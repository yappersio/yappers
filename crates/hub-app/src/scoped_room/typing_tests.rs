//! In-process tests for plan slice S45b and P-PRESENCE-SCALE D2 and D4:
//! typing signals (`super::typing`), which reach only the viewers of their
//! channel (`super::viewing`), and mention notices
//! (`super::mention_notice`), over real sessions on
//! `hub_net::scoped_link::MemoryNetwork` with a paused clock, which also
//! moves the presence clock (`voice_presence::presence_now_ms`) typing runs
//! on. Members' sides of their sessions with the owner are driven by hand
//! ([`ManualPeer`]), so a test writes typing signals, viewing notices and
//! mention notices of its own -- replayed or hurried ones included -- and
//! sees every frame the owner's session sends back.
//!
//! `TestAccount`, `endpoint_id_from_seed`, `dial_pair`, `invite_and_join`,
//! `space_with_members`, `handshake_with_owner`, `ManualPeer`, `eventually`
//! and `settle` are trimmed copies of `voice_presence_tests.rs`'s own
//! helpers, per the convention of copying rather than sharing across sibling
//! test modules.

use std::{collections::BTreeSet, sync::Arc, time::Duration};

use hub_core::{
    codec::{decode_canonical_body, encode_canonical_body},
    ids::{AccountId, RoomChannelId, RoomId, RoomOperationId, RoomScopeId},
    limits::{TYPING_DISPLAY_MS, TYPING_REPEAT_MS},
    message::MessageType,
    room_scope::derive_room_scope_id,
    room_scoped_control::{RoomChannelAccessGrantee, RoomChannelAccessMode},
    room_scoped_session::{
        ROOM_SCOPED_SESSION_ALPN, RoomScopedFrame, RoomScopedFrameKind, RoomScopedViewers,
    },
    typing_signal::{SignedTypingSignal, TypingFlags, TypingSignalUnsigned},
    wire::WireVersion,
};
use hub_crypto::{DeviceKeyBundle, VaultPassword};
use hub_net::{
    EndpointMode, MemoryNetwork, ScopedDialer, ScopedLink, ScopedListener, ScopedSendStream,
    read_frame_generic, write_frame_generic,
};
use hub_store::LocalIdentity;
use tokio::sync::{broadcast::error::TryRecvError, mpsc};

use crate::{HubApp, InitialVaultProtector};

use super::{
    EstablishedScopedSession, authoring, governance, scoped_session_accept,
    scoped_session_initiate, sync, typing::TYPING_REPEAT_DUE_MS,
    viewing::OFF_SCREEN_OUTBOUND_TARGET, voice_presence,
};

/// Bound on waiting for what the live path delivers: well inside a
/// heartbeat, so no heartbeat can be what delivered it.
const LIVE_BOUND: Duration = Duration::from_secs(10);

/// Bound on a hand-driven member reading one frame: longer than any test
/// here runs.
const FRAME_BOUND: Duration = Duration::from_secs(900);

/// One locally created account plus its data directory, closed over its own
/// `HubApp`, with an owned `Arc<DeviceKeyBundle>` moved out of its vault
/// session by binding one throwaway `LocalOnly` endpoint.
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

    /// The iroh endpoint this device's manifest entry names (TH-35).
    fn endpoint_id(&self) -> hub_core::ids::IrohEndpointId {
        self.identity.iroh_endpoint_id()
    }
}

/// TH-35: one connected pair of `ScopedLink`s between two given endpoints --
/// the ones two devices' manifest entries name, as a session requires.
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

/// Invites `member` into `owner`'s Space and admits its acceptance into
/// `owner`'s store, `member` importing the Space's history first. Returns
/// the acceptance's operation id.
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

/// One Space `owner` creates, every account of `members` invited and
/// admitted in `owner`'s store, each pair holding the other's authority.
fn space_with_members(owner: &TestAccount, members: &[&TestAccount], base_ms: u64) -> RoomId {
    let space = owner
        .app
        .scoped_rooms()
        .create_space(&owner.device, "Space", base_ms)
        .expect("create space");
    let room_id = space.room_id;
    let mut everyone: Vec<&TestAccount> = vec![owner];
    everyone.extend(members.iter().copied());
    for a in &everyone {
        for b in &everyone {
            if a.account_id() == b.account_id() {
                continue;
            }
            a.app.scoped_rooms().register_account_authority(
                b.app
                    .scoped_rooms()
                    .local_account_authority(room_id)
                    .expect("peer local authority"),
            );
        }
    }
    let mut step_ms = base_ms + 100;
    for member in members {
        invite_and_join(owner, member, room_id, step_ms);
        step_ms += 100;
    }
    room_id
}

