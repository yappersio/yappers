//! In-process tests for plan slice S44e and P-PRESENCE-SCALE D1: online
//! presence (`super::space_presence`) over real sessions on
//! `hub_net::scoped_link::MemoryNetwork` with a paused clock, which also
//! moves the presence clock (`voice_presence::presence_now_ms`), so
//! renewals and expiry run on virtual time. A member's side of its session
//! with the owner is driven by hand ([`ManualPeer`]), so a test writes
//! presence frames of its own -- stale, forged, foreign or requests -- and
//! sees every frame the owner's session sends back.
//!
//! `TestAccount`, `endpoint_id_from_seed`, `dial_pair`, `invite_and_join`,
//! `space_with_members`, `handshake_with_owner`, `ManualPeer`, `eventually`
//! and `settle` are trimmed copies of `voice_presence_tests.rs`'s own
//! helpers, per the convention of copying rather than sharing across sibling
//! test modules. [`fresh_join`] runs the real join exchange of
//! `join_tests.rs` instead, for a joiner that holds nothing of the Space.

use std::{sync::Arc, time::Duration};

use hub_core::{
    codec::{decode_canonical_body, encode_canonical_body},
    ids::{AccountId, RoomId, RoomOperationId, RoomScopeId},
    limits::{LAST_SEEN_RETENTION_MS, PRESENCE_RENEWAL_MIN_MS, PRESENCE_REQUEST_MIN_INTERVAL_MS},
    message::MessageType,
    presence_state::{
        PresenceFlags, PresenceIncarnation, PresenceStateExt, PresenceStateUnsigned,
        SignedPresenceState,
    },
    room_scope::derive_room_scope_id,
    room_scoped_session::{
        ROOM_SCOPED_SESSION_ALPN, RoomScopedFrame, RoomScopedFrameKind, RoomScopedPresenceStates,
    },
    wire::{Ed25519Signature, WireVersion},
};
use hub_crypto::{DeviceKeyBundle, VaultPassword};
use hub_net::{
    EndpointMode, HubTransportPath, MemoryNetwork, ScopedDialer, ScopedLink, ScopedLinkTransport,
    ScopedListener, ScopedSendStream, read_frame_generic, write_frame_generic,
};
use hub_store::{LocalIdentity, RoomScopedLastSeen, RoomScopedLastSeenError};
use tokio::sync::mpsc;

use crate::{HubApp, InitialVaultProtector};

use super::{
    EstablishedScopedSession, ScopedInviteTicket, ScopedMemberPresence, authoring, blocks, join,
    scoped_session_accept, scoped_session_initiate, space_presence, sync, voice_presence,
};

/// Bound on waiting for what the live path delivers: well inside a
/// heartbeat, so no heartbeat can be what delivered it.
const LIVE_BOUND: Duration = Duration::from_secs(10);

/// Bound on a hand-driven member reading one frame: longer than any test
/// here runs.
const FRAME_BOUND: Duration = Duration::from_secs(900);

/// How often a device renews its state in the small Spaces here.
const RENEWAL_MS: u64 = PRESENCE_RENEWAL_MIN_MS;

/// How long a state of the small Spaces here lives: two and a half renewals.
const EXPIRY_MS: u64 = RENEWAL_MS * 5 / 2;

#[path = "space_presence_tests/connected_identity_tests.rs"]
mod connected_identity_tests;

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

/// The presence clock's now.
fn presence_now_ms() -> u64 {
    voice_presence::presence_now_ms().expect("the presence clock is available")
}

/// The topic a Space's presence travels on: its governance scope's id.
fn space_topic(room_id: RoomId) -> RoomScopeId {
    derive_room_scope_id(&authoring::space_scope(room_id)).expect("derive the Space's topic")
}

/// A state of `account`'s device in `room_id`, signed by it.
fn signed_state(
    account: &TestAccount,
    room_id: RoomId,
    sequence: u64,
    flags: PresenceFlags,
    created_at_ms: u64,
) -> SignedPresenceState {
    account
        .device
        .sign_presence_state(PresenceStateUnsigned {
            version: WireVersion::new(),
            room_id,
            account_id: account.account_id(),
            device_id: account.device.device_id(),
            device_generation: account.device.generation(),
            incarnation: PresenceIncarnation::from_bytes([7; 16]),
            sequence,
            flags,
            created_at_ms,
            ext: PresenceStateExt::default(),
        })
        .expect("sign a presence state")
}

/// A `PresenceState` frame of `states` on `room_id`'s topic.
fn presence_states(room_id: RoomId, states: Vec<SignedPresenceState>) -> RoomScopedFrameKind {
    RoomScopedFrameKind::PresenceState {
        topic: space_topic(room_id),
        states: RoomScopedPresenceStates::new(states).expect("bounded presence states"),
    }
}

/// The state of `account_id` a `PresenceState` frame, or a `PresencePush`
/// down the Space's presence tree, carries, if `kind` is one carrying any.
fn carried_state(
    kind: &RoomScopedFrameKind,
    account_id: AccountId,
) -> Option<PresenceStateUnsigned> {
    let states: Vec<&SignedPresenceState> = match kind {
        RoomScopedFrameKind::PresenceState { states, .. } => states.as_slice().iter().collect(),
        RoomScopedFrameKind::PresencePush { entries, .. } => entries
            .as_slice()
            .iter()
            .map(|entry| &entry.state)
            .collect(),
        _ => return None,
    };
    states
        .into_iter()
        .find(|state| state.unsigned.account_id == account_id)
        .map(|state| state.unsigned.clone())
}

/// What `account`'s book shows of `member` in `room_id` now.
fn presence_of(account: &TestAccount, room_id: RoomId, member: AccountId) -> ScopedMemberPresence {
    account
        .app
        .scoped_rooms()
        .space_presence(room_id)
        .expect("list the Space's presence")
        .into_iter()
        .find(|presence| presence.account_id == member)
        .expect("the member is listed")
}

/// The last-seen row `account`'s store holds of `member` in `room_id`: its
/// evidence or tombstone.
fn stored_row(
    account: &TestAccount,
    room_id: RoomId,
    member: AccountId,
) -> Option<RoomScopedLastSeen> {
    account
        .app
        .store()
        .room_scoped_last_seen(room_id)
        .expect("read the stored last seen")
        .into_iter()
        .find(|row| row.account_id == member)
}

/// The last seen `account`'s store holds of `member` in `room_id`.
fn stored_last_seen(account: &TestAccount, room_id: RoomId, member: AccountId) -> Option<u64> {
    stored_row(account, room_id, member).map(|row| row.last_seen_ms)
}

/// A `PresenceRequest` frame on `room_id`'s topic, not asking for last
/// seen: a harmless first frame too.
fn presence_request(room_id: RoomId) -> RoomScopedFrameKind {
    RoomScopedFrameKind::PresenceRequest {
        topic: space_topic(room_id),
        with_last_seen: false,
        after: None,
    }
}

/// A Space `owner` creates, and its invite of `joiner`, which imports
/// nothing of it.
fn space_inviting(owner: &TestAccount, joiner: &TestAccount) -> (RoomId, ScopedInviteTicket) {
    let rooms = owner.app.scoped_rooms();
    let room_id = rooms
        .create_space(&owner.device, "Space", 1_000)
        .expect("create space")
        .room_id;
    let ticket = rooms
        .invite(&owner.device, room_id, joiner.account_id(), 1_100)
        .expect("invite the joiner");
    (room_id, ticket)
}

