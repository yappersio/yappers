//! In-process tests for Yapps realtime in group and Space text channels
//! (`super::app_live`), over real sessions on
//! `hub_net::scoped_link::MemoryNetwork` with a paused clock, which also moves
//! the presence clock (`voice_presence::presence_now_ms`) live notices and
//! buckets run on. The owner's device is the one under test: it joins the
//! instance and runs its real sessions; members' sides are driven by hand
//! ([`ManualPeer`]), so a test writes live notices and signed app frames of
//! its own -- replayed, over-budget or forged ones included -- and sees every
//! frame the owner's session sends back.
//!
//! `TestAccount`, `dial_between`, `invite_and_join`, `handshake_with_owner`,
//! `ManualPeer`, `eventually` and `settle` are trimmed copies of
//! `typing_tests.rs`'s own helpers, per the convention of copying rather than
//! sharing across sibling test modules.

use std::{collections::BTreeSet, sync::Arc, time::Duration};

use hub_core::{
    app_realtime::{AppRealtimeFrame, AppRealtimeFrameUnsigned},
    bounded::BoundedBytes,
    codec::{decode_canonical_body, encode_canonical_body},
    content::ContentFileName,
    ids::{AccountId, RoomChannelId, RoomId, RoomOperationId},
    limits::VIEWING_EXPIRY_MS,
    message::MessageType,
    room_permissions::RoomPermissions,
    room_scope::derive_room_scope_id,
    room_scoped_control::{RoomChannelAccessGrantee, RoomChannelAccessMode},
    room_scoped_session::{
        ROOM_SCOPED_SESSION_ALPN, RoomScopedAppLivePeers, RoomScopedFrame, RoomScopedFrameKind,
    },
    voice_state::VoiceJoinId,
    webxdc::WebxdcInstanceId,
    wire::WireVersion,
};
use hub_crypto::{DeviceKeyBundle, VaultPassword};
use hub_net::{
    EndpointMode, MemoryNetwork, ScopedDialer, ScopedLink, ScopedListener, ScopedSendStream,
    read_frame_generic, write_frame_generic,
};
use hub_store::LocalIdentity;
use tokio::sync::mpsc;

use crate::{HubApp, InitialVaultProtector};

use super::{
    EstablishedScopedSession, ScopedAppLiveChannel, ScopedOutgoingAttachment, app_bundle_hash,
    app_live::{self, APP_LIVE_COVER},
    authoring, blocks, scoped_session_accept, scoped_session_initiate, sync,
};

/// Bound on waiting for what the live path delivers.
const LIVE_BOUND: Duration = Duration::from_secs(10);

/// Bound on a hand-driven member reading one frame: longer than any test
/// here runs.
const FRAME_BOUND: Duration = Duration::from_secs(900);

struct TestAccount {
    _dir: tempfile::TempDir,
    app: Arc<HubApp>,
    identity: LocalIdentity,
    device: Arc<DeviceKeyBundle>,
}

impl TestAccount {
    async fn create(password: &str) -> Self {
        let dir = tempfile::tempdir().expect("create test data directory");
        let app = Arc::new(HubApp::open(Some(dir.path())).expect("open app"));
        let vault_password = VaultPassword::new(password);
        let outcome = app
            .create_account(InitialVaultProtector::Password(&vault_password))
            .expect("create account");
        let identity = outcome.account().identity();
        let unlocked = app
            .unlock_local_device_password(&vault_password, 1)
            .expect("unlock device");
        let node = unlocked
            .bind(EndpointMode::LocalOnly)
            .await
            .expect("bind a throwaway endpoint for its device key bundle");
        let device = node.shared_signing_device();
        Self {
            _dir: dir,
            app,
            identity,
            device,
        }
    }

    fn account_id(&self) -> AccountId {
        self.identity.account_id()
    }

    fn endpoint_id(&self) -> hub_core::ids::IrohEndpointId {
        self.identity.iroh_endpoint_id()
    }
}

async fn dial_between(
    network: &MemoryNetwork,
    dialer_id: hub_core::ids::IrohEndpointId,
    listener_id: hub_core::ids::IrohEndpointId,
) -> (Arc<dyn ScopedLink>, Arc<dyn ScopedLink>) {
    let listener_public =
        iroh::EndpointId::from_bytes(listener_id.as_bytes()).expect("a valid endpoint key");
    let listener = network.listen(listener_id, ROOM_SCOPED_SESSION_ALPN);
    let dialer = network.dialer(dialer_id);
    let (dial_result, accept_result) = tokio::join!(
        dialer.dial(
            iroh::EndpointAddr::new(listener_public),
            ROOM_SCOPED_SESSION_ALPN
        ),
        listener.accept()
    );
    (
        dial_result.expect("dial scoped link"),
        accept_result.expect("accept scoped link"),
    )
}

fn invite_and_join(owner: &TestAccount, member: &TestAccount, room_id: RoomId, base_ms: u64) {
    let ticket = owner
        .app
        .scoped_rooms()
        .invite(&owner.device, room_id, member.account_id(), base_ms + 10)
        .expect("invite member");
    let space_ops =
        authoring::fetch_scope_operations(owner.app.store(), authoring::space_scope(room_id))
            .expect("read owner's space scope operations");
    member
        .app
        .scoped_rooms()
        .import_operations(room_id, space_ops, Vec::new())
        .expect("member imports space ops");
    let request = member
        .app
        .scoped_rooms()
        .request_join(&member.device, &ticket, base_ms + 20)
        .expect("build join request");
    let accept_op = member
        .app
        .scoped_rooms()
        .accept_join(&member.device, &ticket, request, base_ms + 30)
        .expect("member accepts invite");
    let report = owner
        .app
        .scoped_rooms()
        .import_operations(room_id, vec![accept_op.clone()], Vec::new())
        .expect("owner imports acceptance");
    assert!(report.admitted.contains(&accept_op.unsigned.operation_id));
}