/// Completes a real handshake between `member`, dialing, and `owner` over a
/// fresh link pair, and starts `owner`'s sync loop -- which only accepts the
/// sync stream, so it runs once `member` opens and writes to it. Returns
/// `member`'s link and `owner`'s session handle.
async fn handshake_with_owner(
    network: &MemoryNetwork,
    member: &TestAccount,
    owner: &TestAccount,
    room_id: RoomId,
    _seeds: (u8, u8),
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

/// A member's side of a session with the owner, driven by hand (see the
/// module doc): the member completes a real handshake as the dialer, the
/// owner runs its real session, and every frame the owner sends arrives on
/// `frames`.
struct ManualPeer {
    _link: Arc<dyn ScopedLink>,
    send: ScopedSendStream,
    frames: mpsc::UnboundedReceiver<RoomScopedFrameKind>,
    owner_session: sync::ScopedSyncHandle,
}

impl ManualPeer {
    async fn connect(
        network: &MemoryNetwork,
        member: &TestAccount,
        owner: &TestAccount,
        room_id: RoomId,
        seeds: (u8, u8),
    ) -> Self {
        let (link, owner_session) =
            handshake_with_owner(network, member, owner, room_id, seeds).await;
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
        Self {
            _link: link,
            send,
            frames,
            owner_session,
        }
    }

    /// Writes one frame to the owner; the first one starts its session.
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

    /// What `wanted` picks from the next frame the owner sends that it picks
    /// anything from, skipping the others; `None` when no such frame arrives
    /// within `within` of virtual time, or the owner's session ended.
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

    /// Writes `kind` as the first frame, and waits until the owner's session
    /// has started, which its opening heads round shows.
    async fn start(&mut self, kind: RoomScopedFrameKind) {
        self.write(kind).await;
        let started = self
            .next_frame(LIVE_BOUND, |kind| {
                matches!(kind, RoomScopedFrameKind::Heads { .. }).then_some(())
            })
            .await;
        assert!(started.is_some(), "the owner's session never started");
    }

    async fn stop(self) {
        let _ = self.owner_session.stop().await;
    }
}

/// Waits until `done` holds, checking every 10 ms of virtual time for at most
/// `within`. `false` when the bound passes first.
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

/// Cooperatively yields long enough for already-queued, non-timer work to
/// settle, without advancing the clock.
async fn settle() {
    for _ in 0..200 {
        tokio::task::yield_now().await;
    }
}

/// The presence clock's now, which typing signals are stamped on.
fn presence_now_ms() -> u64 {
    voice_presence::presence_now_ms().expect("the presence clock is available")
}

/// A harmless first frame that starts a hand-driven member's session.
fn opening_request(room_id: RoomId) -> RoomScopedFrameKind {
    RoomScopedFrameKind::PresenceRequest {
        topic: space_topic(room_id),
        with_last_seen: false,
        after: None,
    }
}

/// The topic a Space's governance, presence and viewing travel on.
fn space_topic(room_id: RoomId) -> RoomScopeId {
    derive_room_scope_id(&authoring::space_scope(room_id)).expect("derive the Space's topic")
}

/// The topic of `channel_id`, which its typing and mention notices name.
fn channel_topic(room_id: RoomId, channel_id: RoomChannelId) -> RoomScopeId {
    derive_room_scope_id(&authoring::channel_scope(room_id, channel_id))
        .expect("derive the channel's topic")
}

/// A hand-driven member's `Viewing` notice: it views `channel_id`, or
/// nothing.
fn viewing(room_id: RoomId, channel_id: Option<RoomChannelId>) -> RoomScopedFrameKind {
    RoomScopedFrameKind::Viewing {
        topic: space_topic(room_id),
        channel: channel_id,
    }
}

/// A typing signal of `account`'s device in `channel_id`, signed by it.
fn signed_signal(
    account: &TestAccount,
    room_id: RoomId,
    channel_id: RoomChannelId,
    stopped: bool,
    created_at_ms: u64,
) -> SignedTypingSignal {
    let flags = if stopped {
        TypingFlags::STOPPED
    } else {
        TypingFlags::NONE
    };
    account
        .device
        .sign_typing_signal(TypingSignalUnsigned {
            ext: Default::default(),
            version: WireVersion::new(),
            room_id,
            channel_id,
            account_id: account.account_id(),
            device_id: account.device.device_id(),
            device_generation: account.device.generation(),
            flags,
            created_at_ms,
        })
        .expect("sign a typing signal")
}

/// A `Typing` frame of `signal`.
fn typing_frame(signal: SignedTypingSignal) -> RoomScopedFrameKind {
    RoomScopedFrameKind::Typing {
        topic: signal.unsigned.topic().expect("derive the channel's topic"),
        signal,
    }
}

/// The signal of `account_id` a `Typing` frame carries, if `kind` is one.
fn carried_signal(
    kind: &RoomScopedFrameKind,
    account_id: AccountId,
) -> Option<TypingSignalUnsigned> {
    let RoomScopedFrameKind::Typing { signal, .. } = kind else {
        return None;
    };
    (signal.unsigned.account_id == account_id).then_some(signal.unsigned.clone())
}

/// Who `account` shows typing in `channel_id` now.
fn typers(account: &TestAccount, room_id: RoomId, channel_id: RoomChannelId) -> Vec<AccountId> {
    account
        .app
        .scoped_rooms()
        .channel_typers(room_id, channel_id)
        .expect("list the channel's typers")
}

/// Plan slice S45b, review finding D-2: this device's typing goes out at
/// most every four seconds while its user types -- a second before the five
/// its callers repeat at, so a late clock read never drops a repeat -- and
/// one `STOPPED` signal ends it.
#[tokio::test(start_paused = true)]
async fn this_device_types_at_most_every_four_seconds_and_stops_once() {
    let owner = TestAccount::create("s45b-send-owner").await;
    let member = TestAccount::create("s45b-send-member").await;
    let room_id = space_with_members(&owner, &[&member], 1_000);
    let channel_id = owner
        .app
        .scoped_rooms()
        .create_channel(&owner.device, room_id, "general", 1_500)
        .expect("create a text channel");
    let owner_id = owner.account_id();

    let network = MemoryNetwork::new();
    let mut peer = ManualPeer::connect(&network, &member, &owner, room_id, (30, 31)).await;
    peer.start(opening_request(room_id)).await;
    peer.write(viewing(room_id, Some(channel_id))).await;
    settle().await;
    let rooms = owner.app.scoped_rooms();

    rooms
        .set_typing(room_id, channel_id, true)
        .expect("the owner types");
    let first = peer
        .next_frame(LIVE_BOUND, |kind| carried_signal(kind, owner_id))
        .await
        .expect("the owner's typing goes out");
    assert_eq!(first.channel_id, channel_id);
    assert_eq!(first.flags, TypingFlags::NONE);
    // Asked again just before the repeat is due: nothing goes out.
    tokio::time::sleep(Duration::from_millis(TYPING_REPEAT_DUE_MS - 200)).await;
    rooms
        .set_typing(room_id, channel_id, true)
        .expect("the owner keeps typing");
    let repeated = peer
        .next_frame(Duration::from_millis(100), |kind| {
            carried_signal(kind, owner_id)
        })
        .await;
    assert_eq!(repeated, None, "typing repeats at most every four seconds");

    // Asked again once it is due, well before the five seconds.
    tokio::time::sleep(Duration::from_millis(200)).await;
    rooms
        .set_typing(room_id, channel_id, true)
        .expect("the owner still types");
    let second = peer
        .next_frame(LIVE_BOUND, |kind| carried_signal(kind, owner_id))
        .await
        .expect("typing repeats after four seconds");
    assert!(second.created_at_ms >= first.created_at_ms + TYPING_REPEAT_DUE_MS);
    assert!(second.created_at_ms < first.created_at_ms + TYPING_REPEAT_MS);

    rooms
        .set_typing(room_id, channel_id, false)
        .expect("the owner stops");
    let stopped = peer
        .next_frame(LIVE_BOUND, |kind| carried_signal(kind, owner_id))
        .await
        .expect("stopping goes out");
    assert_eq!(stopped.flags, TypingFlags::STOPPED);
    rooms
        .set_typing(room_id, channel_id, false)
        .expect("the owner stays stopped");
    let again = peer
        .next_frame(Duration::from_secs(3), |kind| {
            carried_signal(kind, owner_id)
        })
        .await;
    assert_eq!(again, None, "one stop is enough");

    peer.stop().await;
}

/// Plan slice S45b: a member's typing shows for eight seconds after it
/// arrives, or until its `STOPPED` signal, and every change reaches the
/// subscribers.
#[tokio::test(start_paused = true)]
async fn a_member_typing_shows_for_eight_seconds_or_until_stopped() {
    let owner = TestAccount::create("s45b-show-owner").await;
    let member = TestAccount::create("s45b-show-member").await;
    let room_id = space_with_members(&owner, &[&member], 1_000);
    let channel_id = owner
        .app
        .scoped_rooms()
        .create_channel(&owner.device, room_id, "general", 1_500)
        .expect("create a text channel");
    let member_id = member.account_id();
    let mut changes = owner.app.scoped_rooms().subscribe_typing();

    let network = MemoryNetwork::new();
    let mut peer = ManualPeer::connect(&network, &member, &owner, room_id, (32, 33)).await;
    peer.start(opening_request(room_id)).await;
    let signal = signed_signal(&member, room_id, channel_id, false, presence_now_ms());
    peer.write(typing_frame(signal)).await;
    let shown = || typers(&owner, room_id, channel_id) == [member_id];
    assert!(
        eventually(LIVE_BOUND, shown).await,
        "the member never showed typing"
    );
    let change = changes
        .try_recv()
        .expect("the change reached the subscriber");
    assert_eq!(
        (change.room_id, change.channel_id, change.account_ids),
        (room_id, channel_id, vec![member_id])
    );

    tokio::time::sleep(Duration::from_millis(TYPING_DISPLAY_MS)).await;
    let gone = || typers(&owner, room_id, channel_id).is_empty();
    assert!(
        eventually(LIVE_BOUND, gone).await,
        "the typer never expired"
    );
    let change = changes
        .try_recv()
        .expect("the expiry reached the subscriber");
    assert!(change.account_ids.is_empty());

    let again = signed_signal(&member, room_id, channel_id, false, presence_now_ms());
    peer.write(typing_frame(again)).await;
    assert!(
        eventually(LIVE_BOUND, shown).await,
        "the member never typed again"
    );
    let stopped = signed_signal(&member, room_id, channel_id, true, presence_now_ms() + 1);
    peer.write(typing_frame(stopped)).await;
    assert!(
        eventually(LIVE_BOUND, gone).await,
        "stopping never ended the typing"
    );

    peer.stop().await;
}

/// Plan slice S45b: a valid signal is forwarded to the channel's other
/// readers that view it; a replayed one and one hurried within 2.5 seconds
/// are neither shown nor forwarded.
#[tokio::test(start_paused = true)]
async fn replayed_and_hurried_signals_are_neither_shown_nor_forwarded() {
    let owner = TestAccount::create("s45b-drop-owner").await;
    let typist = TestAccount::create("s45b-drop-typist").await;
    let reader = TestAccount::create("s45b-drop-reader").await;
    let room_id = space_with_members(&owner, &[&typist, &reader], 1_000);
    let channel_id = owner
        .app
        .scoped_rooms()
        .create_channel(&owner.device, room_id, "general", 1_500)
        .expect("create a text channel");
    let typist_id = typist.account_id();

    let network = MemoryNetwork::new();
    let mut listener = ManualPeer::connect(&network, &reader, &owner, room_id, (34, 35)).await;
    listener.start(opening_request(room_id)).await;
    listener.write(viewing(room_id, Some(channel_id))).await;
    let mut peer = ManualPeer::connect(&network, &typist, &owner, room_id, (36, 37)).await;
    peer.start(opening_request(room_id)).await;
    settle().await;

    let now_ms = presence_now_ms();
    let first = signed_signal(&typist, room_id, channel_id, false, now_ms);
    peer.write(typing_frame(first.clone())).await;
    let forwarded = listener
        .next_frame(LIVE_BOUND, |kind| carried_signal(kind, typist_id))
        .await
        .expect("the valid signal reaches the other reader");
    assert_eq!(forwarded, first.unsigned);

    let hurried = signed_signal(&typist, room_id, channel_id, false, now_ms + 1_000);
    peer.write(typing_frame(first)).await;
    peer.write(typing_frame(hurried)).await;
    let more = listener
        .next_frame(Duration::from_secs(5), |kind| {
            carried_signal(kind, typist_id)
        })
        .await;
    assert_eq!(more, None, "a dropped signal was forwarded");
    let book = owner
        .app
        .scoped_rooms()
        .typing_snapshot()
        .expect("read every channel's typers");
    assert_eq!(book.len(), 1);
    assert_eq!(book[0].account_ids, vec![typist_id], "only the first shows");

    listener.stop().await;
    peer.stop().await;
}

/// Review finding P-1: a flood of `STOPPED` signals with no typing signal
/// before them is neither shown nor forwarded -- the channel's other reader
/// receives none of them -- while a typing signal after them still goes on.
#[tokio::test(start_paused = true)]
async fn a_flood_of_stops_is_neither_shown_nor_forwarded() {
    let owner = TestAccount::create("p1-flood-owner").await;
    let typist = TestAccount::create("p1-flood-typist").await;
    let reader = TestAccount::create("p1-flood-reader").await;
    let room_id = space_with_members(&owner, &[&typist, &reader], 1_000);
    let channel_id = owner
        .app
        .scoped_rooms()
        .create_channel(&owner.device, room_id, "general", 1_500)
        .expect("create a text channel");
    let typist_id = typist.account_id();
    let mut changes = owner.app.scoped_rooms().subscribe_typing();

    let network = MemoryNetwork::new();
    let mut listener = ManualPeer::connect(&network, &reader, &owner, room_id, (40, 41)).await;
    listener.start(opening_request(room_id)).await;
    listener.write(viewing(room_id, Some(channel_id))).await;
    let mut peer = ManualPeer::connect(&network, &typist, &owner, room_id, (42, 43)).await;
    peer.start(opening_request(room_id)).await;
    settle().await;

    let now_ms = presence_now_ms();
    for step in 0..50 {
        let stop = signed_signal(&typist, room_id, channel_id, true, now_ms + step);
        peer.write(typing_frame(stop)).await;
    }
    let forwarded = listener
        .next_frame(Duration::from_secs(5), |kind| {
            carried_signal(kind, typist_id)
        })
        .await;
    assert_eq!(forwarded, None, "a stop was forwarded");
    assert!(typers(&owner, room_id, channel_id).is_empty());
    assert!(matches!(changes.try_recv(), Err(TryRecvError::Empty)));

    let typing = signed_signal(&typist, room_id, channel_id, false, now_ms + 100);
    peer.write(typing_frame(typing.clone())).await;
    let first = listener
        .next_frame(LIVE_BOUND, |kind| carried_signal(kind, typist_id))
        .await;
    assert_eq!(
        first,
        Some(typing.unsigned),
        "a typing signal still goes on"
    );

    listener.stop().await;
    peer.stop().await;
}

/// Hands `to` every operation `from` holds of `room_id`'s Space scope and
/// of `channel_id`'s scope.
fn import_space_and_channel(
    from: &TestAccount,
    to: &TestAccount,
    room_id: RoomId,
    channel_id: RoomChannelId,
) {
    for scope in [
        authoring::space_scope(room_id),
        authoring::channel_scope(room_id, channel_id),
    ] {
        let operations = authoring::fetch_scope_operations(from.app.store(), scope)
            .expect("read the scope's operations");
        to.app
            .scoped_rooms()
            .import_operations(room_id, operations, Vec::new())
            .expect("import the scope's operations");
    }
}

/// Review finding R2-5: once this device's account loses read access to a
/// channel, the channel's typers go at once, long before their eight
/// seconds, though their own standing holds. The member's device is the one
/// under test; the owner's side of the session is driven by hand.
#[tokio::test(start_paused = true)]
async fn losing_read_access_clears_a_channel_s_typers() {
    let owner = TestAccount::create("r25-access-owner").await;
    let member = TestAccount::create("r25-access-member").await;
    let room_id = space_with_members(&owner, &[&member], 1_000);
    let (owner_id, member_id) = (owner.account_id(), member.account_id());
    let rooms = owner.app.scoped_rooms();
    let channel_id = rooms
        .create_channel_with_access(&owner.device, room_id, "private", &[], 1_500)
        .expect("create a private channel");
    let membership = governance::state(&owner.app, room_id)
        .expect("read the Space's governance")
        .membership(member_id)
        .expect("the member's membership");
    let grantee = RoomChannelAccessGrantee::Member {
        account_id: member_id,
        membership_operation_id: membership,
    };
    let mode = RoomChannelAccessMode::READ_WRITE;
    let grant = rooms
        .grant_channel_access(&owner.device, room_id, channel_id, grantee, mode, 1_600)
        .expect("grant the member the channel");
    import_space_and_channel(&owner, &member, room_id, channel_id);

    let network = MemoryNetwork::new();
    let mut peer = ManualPeer::connect(&network, &owner, &member, room_id, (44, 45)).await;
    peer.start(opening_request(room_id)).await;
    let signal = signed_signal(&owner, room_id, channel_id, false, presence_now_ms());
    peer.write(typing_frame(signal)).await;
    let shown = || typers(&member, room_id, channel_id) == [owner_id];
    assert!(
        eventually(LIVE_BOUND, shown).await,
        "the owner never showed typing"
    );

    rooms
        .revoke_channel_access(&owner.device, room_id, channel_id, grant, 1_700)
        .expect("revoke the member's access");
    import_space_and_channel(&owner, &member, room_id, channel_id);
    let gone = || typers(&member, room_id, channel_id).is_empty();
    let well_before = Duration::from_millis(TYPING_DISPLAY_MS / 4);
    assert!(
        eventually(well_before, gone).await,
        "the typers outlived the lost access"
    );

    peer.stop().await;
}

/// Plan slice S45b, owner decision 83: with typing indicators off this
/// device neither sends its typing nor shows anyone's.
#[tokio::test(start_paused = true)]
async fn typing_indicators_off_neither_send_nor_show() {
    let owner = TestAccount::create("s45b-off-owner").await;
    let member = TestAccount::create("s45b-off-member").await;
    let room_id = space_with_members(&owner, &[&member], 1_000);
    let channel_id = owner
        .app
        .scoped_rooms()
        .create_channel(&owner.device, room_id, "general", 1_500)
        .expect("create a text channel");
    let owner_id = owner.account_id();
    let rooms = owner.app.scoped_rooms();
    rooms.set_typing_indicators(false);
    assert!(!rooms.typing_indicators());
    let mut changes = rooms.subscribe_typing();

    let network = MemoryNetwork::new();
    let mut peer = ManualPeer::connect(&network, &member, &owner, room_id, (38, 39)).await;
    peer.start(opening_request(room_id)).await;
    peer.write(viewing(room_id, Some(channel_id))).await;
    settle().await;
    rooms
        .set_typing(room_id, channel_id, true)
        .expect("typing with indicators off");
    let sent = peer
        .next_frame(Duration::from_secs(3), |kind| {
            carried_signal(kind, owner_id)
        })
        .await;
    assert_eq!(sent, None, "nothing is sent with indicators off");

    let signal = signed_signal(&member, room_id, channel_id, false, presence_now_ms());
    peer.write(typing_frame(signal)).await;
    tokio::time::sleep(Duration::from_secs(1)).await;
    settle().await;
    assert!(typers(&owner, room_id, channel_id).is_empty());
    assert!(matches!(changes.try_recv(), Err(TryRecvError::Empty)));

    rooms.set_typing_indicators(true);
    rooms
        .set_typing(room_id, channel_id, true)
        .expect("typing with indicators on");
    let sent = peer
        .next_frame(LIVE_BOUND, |kind| carried_signal(kind, owner_id))
        .await;
    assert!(sent.is_some(), "typing goes out once indicators are on");

    peer.stop().await;
}

/// P-PRESENCE-SCALE D2: this device's typing goes to the session peers that
/// view its channel and to no one else, and stops reaching a peer once it
/// views nothing.
#[tokio::test(start_paused = true)]
async fn typing_reaches_viewers_and_no_one_else() {
    let owner = TestAccount::create("psd2-typing-owner").await;
    let viewer = TestAccount::create("psd2-typing-viewer").await;
    let elsewhere = TestAccount::create("psd2-typing-elsewhere").await;
    let room_id = space_with_members(&owner, &[&viewer, &elsewhere], 1_000);
    let channel_id = owner
        .app
        .scoped_rooms()
        .create_channel(&owner.device, room_id, "general", 1_500)
        .expect("create a text channel");
    let owner_id = owner.account_id();

    let network = MemoryNetwork::new();
    let mut watching = ManualPeer::connect(&network, &viewer, &owner, room_id, (60, 61)).await;
    watching.start(opening_request(room_id)).await;
    watching.write(viewing(room_id, Some(channel_id))).await;
    let mut away = ManualPeer::connect(&network, &elsewhere, &owner, room_id, (62, 63)).await;
    away.start(opening_request(room_id)).await;
    settle().await;

    let rooms = owner.app.scoped_rooms();
    rooms
        .set_typing(room_id, channel_id, true)
        .expect("the owner types");
    let seen = watching
        .next_frame(LIVE_BOUND, |kind| carried_signal(kind, owner_id))
        .await;
    assert!(seen.is_some(), "the viewer never saw the typing");
    let unseen = away
        .next_frame(Duration::from_secs(3), |kind| {
            carried_signal(kind, owner_id)
        })
        .await;
    assert_eq!(unseen, None, "a peer viewing nothing received typing");

    watching.write(viewing(room_id, None)).await;
    settle().await;
    tokio::time::sleep(Duration::from_millis(TYPING_REPEAT_DUE_MS)).await;
    rooms
        .set_typing(room_id, channel_id, true)
        .expect("the owner keeps typing");
    let after = watching
        .next_frame(Duration::from_secs(3), |kind| {
            carried_signal(kind, owner_id)
        })
        .await;
    assert_eq!(after, None, "a peer that left the channel received typing");

    watching.stop().await;
    away.stop().await;
}

/// P-PRESENCE-SCALE D2: a device viewing a channel dials, for its viewer
/// cover, the viewers its peers name until two of its sessions view the
/// channel, and none while two do.
#[tokio::test(start_paused = true)]
async fn viewer_cover_keeps_two_sessions_with_other_viewers() {
    let owner = TestAccount::create("psd2-cover-owner").await;
    let first = TestAccount::create("psd2-cover-first").await;
    let second = TestAccount::create("psd2-cover-second").await;
    let third = TestAccount::create("psd2-cover-third").await;
    let fourth = TestAccount::create("psd2-cover-fourth").await;
    let room_id = space_with_members(&owner, &[&first, &second, &third, &fourth], 1_000);
    let channel_id = owner
        .app
        .scoped_rooms()
        .create_channel(&owner.device, room_id, "general", 1_500)
        .expect("create a text channel");
    let network = MemoryNetwork::new();
    let mut peer = ManualPeer::connect(&network, &first, &owner, room_id, (64, 65)).await;
    peer.start(opening_request(room_id)).await;
    let mut second_peer = ManualPeer::connect(&network, &second, &owner, room_id, (66, 67)).await;
    second_peer.start(opening_request(room_id)).await;
    let topic = channel_topic(room_id, channel_id);
    let named = [third.account_id(), fourth.account_id()];
    let connected = BTreeSet::from([first.account_id(), second.account_id()]);
    let viewing_book = owner.app.scoped_room_runtime.viewing();

    // NW-31: only a session asked as the channel opens may steer a dial,
    // and two candidate dials require two independent informants.
    owner
        .app
        .scoped_rooms()
        .set_on_screen(Some(room_id), Some(channel_id))
        .expect("the owner shows the channel");
    for (informant, candidate) in [(&mut peer, named[0]), (&mut second_peer, named[1])] {
        informant.next_frame(LIVE_BOUND, |kind| {
            matches!(kind, RoomScopedFrameKind::ViewersQuery { topic: asked } if *asked == topic)
                .then_some(())
        }).await.expect("the informant was asked about this channel");
        informant
            .write(RoomScopedFrameKind::Viewers {
                topic,
                viewers: RoomScopedViewers::new(vec![candidate]).expect("bounded viewers"),
            })
            .await;
    }
    settle().await;
    assert_eq!(
        viewing_book.cover_dials(room_id, &connected, &named),
        named,
        "two independent answers fill an empty cover"
    );
    peer.write(viewing(room_id, Some(channel_id))).await;
    settle().await;
    assert_eq!(
        viewing_book.cover_dials(room_id, &connected, &named),
        vec![named[0]],
        "one session views the channel"
    );
    second_peer.write(viewing(room_id, Some(channel_id))).await;
    settle().await;
    assert!(
        viewing_book
            .cover_dials(room_id, &connected, &named)
            .is_empty(),
        "two sessions view the channel"
    );

    peer.write(viewing(room_id, None)).await;
    second_peer.write(viewing(room_id, None)).await;
    settle().await;
    assert_eq!(
        viewing_book.cover_dials(room_id, &connected, &named),
        named,
        "no session views the channel"
    );

    peer.stop().await;
    second_peer.stop().await;
}

/// P-PRESENCE-SCALE section 5: until the desktop says what it shows, every
/// Space keeps the full outbound target; then only the Space on screen
/// does, and every other joined Space keeps two.
#[tokio::test(start_paused = true)]
async fn a_space_not_on_screen_keeps_two_outbound_sessions() {
    let owner = TestAccount::create("ps5-target-owner").await;
    let member = TestAccount::create("ps5-target-member").await;
    let shown = space_with_members(&owner, &[&member], 1_000);
    let other = space_with_members(&owner, &[&member], 5_000);
    let viewing_book = owner.app.scoped_room_runtime.viewing();
    let mut changes = viewing_book.subscribe_on_screen();
    assert_eq!(viewing_book.outbound_target(other, 5), 5, "never told");

    let rooms = owner.app.scoped_rooms();
    rooms
        .set_on_screen(Some(shown), None)
        .expect("the desktop shows a Space");
    assert!(changes.has_changed().expect("the book keeps its sender"));
    changes.borrow_and_update();
    assert_eq!(viewing_book.outbound_target(shown, 5), 5);
    assert_eq!(
        viewing_book.outbound_target(other, 5),
        OFF_SCREEN_OUTBOUND_TARGET
    );

    rooms
        .set_on_screen(Some(shown), None)
        .expect("the same again");
    assert!(
        !changes.has_changed().expect("the book keeps its sender"),
        "nothing changed"
    );
    rooms.set_on_screen(None, None).expect("the window hides");
    assert!(changes.has_changed().expect("the book keeps its sender"));
    assert_eq!(
        viewing_book.outbound_target(shown, 5),
        OFF_SCREEN_OUTBOUND_TARGET
    );
}

/// Sends `text` to `channel_id` as `author`, returning its operation id.
fn send(
    author: &TestAccount,
    room_id: RoomId,
    channel_id: RoomChannelId,
    text: &str,
) -> RoomOperationId {
    let rooms = author.app.scoped_rooms();
    let now_ms = presence_now_ms();
    rooms
        .ensure_writer_lane(&author.device, room_id, channel_id, now_ms)
        .expect("open the author's writer lane");
    rooms
        .send_text(&author.device, room_id, channel_id, text, now_ms)
        .expect("send a message")
        .operation_id
}

/// The operation a `MentionNotice` names, if `kind` is one on `topic`.
fn noticed(kind: &RoomScopedFrameKind, topic: RoomScopeId) -> Option<RoomOperationId> {
    match kind {
        RoomScopedFrameKind::MentionNotice {
            topic: noticed,
            operation_id,
        } if *noticed == topic => Some(*operation_id),
        _ => None,
    }
}

/// P-PRESENCE-SCALE D4: a message naming a member sends that member's
/// session a mention notice of it, on the channel's topic; a member it does
/// not name receives none.
#[tokio::test(start_paused = true)]
async fn mention_notice_reaches_the_mentioned_account_and_no_one_else() {
    let owner = TestAccount::create("psd4-notice-owner").await;
    let named = TestAccount::create("psd4-notice-named").await;
    let bystander = TestAccount::create("psd4-notice-bystander").await;
    let room_id = space_with_members(&owner, &[&named, &bystander], 1_000);
    let channel_id = owner
        .app
        .scoped_rooms()
        .create_channel(&owner.device, room_id, "general", 1_500)
        .expect("create a text channel");
    let topic = channel_topic(room_id, channel_id);

    let network = MemoryNetwork::new();
    let mut named_peer = ManualPeer::connect(&network, &named, &owner, room_id, (68, 69)).await;
    named_peer.start(opening_request(room_id)).await;
    let mut other_peer = ManualPeer::connect(&network, &bystander, &owner, room_id, (70, 71)).await;
    other_peer.start(opening_request(room_id)).await;
    settle().await;

    let operation_id = send(&owner, room_id, channel_id, "hello @named");
    owner
        .app
        .scoped_rooms()
        .notify_mentions(room_id, channel_id, operation_id, &[named.account_id()])
        .expect("tell the mentioned member");
    let told = named_peer
        .next_frame(LIVE_BOUND, |kind| noticed(kind, topic))
        .await;
    assert_eq!(told, Some(operation_id));
    let untold = other_peer
        .next_frame(Duration::from_secs(3), |kind| noticed(kind, topic))
        .await;
    assert_eq!(untold, None, "a member the message does not name was told");

    named_peer.stop().await;
    other_peer.stop().await;
}

/// P-PRESENCE-SCALE D4: a notice for a member this device holds no session
/// with waits for one -- the session runtime dials it -- and goes out as it
/// starts.
#[tokio::test(start_paused = true)]
async fn a_mention_notice_waits_for_the_mentioned_account_s_session() {
    let owner = TestAccount::create("psd4-wait-owner").await;
    let named = TestAccount::create("psd4-wait-named").await;
    let room_id = space_with_members(&owner, &[&named], 1_000);
    let channel_id = owner
        .app
        .scoped_rooms()
        .create_channel(&owner.device, room_id, "general", 1_500)
        .expect("create a text channel");
    let topic = channel_topic(room_id, channel_id);

    let operation_id = send(&owner, room_id, channel_id, "hello @named");
    owner
        .app
        .scoped_rooms()
        .notify_mentions(room_id, channel_id, operation_id, &[named.account_id()])
        .expect("tell the mentioned member");

    let network = MemoryNetwork::new();
    let mut named_peer = ManualPeer::connect(&network, &named, &owner, room_id, (72, 73)).await;
    named_peer.start(opening_request(room_id)).await;
    let told = named_peer
        .next_frame(LIVE_BOUND, |kind| noticed(kind, topic))
        .await;
    assert_eq!(told, Some(operation_id), "the waiting notice went out");

    named_peer.stop().await;
}

/// P-PRESENCE-SCALE D4: a forged notice is only a hint. One naming a message
/// this device does not hold has it ask the peer for that message and
/// nothing else -- no message appears -- and one on a topic that is no
/// channel of the Space is dropped.
#[tokio::test(start_paused = true)]
async fn forged_mention_notice_without_the_message_notifies_nothing() {
    let owner = TestAccount::create("psd4-forged-owner").await;
    let member = TestAccount::create("psd4-forged-member").await;
    let room_id = space_with_members(&owner, &[&member], 1_000);
    let channel_id = owner
        .app
        .scoped_rooms()
        .create_channel(&owner.device, room_id, "general", 1_500)
        .expect("create a text channel");
    let forged = RoomOperationId::from_bytes([0x5A; 32]);
    let wanted = |kind: &RoomScopedFrameKind| match kind {
        RoomScopedFrameKind::WantOps { operation_ids } => {
            operation_ids.as_slice().contains(&forged).then_some(())
        }
        _ => None,
    };

    let network = MemoryNetwork::new();
    let mut peer = ManualPeer::connect(&network, &member, &owner, room_id, (74, 75)).await;
    peer.start(opening_request(room_id)).await;
    peer.write(RoomScopedFrameKind::MentionNotice {
        topic: space_topic(room_id),
        operation_id: forged,
    })
    .await;
    let asked = peer.next_frame(Duration::from_secs(3), wanted).await;
    assert_eq!(asked, None, "a notice on no channel's topic was taken");

    peer.write(RoomScopedFrameKind::MentionNotice {
        topic: channel_topic(room_id, channel_id),
        operation_id: forged,
    })
    .await;
    let asked = peer.next_frame(LIVE_BOUND, wanted).await;
    assert_eq!(asked, Some(()), "the notice's message was asked for");
    settle().await;
    assert!(
        super::index::indexed_content_channel(owner.app.store(), forged)
            .expect("read the content index")
            .is_none(),
        "a notice alone holds no message"
    );

    peer.stop().await;
}