/// `joiner`, holding nothing of `room_id` but `ticket`, runs a real
/// handshake and join exchange with `owner` over a fresh link pair, as a
/// device redeeming an invite does: its session starts before it holds the
/// Space's state. Returns the owner's session handle, then the joiner's.
async fn fresh_join(
    network: &MemoryNetwork,
    owner: &TestAccount,
    joiner: &TestAccount,
    room_id: RoomId,
    ticket: &ScopedInviteTicket,
    _seeds: (u8, u8),
) -> (sync::ScopedSyncHandle, sync::ScopedSyncHandle) {
    let (joiner_link, owner_link) =
        dial_between(network, joiner.endpoint_id(), owner.endpoint_id()).await;
    let (initiated, accepted) = tokio::join!(
        scoped_session_initiate(
            &joiner.app,
            joiner_link.clone(),
            room_id,
            &joiner.device,
            2_000
        ),
        scoped_session_accept(&owner.app, owner_link.clone(), &owner.device, 2_000),
    );
    let (joined, admitted) = tokio::join!(
        join::establish_and_join_scoped_session(
            Arc::clone(&joiner.app),
            joiner_link,
            initiated.expect("the joiner initiates"),
            Arc::clone(&joiner.device),
            Some(ticket),
            2_100,
        ),
        join::establish_and_join_scoped_session(
            Arc::clone(&owner.app),
            owner_link,
            accepted.expect("the owner accepts"),
            Arc::clone(&owner.device),
            None,
            2_100,
        ),
    );
    (
        admitted.expect("the owner admits the join"),
        joined.expect("the joiner joins"),
    )
}

/// Whether `account` shows `member` online in `room_id` now; `false` while
/// it holds no Space state to list its members by.
fn shows_online(account: &TestAccount, room_id: RoomId, member: AccountId) -> bool {
    account
        .app
        .scoped_rooms()
        .space_presence(room_id)
        .is_ok_and(|members| {
            members
                .iter()
                .any(|presence| presence.account_id == member && presence.online)
        })
}

/// Plan slice S44e: as a session starts, the owner sends its own state --
/// the first of its incarnation -- and, its book being cold, asks for the
/// member's with last seen; the member's own state shows it online, and the
/// owner's own row is online while it holds the session.
#[tokio::test(start_paused = true)]
async fn a_session_announces_this_device_and_asks_a_cold_book() {
    let owner = TestAccount::create("s44e-start-owner").await;
    let member = TestAccount::create("s44e-start-member").await;
    let room_id = space_with_members(&owner, &[&member], 1_000);
    let (owner_id, member_id) = (owner.account_id(), member.account_id());

    let network = MemoryNetwork::new();
    let mut peer = ManualPeer::connect(&network, &member, &owner, room_id, (10, 11)).await;
    let state = signed_state(&member, room_id, 1, PresenceFlags::NONE, presence_now_ms());
    peer.start(presence_states(room_id, vec![state])).await;

    let announced = peer
        .next_frame(LIVE_BOUND, |kind| carried_state(kind, owner_id))
        .await
        .expect("the owner announces itself");
    assert_eq!(announced.sequence, 1);
    assert_eq!(announced.flags, PresenceFlags::NONE);
    assert_eq!(announced.device_id, owner.device.device_id());
    let asked = peer
        .next_frame(LIVE_BOUND, |kind| match kind {
            RoomScopedFrameKind::PresenceRequest {
                topic,
                with_last_seen,
                ..
            } => Some((*topic, *with_last_seen)),
            _ => None,
        })
        .await
        .expect("the owner's cold book asks");
    assert_eq!(asked, (space_topic(room_id), true));

    let online = || presence_of(&owner, room_id, member_id).online;
    assert!(
        eventually(LIVE_BOUND, online).await,
        "the member never showed online"
    );
    let own = presence_of(&owner, room_id, owner_id);
    assert!(own.online, "the owner's own row is online");
    assert_eq!(own.link, None, "the local account never shows a link");

    assert!(
        eventually(LIVE_BOUND, || owner
            .app
            .scoped_rooms()
            .space_online_count(room_id)
            .unwrap()
            == Some(2))
        .await
    );
    blocks::set_blocked_for_test(&owner.app, &[member_id]);
    assert_eq!(
        owner
            .app
            .scoped_rooms()
            .space_online_count(room_id)
            .unwrap(),
        Some(1)
    );
    blocks::set_blocked_for_test(&owner.app, &[]);
    assert_eq!(
        owner
            .app
            .scoped_rooms()
            .space_online_count(room_id)
            .unwrap(),
        Some(2)
    );

    peer.stop().await;
}

/// Plan slice S44e: this device renews its state every minute in a small
/// Space, down the Space's presence tree; turning sharing off sends one
/// `OFFLINE | HIDDEN` state and then nothing, and turning it on again
/// announces a fresh incarnation.
#[tokio::test(start_paused = true)]
async fn renewals_repeat_every_minute_until_sharing_stops() {
    let owner = TestAccount::create("s44e-heartbeat-owner").await;
    let member = TestAccount::create("s44e-heartbeat-member").await;
    let room_id = space_with_members(&owner, &[&member], 1_000);
    let owner_id = owner.account_id();

    let network = MemoryNetwork::new();
    let mut peer = ManualPeer::connect(&network, &member, &owner, room_id, (12, 13)).await;
    let state = signed_state(&member, room_id, 1, PresenceFlags::NONE, presence_now_ms());
    peer.start(presence_states(room_id, vec![state])).await;
    let first = peer
        .next_frame(LIVE_BOUND, |kind| carried_state(kind, owner_id))
        .await
        .expect("the owner announces itself");

    let heartbeat_bound = Duration::from_millis(RENEWAL_MS) + LIVE_BOUND;
    let heartbeat = peer
        .next_frame(heartbeat_bound, |kind| carried_state(kind, owner_id))
        .await
        .expect("the owner repeats its state");
    assert_eq!(heartbeat.incarnation, first.incarnation);
    assert_eq!(heartbeat.sequence, first.sequence + 1);
    assert!(heartbeat.created_at_ms >= first.created_at_ms + RENEWAL_MS);

    let rooms = owner.app.scoped_rooms();
    // Turned off a while after the heartbeat, so its hidden state is created
    // at the toggle time itself.
    tokio::time::sleep(Duration::from_secs(1)).await;
    let hidden_since_ms = presence_now_ms();
    rooms
        .set_presence_sharing(Some(hidden_since_ms))
        .expect("turn sharing off");
    assert!(!rooms.presence_sharing());
    let hidden = peer
        .next_frame(LIVE_BOUND, |kind| carried_state(kind, owner_id))
        .await
        .expect("the owner hides itself");
    assert_eq!(hidden.flags, PresenceFlags::OFFLINE | PresenceFlags::HIDDEN);
    assert_eq!(hidden.sequence, heartbeat.sequence + 1);
    assert_eq!(hidden.created_at_ms, hidden_since_ms);
    let quiet = Duration::from_millis(2 * RENEWAL_MS);
    let more = peer
        .next_frame(quiet, |kind| carried_state(kind, owner_id))
        .await;
    assert_eq!(more, None, "nothing follows the hidden state");
    assert!(!presence_of(&owner, room_id, owner_id).online);

    rooms.set_presence_sharing(None).expect("turn sharing on");
    let again = peer
        .next_frame(LIVE_BOUND, |kind| carried_state(kind, owner_id))
        .await
        .expect("the owner announces itself again");
    assert_ne!(again.incarnation, first.incarnation);
    assert_eq!(again.sequence, 1);
    assert_eq!(again.flags, PresenceFlags::NONE);

    peer.stop().await;
}