/// Each pair of `everyone` holds the other's authority in `room_id`.
fn share_authorities(everyone: &[&TestAccount], room_id: RoomId) {
    for a in everyone {
        for b in everyone {
            if a.account_id() != b.account_id() {
                a.app.scoped_rooms().register_account_authority(
                    b.app
                        .scoped_rooms()
                        .local_account_authority(room_id)
                        .expect("peer local authority"),
                );
            }
        }
    }
}

/// A Space with `members` and a text channel, or a group with them and its
/// own text channel, the owner holding a Yapp started in that channel.
async fn live_room(
    owner: &TestAccount,
    members: &[&TestAccount],
    group: bool,
) -> (RoomId, RoomChannelId, WebxdcInstanceId) {
    let rooms = owner.app.scoped_rooms();
    let (room_id, group_channel) = if group {
        let group = rooms
            .create_group(&owner.device, "Friends", 1_000)
            .expect("create a group");
        (group.room_id, Some(group.text_channel_id))
    } else {
        let space = rooms
            .create_space(&owner.device, "Space", 1_000)
            .expect("create a space");
        (space.room_id, None)
    };
    let mut everyone: Vec<&TestAccount> = vec![owner];
    everyone.extend(members.iter().copied());
    share_authorities(&everyone, room_id);
    let mut step_ms = 1_100;
    for member in members {
        invite_and_join(owner, member, room_id, step_ms);
        step_ms += 100;
    }
    let channel_id = match group_channel {
        Some(channel_id) => {
            rooms
                .refresh_channel_epoch(&owner.device, room_id, channel_id, step_ms)
                .expect("seal the group's channel to its members");
            channel_id
        }
        None => rooms
            .create_channel(&owner.device, room_id, "general", step_ms)
            .expect("create a text channel"),
    };
    let create = post_app(owner, room_id, channel_id, step_ms + 100).await;
    let record = rooms
        .channel_app_instance(&owner.device, room_id, channel_id, create)
        .expect("read the app message")
        .expect("the message starts a Yapp");
    (room_id, channel_id, record.instance)
}

/// The owner posts a Yapp in `channel_id`; returns the message's create.
async fn post_app(
    author: &TestAccount,
    room_id: RoomId,
    channel_id: RoomChannelId,
    now_ms: u64,
) -> RoomOperationId {
    let bytes = b"PK a watch-together Yapp".to_vec();
    let dir = tempfile::tempdir().expect("create blob directory");
    let blobs = hub_net::FilesystemBlobStore::load(dir.path().join("blobs"))
        .await
        .expect("load blob store");
    let source = dir.path().join("watch.xdc");
    std::fs::write(&source, &bytes).expect("write bundle");
    let mut staged = author
        .app
        .scoped_rooms()
        .stage_attachments(
            &author.device,
            &blobs,
            room_id,
            channel_id,
            vec![ScopedOutgoingAttachment {
                source_path: source,
                file_name: ContentFileName::new("watch.xdc".to_owned()).unwrap(),
                media_type: hub_core::wire::ContentType::new("application/zip".to_owned()).unwrap(),
            }],
            now_ms,
            None,
        )
        .await
        .expect("stage the bundle");
    staged
        .start_app("Watch", None, app_bundle_hash(&bytes))
        .expect("the message starts a Yapp");
    author
        .app
        .scoped_rooms()
        .commit_staged_attachments(&author.device, &mut staged, "", &[], None, now_ms + 1)
        .expect("post the bundle")
        .operation_id
}

async fn handshake_with_owner(
    network: &MemoryNetwork,
    member: &TestAccount,
    owner: &TestAccount,
    room_id: RoomId,
) -> (Arc<dyn ScopedLink>, sync::ScopedSyncHandle) {
    let (member_link, owner_link) =
        dial_between(network, member.endpoint_id(), owner.endpoint_id()).await;
    let (initiated, accepted): (Result<EstablishedScopedSession, _>, _) = tokio::join!(
        scoped_session_initiate(
            &member.app,
            member_link.clone(),
            room_id,
            &member.device,
            2_000
        ),
        scoped_session_accept(&owner.app, owner_link.clone(), &owner.device, 2_000),
    );
    initiated.expect("the member initiates");
    let owner_session = sync::spawn_scoped_sync(
        Arc::clone(&owner.app),
        owner_link,
        accepted.expect("the owner accepts"),
        Arc::clone(&owner.device),
    );
    (member_link, owner_session)
}

/// A member's side of a session with the owner, driven by hand.
struct ManualPeer {
    _link: Arc<dyn ScopedLink>,
    send: ScopedSendStream,
    frames: mpsc::UnboundedReceiver<RoomScopedFrameKind>,
    owner_session: sync::ScopedSyncHandle,
}

impl ManualPeer {
    /// Connects `member` to the owner and starts the owner's session.
    async fn connect(
        network: &MemoryNetwork,
        member: &TestAccount,
        owner: &TestAccount,
        room_id: RoomId,
    ) -> Self {
        let (link, owner_session) = handshake_with_owner(network, member, owner, room_id).await;
        let (send, mut recv) = link.open_bi().await.expect("open the sync stream");
        let (frames_tx, frames) = mpsc::unbounded_channel();
        tokio::spawn(async move {
            loop {
                let read = read_frame_generic(&mut recv, &[MessageType::RoomScoped], FRAME_BOUND);
                let Ok(frame) = read.await else {
                    return;
                };
                let Ok(frame) = decode_canonical_body::<RoomScopedFrame>(frame.body()) else {
                    return;
                };
                if frames_tx.send(frame.kind).is_err() {
                    return;
                }
            }
        });
        let mut peer = Self {
            _link: link,
            send,
            frames,
            owner_session,
        };
        peer.write(RoomScopedFrameKind::PresenceRequest {
            topic: derive_room_scope_id(&authoring::space_scope(room_id)).unwrap(),
            with_last_seen: false,
            after: None,
        })
        .await;
        let started = peer
            .next_frame(LIVE_BOUND, |kind| {
                matches!(kind, RoomScopedFrameKind::Heads { .. }).then_some(())
            })
            .await;
        assert!(started.is_some(), "the owner's session never started");
        peer
    }

