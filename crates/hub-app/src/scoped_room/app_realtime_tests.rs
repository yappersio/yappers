//! Note 33, S7r2: app room live sessions end to end -- real apps in one
//! process, voice presence over real sessions on `MemoryNetwork`, voice links
//! over `MemoryVoiceNetwork`, a paused clock. The helpers are trimmed copies
//! of `voice_forward_tests.rs`'s own (the convention of sibling test
//! modules).

use std::{collections::BTreeSet, sync::Arc, time::Duration};

use hub_core::{
    app_realtime::{AppRealtimeFrame, AppRealtimeFrameUnsigned},
    bounded::BoundedBytes,
    codec::OpaqueExtensions,
    ids::{AccountId, DeviceId, IrohEndpointId, RoomChannelId, RoomId, RoomOperationId},
    room_scoped_control::{RoomChannelAccessGrantee, RoomChannelAccessMode, RoomChannelType},
    room_scoped_session::ROOM_SCOPED_SESSION_ALPN,
    webxdc::WebxdcInstanceId,
    wire::WireVersion,
};
use hub_crypto::{DeviceKeyBundle, VaultPassword};
use hub_net::{
    EndpointMode, MemoryNetwork, ScopedDialer, ScopedLink, ScopedListener,
    voice_link::{MAX_PENDING_VOICE_LINKS, MemoryVoiceNetwork, encode_app_frame_stream},
};
use hub_store::LocalIdentity;
use tokio::{sync::mpsc, time::Instant};

use crate::{HubApp, InitialVaultProtector, ScopedAppRealtimeChannel, ScopedAppRealtimeError};

use super::{
    app_realtime::test_support, authoring, governance, scoped_session_accept,
    scoped_session_initiate, sync, voice_links,
};

const LIVE_BOUND: Duration = Duration::from_secs(10);
const SETTLE_BOUND: Duration = Duration::from_secs(120);
/// The app room's state epoch every test pins.
const STATE_EPOCH: u32 = 1;

/// The app room's instance id, as its place derives it (HUNT-apps-6).
fn instance_of(room_id: RoomId, channel_id: RoomChannelId) -> WebxdcInstanceId {
    hub_core::webxdc::app_room_instance_id(room_id, channel_id, STATE_EPOCH)
}

type Key = (AccountId, DeviceId);

/// Moves paused time in fixed steps while real scheduling runs between them.
struct TestClock(tokio::task::JoinHandle<()>);

impl TestClock {
    fn start() -> Self {
        Self(tokio::spawn(async {
            let step = Duration::from_millis(10);
            let mut last_step = std::time::Instant::now();
            loop {
                std::thread::sleep(Duration::from_millis(1));
                tokio::task::yield_now().await;
                if last_step.elapsed() >= step {
                    tokio::time::advance(step).await;
                    last_step = std::time::Instant::now();
                }
            }
        }))
    }
}

impl Drop for TestClock {
    fn drop(&mut self) {
        self.0.abort();
    }
}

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

    fn endpoint_id(&self) -> IrohEndpointId {
        self.identity.iroh_endpoint_id()
    }

    fn key(&self) -> Key {
        (self.account_id(), self.device.device_id())
    }
}