/// Plan slice S44e and the owner rule of batch 16 (item 11): a member is
/// online while its state lives, 150 seconds after it was created, and past
/// that while its session runs -- a live session means online. Once both
/// ended it shows its last seen, which the store keeps. While it is online,
/// the owner shows its session's link.
#[tokio::test(start_paused = true)]
async fn a_member_is_online_until_its_state_expires_and_its_session_ends() {
    let owner = TestAccount::create("s44e-expiry-owner").await;
    let member = TestAccount::create("s44e-expiry-member").await;
    let room_id = space_with_members(&owner, &[&member], 1_000);
    let member_id = member.account_id();

    let network = MemoryNetwork::new();
    let transport = ScopedLinkTransport {
        path: HubTransportPath::Direct,
        rtt_ms: Some(24),
    };
    network.set_transport(member.endpoint_id(), owner.endpoint_id(), transport);
    let mut peer = ManualPeer::connect(&network, &member, &owner, room_id, (14, 15)).await;
    // Created before it arrives, so its receipt never clamps it.
    let created_at_ms = presence_now_ms() - 5;
    let state = signed_state(&member, room_id, 1, PresenceFlags::NONE, created_at_ms);
    peer.start(presence_states(room_id, vec![state])).await;

    let online = || presence_of(&owner, room_id, member_id).online;
    assert!(
        eventually(LIVE_BOUND, online).await,
        "the member never showed online"
    );
    let shown = presence_of(&owner, room_id, member_id);
    let link = shown
        .link
        .expect("the owner holds a session with the member");
    assert_eq!(link.path, HubTransportPath::Direct);
    assert_eq!(link.rtt_ms, Some(24));
    assert_eq!(stored_last_seen(&owner, room_id, member_id), None);

    let expiry = created_at_ms + EXPIRY_MS;
    tokio::time::sleep(Duration::from_millis(
        expiry.saturating_sub(presence_now_ms()) + 1_000,
    ))
    .await;
    settle().await;
    let shown = presence_of(&owner, room_id, member_id);
    assert!(
        shown.online,
        "the live session no longer shows the member online"
    );
    assert_eq!(
        shown.link.map(|link| link.path),
        Some(HubTransportPath::Direct)
    );

    peer.stop().await;
    let offline = || !presence_of(&owner, room_id, member_id).online;
    assert!(
        eventually(LIVE_BOUND, offline).await,
        "the member never went offline with its session"
    );
    let shown = presence_of(&owner, room_id, member_id);
    assert_eq!(shown.last_seen_ms, Some(created_at_ms));
    assert_eq!(shown.link, None, "no link for a member that is not online");
    // The view turns offline as the session ends; its last seen goes to the
    // store as that end's effects apply, which may come after this test task
    // resumes.
    let stored = || stored_last_seen(&owner, room_id, member_id) == Some(created_at_ms);
    assert!(
        eventually(LIVE_BOUND, stored).await,
        "the owner never stored the member's last seen"
    );
}

/// Plan slice S44e: a stale state, a forged one, one of an account that is
/// no member and one naming the owner's own device are all dropped; a valid
/// one after them is held.
#[tokio::test(start_paused = true)]
async fn invalid_states_are_dropped() {
    let owner = TestAccount::create("s44e-invalid-owner").await;
    let member = TestAccount::create("s44e-invalid-member").await;
    let stranger = TestAccount::create("s44e-invalid-stranger").await;
    let room_id = space_with_members(&owner, &[&member], 1_000);
    let (owner_id, member_id) = (owner.account_id(), member.account_id());

    let network = MemoryNetwork::new();
    let mut peer = ManualPeer::connect(&network, &member, &owner, room_id, (16, 17)).await;
    peer.start(presence_request(room_id)).await;
    // Past the window in which the member's states answer the owner's own
    // request, which would take a stale one as evidence.
    tokio::time::sleep(Duration::from_millis(space_presence::ANSWER_WINDOW_MS)).await;

    let now_ms = presence_now_ms();
    let stale = signed_state(&member, room_id, 1, PresenceFlags::NONE, now_ms - 200_000);
    let mut forged = signed_state(&member, room_id, 2, PresenceFlags::NONE, now_ms);
    let mut signature = *forged.device_signature.as_bytes();
    signature[0] ^= 0xFF;
    forged.device_signature = Ed25519Signature::from_bytes(signature);
    let foreign = signed_state(&stranger, room_id, 1, PresenceFlags::NONE, now_ms);
    let own = signed_state(&owner, room_id, 9, PresenceFlags::NONE, now_ms);
    for state in [stale, forged, foreign, own] {
        peer.write(presence_states(room_id, vec![state])).await;
    }
    settle().await;
    let presence = owner.app.scoped_room_runtime.space_presence();
    assert!(!presence.holds_state_of(room_id, member_id));
    assert!(!presence.holds_state_of(room_id, stranger.account_id()));
    assert!(!presence.holds_state_of(room_id, owner_id));
    assert_eq!(presence.last_seen_of(room_id, member_id), None);

    let valid = signed_state(&member, room_id, 3, PresenceFlags::NONE, now_ms + 1);
    peer.write(presence_states(room_id, vec![valid])).await;
    let held = || presence.holds_state_of(room_id, member_id);
    assert!(
        eventually(LIVE_BOUND, held).await,
        "the valid state was dropped"
    );

    peer.stop().await;
}

/// Plan slice S44e: a request is answered at most once a minute per peer;
/// the answer is what tells the member's own state back, since the presence
/// tree never sends a peer what it sent.
#[tokio::test(start_paused = true)]
async fn a_request_is_answered_once_a_minute() {
    let owner = TestAccount::create("s44e-request-owner").await;
    let member = TestAccount::create("s44e-request-member").await;
    let room_id = space_with_members(&owner, &[&member], 1_000);
    let member_id = member.account_id();
    let request = || presence_request(room_id);

    let network = MemoryNetwork::new();
    let mut peer = ManualPeer::connect(&network, &member, &owner, room_id, (18, 19)).await;
    let state = signed_state(&member, room_id, 1, PresenceFlags::NONE, presence_now_ms());
    peer.start(presence_states(room_id, vec![state])).await;
    tokio::time::sleep(Duration::from_millis(space_presence::ANSWER_WINDOW_MS)).await;

    peer.write(request()).await;
    let answered = peer
        .next_frame(LIVE_BOUND, |kind| carried_state(kind, member_id))
        .await
        .expect("the request is answered with the held states");
    assert_eq!(answered.sequence, 1);
    peer.write(request()).await;
    let again = peer
        .next_frame(Duration::from_secs(20), |kind| {
            carried_state(kind, member_id)
        })
        .await;
    assert_eq!(again, None, "a second request within the minute is ignored");

    let heartbeat = signed_state(&member, room_id, 2, PresenceFlags::NONE, presence_now_ms());
    peer.write(presence_states(room_id, vec![heartbeat])).await;
    tokio::time::sleep(Duration::from_millis(PRESENCE_REQUEST_MIN_INTERVAL_MS)).await;
    peer.write(request()).await;
    let later = peer
        .next_frame(LIVE_BOUND, |kind| carried_state(kind, member_id))
        .await
        .expect("a request a minute later is answered");
    assert_eq!(later.sequence, 2);

    peer.stop().await;
}

/// Plan slice S44e: a kick drops the kicked member's presence and erases its
/// stored last seen at once.
#[tokio::test(start_paused = true)]
async fn a_kick_drops_the_member_and_its_last_seen() {
    let owner = TestAccount::create("s44e-kick-owner").await;
    let member = TestAccount::create("s44e-kick-member").await;
    let room_id = space_with_members(&owner, &[&member], 1_000);
    let member_id = member.account_id();

    let network = MemoryNetwork::new();
    let mut peer = ManualPeer::connect(&network, &member, &owner, room_id, (20, 21)).await;
    // Created before they arrive, so their receipt never clamps them.
    let created_at_ms = presence_now_ms() - 5;
    let online = signed_state(&member, room_id, 1, PresenceFlags::NONE, created_at_ms);
    peer.start(presence_states(room_id, vec![online])).await;
    let offline = signed_state(
        &member,
        room_id,
        2,
        PresenceFlags::OFFLINE,
        created_at_ms + 1,
    );
    peer.write(presence_states(room_id, vec![offline])).await;
    let stored = || stored_last_seen(&owner, room_id, member_id) == Some(created_at_ms + 1);
    assert!(
        eventually(LIVE_BOUND, stored).await,
        "the last seen was never stored"
    );

    owner
        .app
        .scoped_rooms()
        .kick_member(&owner.device, room_id, member_id, 5_000)
        .expect("the owner kicks the member");
    let presence = owner.app.scoped_room_runtime.space_presence();
    let dropped = || {
        !presence.holds_state_of(room_id, member_id)
            && presence.last_seen_of(room_id, member_id).is_none()
            && stored_last_seen(&owner, room_id, member_id).is_none()
    };
    assert!(
        eventually(LIVE_BOUND, dropped).await,
        "the kicked member stayed"
    );

    peer.stop().await;
}