    async fn write(&mut self, kind: RoomScopedFrameKind) {
        let frame = RoomScopedFrame {
            version: WireVersion::new(),
            kind,
        };
        let body = encode_canonical_body(&frame).expect("encode a frame");
        write_frame_generic(&mut self.send, MessageType::RoomScoped, &body, LIVE_BOUND)
            .await
            .expect("write a frame");
    }

    /// Writes one frame to the owner, whose session may have ended.
    async fn try_write(&mut self, kind: RoomScopedFrameKind) {
        let frame = RoomScopedFrame {
            version: WireVersion::new(),
            kind,
        };
        let body = encode_canonical_body(&frame).expect("encode a frame");
        let _ =
            write_frame_generic(&mut self.send, MessageType::RoomScoped, &body, LIVE_BOUND).await;
    }

    async fn next_frame<T>(
        &mut self,
        within: Duration,
        mut wanted: impl FnMut(&RoomScopedFrameKind) -> Option<T>,
    ) -> Option<T> {
        let frames = &mut self.frames;
        tokio::time::timeout(within, async move {
            loop {
                let kind = frames.recv().await?;
                if let Some(found) = wanted(&kind) {
                    return Some(found);
                }
            }
        })
        .await
        .ok()
        .flatten()
    }

    /// Every frame the owner sent so far that `wanted` picks.
    fn drain<T>(&mut self, mut wanted: impl FnMut(&RoomScopedFrameKind) -> Option<T>) -> Vec<T> {
        let mut found = Vec::new();
        while let Ok(kind) = self.frames.try_recv() {
            if let Some(kind) = wanted(&kind) {
                found.push(kind);
            }
        }
        found
    }

    async fn stop(self) {
        let _ = self.owner_session.stop().await;
    }
}