async fn dial_between(
    network: &MemoryNetwork,
    dialer_id: IrohEndpointId,
    listener_id: IrohEndpointId,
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

/// Invites `member` into `owner`'s Space; answers its membership.
fn invite_and_join(
    owner: &TestAccount,
    member: &TestAccount,
    room_id: RoomId,
    base_ms: u64,
) -> RoomOperationId {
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
    accept_op.unsigned.operation_id
}

async fn eventually(
    within: Duration,
    sessions: &[sync::ScopedSyncHandle],
    mut done: impl FnMut() -> bool,
) -> bool {
    let deadline = Instant::now() + within;
    loop {
        if done() {
            return true;
        }
        assert!(
            sessions.iter().all(|session| !session.is_finished()),
            "a session ended"
        );
        if Instant::now() >= deadline {
            return false;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

async fn session_with_owner(
    network: &MemoryNetwork,
    member: &TestAccount,
    owner: &TestAccount,
    room_id: RoomId,
) -> (sync::ScopedSyncHandle, sync::ScopedSyncHandle) {
    let (member_link, owner_link) =
        dial_between(network, member.endpoint_id(), owner.endpoint_id()).await;
    let (initiated, accepted) = tokio::join!(
        scoped_session_initiate(
            &member.app,
            member_link.clone(),
            room_id,
            &member.device,
            2_000
        ),
        scoped_session_accept(&owner.app, owner_link.clone(), &owner.device, 2_000),
    );
    let owner_session = sync::spawn_scoped_sync(
        Arc::clone(&owner.app),
        owner_link,
        accepted.expect("the owner accepts"),
        Arc::clone(&owner.device),
    );
    let member_session = sync::spawn_scoped_sync(
        Arc::clone(&member.app),
        member_link,
        initiated.expect("the member initiates"),
        Arc::clone(&member.device),
    );
    (member_session, owner_session)
}

fn attach_transport(network: &MemoryVoiceNetwork, account: &TestAccount) {
    let listener = network.listen(account.endpoint_id());
    let capacity = voice_links::voice_link_capacity(&account.app);
    let (inbound, receiver) = mpsc::channel(MAX_PENDING_VOICE_LINKS);
    tokio::spawn(async move {
        while let Ok(link) = listener.accept().await {
            let Some(link) = capacity.admit_inbound(link, hub_net::PeerStanding::Account) else {
                continue;
            };
            if inbound.send(link).await.is_err() {
                return;
            }
        }
    });
    voice_links::attach_voice_link_transport(
        &account.app,
        network.dialer(account.endpoint_id()),
        receiver,
    );
}

/// The app room's instance row on `account`'s device, as S6 writes it.
fn hold_instance(account: &TestAccount, room_id: RoomId, channel_id: RoomChannelId) {
    let record = hub_store::WebxdcInstance {
        account: account.account_id(),
        instance: instance_of(room_id, channel_id),
        created_by: account.account_id(),
        place: hub_store::WebxdcPlace::AppRoom {
            room_id,
            channel_id,
            state_epoch: STATE_EPOCH,
            lane_id: RoomOperationId::from_bytes([1; 32]),
            pin_operation_id: RoomOperationId::from_bytes([2; 32]),
            bundle_hash: [3; 32],
            bundle_create: RoomOperationId::from_bytes([4; 32]),
            bundle_origin: RoomOperationId::from_bytes([5; 32]),
        },
        salt: [6; 32],
        manifest_name: "Board".to_owned(),
        icon_hash: None,
        bundle_hash: [3; 32],
        bundle: hub_store::WebxdcBundleRef {
            content_id: hub_core::ids::ContentId::from_bytes([7; 32]),
            ciphertext_blob_hash: hub_core::ids::CiphertextBlobHash::from_bytes([8; 32]),
            ciphertext_bytes: 2,
            plaintext_bytes: 1,
            file_name: "board.xdc".to_owned(),
            media_type: "application/x-webxdc".to_owned(),
        },
        next_sequence: 1,
        next_serial: 1,
        dropped_updates: 0,
        last_seen_serial: 0,
        created_at_ms: 1,
        mode: Default::default(),
    };
    let key = hub_crypto::WebxdcStorageKey::for_device(&account.device);
    account
        .app
        .store()
        .webxdc_state()
        .put_app_room_instance(&key, &record)
        .expect("hold the app room's instance");
}

/// An app room every account of `accounts` holds, each linked to its
/// owner by a session; `read_only` members get read-only access (Listen).
struct Room {
    accounts: Vec<TestAccount>,
    sessions: Vec<sync::ScopedSyncHandle>,
    room_id: RoomId,
    app: RoomChannelId,
}

impl Room {
    async fn new(label: &str, count: usize, read_only: &[usize]) -> Self {
        let mut accounts = Vec::with_capacity(count);
        for index in 0..count {
            accounts.push(TestAccount::create(&format!("{label}-{index}")).await);
        }
        let owner = &accounts[0];
        let room_id = owner
            .app
            .scoped_rooms()
            .create_space(&owner.device, "Space", 1_000)
            .expect("create space")
            .room_id;
        for a in &accounts {
            for b in &accounts {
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
        let mut access = Vec::new();
        for (step, (index, member)) in (1_u64..).zip(accounts.iter().enumerate().skip(1)) {
            let membership = invite_and_join(owner, member, room_id, 1_000 + 100 * step);
            let mode = if read_only.contains(&index) {
                RoomChannelAccessMode::READ_ONLY
            } else {
                RoomChannelAccessMode::READ_WRITE
            };
            access.push((
                RoomChannelAccessGrantee::Member {
                    account_id: member.account_id(),
                    membership_operation_id: membership,
                },
                mode,
            ));
        }
        let app = owner
            .app
            .scoped_rooms()
            .create_channel_of_type(
                &owner.device,
                room_id,
                "board",
                RoomChannelType::APP,
                None,
                &access,
                1_000 + 100 * count as u64,
            )
            .expect("create the app room");
        let network = MemoryNetwork::new();
        let mut sessions = Vec::new();
        for member in &accounts[1..] {
            let (member_session, owner_session) =
                session_with_owner(&network, member, owner, room_id).await;
            sessions.push(member_session);
            sessions.push(owner_session);
        }
        for member in &accounts[1..] {
            let knows = || {
                governance::state(&member.app, room_id)
                    .is_ok_and(|state| state.channel(app).is_some())
            };
            assert!(
                eventually(LIVE_BOUND, &sessions, knows).await,
                "a member never learned of the app room"
            );
        }
        let voice_network = MemoryVoiceNetwork::new();
        for account in &accounts {
            attach_transport(&voice_network, account);
            hold_instance(account, room_id, app);
        }
        Self {
            accounts,
            sessions,
            room_id,
            app,
        }
    }

    fn join(&self, index: usize) -> Result<ScopedAppRealtimeChannel, ScopedAppRealtimeError> {
        let account = &self.accounts[index];
        account.app.scoped_rooms().join_app_realtime(
            &account.device,
            self.room_id,
            self.app,
            instance_of(self.room_id, self.app),
        )
    }

    /// Whether `index` holds a session link to every other one of `joined`.
    fn meshed(&self, joined: &[usize]) -> bool {
        joined
            .iter()
            .all(|index| test_support::link_count(&self.accounts[*index].app) == joined.len() - 1)
    }

    async fn stop(self) {
        for session in self.sessions {
            let _ = session.stop().await;
        }
    }
}

/// The next frame `channel` receives within [`LIVE_BOUND`].
async fn next(channel: &mut ScopedAppRealtimeChannel) -> Option<Vec<u8>> {
    tokio::time::timeout(LIVE_BOUND, channel.frames.recv())
        .await
        .ok()
        .flatten()
}

/// What arrives within two seconds, if anything.
async fn nothing_within(channel: &mut ScopedAppRealtimeChannel) -> bool {
    tokio::time::timeout(Duration::from_secs(2), channel.frames.recv())
        .await
        .is_err()
}

/// A frame of `sender`'s live join, signed by `signer`'s device: a modified
/// client's or forwarder's frame when the two differ.
fn frame_from(
    room: &Room,
    sender: usize,
    signer: usize,
    sequence: u64,
    payload: &[u8],
) -> AppRealtimeFrame {
    let account = &room.accounts[sender];
    let join_id = test_support::join_id(&account.app).expect("the sender is in the session");
    let unsigned = AppRealtimeFrameUnsigned {
        version: WireVersion::new(),
        room_id: room.room_id,
        channel_id: room.app,
        join_id,
        sender_account_id: account.account_id(),
        sender_device_id: account.device.device_id(),
        sender_device_generation: account.device.generation(),
        instance: instance_of(room.room_id, room.app),
        sequence,
        payload: BoundedBytes::new(payload.to_vec()).unwrap(),
        ext: OpaqueExtensions::default(),
    };
    let signing = &room.accounts[signer].device;
    if signer == sender {
        signing.sign_app_realtime_frame(unsigned).unwrap()
    } else {
        // Another device cannot sign as the sender: it signs a copy naming
        // itself and carries that signature over the sender's body.
        let mut own = unsigned.clone();
        own.sender_device_id = signing.device_id();
        own.sender_device_generation = signing.generation();
        let signature = signing
            .sign_app_realtime_frame(own)
            .unwrap()
            .device_signature;
        AppRealtimeFrame {
            version: WireVersion::new(),
            unsigned,
            device_signature: signature,
        }
    }
}

/// Mesh: what one member sends reaches the others, once; a read-only
/// (Listen) member receives but cannot send; a device in a voice call is
/// answered busy; after leaving nothing arrives and nothing was stored.
#[tokio::test(start_paused = true)]
async fn a_mesh_session_round_trips_and_a_listener_cannot_send() {
    let _clock = TestClock::start();
    let room = Room::new("ar-mesh", 4, &[3]).await;
    let joined = [0, 1, 2, 3];
    let mut channels: Vec<ScopedAppRealtimeChannel> = joined
        .iter()
        .map(|index| room.join(*index).expect("join the live session"))
        .collect();
    assert!(
        eventually(SETTLE_BOUND, &room.sessions, || room.meshed(&joined)).await,
        "the live session never linked everyone"
    );
    let before: Vec<_> = room
        .accounts
        .iter()
        .map(|account| account.app.store().persisted_rows_fingerprint().unwrap())
        .collect();

    room.accounts[1]
        .app
        .scoped_rooms()
        .send_app_realtime(b"move e4".to_vec())
        .expect("a writer sends");
    for index in [0, 2, 3] {
        assert_eq!(
            next(&mut channels[index]).await.as_deref(),
            Some(&b"move e4"[..])
        );
    }
    assert!(
        nothing_within(&mut channels[1]).await,
        "a sender does not hear itself"
    );

    // Listen standing: no send, and a frame it signs itself is refused by everyone.
    assert!(matches!(
        room.accounts[3]
            .app
            .scoped_rooms()
            .send_app_realtime(b"x".to_vec()),
        Err(ScopedAppRealtimeError::NoSpeak)
    ));
    let forged = encode_app_frame_stream(&frame_from(&room, 3, 3, 1, b"listener")).unwrap();
    assert!(test_support::send_raw_to(&room.accounts[3].app, room.accounts[0].key(), forged).await);
    assert!(
        nothing_within(&mut channels[0]).await,
        "a Listen member's frame is dropped"
    );

    // A second session while joined is busy, and a voice call is never taken over.
    assert!(matches!(
        room.accounts[0].app.scoped_rooms().join_app_realtime(
            &room.accounts[0].device,
            room.room_id,
            room.app,
            [9; 16]
        ),
        Err(ScopedAppRealtimeError::InstanceMissing | ScopedAppRealtimeError::Busy)
    ));

    // Leaving ends the channel; what is sent after reaches nobody who left.
    room.accounts[2]
        .app
        .scoped_rooms()
        .leave_app_realtime()
        .unwrap();
    assert!(next(&mut channels[2]).await.is_none());
    room.accounts[1]
        .app
        .scoped_rooms()
        .send_app_realtime(b"after".to_vec())
        .unwrap();
    assert_eq!(next(&mut channels[0]).await.as_deref(), Some(&b"after"[..]));
    let after: Vec<_> = room
        .accounts
        .iter()
        .map(|account| account.app.store().persisted_rows_fingerprint().unwrap())
        .collect();
    assert_eq!(before, after, "nothing realtime was stored");
    room.stop().await;
}

/// A device in a voice call is told the live session is busy, and stays in
/// its call.
#[tokio::test(start_paused = true)]
async fn a_device_in_a_voice_call_is_busy() {
    let _clock = TestClock::start();
    let room = Room::new("ar-busy", 2, &[]).await;
    let owner = &room.accounts[0];
    let voice = owner
        .app
        .scoped_rooms()
        .create_voice_channel(
            &owner.device,
            room.room_id,
            "lounge",
            &[(
                RoomChannelAccessGrantee::Everyone,
                RoomChannelAccessMode::READ_WRITE,
            )],
            5_000,
        )
        .unwrap();
    owner
        .app
        .scoped_rooms()
        .join_voice(&owner.device, room.room_id, voice)
        .unwrap();
    assert!(matches!(room.join(0), Err(ScopedAppRealtimeError::Busy)));
    assert_eq!(
        owner.app.scoped_rooms().local_voice_channel(),
        Some((room.room_id, voice))
    );
    room.stop().await;
}

/// S7r3: a live session is no voice call. The device shows in no voice
/// channel (no call strip, no "in a call", no people count), and joining a
/// voice channel ends the session and starts a real call there.
#[tokio::test(start_paused = true)]
async fn an_app_session_is_no_voice_call_and_a_voice_join_ends_it() {
    let _clock = TestClock::start();
    let room = Room::new("ar-not-a-call", 2, &[]).await;
    let owner = &room.accounts[0];
    let voice = owner
        .app
        .scoped_rooms()
        .create_voice_channel(
            &owner.device,
            room.room_id,
            "lounge",
            &[(
                RoomChannelAccessGrantee::Everyone,
                RoomChannelAccessMode::READ_WRITE,
            )],
            5_000,
        )
        .unwrap();
    let mut channel = room.join(0).expect("join the live session");
    let rooms = owner.app.scoped_rooms();
    assert!(rooms.app_realtime_joined());
    assert_eq!(rooms.local_voice_channel(), None);
    assert_eq!(rooms.local_voice_join(), None);
    assert_eq!(rooms.local_voice_people(), None);
    // The presence underneath is the app room's, for the links only.
    assert!(test_support::join_id(&owner.app).is_some());

    rooms
        .join_voice(&owner.device, room.room_id, voice)
        .expect("join a voice call");
    assert!(
        !rooms.app_realtime_joined(),
        "the call ended the live session"
    );
    assert!(
        next(&mut channel).await.is_none(),
        "the app's channel ended"
    );
    assert_eq!(rooms.local_voice_channel(), Some((room.room_id, voice)));
    room.stop().await;
}

/// S7r4: a kick ends the kicked member's live session in that Space, as it
/// ends a voice call there; nothing of it stays.
#[tokio::test(start_paused = true)]
async fn a_kick_ends_the_kicked_members_live_session() {
    let _clock = TestClock::start();
    let room = Room::new("ar-kick", 2, &[]).await;
    let mut channel = room.join(1).expect("join the live session");
    let member = &room.accounts[1];
    assert!(member.app.scoped_rooms().app_realtime_joined());
    room.accounts[0]
        .app
        .scoped_rooms()
        .kick_member(
            &room.accounts[0].device,
            room.room_id,
            member.account_id(),
            9_000,
        )
        .expect("kick the member");
    // The kick reaches the kicked device as any Space operation does (its
    // session with the owner may already be gone): it imports the scope.
    let space_ops = authoring::fetch_scope_operations(
        room.accounts[0].app.store(),
        authoring::space_scope(room.room_id),
    )
    .expect("read the owner's space scope");
    member
        .app
        .scoped_rooms()
        .import_operations(room.room_id, space_ops, Vec::new())
        .expect("the kicked member imports the kick");
    let ended = || !member.app.scoped_rooms().app_realtime_joined();
    assert!(
        eventually(LIVE_BOUND, &room.sessions, ended).await,
        "the kicked member's live session never ended"
    );
    assert!(
        next(&mut channel).await.is_none(),
        "the app's channel ended"
    );
    assert!(test_support::join_id(&member.app).is_none());
    room.stop().await;
}

/// The sender's own bucket drops a frame over budget before it leaves; a
/// receiver drops what a modified sender pushes past the bucket, and a frame
/// altered after signing, or signed by another device, is dropped.
#[tokio::test(start_paused = true)]
async fn altered_forged_and_over_budget_frames_are_dropped() {
    let _clock = TestClock::start();
    let room = Room::new("ar-forge", 3, &[]).await;
    let joined = [0, 1, 2];
    let mut channels: Vec<ScopedAppRealtimeChannel> = joined
        .iter()
        .map(|index| room.join(*index).unwrap())
        .collect();
    assert!(eventually(SETTLE_BOUND, &room.sessions, || room.meshed(&joined)).await);
    let rooms = room.accounts[1].app.scoped_rooms();
    rooms.send_app_realtime(vec![1; 128_000]).unwrap();
    assert!(matches!(
        rooms.send_app_realtime(vec![2; 64_000]),
        Err(ScopedAppRealtimeError::OverBudget)
    ));
    assert_eq!(
        next(&mut channels[0]).await.map(|frame| frame.len()),
        Some(128_000)
    );

    let target = room.accounts[0].key();
    let sender = &room.accounts[2].app;
    // Altered after signing: the signature no longer holds.
    let mut altered = frame_from(&room, 2, 2, 50, b"honest");
    altered.unsigned.payload = BoundedBytes::new(b"altered".to_vec()).unwrap();
    assert!(
        test_support::send_raw_to(sender, target, encode_app_frame_stream(&altered).unwrap()).await
    );
    // Made up: account 2 names account 1's join and signs it itself.
    let made_up = frame_from(&room, 1, 2, 51, b"made up");
    assert!(
        test_support::send_raw_to(sender, target, encode_app_frame_stream(&made_up).unwrap()).await
    );
    assert!(
        nothing_within(&mut channels[0]).await,
        "no altered or forged frame arrives"
    );

    // A modified sender past its bucket: the receiver drops the rest.
    for sequence in 60..64 {
        let frame = frame_from(&room, 2, 2, sequence, &vec![3; 100_000]);
        assert!(
            test_support::send_raw_to(sender, target, encode_app_frame_stream(&frame).unwrap())
                .await
        );
    }
    let mut taken = 0;
    while next_quick(&mut channels[0]).await.is_some() {
        taken += 1;
    }
    assert_eq!(taken, 1, "only the burst's worth arrives");
    // Another sender's honest frame still arrives.
    room.accounts[1]
        .app
        .scoped_rooms()
        .send_app_realtime(b"ok".to_vec())
        .unwrap();
    assert_eq!(next(&mut channels[0]).await.as_deref(), Some(&b"ok"[..]));
    room.stop().await;
}

async fn next_quick(channel: &mut ScopedAppRealtimeChannel) -> Option<Vec<u8>> {
    tokio::time::timeout(Duration::from_secs(2), channel.frames.recv())
        .await
        .ok()
        .flatten()
}

/// P-VOICE-FORWARDERS: past ten devices the session runs on forwarders. A
/// listener's frame reaches everyone through them; a home forwarder that
/// alters a relayed frame, or makes one up in another's name, gets it
/// dropped by its listener; and a modified sender over its bucket three
/// times in a minute is dropped from its forwarder's session.
#[tokio::test(start_paused = true)]
async fn a_forwarded_session_relays_and_its_forwarder_cannot_alter_or_forge() {
    let _clock = TestClock::start();
    let count = 14;
    let room = Room::new("ar-forward", count, &[]).await;
    let joined: Vec<usize> = (0..count).collect();
    let mut channels: Vec<ScopedAppRealtimeChannel> = joined
        .iter()
        .map(|index| room.join(*index).unwrap())
        .collect();
    let settled = || {
        joined.iter().all(|index| {
            let status = room.accounts[*index].app.scoped_rooms().voice_call_status();
            status.forwarded && status.notice.is_none()
        }) && joined.iter().all(|index| {
            let app = &room.accounts[*index].app;
            test_support::forwards(app) || test_support::home(app).is_some()
        })
    };
    assert!(
        eventually(SETTLE_BOUND, &room.sessions, settled).await,
        "the session never settled on forwarders"
    );
    let listener = joined
        .iter()
        .copied()
        .find(|index| !test_support::forwards(&room.accounts[*index].app))
        .expect("a listener");
    // A call that just settled may still move a link: send again (a new
    // frame each time) until every other device took one.
    let mut waiting: Vec<usize> = joined
        .iter()
        .copied()
        .filter(|index| *index != listener)
        .collect();
    for _ in 0..5 {
        room.accounts[listener]
            .app
            .scoped_rooms()
            .send_app_realtime(b"relayed".to_vec())
            .unwrap();
        let mut still = Vec::new();
        for index in waiting {
            if next_quick(&mut channels[index]).await.as_deref() != Some(&b"relayed"[..]) {
                still.push(index);
            }
        }
        waiting = still;
        if waiting.is_empty() {
            break;
        }
        tokio::time::sleep(Duration::from_secs(2)).await;
    }
    assert!(
        waiting.is_empty(),
        "devices {waiting:?} never received the listener's frame"
    );
    for channel in &mut channels {
        while channel.frames.try_recv().is_ok() {}
    }

    // The listener's home forwarder turns against it.
    let home_key = test_support::home(&room.accounts[listener].app).expect("a home");
    let forwarder = joined
        .iter()
        .copied()
        .find(|index| room.accounts[*index].key() == home_key)
        .expect("the home is a member");
    let speaker = joined
        .iter()
        .copied()
        .find(|index| *index != listener && *index != forwarder)
        .expect("another speaker");
    let mut altered = frame_from(&room, speaker, speaker, 90, b"honest");
    altered.unsigned.payload = BoundedBytes::new(b"altered".to_vec()).unwrap();
    let forged = frame_from(&room, speaker, forwarder, 91, b"forged");
    let target = room.accounts[listener].key();
    for frame in [&altered, &forged] {
        assert!(
            test_support::send_raw_to(
                &room.accounts[forwarder].app,
                target,
                encode_app_frame_stream(frame).unwrap()
            )
            .await
        );
    }
    assert!(
        nothing_within(&mut channels[listener]).await,
        "the listener takes nothing its forwarder altered or made up"
    );

    // A modified listener floods its forwarders: three overruns within a
    // minute and the forwarder drops it from its session.
    let flood_join = test_support::join_id(&room.accounts[listener].app).unwrap();
    let forwarders: BTreeSet<Key> = test_support::linked(&room.accounts[listener].app);
    for sequence in 100..106 {
        let frame = frame_from(&room, listener, listener, sequence, &vec![4; 100_000]);
        let bytes = encode_app_frame_stream(&frame).unwrap();
        for key in &forwarders {
            assert!(
                test_support::send_raw_to(&room.accounts[listener].app, *key, bytes.clone()).await
            );
        }
    }
    let expelled = || test_support::expelled(&room.accounts[forwarder].app, flood_join);
    assert!(
        eventually(LIVE_BOUND, &room.sessions, expelled).await,
        "the forwarder never dropped the flooding sender"
    );
    room.stop().await;
}