/// Review finding P-2: sharing turned off with no network, before any
/// session, is signed as the next session starts: that session receives the
/// owner's hidden state, created at the time sharing was turned off, and
/// the owner's answers carry it too.
#[tokio::test(start_paused = true)]
async fn sharing_turned_off_without_a_network_reaches_the_next_session() {
    let owner = TestAccount::create("p2-toggle-owner").await;
    let member = TestAccount::create("p2-toggle-member").await;
    let room_id = space_with_members(&owner, &[&member], 1_000);
    let owner_id = owner.account_id();
    // Turned off a minute ago, while no network ran.
    let hidden_since_ms = presence_now_ms() - 60_000;
    owner
        .app
        .scoped_rooms()
        .set_presence_sharing(Some(hidden_since_ms))
        .expect("turn sharing off");

    let network = MemoryNetwork::new();
    let mut peer = ManualPeer::connect(&network, &member, &owner, room_id, (40, 41)).await;
    let state = signed_state(&member, room_id, 1, PresenceFlags::NONE, presence_now_ms());
    peer.start(presence_states(room_id, vec![state])).await;
    let hidden = peer
        .next_frame(LIVE_BOUND, |kind| carried_state(kind, owner_id))
        .await
        .expect("the owner tells the new session it hides");
    assert_eq!(hidden.flags, PresenceFlags::OFFLINE | PresenceFlags::HIDDEN);
    assert_eq!(hidden.created_at_ms, hidden_since_ms);
    assert!(!presence_of(&owner, room_id, owner_id).online);

    tokio::time::sleep(Duration::from_millis(space_presence::ANSWER_WINDOW_MS)).await;
    peer.write(presence_request(room_id)).await;
    let answered = peer
        .next_frame(LIVE_BOUND, |kind| carried_state(kind, owner_id))
        .await
        .expect("the answer carries the owner's hidden state");
    assert_eq!(answered, hidden);

    peer.stop().await;
}

/// Review finding P-2: a member's tombstone survives this device's
/// restart, and a member that missed the hiding answers the restarted
/// device's cold request with older evidence and the state before the
/// hiding, both of which it refuses.
#[tokio::test(start_paused = true)]
async fn a_restarted_device_keeps_a_tombstone_and_refuses_older_evidence() {
    let owner = TestAccount::create("p2-tombstone-owner").await;
    let hider = TestAccount::create("p2-tombstone-hider").await;
    let other = TestAccount::create("p2-tombstone-other").await;
    let room_id = space_with_members(&owner, &[&hider, &other], 1_000);
    let (hider_id, other_id) = (hider.account_id(), other.account_id());

    let network = MemoryNetwork::new();
    let mut from_hider = ManualPeer::connect(&network, &hider, &owner, room_id, (42, 43)).await;
    // Created before they arrive, so their receipt never clamps them.
    let created_at_ms = presence_now_ms() - 5;
    let online = signed_state(&hider, room_id, 1, PresenceFlags::NONE, created_at_ms);
    from_hider
        .start(presence_states(room_id, vec![online.clone()]))
        .await;
    let flags = PresenceFlags::OFFLINE | PresenceFlags::HIDDEN;
    let hidden = signed_state(&hider, room_id, 2, flags, created_at_ms + 1);
    from_hider
        .write(presence_states(room_id, vec![hidden.clone()]))
        .await;
    let tombstone = || {
        stored_row(&owner, room_id, hider_id)
            .is_some_and(|row| row == RoomScopedLastSeen::of_state(row.last_seen_ms, &hidden))
    };
    assert!(
        eventually(LIVE_BOUND, tombstone).await,
        "the tombstone was never stored"
    );
    from_hider.stop().await;

    // The owner's session runtime stops and starts again: its books go.
    space_presence::network_stopped(&owner.app);
    space_presence::network_started(&owner.app);
    let restarted = presence_of(&owner, room_id, hider_id);
    assert!(!restarted.online);
    assert_eq!(restarted.last_seen_ms, None, "the tombstone survived");

    let mut from_other = ManualPeer::connect(&network, &other, &owner, room_id, (44, 45)).await;
    from_other.start(presence_request(room_id)).await;
    let asked = from_other
        .next_frame(LIVE_BOUND, |kind| match kind {
            RoomScopedFrameKind::PresenceRequest { with_last_seen, .. } => Some(*with_last_seen),
            _ => None,
        })
        .await;
    assert_eq!(asked, Some(true), "the restarted owner asks for last seen");
    let older = signed_state(
        &hider,
        room_id,
        1,
        PresenceFlags::OFFLINE,
        created_at_ms - 3_600_000,
    );
    from_other
        .write(presence_states(room_id, vec![older]))
        .await;
    from_other
        .write(presence_states(room_id, vec![online]))
        .await;
    // Its own state after them shows once they were all taken.
    let own = signed_state(&other, room_id, 1, PresenceFlags::NONE, presence_now_ms());
    from_other.write(presence_states(room_id, vec![own])).await;
    let other_online = || presence_of(&owner, room_id, other_id).online;
    assert!(
        eventually(LIVE_BOUND, other_online).await,
        "the answering member never showed online"
    );
    let shown = presence_of(&owner, room_id, hider_id);
    assert!(!shown.online, "the state before the hiding is a replay");
    assert_eq!(shown.last_seen_ms, None, "older evidence is refused");
    let stored = stored_row(&owner, room_id, hider_id).expect("the stored tombstone");
    assert_eq!(
        stored,
        RoomScopedLastSeen::of_state(stored.last_seen_ms, &hidden),
        "the store keeps the tombstone"
    );

    from_other.stop().await;
}