async fn eventually(within: Duration, mut done: impl FnMut() -> bool) -> bool {
    let deadline = tokio::time::Instant::now() + within;
    loop {
        if done() {
            return true;
        }
        if tokio::time::Instant::now() >= deadline {
            return false;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

async fn settle() {
    for _ in 0..200 {
        tokio::task::yield_now().await;
    }
}

fn live_notice(
    channel_id: RoomChannelId,
    instance: WebxdcInstanceId,
    live_id: [u8; 16],
    on: bool,
) -> RoomScopedFrameKind {
    RoomScopedFrameKind::AppLive {
        channel: channel_id,
        instance,
        live_id,
        on,
    }
}

/// One app frame of `member`'s device under `live_id`, signed by it.
fn signed_frame(
    member: &TestAccount,
    room_id: RoomId,
    channel_id: RoomChannelId,
    instance: WebxdcInstanceId,
    live_id: [u8; 16],
    sequence: u64,
    payload: Vec<u8>,
) -> AppRealtimeFrame {
    member
        .device
        .sign_app_realtime_frame(AppRealtimeFrameUnsigned {
            version: WireVersion::new(),
            room_id,
            channel_id,
            join_id: VoiceJoinId::from_bytes(live_id),
            sender_account_id: member.account_id(),
            sender_device_id: member.device.device_id(),
            sender_device_generation: member.device.generation(),
            instance,
            sequence,
            payload: BoundedBytes::new(payload).expect("a payload within the bound"),
            ext: Default::default(),
        })
        .expect("sign an app frame")
}

fn data(frame: AppRealtimeFrame) -> RoomScopedFrameKind {
    RoomScopedFrameKind::AppLiveData(frame)
}

/// The payload of an `AppLiveData` frame.
fn carried(kind: &RoomScopedFrameKind) -> Option<Vec<u8>> {
    match kind {
        RoomScopedFrameKind::AppLiveData(frame) => Some(frame.unsigned.payload.as_slice().to_vec()),
        _ => None,
    }
}

/// What the joined channel received so far.
fn received(channel: &mut ScopedAppLiveChannel) -> Vec<Vec<u8>> {
    let mut frames = Vec::new();
    while let Ok(frame) = channel.frames.try_recv() {
        frames.push(frame);
    }
    frames
}

fn join(
    owner: &TestAccount,
    room_id: RoomId,
    channel_id: RoomChannelId,
    instance: WebxdcInstanceId,
) -> ScopedAppLiveChannel {
    owner
        .app
        .scoped_rooms()
        .join_app_live(&owner.device, room_id, channel_id, instance)
        .expect("the owner joins the Yapp's live session")
}

/// A member connected and live in `instance` under `live_id`, its live notice
/// taken by the owner.
async fn live_member(
    network: &MemoryNetwork,
    member: &TestAccount,
    owner: &TestAccount,
    room_id: RoomId,
    channel_id: RoomChannelId,
    instance: WebxdcInstanceId,
    live_id: [u8; 16],
) -> ManualPeer {
    let mut peer = ManualPeer::connect(network, member, owner, room_id).await;
    peer.write(live_notice(channel_id, instance, live_id, true))
        .await;
    let before = app_live::test_support::live_peers(&owner.app, room_id, &instance);
    assert!(
        eventually(LIVE_BOUND, || {
            app_live::test_support::live_peers(&owner.app, room_id, &instance) > before
        })
        .await,
        "the owner takes the member's live notice"
    );
    peer
}

#[tokio::test(start_paused = true)]
async fn two_members_of_a_group_exchange_frames_and_nothing_is_stored() {
    let owner = TestAccount::create("live-group-owner").await;
    let member = TestAccount::create("live-group-member").await;
    let (room_id, channel_id, instance) = live_room(&owner, &[&member], true).await;
    let mut channel = join(&owner, room_id, channel_id, instance);
    let network = MemoryNetwork::new();
    let mut peer = ManualPeer::connect(&network, &member, &owner, room_id).await;
    // The joined owner tells the new session it is live, and asks it.
    let told = peer
        .next_frame(LIVE_BOUND, |kind| match kind {
            RoomScopedFrameKind::AppLive {
                instance: named,
                on: true,
                live_id,
                ..
            } if *named == instance => Some(*live_id),
            _ => None,
        })
        .await
        .expect("the owner says it is live");
    assert_eq!(
        Some(told),
        app_live::test_support::live_id(&owner.app, &instance)
    );
    peer.write(live_notice(channel_id, instance, [7; 16], true))
        .await;
    assert!(
        eventually(LIVE_BOUND, || {
            app_live::test_support::live_peers(&owner.app, room_id, &instance) == 1
        })
        .await
    );
    settle().await;
    let before = owner
        .app
        .store()
        .persisted_rows_fingerprint()
        .expect("fingerprint the owner's store");

    owner
        .app
        .scoped_rooms()
        .send_app_live(instance, b"play 12.5".to_vec())
        .expect("the owner sends");
    let sent = peer
        .next_frame(LIVE_BOUND, |kind| match kind {
            RoomScopedFrameKind::AppLiveData(frame) => Some(frame.clone()),
            _ => None,
        })
        .await
        .expect("the member receives the frame");
    assert_eq!(sent.unsigned.payload.as_slice(), b"play 12.5");
    assert_eq!(sent.unsigned.sender_account_id, owner.account_id());
    assert_eq!(sent.unsigned.join_id.as_bytes(), &told);
    assert_eq!(sent.unsigned.sequence, 1);

    peer.write(data(signed_frame(
        &member,
        room_id,
        channel_id,
        instance,
        [7; 16],
        1,
        b"pause".to_vec(),
    )))
    .await;
    let mut got = Vec::new();
    assert!(
        eventually(LIVE_BOUND, || {
            got.extend(received(&mut channel));
            !got.is_empty()
        })
        .await
    );
    assert_eq!(got, vec![b"pause".to_vec()]);
    settle().await;
    assert_eq!(
        owner.app.store().persisted_rows_fingerprint().unwrap(),
        before,
        "a live session stores nothing"
    );
    peer.stop().await;
}

#[tokio::test(start_paused = true)]
async fn a_member_who_did_not_join_receives_nothing() {
    let owner = TestAccount::create("live-nojoin-owner").await;
    let live = TestAccount::create("live-nojoin-live").await;
    let viewer = TestAccount::create("live-nojoin-viewer").await;
    let (room_id, channel_id, instance) = live_room(&owner, &[&live, &viewer], false).await;
    let mut channel = join(&owner, room_id, channel_id, instance);
    let network = MemoryNetwork::new();
    let mut live_peer = live_member(
        &network, &live, &owner, room_id, channel_id, instance, [1; 16],
    )
    .await;
    let mut viewer_peer = ManualPeer::connect(&network, &viewer, &owner, room_id).await;
    viewer_peer
        .write(RoomScopedFrameKind::Viewing {
            topic: derive_room_scope_id(&authoring::space_scope(room_id)).unwrap(),
            channel: Some(channel_id),
        })
        .await;
    settle().await;

    owner
        .app
        .scoped_rooms()
        .send_app_live(instance, b"beat 1".to_vec())
        .unwrap();
    live_peer
        .write(data(signed_frame(
            &live,
            room_id,
            channel_id,
            instance,
            [1; 16],
            1,
            b"seek 30".to_vec(),
        )))
        .await;
    assert_eq!(
        live_peer.next_frame(LIVE_BOUND, carried).await,
        Some(b"beat 1".to_vec())
    );
    assert!(eventually(LIVE_BOUND, || !received(&mut channel).is_empty()).await);
    tokio::time::sleep(Duration::from_secs(2)).await;
    assert!(
        viewer_peer.drain(carried).is_empty(),
        "a viewer that did not join gets no frame"
    );
    live_peer.stop().await;
    viewer_peer.stop().await;
}

#[tokio::test(start_paused = true)]
async fn a_frame_reaches_a_joined_device_two_sessions_away_once() {
    let owner = TestAccount::create("live-hop-owner").await;
    let a = TestAccount::create("live-hop-a").await;
    let b = TestAccount::create("live-hop-b").await;
    let (room_id, channel_id, instance) = live_room(&owner, &[&a, &b], false).await;
    let mut channel = join(&owner, room_id, channel_id, instance);
    let network = MemoryNetwork::new();
    let mut peer_a =
        live_member(&network, &a, &owner, room_id, channel_id, instance, [1; 16]).await;
    let mut peer_b =
        live_member(&network, &b, &owner, room_id, channel_id, instance, [2; 16]).await;

    let frame = signed_frame(
        &a,
        room_id,
        channel_id,
        instance,
        [1; 16],
        1,
        b"seek 42".to_vec(),
    );
    peer_a.write(data(frame.clone())).await;
    let forwarded = peer_b
        .next_frame(LIVE_BOUND, |kind| match kind {
            RoomScopedFrameKind::AppLiveData(frame) => Some(frame.clone()),
            _ => None,
        })
        .await
        .expect("b, two sessions from a, gets a's frame");
    assert_eq!(forwarded, frame, "forwarded unchanged");
    // The same frame again, as from a second path: taken and forwarded once.
    peer_a.write(data(frame)).await;
    tokio::time::sleep(Duration::from_secs(2)).await;
    assert!(peer_b.drain(carried).is_empty(), "forwarded once");
    assert!(peer_a.drain(carried).is_empty(), "never back to its sender");
    assert_eq!(received(&mut channel), vec![b"seek 42".to_vec()]);
    peer_a.stop().await;
    peer_b.stop().await;
}

#[tokio::test(start_paused = true)]
async fn a_replayed_or_older_sequence_is_dropped_and_not_forwarded() {
    let owner = TestAccount::create("live-replay-owner").await;
    let a = TestAccount::create("live-replay-a").await;
    let b = TestAccount::create("live-replay-b").await;
    let (room_id, channel_id, instance) = live_room(&owner, &[&a, &b], false).await;
    let mut channel = join(&owner, room_id, channel_id, instance);
    let network = MemoryNetwork::new();
    let mut peer_a =
        live_member(&network, &a, &owner, room_id, channel_id, instance, [1; 16]).await;
    let mut peer_b =
        live_member(&network, &b, &owner, room_id, channel_id, instance, [2; 16]).await;

    for (sequence, payload) in [(5, "five"), (5, "five again"), (3, "three"), (6, "six")] {
        peer_a
            .write(data(signed_frame(
                &a,
                room_id,
                channel_id,
                instance,
                [1; 16],
                sequence,
                payload.as_bytes().to_vec(),
            )))
            .await;
    }
    let mut got = Vec::new();
    assert!(
        eventually(LIVE_BOUND, || {
            got.extend(received(&mut channel));
            got.len() >= 2
        })
        .await
    );
    tokio::time::sleep(Duration::from_secs(2)).await;
    got.extend(received(&mut channel));
    assert_eq!(got, vec![b"five".to_vec(), b"six".to_vec()]);
    assert_eq!(
        peer_b.drain(carried),
        vec![b"five".to_vec(), b"six".to_vec()]
    );
    peer_a.stop().await;
    peer_b.stop().await;
}

#[tokio::test(start_paused = true)]
async fn a_frame_over_the_senders_bucket_is_dropped_by_every_receiver() {
    let owner = TestAccount::create("live-bucket-owner").await;
    let a = TestAccount::create("live-bucket-a").await;
    let b = TestAccount::create("live-bucket-b").await;
    let (room_id, channel_id, instance) = live_room(&owner, &[&a, &b], false).await;
    let mut channel = join(&owner, room_id, channel_id, instance);
    let network = MemoryNetwork::new();
    let mut peer_a =
        live_member(&network, &a, &owner, room_id, channel_id, instance, [1; 16]).await;
    let mut peer_b =
        live_member(&network, &b, &owner, room_id, channel_id, instance, [2; 16]).await;

    // Twelve 15,000-byte frames at once: 180,000 bytes against a 128 KiB
    // burst. The rest refills at 32 KiB/s only.
    let sent = 12_u8;
    for sequence in 1..=sent {
        let mut payload = vec![sequence; 15_000];
        payload[0] = sequence;
        peer_a
            .write(data(signed_frame(
                &a,
                room_id,
                channel_id,
                instance,
                [1; 16],
                u64::from(sequence),
                payload,
            )))
            .await;
    }
    tokio::time::sleep(Duration::from_millis(200)).await;
    let delivered: Vec<u8> = received(&mut channel)
        .iter()
        .map(|frame| frame[0])
        .collect();
    let forwarded: Vec<u8> = peer_b.drain(carried).iter().map(|frame| frame[0]).collect();
    assert!(
        delivered.len() < usize::from(sent),
        "frames over the bucket are dropped: {delivered:?}"
    );
    assert!(delivered.len() >= 8, "the burst passes: {delivered:?}");
    assert_eq!(forwarded, delivered, "what is dropped is never forwarded");
    peer_a.stop().await;
    peer_b.stop().await;
}

#[tokio::test(start_paused = true)]
async fn three_strikes_stop_a_sender_until_it_joins_again() {
    let owner = TestAccount::create("live-strikes-owner").await;
    let a = TestAccount::create("live-strikes-a").await;
    let (room_id, channel_id, instance) = live_room(&owner, &[&a], false).await;
    let mut channel = join(&owner, room_id, channel_id, instance);
    let network = MemoryNetwork::new();
    let mut peer_a =
        live_member(&network, &a, &owner, room_id, channel_id, instance, [1; 16]).await;

    // The first largest frame empties the bucket; three more strike out.
    for sequence in 1..=4 {
        peer_a
            .write(data(signed_frame(
                &a,
                room_id,
                channel_id,
                instance,
                [1; 16],
                sequence,
                vec![9; 128_000],
            )))
            .await;
    }
    assert!(eventually(LIVE_BOUND, || received(&mut channel).len() == 1).await);
    // Well past a full refill, the stopped live session stays stopped.
    tokio::time::sleep(Duration::from_secs(5)).await;
    peer_a
        .write(data(signed_frame(
            &a,
            room_id,
            channel_id,
            instance,
            [1; 16],
            5,
            b"small".to_vec(),
        )))
        .await;
    tokio::time::sleep(Duration::from_secs(1)).await;
    assert!(
        received(&mut channel).is_empty(),
        "a stopped sender is not taken"
    );
    // Joining again, under a new live id, it is heard again.
    peer_a
        .write(live_notice(channel_id, instance, [3; 16], true))
        .await;
    peer_a
        .write(data(signed_frame(
            &a,
            room_id,
            channel_id,
            instance,
            [3; 16],
            1,
            b"back".to_vec(),
        )))
        .await;
    let mut got = Vec::new();
    assert!(
        eventually(LIVE_BOUND, || {
            got.extend(received(&mut channel));
            !got.is_empty()
        })
        .await
    );
    assert_eq!(got, vec![b"back".to_vec()]);
    peer_a.stop().await;
}

#[tokio::test(start_paused = true)]
async fn a_member_without_send_message_may_listen_but_not_send() {
    let owner = TestAccount::create("live-mute-owner").await;
    let a = TestAccount::create("live-mute-a").await;
    let (room_id, channel_id, instance) = live_room(&owner, &[&a], false).await;
    let everyone = super::governance::state(&owner.app, room_id)
        .unwrap()
        .default_member_permissions()
        .expect("the Space's Everyone mask");
    owner
        .app
        .scoped_rooms()
        .set_everyone_permissions(
            &owner.device,
            room_id,
            everyone.difference(RoomPermissions::SEND_MESSAGE),
            5_000,
        )
        .expect("nobody but the owner may send");
    let state = super::governance::state(&owner.app, room_id).unwrap();
    assert!(!state.app_live_standing(a.account_id(), channel_id));
    assert!(state.channel_access(a.account_id(), channel_id).is_some());
    let mut channel = join(&owner, room_id, channel_id, instance);
    let network = MemoryNetwork::new();
    let mut peer_a =
        live_member(&network, &a, &owner, room_id, channel_id, instance, [1; 16]).await;

    // It listens: the owner's frames reach it.
    owner
        .app
        .scoped_rooms()
        .send_app_live(instance, b"play".to_vec())
        .unwrap();
    assert_eq!(
        peer_a.next_frame(LIVE_BOUND, carried).await,
        Some(b"play".to_vec())
    );
    // It does not send: its frames are dropped.
    peer_a
        .write(data(signed_frame(
            &a,
            room_id,
            channel_id,
            instance,
            [1; 16],
            1,
            b"seek".to_vec(),
        )))
        .await;
    tokio::time::sleep(Duration::from_secs(2)).await;
    assert!(received(&mut channel).is_empty());
    peer_a.stop().await;
}

#[tokio::test(start_paused = true)]
async fn a_kicked_members_frames_stop_at_once() {
    let owner = TestAccount::create("live-kick-owner").await;
    let a = TestAccount::create("live-kick-a").await;
    let (room_id, channel_id, instance) = live_room(&owner, &[&a], false).await;
    let mut channel = join(&owner, room_id, channel_id, instance);
    let network = MemoryNetwork::new();
    let mut peer_a =
        live_member(&network, &a, &owner, room_id, channel_id, instance, [1; 16]).await;
    peer_a
        .write(data(signed_frame(
            &a,
            room_id,
            channel_id,
            instance,
            [1; 16],
            1,
            b"before".to_vec(),
        )))
        .await;
    assert!(
        eventually(LIVE_BOUND, || received(&mut channel)
            == vec![b"before".to_vec()])
        .await
    );

    owner
        .app
        .scoped_rooms()
        .kick_member(&owner.device, room_id, a.account_id(), 6_000)
        .expect("kick the member");
    peer_a
        .try_write(data(signed_frame(
            &a,
            room_id,
            channel_id,
            instance,
            [1; 16],
            2,
            b"after".to_vec(),
        )))
        .await;
    tokio::time::sleep(Duration::from_secs(2)).await;
    assert!(
        received(&mut channel).is_empty(),
        "a kicked member is not heard"
    );
    peer_a.stop().await;
}

/// A member in timeout keeps reading but its app frames, like its reactions,
/// votes and voice, are refused here and never forwarded.
#[tokio::test(start_paused = true)]
async fn a_timed_out_members_frames_are_dropped_and_not_forwarded() {
    let owner = TestAccount::create("live-timeout-owner").await;
    let a = TestAccount::create("live-timeout-a").await;
    let b = TestAccount::create("live-timeout-b").await;
    let (room_id, channel_id, instance) = live_room(&owner, &[&a, &b], false).await;
    let mut channel = join(&owner, room_id, channel_id, instance);
    let network = MemoryNetwork::new();
    let mut peer_a =
        live_member(&network, &a, &owner, room_id, channel_id, instance, [1; 16]).await;
    let mut peer_b =
        live_member(&network, &b, &owner, room_id, channel_id, instance, [2; 16]).await;
    peer_a
        .write(data(signed_frame(
            &a,
            room_id,
            channel_id,
            instance,
            [1; 16],
            1,
            b"before".to_vec(),
        )))
        .await;
    assert!(
        eventually(LIVE_BOUND, || received(&mut channel)
            == vec![b"before".to_vec()])
        .await
    );
    assert_eq!(peer_b.drain(carried), vec![b"before".to_vec()]);

    let now_ms = super::voice_presence::presence_now_ms().expect("a presence clock");
    owner
        .app
        .scoped_rooms()
        .time_out_member(
            &owner.device,
            room_id,
            a.account_id(),
            Some(600_000),
            now_ms,
        )
        .expect("time the member out");
    peer_a
        .write(data(signed_frame(
            &a,
            room_id,
            channel_id,
            instance,
            [1; 16],
            2,
            b"after".to_vec(),
        )))
        .await;
    tokio::time::sleep(Duration::from_secs(2)).await;
    assert!(
        received(&mut channel).is_empty(),
        "a timed-out member is not heard"
    );
    assert!(
        peer_b.drain(carried).is_empty(),
        "a timed-out member's frame is not forwarded"
    );
    peer_a.stop().await;
    peer_b.stop().await;
}

/// A member's device that floods empty frames under ever new live ids is held
/// by its byte bucket, and what this device keeps of it stays a few live ids.
#[tokio::test(start_paused = true)]
async fn empty_frames_under_rotating_live_ids_stay_bounded() {
    let owner = TestAccount::create("live-flood-owner").await;
    let a = TestAccount::create("live-flood-a").await;
    let b = TestAccount::create("live-flood-b").await;
    let (room_id, channel_id, instance) = live_room(&owner, &[&a, &b], false).await;
    let _channel = join(&owner, room_id, channel_id, instance);
    let network = MemoryNetwork::new();
    let mut peer_a =
        live_member(&network, &a, &owner, room_id, channel_id, instance, [1; 16]).await;
    let mut peer_b =
        live_member(&network, &b, &owner, room_id, channel_id, instance, [2; 16]).await;

    let sent: u16 = 3_000;
    for n in 0..sent {
        let mut live_id = [7; 16];
        live_id[..2].copy_from_slice(&n.to_be_bytes());
        peer_a
            .write(data(signed_frame(
                &a,
                room_id,
                channel_id,
                instance,
                live_id,
                1,
                Vec::new(),
            )))
            .await;
    }
    tokio::time::sleep(Duration::from_secs(2)).await;
    let kept = app_live::test_support::sender_live_ids(&owner.app, &instance);
    assert!(kept <= 8, "the live ids kept stay bounded: {kept}");
    let forwarded = peer_b.drain(carried).len();
    assert!(
        forwarded < usize::from(sent),
        "empty frames are charged to the bucket: {forwarded} of {sent} forwarded"
    );
    peer_a.stop().await;
    peer_b.stop().await;
}

/// Owner decision 2026-11-26: a block only hides, so a blocked member's frames are delivered
/// and forwarded like anyone's and the app's live state stays one for every member.
#[tokio::test(start_paused = true)]
async fn a_blocked_members_frames_are_delivered_and_forwarded_here() {
    let owner = TestAccount::create("live-block-owner").await;
    let a = TestAccount::create("live-block-a").await;
    let b = TestAccount::create("live-block-b").await;
    let (room_id, channel_id, instance) = live_room(&owner, &[&a, &b], false).await;
    let mut channel = join(&owner, room_id, channel_id, instance);
    let network = MemoryNetwork::new();
    let mut peer_a =
        live_member(&network, &a, &owner, room_id, channel_id, instance, [1; 16]).await;
    let mut peer_b =
        live_member(&network, &b, &owner, room_id, channel_id, instance, [2; 16]).await;
    blocks::set_blocked_for_test(&owner.app, &[a.account_id()]);

    peer_a
        .write(data(signed_frame(
            &a,
            room_id,
            channel_id,
            instance,
            [1; 16],
            1,
            b"blocked".to_vec(),
        )))
        .await;
    assert_eq!(
        peer_b.next_frame(LIVE_BOUND, carried).await,
        Some(b"blocked".to_vec()),
        "a blocked member's frame is forwarded"
    );
    peer_b
        .write(data(signed_frame(
            &b,
            room_id,
            channel_id,
            instance,
            [2; 16],
            1,
            b"heard".to_vec(),
        )))
        .await;
    assert_eq!(
        peer_a.next_frame(LIVE_BOUND, carried).await,
        Some(b"heard".to_vec()),
        "the blocked member still hears others through here"
    );
    tokio::time::sleep(Duration::from_secs(1)).await;
    assert_eq!(
        received(&mut channel),
        vec![b"blocked".to_vec(), b"heard".to_vec()],
        "the blocked member's frame reaches the app here"
    );
    // After the unblock nothing changes for the app.
    blocks::set_blocked_for_test(&owner.app, &[]);
    peer_a
        .write(data(signed_frame(
            &a,
            room_id,
            channel_id,
            instance,
            [1; 16],
            2,
            b"unblocked".to_vec(),
        )))
        .await;
    assert_eq!(
        peer_b.next_frame(LIVE_BOUND, carried).await,
        Some(b"unblocked".to_vec())
    );
    tokio::time::sleep(Duration::from_secs(1)).await;
    assert_eq!(received(&mut channel), vec![b"unblocked".to_vec()]);
    peer_a.stop().await;
    peer_b.stop().await;
}

#[tokio::test(start_paused = true)]
async fn a_device_in_a_voice_call_still_joins_and_sends() {
    let owner = TestAccount::create("live-voice-owner").await;
    let a = TestAccount::create("live-voice-a").await;
    let (room_id, channel_id, instance) = live_room(&owner, &[&a], false).await;
    let rooms = owner.app.scoped_rooms();
    let voice = rooms
        .create_voice_channel(
            &owner.device,
            room_id,
            "voice",
            &[(
                RoomChannelAccessGrantee::Everyone,
                RoomChannelAccessMode::READ_WRITE,
            )],
            7_000,
        )
        .expect("create a voice channel");
    rooms
        .join_voice(&owner.device, room_id, voice)
        .expect("the owner is in a call");
    let _channel = join(&owner, room_id, channel_id, instance);
    let network = MemoryNetwork::new();
    let mut peer_a =
        live_member(&network, &a, &owner, room_id, channel_id, instance, [1; 16]).await;
    rooms
        .send_app_live(instance, b"play".to_vec())
        .expect("a device in a call sends");
    assert_eq!(
        peer_a.next_frame(LIVE_BOUND, carried).await,
        Some(b"play".to_vec())
    );
    assert!(rooms.local_voice_channel().is_some(), "the call goes on");
    peer_a.stop().await;
}

#[tokio::test(start_paused = true)]
async fn leaving_sends_off_and_peers_forget_within_the_expiry() {
    let owner = TestAccount::create("live-leave-owner").await;
    let a = TestAccount::create("live-leave-a").await;
    let (room_id, channel_id, instance) = live_room(&owner, &[&a], false).await;
    let _channel = join(&owner, room_id, channel_id, instance);
    let network = MemoryNetwork::new();
    let mut peer_a =
        live_member(&network, &a, &owner, room_id, channel_id, instance, [1; 16]).await;
    let live_id = app_live::test_support::live_id(&owner.app, &instance).unwrap();

    // A member that stops renewing is forgotten within the expiry.
    tokio::time::sleep(Duration::from_millis(VIEWING_EXPIRY_MS + 1_000)).await;
    assert_eq!(
        app_live::test_support::live_peers(&owner.app, room_id, &instance),
        0
    );
    owner
        .app
        .scoped_rooms()
        .send_app_live(instance, b"to nobody".to_vec())
        .unwrap();
    // One that says so again is live again, and its off is taken at once.
    peer_a
        .write(live_notice(channel_id, instance, [1; 16], true))
        .await;
    assert!(
        eventually(LIVE_BOUND, || {
            app_live::test_support::live_peers(&owner.app, room_id, &instance) == 1
        })
        .await
    );
    peer_a
        .write(live_notice(channel_id, instance, [1; 16], false))
        .await;
    assert!(
        eventually(LIVE_BOUND, || {
            app_live::test_support::live_peers(&owner.app, room_id, &instance) == 0
        })
        .await
    );
    assert!(
        peer_a.drain(carried).is_empty(),
        "a forgotten peer gets nothing"
    );

    owner.app.scoped_rooms().leave_app_live(instance);
    let off = peer_a
        .next_frame(LIVE_BOUND, |kind| match kind {
            RoomScopedFrameKind::AppLive {
                instance: named,
                live_id,
                on: false,
                ..
            } if *named == instance => Some(*live_id),
            _ => None,
        })
        .await;
    assert_eq!(off, Some(live_id), "leaving says off");
    assert!(!owner.app.scoped_rooms().app_live_joined(&instance));
    assert_eq!(
        owner
            .app
            .scoped_rooms()
            .send_app_live(instance, b"x".to_vec())
            .err()
            .map(|error| error.to_string()),
        Some("this device has not joined the app's live session".to_owned())
    );
    peer_a.stop().await;
}

#[tokio::test(start_paused = true)]
async fn a_device_below_cover_dials_the_peers_it_learns_of() {
    let owner = TestAccount::create("live-cover-owner").await;
    let a = TestAccount::create("live-cover-a").await;
    let c = TestAccount::create("live-cover-c").await;
    let d = TestAccount::create("live-cover-d").await;
    let (room_id, channel_id, instance) = live_room(&owner, &[&a, &c, &d], false).await;
    let _channel = join(&owner, room_id, channel_id, instance);
    let network = MemoryNetwork::new();
    let mut peer_a = ManualPeer::connect(&network, &a, &owner, room_id).await;
    // Below cover, the new session is asked who is live.
    let asked = peer_a
        .next_frame(LIVE_BOUND, |kind| {
            matches!(kind, RoomScopedFrameKind::AppLiveQuery { instance: named, .. } if *named == instance)
                .then_some(())
        })
        .await;
    assert!(asked.is_some(), "a device below cover asks");
    let mut named = vec![c.account_id(), d.account_id(), owner.account_id()];
    named.sort();
    peer_a
        .write(RoomScopedFrameKind::AppLivePeers {
            channel: channel_id,
            instance,
            accounts: RoomScopedAppLivePeers::new(named).unwrap(),
        })
        .await;
    let learned: BTreeSet<AccountId> = [c.account_id(), d.account_id()].into();
    assert!(
        eventually(LIVE_BOUND, || {
            app_live::test_support::learned(&owner.app, &instance) == learned
        })
        .await,
        "the accounts it names are learned, the owner's own left out"
    );
    let live = owner.app.scoped_room_runtime.app_live();
    let candidates = live.candidate_peers(room_id, 16);
    assert_eq!(
        candidates.iter().copied().collect::<BTreeSet<_>>(),
        learned,
        "the session runtime gets them as candidates"
    );
    let connected: BTreeSet<AccountId> = [a.account_id()].into();
    let dials: BTreeSet<AccountId> = live
        .cover_dials(room_id, &connected, &candidates)
        .into_iter()
        .collect();
    assert_eq!(
        dials, learned,
        "and dials them, being below {APP_LIVE_COVER}"
    );
    // One already connected is not dialed again.
    let connected: BTreeSet<AccountId> = [a.account_id(), c.account_id()].into();
    assert_eq!(
        live.cover_dials(room_id, &connected, &candidates),
        vec![d.account_id()]
    );

    // It answers a query the same way: its live peers and what it learned.
    peer_a
        .write(live_notice(channel_id, instance, [1; 16], true))
        .await;
    peer_a
        .write(RoomScopedFrameKind::AppLiveQuery {
            channel: channel_id,
            instance,
        })
        .await;
    let answer = peer_a
        .next_frame(LIVE_BOUND, |kind| match kind {
            RoomScopedFrameKind::AppLivePeers { accounts, .. } => {
                Some(accounts.as_slice().iter().copied().collect::<BTreeSet<_>>())
            }
            _ => None,
        })
        .await
        .expect("a query is answered");
    let mut expected = learned.clone();
    expected.insert(owner.account_id());
    assert_eq!(answer, expected, "the asker itself is left out");
    peer_a.stop().await;
}

#[tokio::test(start_paused = true)]
async fn the_chat_lock_leaves_the_live_session() {
    let owner = TestAccount::create("live-lock-owner").await;
    let a = TestAccount::create("live-lock-a").await;
    let (room_id, channel_id, instance) = live_room(&owner, &[&a], true).await;
    let _channel = join(&owner, room_id, channel_id, instance);
    let network = MemoryNetwork::new();
    let mut peer_a =
        live_member(&network, &a, &owner, room_id, channel_id, instance, [1; 16]).await;

    owner
        .app
        .chat_lock_lock(
            owner.account_id(),
            hub_store::ChatLockTarget::room(room_id),
            8_000,
        )
        .expect("lock the group");
    let off = peer_a
        .next_frame(LIVE_BOUND, |kind| {
            matches!(kind, RoomScopedFrameKind::AppLive { on: false, instance: named, .. } if *named == instance)
                .then_some(())
        })
        .await;
    assert!(off.is_some(), "the lock leaves the live session");
    assert!(!owner.app.scoped_rooms().app_live_joined(&instance));
    peer_a.stop().await;
}

/// Forward behaviour (item 4): a frame of a kind a newer Yappers adds (a future app-live
/// variant) is answered `Unsupported` and ignored; the session stays up and the next frame
/// still flows.
#[tokio::test(start_paused = true)]
async fn an_unknown_frame_kind_is_ignored_and_the_session_stays_up() {
    let owner = TestAccount::create("live-future-owner").await;
    let a = TestAccount::create("live-future-a").await;
    let b = TestAccount::create("live-future-b").await;
    let (room_id, channel_id, instance) = live_room(&owner, &[&a, &b], false).await;
    let mut channel = join(&owner, room_id, channel_id, instance);
    let network = MemoryNetwork::new();
    let mut peer_a =
        live_member(&network, &a, &owner, room_id, channel_id, instance, [1; 16]).await;
    let mut peer_b =
        live_member(&network, &b, &owner, room_id, channel_id, instance, [2; 16]).await;
    // What a newer build writes: this build refuses to encode a kind it does not know, so the
    // frame goes out as raw bytes.
    let future = postcard::to_allocvec(&RoomScopedFrame {
        version: WireVersion::new(),
        kind: RoomScopedFrameKind::Unknown { tag: 900 },
    })
    .expect("raw bytes of a future frame");
    write_frame_generic(
        &mut peer_a.send,
        MessageType::RoomScoped,
        &future,
        LIVE_BOUND,
    )
    .await
    .expect("write the future frame");
    let answered = peer_a
        .next_frame(LIVE_BOUND, |kind| match kind {
            RoomScopedFrameKind::Unsupported { kind } => Some(*kind),
            _ => None,
        })
        .await;
    assert_eq!(
        answered,
        Some(900),
        "the owner says it does not know the kind"
    );
    let frame = signed_frame(
        &a,
        room_id,
        channel_id,
        instance,
        [1; 16],
        1,
        b"after".to_vec(),
    );
    peer_a.write(data(frame.clone())).await;
    let forwarded = peer_b
        .next_frame(LIVE_BOUND, |kind| match kind {
            RoomScopedFrameKind::AppLiveData(frame) => Some(frame.clone()),
            _ => None,
        })
        .await
        .expect("the session is still up after the unknown frame");
    assert_eq!(forwarded, frame);
    assert_eq!(received(&mut channel), vec![b"after".to_vec()]);
    peer_a.stop().await;
    peer_b.stop().await;
}