/// SW-16: has `account`'s store open its database again in place, as after a
/// disk that was full for a moment: a write that waits for the disk fails,
/// and the next store use opens the file again as the last durable commit
/// left it.
fn reopen_after_a_full_disk(account: &TestAccount, room_id: RoomId) {
    let store = account.app.store();
    let reopens = store.database_reopens();
    store.set_disk_full_for_test(true);
    assert!(
        store.sync_room_scoped_last_seen().is_err(),
        "the disk is full"
    );
    store.set_disk_full_for_test(false);
    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    while store.database_reopens() == reopens {
        assert!(
            std::time::Instant::now() < deadline,
            "the database never opened again: {:?}",
            store.database_reopen_error()
        );
        let _ = store.room_scoped_last_seen(room_id);
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// SW-16: a reopen of the store's database after an I/O error loses the
/// last seen and tombstones not on disk yet -- modeled here by erasing a
/// member's tombstone and putting that on disk before the reopen. The
/// Space's book still holds the tombstone, and stores it again once the
/// reopen is handled, waiting for the disk, so the hiding outlives the
/// reopen and a restart after it.
#[tokio::test(start_paused = true)]
async fn a_store_reopen_has_the_book_store_its_tombstones_again() {
    let owner = TestAccount::create("sw16-tombstone-owner").await;
    let hider = TestAccount::create("sw16-tombstone-hider").await;
    let room_id = space_with_members(&owner, &[&hider], 1_000);
    let hider_id = hider.account_id();

    let network = MemoryNetwork::new();
    let mut from_hider = ManualPeer::connect(&network, &hider, &owner, room_id, (94, 95)).await;
    let created_at_ms = presence_now_ms() - 5;
    let online = signed_state(&hider, room_id, 1, PresenceFlags::NONE, created_at_ms);
    from_hider
        .start(presence_states(room_id, vec![online]))
        .await;
    let flags = PresenceFlags::OFFLINE | PresenceFlags::HIDDEN;
    let hidden = signed_state(&hider, room_id, 2, flags, created_at_ms + 1);
    from_hider
        .write(presence_states(room_id, vec![hidden.clone()]))
        .await;
    let tombstone = || {
        stored_row(&owner, room_id, hider_id)
            .is_some_and(|row| row == RoomScopedLastSeen::of_state(row.last_seen_ms, &hidden))
    };
    assert!(
        eventually(LIVE_BOUND, tombstone).await,
        "the tombstone was never stored"
    );
    from_hider.stop().await;

    let store = owner.app.store();
    store
        .delete_room_scoped_last_seen(room_id, hider_id)
        .expect("erase the tombstone");
    store
        .sync_room_scoped_last_seen()
        .expect("put the erasure on disk");
    reopen_after_a_full_disk(&owner, room_id);
    assert!(!tombstone(), "the store lost the tombstone");
    super::relayed_flush::publish_durable(&owner.app);
    assert!(tombstone(), "the book stores its tombstone again");
    reopen_after_a_full_disk(&owner, room_id);
    assert!(tombstone(), "the tombstone stored again is on disk");
}

/// A Space's stored last seen that could not be read stays in the store: a
/// reopen of the database clears none of it, adds what the book took since,
/// and has it read again, without the rows of a member removed meanwhile.
#[tokio::test(start_paused = true)]
async fn a_last_seen_that_failed_to_load_survives_a_store_reopen() {
    let owner = TestAccount::create("net06-owner").await;
    let hider = TestAccount::create("net06-hider").await;
    let removed = TestAccount::create("net06-removed").await;
    let other = TestAccount::create("net06-other").await;
    let room_id = space_with_members(&owner, &[&hider, &removed, &other], 1_000);
    let (hider_id, removed_id, other_id) =
        (hider.account_id(), removed.account_id(), other.account_id());
    let at_ms = presence_now_ms() - 5;
    let hides = PresenceFlags::OFFLINE | PresenceFlags::HIDDEN;
    let row = |account, flags| {
        RoomScopedLastSeen::of_state(at_ms, &signed_state(account, room_id, 1, flags, at_ms))
    };
    let tombstone = row(&hider, hides);
    let seen = row(&removed, PresenceFlags::OFFLINE);
    owner
        .app
        .store()
        .put_room_scoped_last_seen(&[tombstone.clone(), seen.clone()])
        .expect("store the rows");

    space_presence::load_last_seen_with(&owner.app, room_id, |_| {
        Err(RoomScopedLastSeenError::Corrupt)
    });
    space_presence::load_last_seen_with(&owner.app, room_id, |_| {
        panic!("a failed read is not repeated at once")
    });
    let presence = owner.app.scoped_room_runtime.space_presence();
    assert_eq!(presence.last_seen_of(room_id, hider_id), None);
    let taken = signed_state(&other, room_id, 1, PresenceFlags::OFFLINE, at_ms);
    presence.admit_validated(room_id, vec![taken], at_ms);
    owner
        .app
        .scoped_rooms()
        .kick_member(&owner.device, room_id, removed_id, 5_000)
        .expect("the owner kicks the member");

    space_presence::store_reopened(&owner.app);
    assert_eq!(
        stored_row(&owner, room_id, hider_id),
        Some(tombstone.clone())
    );
    assert_eq!(stored_row(&owner, room_id, removed_id), Some(seen));
    assert_eq!(stored_last_seen(&owner, room_id, other_id), Some(at_ms));

    let shown = presence_of(&owner, room_id, hider_id);
    assert_eq!(shown.last_seen_ms, None, "the hide holds again");
    assert_eq!(presence.last_seen_of(room_id, hider_id), Some(tombstone));
    assert_eq!(
        presence_of(&owner, room_id, other_id).last_seen_ms,
        Some(at_ms)
    );
    assert_eq!(presence.last_seen_of(room_id, removed_id), None);
    assert_eq!(stored_row(&owner, room_id, removed_id), None);

    // The book now stands for the stored rows: it clears and stores them again.
    space_presence::store_reopened(&owner.app);
    assert!(stored_row(&owner, room_id, hider_id).is_some());
}

/// Review findings P-3 and D-3: going offline holds until the session
/// runtime starts again. A session starting meanwhile announces nothing of
/// this device, whose own row stays offline; the first session after the
/// start announces it under a fresh incarnation.
#[tokio::test(start_paused = true)]
async fn a_session_after_going_offline_announces_nothing() {
    let owner = TestAccount::create("p3-offline-owner").await;
    let member = TestAccount::create("p3-offline-member").await;
    let other = TestAccount::create("p3-offline-other").await;
    let room_id = space_with_members(&owner, &[&member, &other], 1_000);
    let owner_id = owner.account_id();
    let announcement = |kind: &RoomScopedFrameKind| {
        carried_state(kind, owner_id).filter(|state| !state.flags.contains(PresenceFlags::OFFLINE))
    };

    let network = MemoryNetwork::new();
    let mut first = ManualPeer::connect(&network, &member, &owner, room_id, (46, 47)).await;
    let state = signed_state(&member, room_id, 1, PresenceFlags::NONE, presence_now_ms());
    first.start(presence_states(room_id, vec![state])).await;
    let announced = first
        .next_frame(LIVE_BOUND, announcement)
        .await
        .expect("the owner announces itself");

    owner.app.scoped_rooms().go_offline();
    let offline = first
        .next_frame(LIVE_BOUND, |kind| carried_state(kind, owner_id))
        .await
        .expect("the owner goes offline");
    assert_eq!(offline.flags, PresenceFlags::OFFLINE);

    let mut second = ManualPeer::connect(&network, &other, &owner, room_id, (48, 49)).await;
    let state = signed_state(&other, room_id, 1, PresenceFlags::NONE, presence_now_ms());
    second.start(presence_states(room_id, vec![state])).await;
    let quiet = Duration::from_millis(2 * RENEWAL_MS);
    let meanwhile = second.next_frame(quiet, announcement).await;
    assert_eq!(meanwhile, None, "announced while offline");
    assert!(!presence_of(&owner, room_id, owner_id).online);
    second.stop().await;

    space_presence::network_started(&owner.app);
    let mut third = ManualPeer::connect(&network, &other, &owner, room_id, (50, 51)).await;
    let state = signed_state(&other, room_id, 2, PresenceFlags::NONE, presence_now_ms());
    third.start(presence_states(room_id, vec![state])).await;
    let again = third
        .next_frame(LIVE_BOUND, announcement)
        .await
        .expect("the owner announces itself after the start");
    assert_ne!(again.incarnation, announced.incarnation);

    first.stop().await;
    third.stop().await;
}

/// Review finding P-5: a stored last seen past the 30-day retention is shown
/// no more at once, and the Space's task prunes it from memory and the store
/// on its daily deadline while the app keeps running.
#[tokio::test(start_paused = true)]
async fn a_last_seen_past_the_retention_goes_while_the_app_runs() {
    let owner = TestAccount::create("p5-retention-owner").await;
    let member = TestAccount::create("p5-retention-member").await;
    let room_id = space_with_members(&owner, &[&member], 1_000);
    let member_id = member.account_id();
    // Seen half a day short of the retention, before the Space's book starts.
    let seen_ms = presence_now_ms() - LAST_SEEN_RETENTION_MS + 12 * 3_600_000;
    let evidence = signed_state(&member, room_id, 1, PresenceFlags::OFFLINE, seen_ms);
    let row = RoomScopedLastSeen::of_state(seen_ms, &evidence);
    owner
        .app
        .store()
        .put_room_scoped_last_seen(&[row])
        .expect("store the last seen");

    let network = MemoryNetwork::new();
    let mut peer = ManualPeer::connect(&network, &member, &owner, room_id, (52, 53)).await;
    peer.start(presence_request(room_id)).await;
    let shown = presence_of(&owner, room_id, member_id);
    assert_eq!(shown.last_seen_ms, Some(seen_ms));
    peer.stop().await;

    tokio::time::sleep(Duration::from_secs(13 * 3_600)).await;
    let shown = presence_of(&owner, room_id, member_id);
    assert_eq!(shown.last_seen_ms, None, "past the retention");
    assert!(
        stored_last_seen(&owner, room_id, member_id).is_some(),
        "the daily prune is still to come"
    );

    tokio::time::sleep(Duration::from_secs(11 * 3_600)).await;
    let presence = owner.app.scoped_room_runtime.space_presence();
    let pruned = || {
        stored_last_seen(&owner, room_id, member_id).is_none()
            && presence.last_seen_of(room_id, member_id).is_none()
    };
    assert!(
        eventually(LIVE_BOUND, pruned).await,
        "the daily prune never ran"
    );
}

/// Review finding P-7: a Space's presence task ends, and its book goes, once
/// the Space admits the local account's removal.
#[tokio::test(start_paused = true)]
async fn a_kick_of_the_local_account_ends_its_presence_task() {
    let owner = TestAccount::create("p7-kick-owner").await;
    let member = TestAccount::create("p7-kick-member").await;
    let room_id = space_with_members(&owner, &[&member], 1_000);

    // The member's device is the one under test: the owner's side of the
    // session is driven by hand.
    let network = MemoryNetwork::new();
    let mut peer = ManualPeer::connect(&network, &owner, &member, room_id, (54, 55)).await;
    let state = signed_state(&owner, room_id, 1, PresenceFlags::NONE, presence_now_ms());
    peer.start(presence_states(room_id, vec![state])).await;
    let presence = member.app.scoped_room_runtime.space_presence();
    let wake = presence.task_wake(room_id).expect("a task runs");

    owner
        .app
        .scoped_rooms()
        .kick_member(&owner.device, room_id, member.account_id(), 5_000)
        .expect("the owner kicks the member");
    let space_ops =
        authoring::fetch_scope_operations(owner.app.store(), authoring::space_scope(room_id))
            .expect("read the owner's Space operations");
    member
        .app
        .scoped_rooms()
        .import_operations(room_id, space_ops, Vec::new())
        .expect("the member admits its kick");
    let book_gone = || presence.task_wake(room_id).is_none();
    assert!(
        eventually(LIVE_BOUND, book_gone).await,
        "the book outlived the local account's removal"
    );

    // The session still holds the book's wake (review finding R2-6); once it
    // ends, only this test holds it, so the task has ended too.
    peer.stop().await;
    let ended = || Arc::strong_count(&wake) == 1;
    assert!(
        eventually(LIVE_BOUND, ended).await,
        "the task outlived the local account's removal"
    );
}

/// Review finding P-7: the session runtime's stop ends the Space's presence
/// task and takes its book; the Space's next session starts it again and
/// announces this device under a fresh incarnation.
#[tokio::test(start_paused = true)]
async fn a_stopped_network_ends_the_presence_task_until_the_next_session() {
    let owner = TestAccount::create("p7-stop-owner").await;
    let member = TestAccount::create("p7-stop-member").await;
    let room_id = space_with_members(&owner, &[&member], 1_000);
    let owner_id = owner.account_id();

    let network = MemoryNetwork::new();
    let mut peer = ManualPeer::connect(&network, &member, &owner, room_id, (56, 57)).await;
    let state = signed_state(&member, room_id, 1, PresenceFlags::NONE, presence_now_ms());
    peer.start(presence_states(room_id, vec![state])).await;
    let first = peer
        .next_frame(LIVE_BOUND, |kind| carried_state(kind, owner_id))
        .await
        .expect("the owner announces itself");
    let presence = owner.app.scoped_room_runtime.space_presence();
    let wake = presence.task_wake(room_id).expect("a task runs");
    peer.stop().await;

    space_presence::network_stopped(&owner.app);
    let ended = || presence.task_wake(room_id).is_none() && Arc::strong_count(&wake) == 1;
    assert!(
        eventually(LIVE_BOUND, ended).await,
        "the task outlived the network"
    );

    let mut again = ManualPeer::connect(&network, &member, &owner, room_id, (58, 59)).await;
    let state = signed_state(&member, room_id, 2, PresenceFlags::NONE, presence_now_ms());
    again.start(presence_states(room_id, vec![state])).await;
    let announced = again
        .next_frame(LIVE_BOUND, |kind| carried_state(kind, owner_id))
        .await
        .expect("the owner announces itself again");
    assert_ne!(announced.incarnation, first.incarnation);
    assert!(
        presence.task_wake(room_id).is_some(),
        "the next session starts the task again"
    );

    again.stop().await;
}

/// Review finding R2-1: the hider's clock runs 120 s ahead. Its heartbeat
/// from 30 s before it hid -- answered to the restarted owner by a member
/// that missed the hiding, once too old to count as online -- has a later
/// time than the tombstone's receipt, and is refused all the same: the
/// device's own order decides. The restarted book holds the tombstone
/// before its first session reads anything.
#[tokio::test(start_paused = true)]
async fn a_tombstone_holds_against_a_hider_whose_clock_runs_ahead() {
    let owner = TestAccount::create("r21-clock-owner").await;
    let hider = TestAccount::create("r21-clock-hider").await;
    let other = TestAccount::create("r21-clock-other").await;
    let room_id = space_with_members(&owner, &[&hider, &other], 1_000);
    let (hider_id, other_id) = (hider.account_id(), other.account_id());
    let ahead_ms = 120_000;

    let network = MemoryNetwork::new();
    let mut from_hider = ManualPeer::connect(&network, &hider, &owner, room_id, (60, 61)).await;
    let heartbeat_ms = presence_now_ms() + ahead_ms;
    let heartbeat = signed_state(&hider, room_id, 1, PresenceFlags::NONE, heartbeat_ms);
    from_hider
        .start(presence_states(room_id, vec![heartbeat.clone()]))
        .await;
    tokio::time::sleep(Duration::from_secs(30)).await;
    let flags = PresenceFlags::OFFLINE | PresenceFlags::HIDDEN;
    let hidden_ms = presence_now_ms() + ahead_ms;
    let hidden = signed_state(&hider, room_id, 2, flags, hidden_ms);
    from_hider
        .write(presence_states(room_id, vec![hidden.clone()]))
        .await;
    let tombstone = || {
        stored_row(&owner, room_id, hider_id)
            .is_some_and(|row| row == RoomScopedLastSeen::of_state(row.last_seen_ms, &hidden))
    };
    assert!(
        eventually(LIVE_BOUND, tombstone).await,
        "the tombstone was never stored"
    );
    from_hider.stop().await;

    // The owner's network restarts, and the heartbeat grows too old to
    // count as online: an answer can only offer it as evidence.
    space_presence::network_stopped(&owner.app);
    space_presence::network_started(&owner.app);
    let too_old_ms = heartbeat_ms + EXPIRY_MS + 1_000;
    tokio::time::sleep(Duration::from_millis(too_old_ms - presence_now_ms())).await;

    let mut from_other = ManualPeer::connect(&network, &other, &owner, room_id, (62, 63)).await;
    let own = signed_state(&other, room_id, 1, PresenceFlags::NONE, presence_now_ms());
    from_other.start(presence_states(room_id, vec![own])).await;
    let asked = from_other
        .next_frame(LIVE_BOUND, |kind| match kind {
            RoomScopedFrameKind::PresenceRequest { with_last_seen, .. } => Some(*with_last_seen),
            _ => None,
        })
        .await;
    assert_eq!(asked, Some(true), "the restarted owner asks for last seen");
    from_other
        .write(presence_states(room_id, vec![heartbeat]))
        .await;
    // A later state of its own shows once the heartbeat was taken or not.
    tokio::time::sleep(Duration::from_secs(1)).await;
    let later = signed_state(&other, room_id, 2, PresenceFlags::NONE, presence_now_ms());
    from_other
        .write(presence_states(room_id, vec![later.clone()]))
        .await;
    let taken = || {
        owner
            .app
            .scoped_room_runtime
            .space_presence()
            .last_seen_of(room_id, other_id)
            .is_some_and(|seen| seen == RoomScopedLastSeen::of_state(seen.last_seen_ms, &later))
    };
    assert!(
        eventually(LIVE_BOUND, taken).await,
        "the answering member's later state never arrived"
    );
    let shown = presence_of(&owner, room_id, hider_id);
    assert!(!shown.online);
    assert_eq!(shown.last_seen_ms, None, "the heartbeat is refused");
    let stored = stored_row(&owner, room_id, hider_id).expect("the stored tombstone");
    assert_eq!(
        stored,
        RoomScopedLastSeen::of_state(stored.last_seen_ms, &hidden),
        "the store keeps the tombstone"
    );

    from_other.stop().await;
}

/// Plan slice S44e, found by a real two-node run: a device joining a Space
/// starts its session before it holds the Space's state, when it can take
/// neither the owner's state nor its request. Once the session brought that
/// state, the joiner greets the owner and asks for its states, and shows
/// the owner online within seconds -- not at the owner's next heartbeat.
#[tokio::test(start_paused = true)]
async fn a_fresh_joiner_sees_the_owner_online_within_seconds() {
    let owner = TestAccount::create("s44e-fresh-owner-1").await;
    let joiner = TestAccount::create("s44e-fresh-joiner-1").await;
    let (room_id, ticket) = space_inviting(&owner, &joiner);

    let network = MemoryNetwork::new();
    let (owner_session, joiner_session) =
        fresh_join(&network, &owner, &joiner, room_id, &ticket, (64, 65)).await;
    let owner_id = owner.account_id();
    let sees_owner = || shows_online(&joiner, room_id, owner_id);
    assert!(
        eventually(LIVE_BOUND, sees_owner).await,
        "the joiner showed the owner online only at its heartbeat"
    );

    let _ = joiner_session.stop().await;
    let _ = owner_session.stop().await;
}

/// Plan slice S44e, found by a real two-node run: the owner shows a device
/// that just joined its Space online within seconds, the joiner greeting it
/// once its session brought the Space's state; and still past the expiry of
/// that first state, since the joiner's presence task -- started by a
/// session that began before the joiner was a member by its own state --
/// runs and repeats its state.
#[tokio::test(start_paused = true)]
async fn the_owner_sees_a_fresh_joiner_online_within_seconds_and_after() {
    let owner = TestAccount::create("s44e-fresh-owner-2").await;
    let joiner = TestAccount::create("s44e-fresh-joiner-2").await;
    let (room_id, ticket) = space_inviting(&owner, &joiner);

    let network = MemoryNetwork::new();
    let (owner_session, joiner_session) =
        fresh_join(&network, &owner, &joiner, room_id, &ticket, (66, 67)).await;
    let joiner_id = joiner.account_id();
    let sees_joiner = || shows_online(&owner, room_id, joiner_id);
    assert!(
        eventually(LIVE_BOUND, sees_joiner).await,
        "the owner never showed the joiner online before its heartbeat"
    );
    let presence = joiner.app.scoped_room_runtime.space_presence();
    assert!(
        presence.task_wake(room_id).is_some(),
        "the joiner's presence task ended as its session started"
    );

    // Past the expiry of the joiner's first state: only its heartbeats keep
    // it online.
    tokio::time::sleep(Duration::from_millis(EXPIRY_MS)).await;
    assert!(sees_joiner(), "the joiner stopped repeating its state");

    let _ = joiner_session.stop().await;
    let _ = owner_session.stop().await;
}

/// Plan slice S40: a member the local account blocked reads as one that
/// hides its status -- not online, no last seen, no link -- while its
/// presence still arrives, and shows again once the block goes.
#[tokio::test(start_paused = true)]
async fn a_blocked_member_reads_as_hiding_its_status() {
    let owner = TestAccount::create("s40-presence-owner").await;
    let joiner = TestAccount::create("s40-presence-joiner").await;
    let (room_id, ticket) = space_inviting(&owner, &joiner);

    let network = MemoryNetwork::new();
    let (owner_session, joiner_session) =
        fresh_join(&network, &owner, &joiner, room_id, &ticket, (68, 69)).await;
    let joiner_id = joiner.account_id();
    let sees_joiner = || shows_online(&owner, room_id, joiner_id);
    assert!(
        eventually(LIVE_BOUND, sees_joiner).await,
        "the owner never showed the joiner online"
    );

    blocks::set_blocked_for_test(&owner.app, &[joiner_id]);
    let hidden = presence_of(&owner, room_id, joiner_id);
    assert!(!hidden.online, "a blocked member shows online");
    assert_eq!(
        hidden.last_seen_ms, None,
        "a blocked member shows a last seen"
    );
    assert_eq!(hidden.link, None, "a blocked member shows a link");

    blocks::set_blocked_for_test(&owner.app, &[]);
    assert!(sees_joiner(), "the unblocked member does not show online");

    let _ = joiner_session.stop().await;
    let _ = owner_session.stop().await;
}

#[tokio::test(start_paused = true)]
async fn contact_presence_new_incarnation_survives_an_inactive_shared_room_tombstone() {
    let owner = TestAccount::create("c13-cross-room-owner").await;
    let member = TestAccount::create("c13-cross-room-member").await;
    let inactive = space_with_members(&owner, &[&member], 1000);
    let active = space_with_members(&owner, &[&member], 3000);
    let network = MemoryNetwork::new();
    let mut old_peer = ManualPeer::connect(&network, &member, &owner, inactive, (71, 72)).await;
    let hidden_at = presence_now_ms().saturating_sub(10);
    let hidden = signed_state(
        &member,
        inactive,
        2,
        PresenceFlags::OFFLINE | PresenceFlags::HIDDEN,
        hidden_at,
    );
    old_peer
        .start(presence_states(inactive, vec![hidden]))
        .await;
    assert!(
        eventually(LIVE_BOUND, || stored_row(
            &owner,
            inactive,
            member.account_id()
        )
        .is_some_and(|row| row.flags.contains(PresenceFlags::HIDDEN)))
        .await
    );
    old_peer.stop().await;
    settle().await;

    let mut live_peer = ManualPeer::connect(&network, &member, &owner, active, (73, 74)).await;
    let mut unsigned =
        signed_state(&member, active, 1, PresenceFlags::NONE, presence_now_ms()).unsigned;
    unsigned.incarnation = PresenceIncarnation::from_bytes([8; 16]);
    let visible = member
        .device
        .sign_presence_state(unsigned)
        .expect("sign genuinely new incarnation");
    live_peer
        .start(presence_states(active, vec![visible.clone()]))
        .await;
    assert!(
        eventually(LIVE_BOUND, || shows_online(
            &owner,
            active,
            member.account_id()
        ))
        .await
    );
    let read = || {
        owner
            .app
            .scoped_rooms()
            .contact_visible_presence(&[member.account_id()])
            .unwrap()
            .0
            .remove(0)
    };
    assert!(
        read().online,
        "old inactive-room HIDDEN cannot hide a later device incarnation"
    );
    assert!(!read().hidden);
    assert!(
        stored_row(&owner, inactive, member.account_id())
            .unwrap()
            .flags
            .contains(PresenceFlags::HIDDEN),
        "read-side aggregate does not rewrite a stored room tombstone"
    );

    // A real newer privacy state in the active room still suppresses the earlier visible state.
    let hidden = member
        .device
        .sign_presence_state(PresenceStateUnsigned {
            flags: PresenceFlags::OFFLINE | PresenceFlags::HIDDEN,
            sequence: 2,
            created_at_ms: presence_now_ms(),
            ..visible.unsigned
        })
        .unwrap();
    live_peer.write(presence_states(active, vec![hidden])).await;
    assert!(eventually(LIVE_BOUND, || read().hidden).await);
    let hidden = read();
    assert!(!hidden.online);
    assert_eq!(hidden.last_seen_ms, None);
    live_peer.stop().await;
}

#[tokio::test(start_paused = true)]
async fn contact_presence_rechecks_current_device_generation_of_loaded_evidence() {
    let owner = TestAccount::create("c13-current-authority-owner").await;
    let member = TestAccount::create("c13-current-authority-member").await;
    let valid_member = TestAccount::create("c13-current-authority-valid-member").await;
    let stale_generation_room = space_with_members(&owner, &[&member], 1000);
    let valid_room = space_with_members(&owner, &[&valid_member], 3000);
    let at = presence_now_ms().saturating_sub(5);
    let member_state = signed_state(
        &member,
        stale_generation_room,
        1,
        PresenceFlags::OFFLINE,
        at,
    );
    let valid = signed_state(&valid_member, valid_room, 1, PresenceFlags::OFFLINE, at);
    // An actual non-current generation bundle owns the signature. The production signer must
    // never be asked to label the current bundle as another generation.
    struct NextGenerationEntropy {
        device_id: [u8; 32],
        identity_filled: bool,
    }
    impl hub_crypto::EntropySource for NextGenerationEntropy {
        fn fill(&mut self, bytes: &mut [u8]) -> Result<(), hub_crypto::EntropyError> {
            if self.identity_filled {
                bytes.fill(0x53);
            } else {
                bytes.copy_from_slice(&self.device_id);
                self.identity_filled = true;
            }
            Ok(())
        }
    }
    let non_current = DeviceKeyBundle::generate(
        member
            .device
            .generation()
            .checked_add(1)
            .expect("next fixture generation"),
        &mut NextGenerationEntropy {
            device_id: *member.device.device_id().as_bytes(),
            identity_filled: false,
        },
    )
    .expect("generate an owned non-current device generation");
    assert_eq!(non_current.device_id(), member.device.device_id());
    let current_authority = member
        .app
        .scoped_rooms()
        .local_account_authority(stale_generation_room)
        .expect("current member authority");
    let active = current_authority
        .current_manifest()
        .id_body
        .active_devices
        .as_slice();
    assert!(
        active
            .iter()
            .any(|entry| entry.device_id == non_current.device_id()
                && entry.device_generation == member.device.generation())
    );
    assert!(
        !active
            .iter()
            .any(|entry| entry.device_id == non_current.device_id()
                && entry.device_generation == non_current.generation())
    );
    let wrong_generation = non_current
        .sign_presence_state(PresenceStateUnsigned {
            device_id: non_current.device_id(),
            device_generation: non_current.generation(),
            ..member_state.unsigned.clone()
        })
        .expect("sign with the real non-current bundle identity");
    hub_crypto::verify_presence_state_signature(
        non_current.signing_key().public_key(),
        &wrong_generation,
    )
    .expect("non-current evidence has a valid cryptographic signature");
    owner
        .app
        .store()
        .put_room_scoped_last_seen(&[
            RoomScopedLastSeen::of_state(at, &wrong_generation),
            RoomScopedLastSeen::of_state(at, &valid),
        ])
        .unwrap();
    let (rows, partial) = owner
        .app
        .scoped_rooms()
        .contact_visible_presence(&[member.account_id(), valid_member.account_id()])
        .unwrap();
    assert!(!partial);
    // Rows come in account order, not request order: look each one up.
    let row_of = |account| {
        rows.iter()
            .find(|row| row.account_id == account)
            .cloned()
            .expect("a row per wanted account")
    };
    let row = row_of(member.account_id());
    assert!(!row.online);
    assert!(
        !row.visibility_known,
        "a reduced row names a device generation the manifest no longer has"
    );
    assert_eq!(row.last_seen_ms, None);
    let row = row_of(valid_member.account_id());
    assert!(
        row.visibility_known,
        "the same shape with the current generation is accepted"
    );
    assert_eq!(row.last_seen_ms, Some(at));
}

/// Plan P-SPACE-SCALE R-SPACE-5: contact presence reads at most 32 Spaces,
/// taken from the Spaces the local account is still in. Thirty-two left
/// Spaces, all with lower ids than the one live Space, neither use the 32 up
/// nor make the answer partial.
#[tokio::test(start_paused = true)]
async fn presence_ignores_left_spaces_before_taking_thirty_two() {
    let owner = TestAccount::create("space-scale-left-owner").await;
    let member = TestAccount::create("space-scale-left-member").await;
    let mut rooms: Vec<RoomId> = (0..33_u64)
        .map(|index| space_with_members(&owner, &[&member], 1_000 + index * 1_000))
        .collect();
    rooms.sort_unstable();
    let live = rooms.pop().expect("33 Spaces");
    for (index, room_id) in (0_u64..).zip(&rooms) {
        member
            .app
            .scoped_rooms()
            .leave_space(&member.device, *room_id, 100_000 + index)
            .expect("the member leaves a Space");
    }

    let at = presence_now_ms().saturating_sub(5);
    member
        .app
        .store()
        .put_room_scoped_last_seen(&[RoomScopedLastSeen::of_state(
            at,
            &signed_state(&owner, live, 1, PresenceFlags::OFFLINE, at),
        )])
        .expect("store the owner's last seen in the live Space");
    let (mut rows, partial) = member
        .app
        .scoped_rooms()
        .contact_visible_presence(&[owner.account_id()])
        .expect("read contact presence");
    assert!(!partial, "left Spaces do not count toward the 32");
    let row = rows.remove(0);
    assert!(row.visibility_known, "the live Space is read");
    assert_eq!(row.last_seen_ms, Some(at));
}

/// A signed foreign state received during the cold answer window is retained,
/// not forwarded. A later warm neighbour must learn it without a renewal or
/// full snapshot request. This sparse topology has no source-to-late edge.
#[tokio::test(start_paused = true)]
async fn a_warm_new_neighbour_fetches_verified_foreign_presence_before_renewal() {
    let relay = TestAccount::create("presence-catchup-relay").await;
    let source = TestAccount::create("presence-catchup-source").await;
    let late = TestAccount::create("presence-catchup-late").await;
    let room_id = space_with_members(&relay, &[&source, &late], 1_000);
    let network = MemoryNetwork::new();
    let mut first = ManualPeer::connect(&network, &source, &relay, room_id, (31, 32)).await;
    first.start(presence_request(room_id)).await;
    assert!(
        first
            .next_frame(LIVE_BOUND, |frame| matches!(
                frame,
                RoomScopedFrameKind::PresenceRequest { .. }
            )
            .then_some(()))
            .await
            .is_some()
    );
    let original = signed_state(&source, room_id, 1, PresenceFlags::NONE, presence_now_ms());
    first
        .write(presence_states(room_id, vec![original.clone()]))
        .await;
    assert!(
        eventually(LIVE_BOUND, || shows_online(
            &relay,
            room_id,
            source.account_id()
        ))
        .await
    );
    let started = tokio::time::Instant::now();
    let mut neighbour = ManualPeer::connect(&network, &late, &relay, room_id, (33, 34)).await;
    let own = signed_state(&late, room_id, 1, PresenceFlags::NONE, presence_now_ms());
    neighbour.start(presence_states(room_id, vec![own])).await;
    let id = hub_core::presence_state::derive_presence_gossip_id(&original).unwrap();
    let round = neighbour
        .next_frame(LIVE_BOUND, |frame| match frame {
            RoomScopedFrameKind::PresenceIHave { announcements, .. } => announcements
                .as_slice()
                .iter()
                .find(|entry| entry.operation_id == id)
                .map(|entry| entry.round),
            _ => None,
        })
        .await
        .expect("warm neighbour receives the foreign-state id before renewal");
    neighbour
        .write(RoomScopedFrameKind::PresenceGraft {
            topic: space_topic(room_id),
            state_id: Some(id),
            round,
        })
        .await;
    let fetched = neighbour
        .next_frame(LIVE_BOUND, |frame| match frame {
            RoomScopedFrameKind::PresencePush { entries, .. } => entries
                .as_slice()
                .iter()
                .find(|entry| entry.state.unsigned.account_id == source.account_id())
                .map(|entry| entry.state.clone()),
            _ => None,
        })
        .await
        .expect("the relay answers with the original signed foreign state");
    assert_eq!(fetched, original);
    hub_crypto::verify_presence_state_signature(source.device.signing_key().public_key(), &fetched)
        .expect("the forwarded original verifies under the actual active source device key");
    assert!(started.elapsed() < Duration::from_secs(10));
    assert_eq!(
        fetched.unsigned.sequence, 1,
        "no renewal can satisfy catch-up"
    );
    neighbour.stop().await;
    first.stop().await;
}
