//! In-process tests for ADR 0055 plan slices M11c and M11d: live fan-out by
//! gossip ([`super::gossip`]) over `hub_net::scoped_link::MemoryNetwork`
//! with a paused clock, and for plan slice M11e, anti-entropy by heads
//! digest (`super::sync`'s step 5) and the room's digest cache; the digest
//! tests count what every session writes with `sync::take_written_frames`.
//! Plan slice P1's tests check the pull path beside gossip: what it leaves
//! to a graft, what a nudge's pull nudges, what a pull response hands
//! admission, and how far a `WantOps` answer walks back.
//! Most tests drive one member's side of a session by hand ([`ManualPeer`]):
//! a real S11a handshake with the owner, whose own session runs the real
//! sync loop, then frames written straight onto the sync stream and every
//! frame the owner sends read back, so a test sees exactly what the owner's
//! gossip driver answers. The congestion and digest-cache tests register
//! stand-in sessions with the owner's driver directly, over writer queues
//! they drain themselves, and the push-deadline test drives a real writer
//! task over a pipe of its own. The twenty-member and partition tests run full
//! session runtimes instead, bar the idle-digest test, whose members each
//! hold one session with the owner and nothing else, so no session rotation
//! adds a heads round to what it counts. Test round 1's N2 tests hold the
//! owner's writer on one answer to a hand-driven member that reads nothing
//! through a bounded stream window ([`StalledPeer`]), so what the owner
//! queues after it waits until the member reads again.
//!
//! `TestAccount`, `dial_pair`, `invite_and_join`, `join_space_with_members`,
//! `channel_lane`, `settle` and `test_now_ms` are trimmed copies of
//! `sync_tests.rs`'s and `session_runtime_tests.rs`'s own helpers, per those
//! modules' convention of copying rather than sharing across sibling test
//! modules. The runtime tests author against [`test_now_ms`], since a
//! runtime's inbound admission stamps real wall time on every dial; the
//! hand-driven tests pass their own clock to the handshake instead.

use std::{
    collections::{BTreeMap, BTreeSet},
    sync::Arc,
    time::Duration,
};

use hub_core::{
    bounded::BoundedBytes,
    channel_object::derive_channel_object_commitment_digest,
    channel_publication::decode_scoped_channel_publication,
    codec::{decode_canonical_body, encode_canonical_body},
    ids::{AccountId, RoomChannelId, RoomId, RoomOperationId, RoomScopeId},
    message::MessageType,
    room_operation::RoomOperationKind,
    room_scope::{RoomScopeIdBody, derive_room_scope_id},
    room_scoped_control::{RoomChannelAccessGrantee, RoomChannelAccessMode},
    room_scoped_operation::SignedRoomScopedOperation,
    room_scoped_session::{
        OpsPushExt, ROOM_SCOPED_SESSION_ALPN, RoomScopedCloseCode, RoomScopedFrame,
        RoomScopedFrameKind, RoomScopedGossipAnnouncement, RoomScopedGossipAnnouncements,
        RoomScopedGossipPushEntries, RoomScopedGossipPushEntry, RoomScopedHeadsDigest,
        RoomScopedObjectBatch, RoomScopedObjectPush, RoomScopedOpsList, RoomScopedWantOpsList,
    },
    wire::{Ed25519Signature, WireVersion},
};
use hub_crypto::{DeviceKeyBundle, VaultPassword};
use hub_net::{
    EndpointMode, GenericFrameIoError, MemoryNetwork, ROOM_GOSSIP_GRAFT_TIMEOUT, ScopedDialer,
    ScopedLink, ScopedListener, ScopedRecvStream, ScopedSendStream, read_frame_generic,
    write_frame_generic,
};
use hub_store::{LocalIdentity, RoomScopedAdmissionObject};
use tokio::sync::mpsc;

use crate::{HubApp, InitialVaultProtector};

use super::{
    EstablishedScopedSession, ScopedMessageContent, ScopedMessagePageRequest,
    ScopedRoomSessionRuntime, authoring,
    gossip::{GOSSIP_ANNOUNCED_GRACE, SeenState, SessionGossip},
    governance, scoped_session_accept, scoped_session_initiate, sync,
};

/// Bound on waiting for what the live path delivers: well inside
/// `SCOPED_SYNC_ANTI_ENTROPY_INTERVAL`, so no heads round can be what
/// delivered it.
const LIVE_BOUND: Duration = Duration::from_secs(10);

/// Bound on what the runtime tests wait for, anti-entropy included, in
/// virtual time.
const WAIT_FOR_HARD_BOUND: Duration = Duration::from_secs(120);

/// Bound on a hand-driven member reading one frame: longer than any test
/// here runs.
const FRAME_BOUND: Duration = Duration::from_secs(600);

/// The round a hand-driven member grafts at.
const GRAFT_ROUND: u16 = 3;

/// One locally created account plus its data directory, closed over its own
/// `HubApp`, with an owned `Arc<DeviceKeyBundle>` moved out of its vault
/// session by binding one throwaway `LocalOnly` endpoint; see
/// `session_runtime_tests.rs`'s own `TestAccount`.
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

    /// How many times arrivals have handed `operation_id` to this account's
    /// admission.
    fn admissions_of(&self, operation_id: RoomOperationId) -> u64 {
        self.app.scoped_room_runtime.admissions_of(operation_id)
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

/// One Space and one channel `owner` creates and opens its own writer lane
/// in, every account of `members` invited, admitted and granted the channel
/// in `owner`'s store alone. Every pair holds the other's authority first:
/// each join imports the Space's history, which holds the earlier members'
/// acceptances.
fn join_space_with_members(
    owner: &TestAccount,
    members: &[&TestAccount],
    base_ms: u64,
) -> (RoomId, RoomChannelId) {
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
    let channel_id = owner
        .app
        .scoped_rooms()
        .create_channel(&owner.device, room_id, "general", base_ms + 10)
        .expect("create channel");
    owner
        .app
        .scoped_rooms()
        .ensure_writer_lane(&owner.device, room_id, channel_id, base_ms + 20)
        .expect("open owner's writer lane");

    let mut step_ms = base_ms + 100;
    for member in members {
        let accept_operation_id = invite_and_join(owner, member, room_id, step_ms);
        owner
            .app
            .scoped_rooms()
            .grant_channel_access(
                &owner.device,
                room_id,
                channel_id,
                RoomChannelAccessGrantee::Member {
                    account_id: member.account_id(),
                    membership_operation_id: accept_operation_id,
                },
                RoomChannelAccessMode::READ_WRITE,
                step_ms + 40,
            )
            .expect("grant member channel access");
        step_ms += 100;
    }
    (room_id, channel_id)
}

/// The membership incarnation `subject_account_id` writes under in
/// `channel_id`, by `account`'s own folded state.
fn channel_lane(
    account: &TestAccount,
    room_id: RoomId,
    channel_id: RoomChannelId,
    subject_account_id: AccountId,
) -> RoomOperationId {
    let state = governance::state(&account.app, room_id).expect("read the Space's governance");
    state
        .channel_lane_basis(channel_id, subject_account_id)
        .expect("account holds access to the channel")
}

/// `account`'s own writer lane in `channel_id`.
fn own_lane(account: &TestAccount, room_id: RoomId, channel_id: RoomChannelId) -> RoomScopeIdBody {
    let author = account.account_id();
    let membership = channel_lane(account, room_id, channel_id, author);
    authoring::writer_scope(room_id, channel_id, author, membership)
}

/// The id of `author`'s writer lane in `channel_id`, by `observer`'s state.
fn lane_id(
    observer: &TestAccount,
    room_id: RoomId,
    channel_id: RoomChannelId,
    author: AccountId,
) -> RoomScopeId {
    let membership = channel_lane(observer, room_id, channel_id, author);
    derive_room_scope_id(&authoring::writer_scope(
        room_id, channel_id, author, membership,
    ))
    .expect("derive a writer lane scope id")
}

/// The topic a channel's operations travel on: its authority scope's id.
fn channel_topic(room_id: RoomId, channel_id: RoomChannelId) -> RoomScopeId {
    derive_room_scope_id(&authoring::channel_scope(room_id, channel_id))
        .expect("derive the channel's topic")
}

/// Readies `member` to author in `channel_id` with no session: it imports
/// `owner`'s Space and channel history and `owner`'s writer lane, which
/// carries the channel's keys (ADR 0055 plan slice S46a), and opens its own
/// writer lane, and `owner` imports that lane's opening, so a message
/// `member` sends next is admissible at `owner` the moment it arrives.
/// Returns the opening's id.
fn open_member_lane(
    owner: &TestAccount,
    member: &TestAccount,
    room_id: RoomId,
    channel_id: RoomChannelId,
    now_ms: u64,
) -> RoomOperationId {
    for scope in [
        authoring::space_scope(room_id),
        authoring::channel_scope(room_id, channel_id),
        own_lane(owner, room_id, channel_id),
    ] {
        let history = authoring::fetch_scope_operations(owner.app.store(), scope)
            .expect("read the owner's history");
        let report = member
            .app
            .scoped_rooms()
            .import_operations(room_id, history, Vec::new())
            .expect("the member imports the owner's history");
        assert!(report.rejected.is_empty(), "import rejected: {report:?}");
    }
    member
        .app
        .scoped_rooms()
        .ensure_writer_lane(&member.device, room_id, channel_id, now_ms)
        .expect("the member opens its writer lane");
    let lane = own_lane(member, room_id, channel_id);
    let opening = authoring::fetch_scope_operations(member.app.store(), lane)
        .expect("read the member's writer lane");
    let opened = opening
        .first()
        .expect("the lane holds its opening")
        .unsigned
        .operation_id;
    let report = owner
        .app
        .scoped_rooms()
        .import_operations(room_id, opening, Vec::new())
        .expect("the owner imports the member's lane opening");
    assert_eq!(report.admitted, vec![opened], "{report:?}");
    opened
}

/// `account` sends `text` in `channel_id`; returns the resulting operation
/// with its channel object, as a push carries them.
fn authored(
    account: &TestAccount,
    room_id: RoomId,
    channel_id: RoomChannelId,
    text: &str,
    now_ms: u64,
) -> (SignedRoomScopedOperation, Vec<RoomScopedObjectPush>) {
    let sent = account
        .app
        .scoped_rooms()
        .send_text(&account.device, room_id, channel_id, text, now_ms)
        .expect("send text");
    let lane = own_lane(account, room_id, channel_id);
    let operation = authoring::find_scope_operation(account.app.store(), lane, sent.operation_id)
        .expect("read the writer lane")
        .expect("the lane holds the message");
    let objects = channel_object(account, &operation).into_iter().collect();
    (operation, objects)
}

/// `operation`'s channel object in `account`'s store, as a push carries it.
fn channel_object(
    account: &TestAccount,
    operation: &SignedRoomScopedOperation,
) -> Option<RoomScopedObjectPush> {
    if operation.unsigned.id_body.operation_kind != RoomOperationKind::MESSAGE {
        return None;
    }
    let publication = decode_scoped_channel_publication(operation).expect("decode publication");
    let object_id =
        derive_channel_object_commitment_digest(&publication.commitment).expect("object id");
    let object = account
        .app
        .store()
        .room_scoped_object(object_id)
        .expect("read object")?;
    Some(RoomScopedObjectPush {
        commitment: object.commitment,
        ciphertext: BoundedBytes::new(object.ciphertext).expect("bound ciphertext"),
    })
}

/// `account` sends `text` in `channel_id` at the wall clock's now; returns
/// the operation's id.
fn send(
    account: &TestAccount,
    room_id: RoomId,
    channel_id: RoomChannelId,
    text: &str,
) -> RoomOperationId {
    account
        .app
        .scoped_rooms()
        .send_text(&account.device, room_id, channel_id, text, test_now_ms())
        .expect("send text")
        .operation_id
}

/// Whether `account` holds `operation_id` in `scope_id`.
fn holds(account: &TestAccount, scope_id: RoomScopeId, operation_id: RoomOperationId) -> bool {
    account
        .app
        .store()
        .room_scoped_durable_operation(scope_id, operation_id)
        .ok()
        .flatten()
        .is_some()
}

/// Waits until `account` holds `operation_id` in `scope_id`, checking every
/// 10 ms of virtual time -- a cheap point read -- for at most `within`, and
/// fails at once should any of `sessions` end first. `false` when the bound
/// passes first.
async fn arrives(
    account: &TestAccount,
    scope_id: RoomScopeId,
    operation_id: RoomOperationId,
    within: Duration,
    sessions: &[&sync::ScopedSyncHandle],
) -> bool {
    let deadline = tokio::time::Instant::now() + within;
    loop {
        if holds(account, scope_id, operation_id) {
            return true;
        }
        assert!(
            sessions.iter().all(|session| !session.is_finished()),
            "a session ended before {operation_id:?} arrived"
        );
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

/// These two gossip-specific cases must not mistake new opening refresh
/// repairs for nudge fan-out. Startup still completes over the actual link;
/// only later refresh emission is paused, never ACK validation.
async fn isolate_completed_opening_refresh(
    left_session: &sync::ScopedSyncHandle,
    right_session: &sync::ScopedSyncHandle,
) {
    let deadline = tokio::time::Instant::now() + LIVE_BOUND;
    loop {
        if left_session.exchange_status() == sync::OpeningStatus::Complete
            && right_session.exchange_status() == sync::OpeningStatus::Complete
        {
            let left_round = left_session
                .pause_opening_refresh_emission_for_test()
                .expect("actual left opening round");
            let right_round = right_session
                .pause_opening_refresh_emission_for_test()
                .expect("actual right opening round");
            eprintln!(
                "gossip isolation: completed opening rounds {left_round:?}/{right_round:?}; subsequent refresh emission paused"
            );
            return;
        }
        assert!(
            !left_session.is_finished() && !right_session.is_finished(),
            "opening sessions stay live"
        );
        assert!(
            tokio::time::Instant::now() < deadline,
            "actual bidirectional opening did not complete within LIVE_BOUND; left: {}; right: {}",
            left_session.opening_debug_for_test(),
            right_session.opening_debug_for_test(),
        );
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

fn test_now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .ok()
        .and_then(|duration| u64::try_from(duration.as_millis()).ok())
        .expect("system clock is available and in range")
}

/// A push of `operation` alone on `topic`, at round 0, with `objects`.
fn push(
    topic: RoomScopeId,
    operation: SignedRoomScopedOperation,
    objects: Vec<RoomScopedObjectPush>,
) -> RoomScopedFrameKind {
    let entry = RoomScopedGossipPushEntry {
        round: 0,
        operation,
    };
    RoomScopedFrameKind::GossipPush {
        topic,
        entries: RoomScopedGossipPushEntries::new(vec![entry]).expect("one push entry"),
        objects: RoomScopedObjectBatch::new(objects).expect("bounded objects"),
    }
}

/// An announcement of `operation_id` alone on `topic`, at round 1.
fn ihave(topic: RoomScopeId, operation_id: RoomOperationId) -> RoomScopedFrameKind {
    let announcement = RoomScopedGossipAnnouncement {
        operation_id,
        round: 1,
    };
    RoomScopedFrameKind::GossipIHave {
        topic,
        announcements: RoomScopedGossipAnnouncements::new(vec![announcement])
            .expect("one announcement"),
    }
}

/// A graft on `topic` at [`GRAFT_ROUND`], naming `operation_id` if any.
fn graft(topic: RoomScopeId, operation_id: Option<RoomOperationId>) -> RoomScopedFrameKind {
    RoomScopedFrameKind::GossipGraft {
        topic,
        operation_id,
        round: GRAFT_ROUND,
    }
}

/// The round `kind` pushes `operation_id` at, if it is a push of it.
fn pushed_round(kind: &RoomScopedFrameKind, operation_id: RoomOperationId) -> Option<u16> {
    let RoomScopedFrameKind::GossipPush { entries, .. } = kind else {
        return None;
    };
    entries
        .as_slice()
        .iter()
        .find(|entry| entry.operation.unsigned.operation_id == operation_id)
        .map(|entry| entry.round)
}

/// The operation a graft names, if `kind` is one naming any.
fn grafted_operation(kind: &RoomScopedFrameKind) -> Option<RoomOperationId> {
    match kind {
        RoomScopedFrameKind::GossipGraft { operation_id, .. } => *operation_id,
        _ => None,
    }
}

/// Completes a real handshake between `member`, dialing, and `owner` over a
/// fresh link pair, and starts `owner`'s sync loop -- which only accepts the
/// sync stream, so it runs once `member` opens and writes to it. Returns
/// `member`'s link and established session, and `owner`'s session handle.
async fn handshake_with_owner(
    network: &MemoryNetwork,
    member: &TestAccount,
    owner: &TestAccount,
    room_id: RoomId,
    _seeds: (u8, u8),
) -> (
    Arc<dyn ScopedLink>,
    EstablishedScopedSession,
    sync::ScopedSyncHandle,
) {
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
    (
        member_link,
        initiated.expect("the member initiates"),
        owner_session,
    )
}

/// A real session between `member` and `owner`, each side running its own
/// sync loop; returns `member`'s handle, then `owner`'s.
async fn session_with_owner(
    network: &MemoryNetwork,
    member: &TestAccount,
    owner: &TestAccount,
    room_id: RoomId,
    seeds: (u8, u8),
) -> (sync::ScopedSyncHandle, sync::ScopedSyncHandle) {
    let (link, session, owner_session) =
        handshake_with_owner(network, member, owner, room_id, seeds).await;
    let member_session = sync::spawn_scoped_sync(
        Arc::clone(&member.app),
        link,
        session,
        Arc::clone(&member.device),
    );
    (member_session, owner_session)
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
        let (link, _session, owner_session) =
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

    async fn stop(self) {
        let _ = self.owner_session.stop().await;
    }
}

/// Polls every runtime's live peers for `room_id` until every account of
/// `accounts` is reachable from `accounts[0]`, the owner, over the live
/// session graph they describe, bounded by [`WAIT_FOR_HARD_BOUND`] of
/// virtual time. `runtimes` is index-aligned with `accounts`. Unlike
/// `session_runtime_tests.rs`'s own settle, it asserts no fan-out bound:
/// that module owns decision 24's bounds.
async fn settle_session_graph(
    runtimes: &[ScopedRoomSessionRuntime],
    accounts: &[AccountId],
    room_id: RoomId,
) {
    let deadline = tokio::time::Instant::now() + WAIT_FOR_HARD_BOUND;
    loop {
        let mut adjacency: BTreeMap<AccountId, BTreeSet<AccountId>> = BTreeMap::new();
        for (runtime, &account) in runtimes.iter().zip(accounts) {
            for peer in runtime.connected_peers(room_id).await {
                adjacency.entry(account).or_default().insert(peer);
                adjacency.entry(peer).or_default().insert(account);
            }
        }
        let mut reached = BTreeSet::from([accounts[0]]);
        let mut frontier = vec![accounts[0]];
        while let Some(current) = frontier.pop() {
            for &peer in adjacency.get(&current).into_iter().flatten() {
                if reached.insert(peer) {
                    frontier.push(peer);
                }
            }
        }
        if accounts.iter().all(|account| reached.contains(account)) {
            return;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "the live session graph reached only {} of {} accounts within \
             {WAIT_FOR_HARD_BOUND:?}",
            reached.len(),
            accounts.len()
        );
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

/// Waits until every account of `members` holds `operation_id` in
/// `scope_id`, bounded by [`WAIT_FOR_HARD_BOUND`] of virtual time.
async fn all_hold(members: &[TestAccount], scope_id: RoomScopeId, operation_id: RoomOperationId) {
    let deadline = tokio::time::Instant::now() + WAIT_FOR_HARD_BOUND;
    loop {
        let missing: Vec<usize> = members
            .iter()
            .enumerate()
            .filter(|(_, member)| !holds(member, scope_id, operation_id))
            .map(|(index, _)| index)
            .collect();
        if missing.is_empty() {
            return;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "members {missing:?} never received {operation_id:?} within {WAIT_FOR_HARD_BOUND:?}"
        );
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

/// An owner and `members` members of one Space and one channel, all created
/// under `label` and joined through [`join_space_with_members`] at the wall
/// clock's now, as the runtimes' inbound admission requires.
async fn space_of(
    label: &str,
    members: usize,
) -> (TestAccount, Vec<TestAccount>, RoomId, RoomChannelId) {
    let owner = TestAccount::create(&format!("{label}-owner")).await;
    let mut accounts = Vec::with_capacity(members);
    for index in 0..members {
        accounts.push(TestAccount::create(&format!("{label}-member-{index}")).await);
    }
    let member_refs: Vec<&TestAccount> = accounts.iter().collect();
    let (room_id, channel_id) = join_space_with_members(&owner, &member_refs, test_now_ms());
    (owner, accounts, room_id, channel_id)
}

/// `account`'s own session runtime over `network`, under owner decision
/// 24's default fan-out.
fn spawn_runtime(network: &MemoryNetwork, account: &TestAccount) -> ScopedRoomSessionRuntime {
    ScopedRoomSessionRuntime::spawn(
        Arc::clone(&account.app),
        account.identity,
        Arc::clone(&account.device),
        network.dialer(account.endpoint_id()) as Arc<dyn ScopedDialer>,
        network.listen(account.endpoint_id(), ROOM_SCOPED_SESSION_ALPN) as Arc<dyn ScopedListener>,
    )
}

/// Stands in for a session's writer task over a queue from
/// `sync::WriterQueue::new_for_test`: writes every frame `queue` holds so
/// far, and returns what they were.
fn write_queued(
    queue: &sync::WriterQueue,
    frames: &mut mpsc::UnboundedReceiver<sync::QueuedFrame>,
) -> Vec<RoomScopedFrameKind> {
    let mut written = Vec::new();
    while let Ok(queued) = frames.try_recv() {
        written.push(queue.written_for_test(queued).kind);
    }
    written
}

/// Whether `kind` pushes or announces `operation_id`.
fn carries(kind: &RoomScopedFrameKind, operation_id: RoomOperationId) -> bool {
    match kind {
        RoomScopedFrameKind::GossipPush { entries, .. } => entries
            .as_slice()
            .iter()
            .any(|entry| entry.operation.unsigned.operation_id == operation_id),
        RoomScopedFrameKind::GossipIHave { announcements, .. } => announcements
            .as_slice()
            .iter()
            .any(|announcement| announcement.operation_id == operation_id),
        _ => false,
    }
}

/// ADR 0055 plan slice M11c: nothing is forwarded before it is verified. A
/// member pushes the owner a message whose signature was tampered with,
/// then a valid one; the owner rejects the first, and only the second
/// reaches a third member over its own session with the owner.
#[tokio::test(start_paused = true)]
async fn gossip_push_with_a_bad_signature_never_reaches_a_third_session() {
    let owner = TestAccount::create("m11c-forged-owner").await;
    let member = TestAccount::create("m11c-forged-member").await;
    let third = TestAccount::create("m11c-forged-third").await;
    let (room_id, channel_id) = join_space_with_members(&owner, &[&member, &third], 1_000);
    let opened = open_member_lane(&owner, &member, room_id, channel_id, 2_500);
    let (valid, valid_objects) = authored(&member, room_id, channel_id, "valid", 2_600);
    let (mut forged, forged_objects) = authored(&member, room_id, channel_id, "forged", 2_700);
    let mut signature = *forged.device_signature.as_bytes();
    signature[0] ^= 0xFF;
    forged.device_signature = Ed25519Signature::from_bytes(signature);
    let forged_id = forged.unsigned.operation_id;
    let member_lane = lane_id(&owner, room_id, channel_id, member.account_id());

    let network = MemoryNetwork::new();
    let (third_session, owner_session) =
        session_with_owner(&network, &third, &owner, room_id, (10, 11)).await;
    // The third member reads the channel, and holds the member's lane, before
    // anything is pushed to it.
    let sessions = [&third_session, &owner_session];
    assert!(
        arrives(&third, member_lane, opened, LIVE_BOUND, &sessions).await,
        "the third member never caught up on the member's writer lane"
    );
    settle().await;

    let mut peer = ManualPeer::connect(&network, &member, &owner, room_id, (12, 13)).await;
    let topic = channel_topic(room_id, channel_id);
    peer.write(push(topic, forged, forged_objects)).await;
    peer.write(push(topic, valid.clone(), valid_objects)).await;

    let valid_id = valid.unsigned.operation_id;
    let sessions = [&third_session, &owner_session, &peer.owner_session];
    assert!(
        arrives(&third, member_lane, valid_id, LIVE_BOUND, &sessions).await,
        "the valid push never reached the third member"
    );
    assert_eq!(
        owner
            .app
            .scoped_room_runtime
            .gossip_seen(room_id, forged_id),
        Some(SeenState::Rejected),
        "the owner rejects the tampered push"
    );
    assert_eq!(
        third
            .app
            .scoped_room_runtime
            .gossip_seen(room_id, forged_id),
        None,
        "the tampered push never reaches the third member's session"
    );
    assert!(!holds(&third, member_lane, forged_id));

    peer.stop().await;
    let _ = third_session.stop().await;
    let _ = owner_session.stop().await;
}

/// ADR 0055 plan slice M11c: a second copy of a pushed operation this device
/// already admitted never reaches admission, and prunes its sender from the
/// topic's tree.
#[tokio::test(start_paused = true)]
async fn duplicate_gossip_push_is_admitted_once_and_prunes_its_sender() {
    let owner = TestAccount::create("m11c-duplicate-owner").await;
    let member = TestAccount::create("m11c-duplicate-member").await;
    let (room_id, channel_id) = join_space_with_members(&owner, &[&member], 1_000);
    open_member_lane(&owner, &member, room_id, channel_id, 2_500);
    let (message, objects) = authored(&member, room_id, channel_id, "twice", 2_600);
    let member_lane = lane_id(&owner, room_id, channel_id, member.account_id());

    let network = MemoryNetwork::new();
    let mut peer = ManualPeer::connect(&network, &member, &owner, room_id, (20, 21)).await;
    let topic = channel_topic(room_id, channel_id);
    let message_id = message.unsigned.operation_id;
    peer.write(push(topic, message.clone(), objects.clone()))
        .await;
    peer.write(push(topic, message, objects)).await;

    let pruned = peer
        .next_frame(LIVE_BOUND, |kind| match kind {
            RoomScopedFrameKind::GossipPrune { topic } => Some(*topic),
            _ => None,
        })
        .await;
    assert_eq!(
        pruned,
        Some(topic),
        "the owner prunes the member for its duplicate push"
    );
    assert!(holds(&owner, member_lane, message_id));
    assert_eq!(
        owner.admissions_of(message_id),
        1,
        "the duplicate push never reaches admission"
    );

    peer.stop().await;
}

/// ADR 0055 plan slice M11c: an announcement of an operation this device
/// already holds never reaches the fan-out core, so it is never grafted,
/// while one of an operation it lacks is grafted from its announcer. The
/// held operation was authored before the owner's driver started, so the
/// store, not the driver's duplicate table, is what knows it.
#[tokio::test(start_paused = true)]
async fn gossip_ihave_for_a_held_operation_causes_no_graft() {
    let owner = TestAccount::create("m11c-ihave-owner").await;
    let member = TestAccount::create("m11c-ihave-member").await;
    let (room_id, channel_id) = join_space_with_members(&owner, &[&member], 1_000);
    let held = owner
        .app
        .scoped_rooms()
        .send_text(&owner.device, room_id, channel_id, "held", 1_500)
        .expect("the owner sends text")
        .operation_id;
    open_member_lane(&owner, &member, room_id, channel_id, 2_500);
    let (lacking, _) = authored(&member, room_id, channel_id, "lacking", 2_600);
    let lacking = lacking.unsigned.operation_id;

    let network = MemoryNetwork::new();
    let mut peer = ManualPeer::connect(&network, &member, &owner, room_id, (30, 31)).await;
    let topic = channel_topic(room_id, channel_id);
    peer.write(ihave(topic, held)).await;
    peer.write(ihave(topic, lacking)).await;

    // A graft of the held operation would be due first: it was announced
    // first.
    let grafted = peer.next_frame(LIVE_BOUND, grafted_operation).await;
    assert_eq!(
        grafted,
        Some(lacking),
        "the first graft asks for the lacking operation"
    );
    let late = peer
        .next_frame(Duration::from_secs(2), grafted_operation)
        .await;
    assert_eq!(late, None, "nothing ever grafts the held operation");

    peer.stop().await;
}

/// SYNC-ROBUST (PB-D): a neighbour the tree holds eager that announces an
/// operation instead of pushing it -- a leaf, or congested toward this
/// device -- is grafted at once, not after the core's graft timeout. The
/// member's session is new, so the owner holds it eager; it announces a
/// message the owner lacks, then answers the graft with the push, and the
/// owner holds the message well before the graft timeout would have passed.
#[tokio::test(start_paused = true)]
async fn an_eager_neighbour_that_only_announces_is_grafted_at_once() {
    let owner = TestAccount::create("pb-d-eager-owner").await;
    let member = TestAccount::create("pb-d-eager-member").await;
    let (room_id, channel_id) = join_space_with_members(&owner, &[&member], 1_000);
    open_member_lane(&owner, &member, room_id, channel_id, 2_500);
    let (message, objects) = authored(&member, room_id, channel_id, "announced only", 2_600);
    let message_id = message.unsigned.operation_id;
    let member_lane = lane_id(&owner, room_id, channel_id, member.account_id());

    let network = MemoryNetwork::new();
    let mut peer = ManualPeer::connect(&network, &member, &owner, room_id, (140, 141)).await;
    let topic = channel_topic(room_id, channel_id);
    let started = tokio::time::Instant::now();
    peer.write(ihave(topic, message_id)).await;
    let grafted = peer
        .next_frame(ROOM_GOSSIP_GRAFT_TIMEOUT / 2, grafted_operation)
        .await;
    assert_eq!(
        grafted,
        Some(message_id),
        "the owner grafts its eager neighbour at once"
    );
    peer.write(push(topic, message, objects)).await;
    let sessions = [&peer.owner_session];
    assert!(
        arrives(
            &owner,
            member_lane,
            message_id,
            ROOM_GOSSIP_GRAFT_TIMEOUT,
            &sessions
        )
        .await,
        "the grafted message never arrived"
    );
    assert!(
        started.elapsed() < ROOM_GOSSIP_GRAFT_TIMEOUT,
        "the owner held the message only after {:?}",
        started.elapsed()
    );

    peer.stop().await;
}

/// SYNC-ROBUST (PB-D): an announced operation that no graft brings -- the
/// announcer's answer refused toward a congested device, say, and no later
/// operation of its chain showing a gap -- goes to repair once the
/// announcement's grace has passed, and arrives within the grace and one
/// repair round, never at the next digest round. The member announces a
/// message the owner lacks and leaves the owner's graft unanswered; the
/// owner then asks for it by `WantOps`, and holds it once answered. R2: the
/// member is the only neighbour reading the topic, so its one announcement
/// is enough.
#[tokio::test(start_paused = true)]
async fn an_announced_operation_no_graft_brings_is_repaired_after_the_grace() {
    let owner = TestAccount::create("pb-d-unanswered-owner").await;
    let member = TestAccount::create("pb-d-unanswered-member").await;
    let (room_id, channel_id) = join_space_with_members(&owner, &[&member], 1_000);
    open_member_lane(&owner, &member, room_id, channel_id, 2_500);
    let (message, objects) = authored(&member, room_id, channel_id, "never pushed", 2_600);
    let message_id = message.unsigned.operation_id;
    let member_lane = lane_id(&owner, room_id, channel_id, member.account_id());

    let network = MemoryNetwork::new();
    let mut peer = ManualPeer::connect(&network, &member, &owner, room_id, (150, 151)).await;
    let topic = channel_topic(room_id, channel_id);
    let started = tokio::time::Instant::now();
    peer.write(ihave(topic, message_id)).await;
    let bound = GOSSIP_ANNOUNCED_GRACE + Duration::from_secs(1);
    peer.next_frame(bound, |kind| wants(kind, message_id).then_some(()))
        .await
        .expect("the owner never asked for the announced message within {bound:?}");
    peer.write(ops_push(vec![message], objects)).await;
    let sessions = [&peer.owner_session];
    assert!(
        arrives(
            &owner,
            member_lane,
            message_id,
            Duration::from_secs(1),
            &sessions
        )
        .await,
        "the repaired message never arrived"
    );
    assert!(
        started.elapsed() < bound + Duration::from_secs(1),
        "the owner held the message only after {:?}",
        started.elapsed()
    );

    peer.stop().await;
}

/// ADR 0055 plan slice M11c: a graft for an operation the fan-out core no
/// longer caches -- pushed to the member when the owner authored it, then
/// kept past the core's 30 s message cache -- is answered from the store.
#[tokio::test(start_paused = true)]
async fn stale_gossip_graft_is_served_from_the_store() {
    let owner = TestAccount::create("m11c-graft-owner").await;
    let member = TestAccount::create("m11c-graft-member").await;
    let (room_id, channel_id) = join_space_with_members(&owner, &[&member], 1_000);

    let network = MemoryNetwork::new();
    let mut peer = ManualPeer::connect(&network, &member, &owner, room_id, (40, 41)).await;
    let topic = channel_topic(room_id, channel_id);
    // A graft naming nothing only asks for eager pushes; it also starts the
    // owner's session, which registers the member with the room's driver
    // before its first heads round.
    peer.write(graft(topic, None)).await;
    let started = peer
        .next_frame(LIVE_BOUND, |kind| {
            matches!(kind, RoomScopedFrameKind::Heads { .. }).then_some(())
        })
        .await;
    assert!(started.is_some(), "the owner's session never started");
    settle().await;

    let sent = send(&owner, room_id, channel_id, "cached, then stale");
    let pushed = peer
        .next_frame(LIVE_BOUND, |kind| pushed_round(kind, sent))
        .await;
    assert_eq!(
        pushed,
        Some(0),
        "the owner pushes what it authors to its eager neighbour"
    );

    // Past the core's 30 s message cache, which it evicts every second.
    tokio::time::sleep(Duration::from_secs(31)).await;
    peer.write(graft(topic, Some(sent))).await;
    let served = peer
        .next_frame(LIVE_BOUND, |kind| pushed_round(kind, sent))
        .await;
    assert_eq!(
        served,
        Some(GRAFT_ROUND),
        "the stale graft is answered from the store, at the graft's round"
    );

    peer.stop().await;
}

/// ADR 0055 plan slice M11c: a pushed operation that waits in the pending
/// buffer is forwarded once the operation it depends on arrives and both
/// are admitted, with the sender and round remembered from its own push.
#[tokio::test(start_paused = true)]
async fn pending_gossip_push_is_forwarded_once_its_dependency_is_admitted() {
    let owner = TestAccount::create("m11c-pending-owner").await;
    let member = TestAccount::create("m11c-pending-member").await;
    let third = TestAccount::create("m11c-pending-third").await;
    let (room_id, channel_id) = join_space_with_members(&owner, &[&member, &third], 1_000);
    let opened = open_member_lane(&owner, &member, room_id, channel_id, 2_500);
    let (first, first_objects) = authored(&member, room_id, channel_id, "first", 2_600);
    let (second, second_objects) = authored(&member, room_id, channel_id, "second", 2_700);
    let first_id = first.unsigned.operation_id;
    let second_id = second.unsigned.operation_id;
    let member_lane = lane_id(&owner, room_id, channel_id, member.account_id());

    let network = MemoryNetwork::new();
    let (third_session, owner_session) =
        session_with_owner(&network, &third, &owner, room_id, (50, 51)).await;
    let sessions = [&third_session, &owner_session];
    assert!(
        arrives(&third, member_lane, opened, LIVE_BOUND, &sessions).await,
        "the third member never caught up on the member's writer lane"
    );
    settle().await;

    let mut peer = ManualPeer::connect(&network, &member, &owner, room_id, (52, 53)).await;
    let topic = channel_topic(room_id, channel_id);
    peer.write(push(topic, second, second_objects)).await;
    // `second` waits on `first`, which the owner asks the member for as the
    // range of the member's chain from the owner's tip there, `opened`
    // (SR-A1, `super::repair`): the answer runs from the tip, skipping it
    // once the member showed or sent it, up to `first`.
    let wanted = peer
        .next_frame(LIVE_BOUND, |kind| match kind {
            RoomScopedFrameKind::WantOps { operation_ids } => {
                Some(operation_ids.as_slice().to_vec())
            }
            _ => None,
        })
        .await;
    let mut range = vec![opened, first_id];
    range.sort_unstable();
    assert_eq!(wanted, Some(range));
    assert_eq!(
        owner
            .app
            .scoped_room_runtime
            .gossip_seen(room_id, second_id),
        Some(SeenState::Pending)
    );
    peer.write(push(topic, first, first_objects)).await;

    let sessions = [&third_session, &owner_session, &peer.owner_session];
    assert!(
        arrives(&third, member_lane, second_id, LIVE_BOUND, &sessions).await,
        "the released push never reached the third member"
    );

    peer.stop().await;
    let _ = third_session.stop().await;
    let _ = owner_session.stop().await;
}

/// SPC-02: the first completed opening exchange of a room is noted once since the process
/// started, and publishes the Space's channel scope exactly once, so a channel read refused
/// while the device was catching up reads again. A second exchange of the same room adds
/// nothing.
#[tokio::test(start_paused = true)]
async fn the_first_completed_opening_notes_the_room_and_invalidates_its_channels_once() {
    let owner = TestAccount::create("spc02-opening-owner").await;
    let member = TestAccount::create("spc02-opening-member").await;
    let (room_id, _channel_id) = join_space_with_members(&owner, &[&member], 1_000);
    let mut invalidations = member.app.subscribe_state_invalidations();

    assert!(
        !member.app.scoped_room_runtime.room_exchanged(room_id),
        "no exchange completed before the first session"
    );
    let network = MemoryNetwork::new();
    let (first_member, first_owner) =
        session_with_owner(&network, &member, &owner, room_id, (60, 61)).await;
    await_room_exchanged(&member, room_id).await;
    let _ = first_member.stop().await;
    let _ = first_owner.stop().await;
    assert_eq!(
        channel_invalidations(&mut invalidations, room_id),
        1,
        "the first exchange publishes the room's channel scope once"
    );

    let (second_member, second_owner) =
        session_with_owner(&network, &member, &owner, room_id, (62, 63)).await;
    await_room_exchanged(&member, room_id).await;
    let _ = second_member.stop().await;
    let _ = second_owner.stop().await;
    assert_eq!(
        channel_invalidations(&mut invalidations, room_id),
        0,
        "a later exchange in the same room publishes nothing new"
    );
}

/// Waits until `account` notes a completed opening exchange of `room_id`, bounded by
/// [`WAIT_FOR_HARD_BOUND`] of virtual time.
async fn await_room_exchanged(account: &TestAccount, room_id: RoomId) {
    let deadline = tokio::time::Instant::now() + WAIT_FOR_HARD_BOUND;
    while !account.app.scoped_room_runtime.room_exchanged(room_id) {
        assert!(
            tokio::time::Instant::now() < deadline,
            "no opening exchange in {room_id:?} completed within {WAIT_FOR_HARD_BOUND:?}"
        );
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

/// How many pending invalidations are exactly `room_id`'s channel scope, draining the receiver.
/// An admission publishes that scope beside the Space's own, so only the opening's own event
/// (the one scope alone) counts.
fn channel_invalidations(
    invalidations: &mut tokio::sync::broadcast::Receiver<crate::StateInvalidation>,
    room_id: RoomId,
) -> usize {
    let mut count = 0;
    loop {
        match invalidations.try_recv() {
            Ok(event) => {
                let scopes = event.scopes.as_slice();
                count += usize::from(
                    scopes.len() == 1
                        && matches!(
                            scopes[0],
                            crate::StateInvalidationScope::SpaceChannels { room_id: named }
                                if named == room_id
                        ),
                );
            }
            Err(tokio::sync::broadcast::error::TryRecvError::Empty) => return count,
            Err(tokio::sync::broadcast::error::TryRecvError::Closed) => return count,
            Err(tokio::sync::broadcast::error::TryRecvError::Lagged(_)) => {}
        }
    }
}

/// ADR 0055 plan slice M11c: a Space of 20 members (the owner plus 19), each
/// on its own session runtime under owner decision 24's default fan-out,
/// delivers the owner's messages to every member at no more than 1.3
/// admissions per member per message -- under the flood gossip replaced, a
/// member admitted each about once per session it held. An admission is one
/// hand-off of a counted message to a member's admission, by any path, so
/// history a member may still be pulling does not count. A warm-up message
/// comes first, so every member has caught up on the channel's history and
/// the trees have formed from its broadcast; each counted message then
/// reaches every member before the next is sent.
#[tokio::test(start_paused = true)]
async fn twenty_member_space_gossips_within_the_admission_budget() {
    const MEMBERS: usize = 19;
    const MESSAGES: usize = 5;
    let (owner, members, room_id, channel_id) = space_of("m11c-twenty", MEMBERS).await;

    let network = MemoryNetwork::new();
    let runtimes: Vec<ScopedRoomSessionRuntime> = std::iter::once(&owner)
        .chain(&members)
        .map(|account| spawn_runtime(&network, account))
        .collect();
    let accounts: Vec<AccountId> = std::iter::once(&owner)
        .chain(&members)
        .map(TestAccount::account_id)
        .collect();
    settle_session_graph(&runtimes, &accounts, room_id).await;

    let owner_lane = lane_id(&owner, room_id, channel_id, owner.account_id());
    let warm_up = send(&owner, room_id, channel_id, "warm-up");
    all_hold(&members, owner_lane, warm_up).await;
    tokio::time::sleep(Duration::from_secs(1)).await;

    let mut sent = Vec::with_capacity(MESSAGES);
    for index in 0..MESSAGES {
        let operation_id = send(&owner, room_id, channel_id, &format!("gossip {index}"));
        all_hold(&members, owner_lane, operation_id).await;
        sent.push(operation_id);
    }
    // Late copies land before anything is counted.
    tokio::time::sleep(Duration::from_secs(1)).await;
    let per_member: Vec<u64> = members
        .iter()
        .map(|member| sent.iter().map(|id| member.admissions_of(*id)).sum())
        .collect();
    let total: u64 = per_member.iter().sum();
    let deliveries = u64::try_from(MEMBERS * MESSAGES).expect("a small count");
    assert!(
        total * 10 <= deliveries * 13,
        "{total} admissions for {deliveries} deliveries, more than 1.3 per member per message; \
         per member: {per_member:?}"
    );

    for runtime in runtimes {
        let _ = runtime.shutdown().await;
    }
}

/// ADR 0055 plan slice M11c, guarding the S46efg live-delivery regression:
/// in a steady Space -- twenty members, ten of them online, one sending ten
/// messages a second -- live messages travel by eager push alone. While
/// they flow no session asks for or sends an operation by anti-entropy
/// (`WantOps`, `OpsPush`), whose answers would race the pushes and prune
/// the trees, and each message reaches each online member about once.
#[tokio::test(start_paused = true)]
async fn steady_space_delivers_live_messages_by_eager_push_alone() {
    const MEMBERS: usize = 19;
    const ONLINE: usize = 9;
    const MESSAGES: usize = 20;
    let (owner, members, room_id, channel_id) = space_of("s46g-steady", MEMBERS).await;
    let online = &members[..ONLINE];

    let network = MemoryNetwork::new();
    let runtimes: Vec<ScopedRoomSessionRuntime> = std::iter::once(&owner)
        .chain(online)
        .map(|account| spawn_runtime(&network, account))
        .collect();
    let accounts: Vec<AccountId> = std::iter::once(&owner)
        .chain(online)
        .map(TestAccount::account_id)
        .collect();
    settle_session_graph(&runtimes, &accounts, room_id).await;
    // The opening exchange continues past connectivity: a session that has
    // not completed it catches up by pull, and those pulls would re-admit
    // the live messages as extra "deliveries". Measure only a settled room.
    for account in online {
        await_room_exchanged(account, room_id).await;
    }

    let owner_lane = lane_id(&owner, room_id, channel_id, owner.account_id());
    let warm_up = send(&owner, room_id, channel_id, "warm-up");
    all_hold(online, owner_lane, warm_up).await;
    tokio::time::sleep(Duration::from_secs(1)).await;

    let _ = sync::take_written_frames();
    let mut sent = Vec::with_capacity(MESSAGES);
    for index in 0..MESSAGES {
        sent.push(send(
            &owner,
            room_id,
            channel_id,
            &format!("steady {index}"),
        ));
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    for operation_id in &sent {
        all_hold(online, owner_lane, *operation_id).await;
    }
    let written = sync::take_written_frames();
    assert_eq!(
        (written.wants, written.ops_pushes, written.pulls),
        (0, 0, 0),
        "live messages travelled by anti-entropy: {written:?}"
    );

    // Late copies land before anything is counted.
    tokio::time::sleep(Duration::from_secs(1)).await;
    let total: u64 = online
        .iter()
        .map(|member| sent.iter().map(|id| member.admissions_of(*id)).sum::<u64>())
        .sum();
    let deliveries = u64::try_from(ONLINE * MESSAGES).expect("a small count");
    assert!(
        total * 10 <= deliveries * 11,
        "{total} admissions for {deliveries} deliveries, more than 1.1 per member per message"
    );

    for runtime in runtimes {
        let _ = runtime.shutdown().await;
    }
}

/// SYNC-ROBUST (PB-D): once the trees have formed, steady gossip pushes each
/// message to each member about once. Twelve members on their own runtimes;
/// three warm-up messages, whose duplicate copies prune the redundant eager
/// links; then twenty messages, two a second, counting every eager copy any
/// session writes. The bound: a converged tree delivers each message once
/// per member, and a message that still races down two eager links prunes
/// one of them for good. Twelve devices hold at most sixty sessions (five
/// dials each), so the window has at most 120 such races -- one per link
/// direction -- against 220 deliveries: at most about 1.55 copies per
/// delivery, under the target of 2 (G2 measured 4.8 with the old timers).
#[tokio::test(start_paused = true)]
async fn steady_gossip_pushes_each_message_about_once_per_member() {
    const MEMBERS: usize = 11;
    const WARM_UP: usize = 3;
    const MESSAGES: usize = 20;
    let (owner, members, room_id, channel_id) = space_of("pb-d-copies", MEMBERS).await;

    let network = MemoryNetwork::new();
    let runtimes: Vec<ScopedRoomSessionRuntime> = std::iter::once(&owner)
        .chain(&members)
        .map(|account| spawn_runtime(&network, account))
        .collect();
    let accounts: Vec<AccountId> = std::iter::once(&owner)
        .chain(&members)
        .map(TestAccount::account_id)
        .collect();
    settle_session_graph(&runtimes, &accounts, room_id).await;

    let owner_lane = lane_id(&owner, room_id, channel_id, owner.account_id());
    for index in 0..WARM_UP {
        let warm_up = send(&owner, room_id, channel_id, &format!("warm-up {index}"));
        all_hold(&members, owner_lane, warm_up).await;
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
    tokio::time::sleep(Duration::from_secs(1)).await;

    let _ = sync::take_written_frames();
    let mut sent = Vec::with_capacity(MESSAGES);
    for index in 0..MESSAGES {
        sent.push(send(
            &owner,
            room_id,
            channel_id,
            &format!("copies {index}"),
        ));
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
    for operation_id in &sent {
        all_hold(&members, owner_lane, *operation_id).await;
    }
    // Late copies land before anything is counted.
    tokio::time::sleep(Duration::from_secs(1)).await;
    let written = sync::take_written_frames();
    let deliveries = u64::try_from(MEMBERS * MESSAGES).expect("a small count");
    assert!(
        written.pushed_operations * 10 <= deliveries * 20,
        "{} eager copies for {deliveries} deliveries, more than 2 per delivery",
        written.pushed_operations
    );

    for runtime in runtimes {
        let _ = runtime.shutdown().await;
    }
}

/// `owner` sends `count` messages in `channel_id`, half a second of virtual
/// time apart, each named after `label`; every id is added to `sent`.
async fn send_stream(
    owner: &TestAccount,
    room_id: RoomId,
    channel_id: RoomChannelId,
    label: &str,
    count: usize,
    sent: &mut Vec<RoomOperationId>,
) {
    for index in 0..count {
        sent.push(send(
            owner,
            room_id,
            channel_id,
            &format!("{label} {index}"),
        ));
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
}

/// ADR 0055 plan slice M11d: an operation this device pulled never enters a
/// tree, so the device nudges the room's other sessions with the heads of
/// the scope it grew, and they pull it in turn, well inside their next
/// anti-entropy round. A member hands the owner a message by `OpsPush`, the
/// way a `WantOps` is answered; a third member, on its own session with the
/// owner, then holds it within [`LIVE_BOUND`], while the member it was
/// pulled from gets no heads of its lane.
#[tokio::test(start_paused = true)]
async fn pulled_operation_nudges_the_rooms_other_sessions() {
    let owner = TestAccount::create("m11d-nudge-owner").await;
    let member = TestAccount::create("m11d-nudge-member").await;
    let third = TestAccount::create("m11d-nudge-third").await;
    let (room_id, channel_id) = join_space_with_members(&owner, &[&member, &third], 1_000);
    let opened = open_member_lane(&owner, &member, room_id, channel_id, 2_500);
    let (message, objects) = authored(&member, room_id, channel_id, "pulled", 2_600);
    let message_id = message.unsigned.operation_id;
    let member_lane = lane_id(&owner, room_id, channel_id, member.account_id());

    let network = MemoryNetwork::new();
    let (third_session, owner_session) =
        session_with_owner(&network, &third, &owner, room_id, (60, 61)).await;
    let sessions = [&third_session, &owner_session];
    assert!(
        arrives(&third, member_lane, opened, LIVE_BOUND, &sessions).await,
        "the third member never caught up on the member's writer lane"
    );
    settle().await;

    let mut peer = ManualPeer::connect(&network, &member, &owner, room_id, (62, 63)).await;
    // A graft naming nothing starts the owner's session, whose first heads
    // round follows; everything the owner sends until it falls quiet is read
    // past before the message is handed over.
    let topic = channel_topic(room_id, channel_id);
    peer.write(graft(topic, None)).await;
    let started = peer
        .next_frame(LIVE_BOUND, |kind| {
            matches!(kind, RoomScopedFrameKind::Heads { .. }).then_some(())
        })
        .await;
    assert!(started.is_some(), "the owner's session never started");
    while peer
        .next_frame(Duration::from_millis(500), |_| Some(()))
        .await
        .is_some()
    {}

    let answered = RoomScopedFrameKind::OpsPush {
        ops: RoomScopedOpsList::new(vec![message]).expect("one operation"),
        objects: RoomScopedObjectBatch::new(objects).expect("bounded objects"),
        ext: OpsPushExt::default(),
    };
    peer.write(answered).await;

    let sessions = [&third_session, &owner_session, &peer.owner_session];
    assert!(
        arrives(&third, member_lane, message_id, LIVE_BOUND, &sessions).await,
        "the pulled message never reached the third member before its anti-entropy round"
    );
    let lane_heads = peer
        .next_frame(Duration::from_secs(2), |kind| match kind {
            RoomScopedFrameKind::Heads { scope, .. } => {
                (derive_room_scope_id(scope).ok() == Some(member_lane)).then_some(())
            }
            _ => None,
        })
        .await;
    assert_eq!(
        lane_heads, None,
        "the member the message was pulled from is left out of the nudge"
    );

    peer.stop().await;
    let _ = third_session.stop().await;
    let _ = owner_session.stop().await;
}

/// SYNC-ROBUST (research recommendation 6): a peer whose pushes wait past
/// its writer queue's soft budget is congested -- it hears of further
/// operations by announcement only, keeping its session and its place in
/// every topic -- and once its pushes have been written, it is pushed to
/// again. Two stand-in sessions register with the owner's driver over writer
/// queues this test writes itself: the third member's as it fills, the
/// member's only at the end.
#[tokio::test(start_paused = true)]
async fn congested_peer_hears_announcements_until_its_pushes_drain() {
    const MAX_MESSAGES: u64 = 400;
    let owner = TestAccount::create("sr-a2-congested-owner").await;
    let member = TestAccount::create("sr-a2-congested-member").await;
    let third = TestAccount::create("sr-a2-congested-third").await;
    let (room_id, channel_id) = join_space_with_members(&owner, &[&member, &third], 1_000);

    let (member_queue, mut member_frames) = sync::WriterQueue::new_for_test();
    let member_id = member.account_id();
    let member_session = SessionGossip::join(&owner.app, room_id, member_id, &member_queue)
        .expect("register the member's stand-in session");
    let (third_queue, mut third_frames) = sync::WriterQueue::new_for_test();
    let third_id = third.account_id();
    let third_session = SessionGossip::join(&owner.app, room_id, third_id, &third_queue)
        .expect("register the third member's stand-in session");
    settle().await;

    // The owner sends until the member, whose frames stay unwritten, hears
    // of a message by announcement alone.
    let mut unwritten = Vec::new();
    let mut announced_only = None;
    for index in 0..MAX_MESSAGES {
        let sent = owner
            .app
            .scoped_rooms()
            .send_text(
                &owner.device,
                room_id,
                channel_id,
                &format!("burst {index}"),
                2_000 + index,
            )
            .expect("the owner sends text")
            .operation_id;
        settle().await;
        assert!(
            write_queued(&third_queue, &mut third_frames)
                .iter()
                .any(|kind| pushed_round(kind, sent).is_some()),
            "message {index} is pushed to the third member, which keeps up"
        );
        let (mut pushed, mut announced) = (false, false);
        while let Ok(queued) = member_frames.try_recv() {
            pushed |= pushed_round(&queued.frame.kind, sent).is_some();
            announced |= matches!(queued.frame.kind, RoomScopedFrameKind::GossipIHave { .. })
                && carries(&queued.frame.kind, sent);
            unwritten.push(queued);
        }
        if announced && !pushed {
            announced_only = Some(index);
            break;
        }
        assert!(
            pushed,
            "message {index} reached the member neither pushed nor announced"
        );
    }
    assert!(
        announced_only.is_some_and(|index| index > 0),
        "the member never turned congested, or did before its first push"
    );

    // Its pushes written, the member is pushed to again, on the same
    // registration.
    for queued in unwritten {
        member_queue.written_for_test(queued);
    }
    let after = owner
        .app
        .scoped_rooms()
        .send_text(
            &owner.device,
            room_id,
            channel_id,
            "after the drain",
            2_000 + MAX_MESSAGES,
        )
        .expect("the owner sends text")
        .operation_id;
    settle().await;
    assert!(
        write_queued(&member_queue, &mut member_frames)
            .iter()
            .any(|kind| pushed_round(kind, after).is_some()),
        "the member is pushed to once its pushes drained"
    );

    drop(member_session);
    drop(third_session);
}

/// SYNC-ROBUST (research recommendations 6 and 7): a device that lags on
/// its admissions still fetches what is announced to it. Forty messages the
/// owner sends before its driver runs make it a leaf; two stand-in members
/// then announce one operation it lacks, and while the owner keeps sending,
/// each announcer still gets its own graft within the core's graft timeout
/// and retry, the leaf's graft delay and a few steps -- well before a digest
/// round would bring the operation.
#[tokio::test(start_paused = true)]
async fn a_leaf_grafts_every_announcer_under_an_admission_backlog() {
    const BURST: u64 = 40;
    // The second announcer's graft: the core's graft timeout and retry, the
    // leaf's delay (530 ms in all), and room for the steps between.
    const WITHIN: Duration = Duration::from_millis(1_200);
    let owner = TestAccount::create("sr-a2-leaf-owner").await;
    let member = TestAccount::create("sr-a2-leaf-member").await;
    let third = TestAccount::create("sr-a2-leaf-third").await;
    let (room_id, channel_id) = join_space_with_members(&owner, &[&member, &third], 1_000);

    let (member_queue, mut member_frames) = sync::WriterQueue::new_for_test();
    let member_id = member.account_id();
    let member_session = SessionGossip::join(&owner.app, room_id, member_id, &member_queue)
        .expect("register the member's stand-in session");
    let (third_queue, mut third_frames) = sync::WriterQueue::new_for_test();
    let third_id = third.account_id();
    let third_session = SessionGossip::join(&owner.app, room_id, third_id, &third_queue)
        .expect("register the third member's stand-in session");
    settle().await;

    // The burst lands on the room's broadcast before the driver takes any.
    let rooms = owner.app.scoped_rooms();
    for index in 0..BURST {
        rooms
            .send_text(
                &owner.device,
                room_id,
                channel_id,
                &format!("burst {index}"),
                2_000 + index,
            )
            .expect("the owner sends text");
    }
    let topic = channel_topic(room_id, channel_id);
    let lacking = RoomOperationId::from_bytes([0xC3; 32]);
    let announced = [RoomScopedGossipAnnouncement {
        operation_id: lacking,
        round: 1,
    }];
    member_session.announced(topic, &announced).await;
    third_session.announced(topic, &announced).await;

    let started = tokio::time::Instant::now();
    let (mut member_grafted, mut third_grafted) = (false, false);
    let mut index = BURST;
    while !(member_grafted && third_grafted) {
        assert!(
            tokio::time::Instant::now() < started + WITHIN,
            "grafts within {WITHIN:?}: member {member_grafted}, third {third_grafted}"
        );
        rooms
            .send_text(
                &owner.device,
                room_id,
                channel_id,
                &format!("more {index}"),
                2_000 + index,
            )
            .expect("the owner sends text");
        index += 1;
        tokio::time::sleep(Duration::from_millis(10)).await;
        if index == BURST + 1 {
            let room = owner
                .app
                .scoped_room_runtime
                .gossip_room(&owner.app, room_id)
                .expect("the room's driver");
            assert!(room.is_leaf(), "the burst made the owner a leaf");
        }
        let grafts = |kinds: Vec<RoomScopedFrameKind>| {
            kinds
                .iter()
                .any(|kind| grafted_operation(kind) == Some(lacking))
        };
        member_grafted |= grafts(write_queued(&member_queue, &mut member_frames));
        third_grafted |= grafts(write_queued(&third_queue, &mut third_frames));
    }

    drop(member_session);
    drop(third_session);
}

/// SYNC-ROBUST (research recommendation 6): a push that waits past its
/// deadline behind a slow write is dropped, and its operation announced to
/// the peer instead on the control class, while the writer goes on. A real
/// writer task writes into a one-kilobyte pipe nobody reads at first, so a
/// two-kilobyte `WantOps` holds it while a forwarded push waits two seconds,
/// twice its deadline.
#[tokio::test(start_paused = true)]
async fn expired_push_is_announced_instead() {
    let owner = TestAccount::create("sr-a2-expired-owner").await;
    let (room_id, channel_id) = join_space_with_members(&owner, &[], 1_000);
    let (operation, objects) = authored(&owner, room_id, channel_id, "too late", 2_000);
    let operation_id = operation.unsigned.operation_id;
    let topic = channel_topic(room_id, channel_id);

    let (send, mut recv) = tokio::io::duplex(1_024);
    let (failure_tx, mut failure_rx) = mpsc::unbounded_channel();
    let queue = sync::WriterQueue::new();
    let writer = queue.start(Box::pin(send), failure_tx);
    let wanted = (1..=64_u8)
        .map(|seed| RoomOperationId::from_bytes([seed; 32]))
        .collect();
    let want = RoomScopedFrameKind::WantOps {
        operation_ids: RoomScopedWantOpsList::new(wanted).expect("64 wanted ids"),
    };
    let asked = queue
        .enqueue_required(RoomScopedFrame {
            version: WireVersion::new(),
            kind: want,
        })
        .expect("encode the WantOps");
    assert!(asked, "an idle queue takes the WantOps");
    let forwarded = RoomScopedGossipPushEntry {
        round: 1,
        operation,
    };
    let push = RoomScopedFrameKind::GossipPush {
        topic,
        entries: RoomScopedGossipPushEntries::new(vec![forwarded]).expect("one push entry"),
        objects: RoomScopedObjectBatch::new(objects).expect("bounded objects"),
    };
    let queued = queue
        .enqueue_push(
            RoomScopedFrame {
                version: WireVersion::new(),
                kind: push,
            },
            false,
        )
        .expect("encode the push");
    assert!(queued, "a peer with nothing waiting takes the push");
    tokio::time::sleep(Duration::from_secs(2)).await;

    let mut read = Vec::new();
    for _ in 0..2 {
        let frame = read_frame_generic(&mut recv, &[MessageType::RoomScoped], FRAME_BOUND)
            .await
            .expect("read a frame");
        let frame = decode_canonical_body::<RoomScopedFrame>(frame.body()).expect("decode");
        read.push(frame.kind);
    }
    assert!(
        matches!(read[0], RoomScopedFrameKind::WantOps { .. }),
        "the WantOps comes first: {read:?}"
    );
    assert!(
        matches!(read[1], RoomScopedFrameKind::GossipIHave { .. })
            && carries(&read[1], operation_id),
        "the expired push is announced instead: {read:?}"
    );
    assert!(failure_rx.try_recv().is_err(), "the writer goes on");
    drop(queue);
    writer.await.expect("the writer task ends cleanly");
}

/// ADR 0055 plan slice M11d: a twenty-member Space converges through churn.
/// Once the session graph reaches every member, the owner sends a message
/// every half second; after the first three, five members' runtimes shut
/// down, the owner sends three more without them, and they start again, as
/// their devices would after a restart; three more follow. Every member ends
/// up holding every message -- the restarted ones pull what they missed as
/// they reconnect, and the trees re-form around them -- and the graph again
/// reaches everyone.
#[tokio::test(start_paused = true)]
async fn twenty_member_space_converges_through_five_restarts() {
    const MEMBERS: usize = 19;
    const RESTARTED: usize = 5;
    const PER_PHASE: usize = 3;
    let (owner, members, room_id, channel_id) = space_of("m11d-churn", MEMBERS).await;

    let network = MemoryNetwork::new();
    let mut runtimes: Vec<ScopedRoomSessionRuntime> = std::iter::once(&owner)
        .chain(&members)
        .map(|account| spawn_runtime(&network, account))
        .collect();
    let accounts: Vec<AccountId> = std::iter::once(&owner)
        .chain(&members)
        .map(TestAccount::account_id)
        .collect();
    settle_session_graph(&runtimes, &accounts, room_id).await;

    let mut sent = Vec::new();
    send_stream(&owner, room_id, channel_id, "before", PER_PHASE, &mut sent).await;
    // `runtimes` holds the owner's, then each member's in order: the first
    // `RESTARTED` members' go down mid-stream.
    let mut others = runtimes.split_off(1 + RESTARTED);
    for runtime in runtimes.split_off(1) {
        let _ = runtime.shutdown().await;
    }
    send_stream(
        &owner,
        room_id,
        channel_id,
        "while down",
        PER_PHASE,
        &mut sent,
    )
    .await;
    runtimes.extend(
        members[..RESTARTED]
            .iter()
            .map(|member| spawn_runtime(&network, member)),
    );
    runtimes.append(&mut others);
    send_stream(&owner, room_id, channel_id, "after", PER_PHASE, &mut sent).await;

    let owner_lane = lane_id(&owner, room_id, channel_id, owner.account_id());
    for operation_id in sent {
        all_hold(&members, owner_lane, operation_id).await;
    }
    settle_session_graph(&runtimes, &accounts, room_id).await;

    for runtime in runtimes {
        let _ = runtime.shutdown().await;
    }
}

/// ADR 0055 plan slices M11d and M11h: a Space split in two converges once
/// the split heals. Twenty accounts on their own runtimes, the owner with
/// nine members on one side and ten members on the other: while split,
/// every device fills its five outbound dials with members of its own side,
/// so once healed nobody dials across until a session rotation swaps an
/// outbound session for a random member, most likely one across. What the
/// owner sends while split reaches its own side only, even past an
/// anti-entropy round, and reaches everyone once healed, as does what it
/// sends after.
#[tokio::test(start_paused = true)]
async fn partitioned_space_converges_once_healed() {
    const MEMBERS: usize = 19;
    const NEAR: usize = 9;
    let (owner, members, room_id, channel_id) = space_of("m11d-partition", MEMBERS).await;

    let network = MemoryNetwork::new();
    let runtimes: Vec<ScopedRoomSessionRuntime> = std::iter::once(&owner)
        .chain(&members)
        .map(|account| spawn_runtime(&network, account))
        .collect();
    let accounts: Vec<AccountId> = std::iter::once(&owner)
        .chain(&members)
        .map(TestAccount::account_id)
        .collect();
    settle_session_graph(&runtimes, &accounts, room_id).await;
    let owner_lane = lane_id(&owner, room_id, channel_id, owner.account_id());
    let before = send(&owner, room_id, channel_id, "before the split");
    all_hold(&members, owner_lane, before).await;

    let (near, far) = members.split_at(NEAR);
    let split: Vec<_> = std::iter::once(&owner)
        .chain(near)
        .flat_map(|a| far.iter().map(move |b| (a.endpoint_id(), b.endpoint_id())))
        .collect();
    for (a, b) in &split {
        network.partition(*a, *b);
    }
    let during = send(&owner, room_id, channel_id, "during the split");
    all_hold(near, owner_lane, during).await;
    tokio::time::sleep(sync::SCOPED_SYNC_ANTI_ENTROPY_INTERVAL + Duration::from_secs(5)).await;
    assert!(
        far.iter().all(|member| !holds(member, owner_lane, during)),
        "nothing crosses the split"
    );

    for (a, b) in &split {
        network.heal(*a, *b);
    }
    all_hold(far, owner_lane, during).await;
    let after = send(&owner, room_id, channel_id, "after the split");
    all_hold(&members, owner_lane, after).await;

    for runtime in runtimes {
        let _ = runtime.shutdown().await;
    }
}

/// Whether `kind` shows anything of `channel_id`, whose topic is `topic`: a
/// heads round of its scope or of one of its writer lanes, one of its
/// operations, its topic, a heads digest's included, or an acknowledgement of
/// one of its writer lanes (plan slice M07e1).
fn touches_channel(
    kind: &RoomScopedFrameKind,
    channel_id: RoomChannelId,
    topic: RoomScopeId,
) -> bool {
    let in_channel = |operation: &SignedRoomScopedOperation| {
        operation.unsigned.id_body.scope.channel_id == Some(channel_id)
    };
    match kind {
        RoomScopedFrameKind::Heads { scope, .. } => scope.channel_id == Some(channel_id),
        RoomScopedFrameKind::OpsPush { ops, .. } => ops.as_slice().iter().any(in_channel),
        RoomScopedFrameKind::GossipPush {
            topic: pushed,
            entries,
            ..
        } => {
            *pushed == topic
                || entries
                    .as_slice()
                    .iter()
                    .any(|entry| in_channel(&entry.operation))
        }
        RoomScopedFrameKind::GossipIHave {
            topic: announced, ..
        } => *announced == topic,
        RoomScopedFrameKind::GossipGraft { topic: grafted, .. } => *grafted == topic,
        RoomScopedFrameKind::GossipPrune { topic: pruned } => *pruned == topic,
        RoomScopedFrameKind::HeadsDigest {
            topic: digested, ..
        } => *digested == topic,
        RoomScopedFrameKind::OpsAdmitted { scope, .. } => scope.channel_id == Some(channel_id),
        _ => false,
    }
}

/// ADR 0055 plan slice S34e: a private channel reaches only its readers, and
/// a reader whose grant is revoked hears nothing more of it from the revoke
/// on. The owner holds a session with a reader of the channel and one with a
/// member outside it, each driven by hand. The member hears nothing of the
/// channel past an anti-entropy round -- no heads round, heads digest
/// (ADR 0055 plan slice M11e), push or announcement, and no answer to a
/// `WantOps` or a graft naming its message -- while the reader is pushed
/// what the owner sends there. Once the owner revokes the reader's grant,
/// nothing of the channel reaches the reader either, past another
/// anti-entropy round: not the revoke, not the key rotation, not the next
/// message, not a heads round or digest.
#[tokio::test(start_paused = true)]
async fn private_channel_reaches_only_its_readers_and_stops_at_a_revoke() {
    let owner = TestAccount::create("s34e-private-owner").await;
    let reader = TestAccount::create("s34e-private-reader").await;
    let outsider = TestAccount::create("s34e-private-outsider").await;
    let (room_id, general) = join_space_with_members(&owner, &[&reader, &outsider], 1_000);
    let reader_id = reader.account_id();
    let grantee = RoomChannelAccessGrantee::Member {
        account_id: reader_id,
        membership_operation_id: channel_lane(&owner, room_id, general, reader_id),
    };
    let rooms = owner.app.scoped_rooms();
    let secret = rooms
        .create_channel_with_access(
            &owner.device,
            room_id,
            "secret",
            &[(grantee, RoomChannelAccessMode::READ_WRITE)],
            1_500,
        )
        .expect("create the private channel");
    rooms
        .ensure_writer_lane(&owner.device, room_id, secret, 1_510)
        .expect("open the owner's lane in the private channel");
    let before = rooms
        .send_text(&owner.device, room_id, secret, "before", 1_520)
        .expect("the owner sends before any session")
        .operation_id;
    let topic = channel_topic(room_id, secret);
    let space_topic =
        derive_room_scope_id(&authoring::space_scope(room_id)).expect("derive the Space's topic");

    let network = MemoryNetwork::new();
    let mut outside = ManualPeer::connect(&network, &outsider, &owner, room_id, (80, 81)).await;
    outside.write(graft(space_topic, None)).await;
    outside.write(graft(topic, Some(before))).await;
    let want = RoomScopedWantOpsList::new(vec![before]).expect("one wanted operation");
    outside
        .write(RoomScopedFrameKind::WantOps {
            operation_ids: want,
        })
        .await;
    let mut inside = ManualPeer::connect(&network, &reader, &owner, room_id, (82, 83)).await;
    inside.write(graft(topic, None)).await;
    let started = inside
        .next_frame(LIVE_BOUND, |kind| {
            matches!(kind, RoomScopedFrameKind::Heads { .. }).then_some(())
        })
        .await;
    assert!(
        started.is_some(),
        "the owner's session with the reader never started"
    );
    settle().await;

    let live = rooms
        .send_text(&owner.device, room_id, secret, "live", 2_100)
        .expect("the owner sends to its readers")
        .operation_id;
    let pushed = inside
        .next_frame(LIVE_BOUND, |kind| carries(kind, live).then_some(()))
        .await;
    assert!(pushed.is_some(), "the reader hears of the message");
    let quiet = sync::SCOPED_SYNC_ANTI_ENTROPY_INTERVAL + Duration::from_secs(5);
    let leaked = outside
        .next_frame(quiet, |kind| {
            touches_channel(kind, secret, topic).then_some(())
        })
        .await;
    assert_eq!(leaked, None, "the member outside the channel hears of it");

    // Everything the owner sent the reader so far is read past.
    while inside
        .next_frame(Duration::from_millis(500), |_| Some(()))
        .await
        .is_some()
    {}
    let state = governance::state(&owner.app, room_id).expect("read the Space's governance");
    let grant = state
        .live_access_grants(secret)
        .into_iter()
        .find(|(_, (grantee, _))| {
            matches!(
                grantee,
                RoomChannelAccessGrantee::Member { account_id, .. } if *account_id == reader_id
            )
        })
        .map(|(grant, _)| grant)
        .expect("the reader's grant stands");
    rooms
        .revoke_channel_access(&owner.device, room_id, secret, grant, 2_200)
        .expect("the owner revokes the reader's grant");
    let after = rooms
        .send_text(&owner.device, room_id, secret, "after", 2_300)
        .expect("the owner sends after the revoke")
        .operation_id;
    let heard = inside
        .next_frame(quiet, |kind| {
            (touches_channel(kind, secret, topic) || carries(kind, after)).then_some(())
        })
        .await;
    assert_eq!(heard, None, "the revoked reader hears of the channel");

    inside.stop().await;
    outside.stop().await;
}

/// A wall-clock `now_ms` no earlier than anything `account` holds in
/// `room_id`'s Space scope, so an operation naming a membership there is
/// never authored before it.
fn after_space_history(account: &TestAccount, room_id: RoomId) -> u64 {
    let latest =
        authoring::fetch_scope_operations(account.app.store(), authoring::space_scope(room_id))
            .expect("read the Space's history")
            .iter()
            .map(|operation| operation.unsigned.id_body.created_at_ms)
            .max()
            .unwrap_or(0);
    test_now_ms().max(latest + 1)
}

/// Whether `account` reads `text` in `channel_id`.
fn reads_text(
    account: &TestAccount,
    room_id: RoomId,
    channel_id: RoomChannelId,
    text: &str,
) -> bool {
    let request = ScopedMessagePageRequest {
        before: None,
        limit: 50,
    };
    let rooms = account.app.scoped_rooms();
    let Ok(page) = rooms.messages(&account.device, room_id, channel_id, request) else {
        return false;
    };
    page.messages.iter().any(|message| {
        matches!(
            &message.content,
            ScopedMessageContent::Available { text: Some(value), .. } if value == text
        )
    })
}

/// ADR 0055 plan slices S34e and M11f: in a Space of twenty members, each on
/// its own session runtime under owner decision 24's default fan-out, a
/// private channel of three readers -- the owner and two members it grants
/// -- keeps them connected: each holds live sessions with both others,
/// dialing past its five random dials if it must, and a message the owner
/// sends there reaches both members, while no other member ever holds
/// anything of the channel, not even its scope. No device dials more than
/// its five random dials and its cover's two, nor holds more than fifteen
/// sessions.
#[tokio::test(start_paused = true)]
async fn twenty_member_space_keeps_a_private_channels_readers_connected() {
    const MEMBERS: usize = 19;
    const READERS: [usize; 2] = [9, 15];
    let (owner, members, room_id, general) = space_of("s34e-cover", MEMBERS).await;
    let created_ms = after_space_history(&owner, room_id);
    let access: Vec<(RoomChannelAccessGrantee, RoomChannelAccessMode)> = READERS
        .iter()
        .map(|index| {
            let reader = members[*index].account_id();
            let grantee = RoomChannelAccessGrantee::Member {
                account_id: reader,
                membership_operation_id: channel_lane(&owner, room_id, general, reader),
            };
            (grantee, RoomChannelAccessMode::READ_WRITE)
        })
        .collect();
    let secret = owner
        .app
        .scoped_rooms()
        .create_channel_with_access(&owner.device, room_id, "secret", &access, created_ms)
        .expect("create the private channel");
    owner
        .app
        .scoped_rooms()
        .ensure_writer_lane(&owner.device, room_id, secret, created_ms + 1)
        .expect("open the owner's lane in the private channel");

    let network = MemoryNetwork::new();
    let runtimes: Vec<ScopedRoomSessionRuntime> = std::iter::once(&owner)
        .chain(&members)
        .map(|account| spawn_runtime(&network, account))
        .collect();
    let accounts: Vec<AccountId> = std::iter::once(&owner)
        .chain(&members)
        .map(TestAccount::account_id)
        .collect();
    settle_session_graph(&runtimes, &accounts, room_id).await;

    let text = "for the readers only";
    let sent = owner
        .app
        .scoped_rooms()
        .send_text(
            &owner.device,
            room_id,
            secret,
            text,
            test_now_ms().max(created_ms + 2),
        )
        .expect("the owner sends to the channel's readers")
        .operation_id;
    let owner_lane = lane_id(&owner, room_id, secret, owner.account_id());
    // The indices into `runtimes` and `accounts` of the channel's readers,
    // the owner's (0) included.
    let readers: BTreeSet<usize> = std::iter::once(0)
        .chain(READERS.iter().map(|index| index + 1))
        .collect();
    // Arrival is a point lookup; decryption is checked once it holds.
    let deadline = tokio::time::Instant::now() + WAIT_FOR_HARD_BOUND;
    loop {
        let mut covered = true;
        for &index in &readers {
            let peers: BTreeSet<AccountId> = runtimes[index]
                .connected_peers(room_id)
                .await
                .into_iter()
                .collect();
            covered &= readers
                .iter()
                .all(|other| *other == index || peers.contains(&accounts[*other]));
        }
        let arrived = READERS
            .iter()
            .all(|index| holds(&members[*index], owner_lane, sent));
        if covered && arrived {
            break;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "within {WAIT_FOR_HARD_BOUND:?}, the private channel's readers were not all \
             connected ({covered}) or had not all received its message ({arrived})"
        );
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    for index in READERS {
        let deadline = tokio::time::Instant::now() + LIVE_BOUND;
        while !reads_text(&members[index], room_id, secret, text) {
            assert!(
                tokio::time::Instant::now() < deadline,
                "reader {index} holds the message but never reads it"
            );
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    }

    for (index, runtime) in runtimes.iter().enumerate() {
        let outbound = runtime.outbound_session_count(room_id).await;
        let bound = if readers.contains(&index) { 7 } else { 5 };
        assert!(
            outbound <= bound,
            "account {index} dialed {outbound} of its live sessions, more than {bound}"
        );
        let peers = runtime.connected_peers(room_id).await.len();
        assert!(
            peers <= 15,
            "account {index} holds {peers} live sessions, more than 15"
        );
    }
    for (index, member) in members.iter().enumerate() {
        if READERS.contains(&index) {
            continue;
        }
        let scopes = member
            .app
            .store()
            .room_scoped_known_scopes(room_id)
            .expect("read the member's known scopes");
        assert!(
            scopes.iter().all(|scope| scope.channel_id != Some(secret)),
            "member {index}, outside the private channel, holds a scope of it"
        );
    }

    for runtime in runtimes {
        let _ = runtime.shutdown().await;
    }
}

/// The topic `room_id`'s Space governance operations travel on: its scope's
/// id.
fn space_topic(room_id: RoomId) -> RoomScopeId {
    derive_room_scope_id(&authoring::space_scope(room_id)).expect("derive the Space's topic")
}

/// `account`'s heads digest of `topic` in `room_id`, read afresh from its
/// store rather than any cache.
fn digest_of(account: &TestAccount, room_id: RoomId, topic: RoomScopeId) -> RoomScopedHeadsDigest {
    sync::topic_heads_digest(account.app.store(), room_id, topic).expect("digest a topic's heads")
}

/// ADR 0055 plan slice M11e: an idle Space's anti-entropy rounds carry heads
/// digests alone. Nineteen members each hold one session with the owner,
/// both sides running the real sync loop and no runtime, so no session
/// rotation starts a session, and its heads round, while the test counts.
/// Once every member's digests match the owner's, three rounds pass: every
/// frame written in them is a digest without request, one per session side
/// and topic -- the Space's and the channel's -- per round, where each round
/// used to send one Heads frame per scope.
#[tokio::test(start_paused = true)]
async fn idle_twenty_member_space_sends_only_digests_in_its_rounds() {
    const MEMBERS: u8 = 19;
    const ROUNDS: u32 = 3;
    let owner = TestAccount::create("m11e-idle-owner").await;
    let mut members = Vec::new();
    for index in 0..MEMBERS {
        members.push(TestAccount::create(&format!("m11e-idle-member-{index}")).await);
    }
    let member_refs: Vec<&TestAccount> = members.iter().collect();
    let (room_id, channel_id) = join_space_with_members(&owner, &member_refs, 1_000);
    let topics = [space_topic(room_id), channel_topic(room_id, channel_id)];

    let network = MemoryNetwork::new();
    // Each session's first round falls due one interval after it starts, and
    // they all start now: nothing here waits on a timer while they do.
    let interval = sync::SCOPED_SYNC_ANTI_ENTROPY_INTERVAL;
    let first_round = tokio::time::Instant::now() + interval;
    let mut sessions = Vec::new();
    for (index, member) in (0..MEMBERS).zip(&members) {
        let seeds = (100 + 2 * index, 101 + 2 * index);
        let (member_session, owner_session) =
            session_with_owner(&network, member, &owner, room_id, seeds).await;
        sessions.push(member_session);
        sessions.push(owner_session);
    }

    // The heads rounds the sessions started with catch every member up.
    loop {
        let caught_up = members.iter().all(|member| {
            topics.iter().all(|topic| {
                digest_of(member, room_id, *topic) == digest_of(&owner, room_id, *topic)
            })
        });
        if caught_up {
            break;
        }
        assert!(
            sessions.iter().all(|session| !session.is_finished()),
            "a session ended before the members caught up"
        );
        assert!(
            tokio::time::Instant::now() + Duration::from_secs(5) < first_round,
            "the members never caught up before the first anti-entropy round"
        );
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    // Whatever catching up set off settles before anything is counted.
    tokio::time::sleep(Duration::from_secs(2)).await;
    assert!(
        tokio::time::Instant::now() < first_round,
        "the first anti-entropy round ran before the count started"
    );
    let _ = sync::take_written_frames();
    tokio::time::sleep_until(first_round + interval * (ROUNDS - 1) + interval / 2).await;

    let written = sync::take_written_frames();
    let topic_count = u64::try_from(topics.len()).expect("two topics");
    let digests = u64::from(MEMBERS) * 2 * topic_count * u64::from(ROUNDS);
    let expected = sync::WrittenFrames {
        total: digests + written.presence + written.opening_catalogs + written.opening_acks,
        heads: 0,
        digests,
        digest_requests: 0,
        ops_admitted: 0,
        presence: written.presence,
        pulls: 0,
        wants: 0,
        ops_pushes: 0,
        opening_catalogs: 0,
        opening_acks: written.opening_acks,
        pushed_operations: 0,
    };
    assert_eq!(
        written, expected,
        "an idle Space's rounds wrote more than one digest per session side and topic"
    );
    assert!(
        written.opening_acks <= u64::from(MEMBERS) * 2,
        "an opening round may acknowledge only once per session side: {written:?}"
    );
    // Presence runs beside the rounds on its own gossip tree
    // (P-PRESENCE-SCALE D1): every device renews its state once per renewal
    // (60 s at this size), and each renewal crosses every other device once,
    // one push per state and hop -- a member's to the owner, the owner's own
    // and each member's on to the other members. The counted window is
    // shorter than two renewals.
    let renewals_in_window: u64 = 2;
    let devices = u64::from(MEMBERS) + 1;
    let frames_per_renewal = devices * u64::from(MEMBERS);
    let presence = written.presence;
    assert!(
        presence <= renewals_in_window * frames_per_renewal,
        "an idle Space's presence wrote {presence} frames, more than one push per renewal and hop"
    );
    assert!(
        sessions.iter().all(|session| !session.is_finished()),
        "a session ended while the Space was idle"
    );

    for session in sessions {
        let _ = session.stop().await;
    }
}

/// ADR 0055 plan slice M11e: a device that missed an operation while its
/// session stayed up catches up through a digest mismatch. The owner admits
/// a third member's message as pulled from the member it holds a session
/// with, so gossip never pushes it and the pull nudge leaves that member
/// out: nothing tells the member of it before the session's first
/// anti-entropy round, whose digests differ, and the member holds it within
/// [`LIVE_BOUND`] of that round, a digest request and a heads round written
/// on the way.
#[tokio::test(start_paused = true)]
async fn missed_operation_converges_through_a_digest_mismatch() {
    let owner = TestAccount::create("m11e-missed-owner").await;
    let member = TestAccount::create("m11e-missed-member").await;
    let third = TestAccount::create("m11e-missed-third").await;
    let (room_id, channel_id) = join_space_with_members(&owner, &[&member, &third], 1_000);
    let opened = open_member_lane(&owner, &third, room_id, channel_id, 2_500);
    let (message, objects) = authored(&third, room_id, channel_id, "missed", 2_600);
    let message_id = message.unsigned.operation_id;
    let third_lane = lane_id(&owner, room_id, channel_id, third.account_id());

    let network = MemoryNetwork::new();
    let first_round = tokio::time::Instant::now() + sync::SCOPED_SYNC_ANTI_ENTROPY_INTERVAL;
    let (member_session, owner_session) =
        session_with_owner(&network, &member, &owner, room_id, (90, 91)).await;
    let sessions = [&member_session, &owner_session];
    assert!(
        arrives(&member, third_lane, opened, LIVE_BOUND, &sessions).await,
        "the member never caught up on the third member's writer lane"
    );
    settle().await;

    isolate_completed_opening_refresh(&member_session, &owner_session).await;

    let objects = objects
        .into_iter()
        .map(|object| RoomScopedAdmissionObject {
            commitment: object.commitment,
            ciphertext: object.ciphertext.into_inner(),
        })
        .collect();
    let report = owner
        .app
        .scoped_rooms()
        .admit_batch_from_peer(room_id, vec![message], objects, member.account_id())
        .expect("the owner admits the message as pulled from the member");
    assert_eq!(report.admitted, vec![message_id], "{report:?}");
    assert_eq!(
        owner_session.exchange_status(),
        sync::OpeningStatus::Complete,
        "a changed snapshot does not undo what the opening exchanged"
    );
    let _ = sync::take_written_frames();

    let before_round = first_round
        .saturating_duration_since(tokio::time::Instant::now())
        .saturating_sub(Duration::from_secs(1));
    assert!(
        !arrives(&member, third_lane, message_id, before_round, &sessions).await,
        "the member heard of the message before an anti-entropy round"
    );
    let through_round = Duration::from_secs(1) + LIVE_BOUND;
    assert!(
        arrives(&member, third_lane, message_id, through_round, &sessions).await,
        "the member never caught up on the message through the digest round"
    );
    let written = sync::take_written_frames();
    assert!(
        written.digest_requests >= 1 && written.heads >= 1,
        "the member caught up without a digest mismatch: {written:?}"
    );

    let _ = member_session.stop().await;
    let _ = owner_session.stop().await;
}

/// ADR 0055 plan slice M11e: a heads digest never shows a topic to a peer
/// that may not read it. A member outside a private channel sends the owner
/// digests of that channel's topic, with and without request, and of a
/// topic nobody holds: the owner answers none of them, and the session goes
/// on. A digest of the Space's topic that differs from the owner's is
/// answered with the Space's heads and the owner's digest as a request, once
/// per round: the same digest sent again gets no answer.
#[tokio::test(start_paused = true)]
async fn heads_digest_of_an_unreadable_or_unknown_topic_gets_no_answer() {
    let owner = TestAccount::create("m11e-unreadable-owner").await;
    let outsider = TestAccount::create("m11e-unreadable-outsider").await;
    let (room_id, _general) = join_space_with_members(&owner, &[&outsider], 1_000);
    let rooms = owner.app.scoped_rooms();
    let secret = rooms
        .create_channel_with_access(&owner.device, room_id, "secret", &[], 1_500)
        .expect("create a private channel");
    rooms
        .ensure_writer_lane(&owner.device, room_id, secret, 1_510)
        .expect("open the owner's lane in the private channel");
    rooms
        .send_text(&owner.device, room_id, secret, "private", 1_520)
        .expect("the owner sends to the private channel");
    let secret_topic = channel_topic(room_id, secret);
    let unknown_topic = RoomScopeId::from_bytes([0x5A; 32]);
    let space = space_topic(room_id);
    let stale = RoomScopedHeadsDigest::from_bytes([0xC3; 32]);

    let network = MemoryNetwork::new();
    let mut outside = ManualPeer::connect(&network, &outsider, &owner, room_id, (84, 85)).await;
    outside.write(graft(space, None)).await;
    let started = outside
        .next_frame(LIVE_BOUND, |kind| {
            matches!(kind, RoomScopedFrameKind::Heads { .. }).then_some(())
        })
        .await;
    assert!(started.is_some(), "the owner's session never started");
    while outside
        .next_frame(Duration::from_millis(500), |_| Some(()))
        .await
        .is_some()
    {}

    let unanswerable = [
        (secret_topic, false),
        (secret_topic, true),
        (unknown_topic, false),
        (unknown_topic, true),
    ];
    for (topic, request) in unanswerable {
        let digest = RoomScopedFrameKind::HeadsDigest {
            topic,
            digest: stale,
            request,
        };
        outside.write(digest).await;
    }
    let answered = outside
        .next_frame(Duration::from_secs(5), |kind| Some(kind.clone()))
        .await;
    assert_eq!(
        answered, None,
        "the owner answered a digest of a topic the member may not read"
    );
    assert!(
        !outside.owner_session.is_finished(),
        "the owner's session ended over a digest"
    );

    let differing = RoomScopedFrameKind::HeadsDigest {
        topic: space,
        digest: stale,
        request: false,
    };
    outside.write(differing.clone()).await;
    // The digest asking for the member's heads travels on the writer's
    // control class, which goes ahead of the heads (`super::writer`), so
    // the two may come in either order.
    let (mut heads, mut request) = (false, false);
    while !(heads && request) {
        let next = outside
            .next_frame(LIVE_BOUND, |kind| match kind {
                RoomScopedFrameKind::Heads { scope, .. }
                    if derive_room_scope_id(scope).ok() == Some(space) =>
                {
                    Some(true)
                }
                RoomScopedFrameKind::HeadsDigest {
                    topic,
                    request: true,
                    ..
                } if *topic == space => Some(false),
                _ => None,
            })
            .await;
        match next {
            Some(true) => heads = true,
            Some(false) => request = true,
            None => break,
        }
    }
    assert!(
        heads,
        "the owner never answered a differing digest with its heads"
    );
    assert!(request, "the owner never asked for the member's heads");
    outside.write(differing).await;
    let again = outside
        .next_frame(Duration::from_secs(5), |kind| Some(kind.clone()))
        .await;
    assert_eq!(
        again, None,
        "the owner answered the same topic twice in one round"
    );

    outside.stop().await;
}

/// ADR 0055 plan slice M11e: the room's digest cache follows admissions. A
/// stand-in session reads the owner's digests of the Space's and the
/// channel's topics, each equal to one read afresh from the store, and the
/// room caches both; a message the owner sends in the channel drops the
/// channel's digest once the driver takes its admission, and keeps the
/// Space's, and the channel's next digest is the new one.
#[tokio::test(start_paused = true)]
async fn heads_digest_cache_follows_admissions() {
    let owner = TestAccount::create("m11e-cache-owner").await;
    let member = TestAccount::create("m11e-cache-member").await;
    let (room_id, channel_id) = join_space_with_members(&owner, &[&member], 1_000);
    let (queue, _frames) = sync::WriterQueue::new_for_test();
    let session = SessionGossip::join(&owner.app, room_id, member.account_id(), &queue)
        .expect("register the member's stand-in session");
    let room = owner
        .app
        .scoped_room_runtime
        .gossip_room(&owner.app, room_id)
        .expect("the room's gossip driver");
    settle().await;
    let store = owner.app.store();
    let space = space_topic(room_id);
    let channel = channel_topic(room_id, channel_id);

    let space_digest = session
        .heads_digest(store, room_id, space)
        .expect("digest the Space's topic");
    let channel_digest = session
        .heads_digest(store, room_id, channel)
        .expect("digest the channel's topic");
    assert_eq!(space_digest, digest_of(&owner, room_id, space));
    assert_eq!(channel_digest, digest_of(&owner, room_id, channel));
    assert_eq!(room.cached_digest(space), Some(space_digest));
    assert_eq!(room.cached_digest(channel), Some(channel_digest));

    owner
        .app
        .scoped_rooms()
        .send_text(&owner.device, room_id, channel_id, "cached", 2_000)
        .expect("the owner sends text");
    settle().await;
    assert_eq!(
        room.cached_digest(channel),
        None,
        "an admission in the channel left its digest cached"
    );
    assert_eq!(
        room.cached_digest(space),
        Some(space_digest),
        "an admission in the channel dropped the Space's digest"
    );
    let after = session
        .heads_digest(store, room_id, channel)
        .expect("digest the channel's topic again");
    assert_ne!(
        after, channel_digest,
        "the channel's digest missed the message"
    );
    assert_eq!(after, digest_of(&owner, room_id, channel));
    assert_eq!(room.cached_digest(channel), Some(after));

    drop(session);
}

/// Whether `kind` is a `WantOps` naming `operation_id`.
fn wants(kind: &RoomScopedFrameKind, operation_id: RoomOperationId) -> bool {
    matches!(
        kind,
        RoomScopedFrameKind::WantOps { operation_ids }
            if operation_ids.as_slice().contains(&operation_id)
    )
}

/// An `OpsPush` of `ops` with `objects`, as a `WantOps` is answered.
fn ops_push(
    ops: Vec<SignedRoomScopedOperation>,
    objects: Vec<RoomScopedObjectPush>,
) -> RoomScopedFrameKind {
    RoomScopedFrameKind::OpsPush {
        ops: RoomScopedOpsList::new(ops).expect("bounded operations"),
        objects: RoomScopedObjectBatch::new(objects).expect("bounded objects"),
        ext: OpsPushExt::default(),
    }
}

/// Plan slice P1: the pull path leaves an operation a neighbour announced to
/// the graft the announcement starts. The member announces a message the
/// owner lacks, then sends heads naming it: the owner grafts it from the
/// member and asks for it by no `WantOps` within the announcement's grace.
/// Once the grace has passed with nothing pushed, the same heads make the
/// owner ask for it.
#[tokio::test(start_paused = true)]
async fn announced_operation_is_not_pulled_before_its_graft_times_out() {
    let owner = TestAccount::create("p1-announced-owner").await;
    let member = TestAccount::create("p1-announced-member").await;
    let (room_id, channel_id) = join_space_with_members(&owner, &[&member], 1_000);
    open_member_lane(&owner, &member, room_id, channel_id, 2_500);
    let (message, _) = authored(&member, room_id, channel_id, "announced", 2_600);
    let message_id = message.unsigned.operation_id;
    let lane = own_lane(&member, room_id, channel_id);
    let lane_heads =
        sync::heads_frames(member.app.store(), lane).expect("read the member's lane heads");

    let network = MemoryNetwork::new();
    let mut peer = ManualPeer::connect(&network, &member, &owner, room_id, (100, 101)).await;
    let topic = channel_topic(room_id, channel_id);
    peer.write(ihave(topic, message_id)).await;
    for frame in &lane_heads {
        peer.write(frame.kind.clone()).await;
    }
    // Within the grace: the owner grafts the message, and wants nothing.
    let mut grafted = false;
    let within_grace = GOSSIP_ANNOUNCED_GRACE - Duration::from_millis(100);
    let wanted = peer
        .next_frame(within_grace, |kind| {
            grafted |= grafted_operation(kind) == Some(message_id);
            wants(kind, message_id).then_some(())
        })
        .await;
    assert!(grafted, "the owner grafts the announced message");
    assert_eq!(
        wanted, None,
        "the owner pulls an announced message before its graft could answer"
    );

    // Past the grace, with nothing pushed: the next heads round asks.
    tokio::time::sleep(Duration::from_millis(200)).await;
    for frame in lane_heads {
        peer.write(frame.kind).await;
    }
    let wanted = peer
        .next_frame(LIVE_BOUND, |kind| wants(kind, message_id).then_some(()))
        .await;
    assert!(
        wanted.is_some(),
        "the owner never asked for the message its graft did not bring"
    );

    peer.stop().await;
}

/// Plan slice P1: a nudge never sets off another. The member sends the
/// owner heads of its writer lane twice -- the second time unprompted, as a
/// nudge would be, naming a message the owner lacks -- and answers the
/// owner's `WantOps` for it. The owner admits the message, pulled on a
/// nudge, and nudges nobody: a third member, on its own session with the
/// owner, holds nothing of it before its first anti-entropy round.
#[tokio::test(start_paused = true)]
async fn operation_pulled_on_a_nudge_nudges_nobody() {
    let owner = TestAccount::create("p1-cascade-owner").await;
    let member = TestAccount::create("p1-cascade-member").await;
    let third = TestAccount::create("p1-cascade-third").await;
    let (room_id, channel_id) = join_space_with_members(&owner, &[&member, &third], 1_000);
    let opened = open_member_lane(&owner, &member, room_id, channel_id, 2_500);
    let member_lane = lane_id(&owner, room_id, channel_id, member.account_id());
    let lane = own_lane(&member, room_id, channel_id);
    let opening_heads =
        sync::heads_frames(member.app.store(), lane).expect("read the member's lane heads");

    let network = MemoryNetwork::new();
    let first_round = tokio::time::Instant::now() + sync::SCOPED_SYNC_ANTI_ENTROPY_INTERVAL;
    let (third_session, owner_session) =
        session_with_owner(&network, &third, &owner, room_id, (110, 111)).await;
    let sessions = [&third_session, &owner_session];
    assert!(
        arrives(&third, member_lane, opened, LIVE_BOUND, &sessions).await,
        "the third member never caught up on the member's writer lane"
    );
    settle().await;

    isolate_completed_opening_refresh(&third_session, &owner_session).await;

    let mut peer = ManualPeer::connect(&network, &member, &owner, room_id, (112, 113)).await;
    // The member's first heads of its lane start the owner's session, as its
    // opening round would, and name nothing the owner lacks; everything the
    // owner sends until it falls quiet is read past.
    for frame in opening_heads {
        peer.write(frame.kind).await;
    }
    let started = peer
        .next_frame(LIVE_BOUND, |kind| {
            matches!(kind, RoomScopedFrameKind::Heads { .. }).then_some(())
        })
        .await;
    assert!(started.is_some(), "the owner's session never started");
    while peer
        .next_frame(Duration::from_millis(500), |_| Some(()))
        .await
        .is_some()
    {}

    let (message, objects) = authored(&member, room_id, channel_id, "nudged", 2_600);
    let message_id = message.unsigned.operation_id;
    let nudge_heads =
        sync::heads_frames(member.app.store(), lane).expect("read the member's lane heads");
    for frame in nudge_heads {
        peer.write(frame.kind).await;
    }
    let wanted = peer
        .next_frame(LIVE_BOUND, |kind| wants(kind, message_id).then_some(()))
        .await;
    assert!(
        wanted.is_some(),
        "the owner never asked for the nudged message"
    );
    peer.write(ops_push(vec![message], objects)).await;

    let sessions = [&third_session, &owner_session, &peer.owner_session];
    assert!(
        arrives(&owner, member_lane, message_id, LIVE_BOUND, &sessions).await,
        "the owner never admitted the message it pulled"
    );
    assert_eq!(
        owner_session.exchange_status(),
        sync::OpeningStatus::Complete,
        "a changed snapshot does not undo what the opening exchanged"
    );
    let before_round = first_round
        .saturating_duration_since(tokio::time::Instant::now())
        .saturating_sub(Duration::from_secs(1));
    assert!(
        !arrives(&third, member_lane, message_id, before_round, &sessions).await,
        "the owner nudged the third member with what it pulled on a nudge"
    );

    peer.stop().await;
    let _ = third_session.stop().await;
    let _ = owner_session.stop().await;
}

/// Plan slice P1: an operation a pull response repeats that this device
/// already holds never reaches admission, and so never the room lock. The
/// member hands the owner a message by `OpsPush`, then another `OpsPush`
/// carrying it again with the next one: the owner hands each message to
/// admission once.
#[tokio::test(start_paused = true)]
async fn duplicate_in_a_pull_response_never_reaches_admission() {
    let owner = TestAccount::create("p1-duplicate-owner").await;
    let member = TestAccount::create("p1-duplicate-member").await;
    let (room_id, channel_id) = join_space_with_members(&owner, &[&member], 1_000);
    open_member_lane(&owner, &member, room_id, channel_id, 2_500);
    let (first, first_objects) = authored(&member, room_id, channel_id, "first", 2_600);
    let (second, second_objects) = authored(&member, room_id, channel_id, "second", 2_700);
    let first_id = first.unsigned.operation_id;
    let second_id = second.unsigned.operation_id;
    let member_lane = lane_id(&owner, room_id, channel_id, member.account_id());

    let network = MemoryNetwork::new();
    let mut peer = ManualPeer::connect(&network, &member, &owner, room_id, (120, 121)).await;
    peer.write(ops_push(vec![first.clone()], first_objects.clone()))
        .await;
    let sessions = [&peer.owner_session];
    assert!(
        arrives(&owner, member_lane, first_id, LIVE_BOUND, &sessions).await,
        "the owner never admitted the first message"
    );

    let mut objects = first_objects;
    objects.extend(second_objects);
    peer.write(ops_push(vec![first, second], objects)).await;
    let sessions = [&peer.owner_session];
    assert!(
        arrives(&owner, member_lane, second_id, LIVE_BOUND, &sessions).await,
        "the owner never admitted the second message"
    );
    settle().await;
    assert_eq!(
        owner.admissions_of(first_id),
        1,
        "the repeated message reached admission again"
    );
    assert_eq!(owner.admissions_of(second_id), 1);

    peer.stop().await;
}

/// Plan slice P1: a `WantOps` answer walks back only as far as what the
/// asking peer showed it holds. The owner sends three messages; the member
/// announces the second, then asks for the third: the answer carries the
/// third alone, where it would otherwise have walked back through the
/// second and the first to the lane's opening.
#[tokio::test(start_paused = true)]
async fn want_ops_answer_leaves_out_what_the_peer_showed_it_holds() {
    let owner = TestAccount::create("p1-trim-owner").await;
    let member = TestAccount::create("p1-trim-member").await;
    let (room_id, channel_id) = join_space_with_members(&owner, &[&member], 1_000);
    let mut sent = Vec::new();
    for (text, now_ms) in [("first", 1_500), ("second", 1_510), ("third", 1_520)] {
        let operation_id = owner
            .app
            .scoped_rooms()
            .send_text(&owner.device, room_id, channel_id, text, now_ms)
            .expect("the owner sends text")
            .operation_id;
        sent.push(operation_id);
    }

    let network = MemoryNetwork::new();
    let mut peer = ManualPeer::connect(&network, &member, &owner, room_id, (130, 131)).await;
    let topic = channel_topic(room_id, channel_id);
    peer.write(ihave(topic, sent[1])).await;
    let want = RoomScopedFrameKind::WantOps {
        operation_ids: RoomScopedWantOpsList::new(vec![sent[2]]).expect("one wanted id"),
    };
    peer.write(want).await;
    let answered = peer
        .next_frame(LIVE_BOUND, |kind| match kind {
            RoomScopedFrameKind::OpsPush { ops, objects, ext }
                if !ops.as_slice().is_empty()
                    || !objects.as_slice().is_empty()
                    || (ext.opening_catalog.is_none() && ext.opening_complete.is_none()) =>
            {
                Some(
                    ops.as_slice()
                        .iter()
                        .map(|operation| operation.unsigned.operation_id)
                        .collect::<Vec<_>>(),
                )
            }
            _ => None,
        })
        .await;
    assert_eq!(
        answered,
        Some(vec![sent[2]]),
        "the answer walked back past what the member showed it holds"
    );

    peer.stop().await;
}

/// Test round 1, N2: the stream window a [`StalledPeer`] leaves unread: past
/// what either side of a handshake writes before it reads, and well short of
/// one answer of [`STALLING_MESSAGES`] messages of the largest text.
const STALLED_WINDOW_BYTES: usize = 16 * 1024;

/// Test round 1, N2: how many messages of the largest text the answer that
/// holds the owner's writer carries.
const STALLING_MESSAGES: u64 = 4;

/// Test round 1, N2: how long a [`StalledPeer`] reading again waits for one
/// more frame before it takes the owner for done.
const READ_QUIET: Duration = Duration::from_secs(2);

/// Test round 1, N2: a member's side of a session with the owner, driven by
/// hand, that reads nothing until [`Self::read_all`]. Its first frame asks
/// for [`STALLING_MESSAGES`] messages of the largest text, whose answer the
/// owner's writer cannot finish through a window of [`STALLED_WINDOW_BYTES`]:
/// whatever the owner's session queues from then on waits behind it.
struct StalledPeer {
    _network: MemoryNetwork,
    _link: Arc<dyn ScopedLink>,
    send: ScopedSendStream,
    recv: ScopedRecvStream,
    /// The messages the answer holding the owner's writer carries.
    stalling: Vec<RoomOperationId>,
}

impl StalledPeer {
    /// `owner` sends the stalling messages in `channel_id` from `now_ms` on,
    /// and `member` asks for them over a fresh session; returns the member's
    /// side and the owner's session.
    async fn connect(
        owner: &TestAccount,
        member: &TestAccount,
        room_id: RoomId,
        channel_id: RoomChannelId,
        now_ms: u64,
    ) -> (Self, sync::ScopedSyncHandle) {
        let rooms = owner.app.scoped_rooms();
        let stalling: Vec<RoomOperationId> = (0..STALLING_MESSAGES)
            .map(|index| {
                let text = super::test_support::largest_text(&format!("stalling {index} "));
                rooms
                    .send_text(&owner.device, room_id, channel_id, &text, now_ms + index)
                    .expect("the owner sends a message of the largest text")
                    .operation_id
            })
            .collect();
        let network = MemoryNetwork::with_stream_window(STALLED_WINDOW_BYTES);
        let (link, _session, owner_session) =
            handshake_with_owner(&network, member, owner, room_id, (210, 211)).await;
        let (send, recv) = link.open_bi().await.expect("open the sync stream");
        let mut peer = Self {
            _network: network,
            _link: link,
            send,
            recv,
            stalling,
        };
        // The first frame starts the owner's session.
        let asked = want_ops(&peer.stalling);
        peer.write(asked).await;
        settle().await;
        (peer, owner_session)
    }

    /// Writes one frame to the owner.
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

    /// Reads everything the owner sends from now on, until its stream ends
    /// or nothing more arrives for [`READ_QUIET`]; with whether it ended.
    async fn read_all(&mut self) -> (Vec<RoomScopedFrameKind>, bool) {
        let mut frames = Vec::new();
        loop {
            let read = read_frame_generic(&mut self.recv, &[MessageType::RoomScoped], READ_QUIET);
            match read.await {
                Ok(frame) => {
                    let frame = decode_canonical_body::<RoomScopedFrame>(frame.body())
                        .expect("decode a frame");
                    frames.push(frame.kind);
                }
                Err(GenericFrameIoError::ReadTimeout) => return (frames, false),
                Err(_) => return (frames, true),
            }
        }
    }
}

/// A `WantOps` naming `operation_ids`.
fn want_ops(operation_ids: &[RoomOperationId]) -> RoomScopedFrameKind {
    // The wire list is canonical: ascending and without repeats.
    let wanted: BTreeSet<RoomOperationId> = operation_ids.iter().copied().collect();
    RoomScopedFrameKind::WantOps {
        operation_ids: RoomScopedWantOpsList::new(wanted.into_iter().collect())
            .expect("bounded wanted ids"),
    }
}

/// Every operation `frames` push, by `OpsPush` or `GossipPush`.
fn carried(frames: &[RoomScopedFrameKind]) -> BTreeSet<RoomOperationId> {
    let mut carried = BTreeSet::new();
    for kind in frames {
        match kind {
            RoomScopedFrameKind::OpsPush { ops, .. } => carried.extend(
                ops.as_slice()
                    .iter()
                    .map(|operation| operation.unsigned.operation_id),
            ),
            RoomScopedFrameKind::GossipPush { entries, .. } => carried.extend(
                entries
                    .as_slice()
                    .iter()
                    .map(|entry| entry.operation.unsigned.operation_id),
            ),
            _ => {}
        }
    }
    carried
}

/// `owner` sends three short messages in `channel_id` from `now_ms` on,
/// named after `label`; returns their ids.
fn short_messages(
    owner: &TestAccount,
    room_id: RoomId,
    channel_id: RoomChannelId,
    label: &str,
    now_ms: u64,
) -> Vec<RoomOperationId> {
    (0..3)
        .map(|index| {
            owner
                .app
                .scoped_rooms()
                .send_text(
                    &owner.device,
                    room_id,
                    channel_id,
                    &format!("{label} {index}"),
                    now_ms + index,
                )
                .expect("the owner sends text")
                .operation_id
        })
        .collect()
}

/// Whether `kind` is a `DONE` close.
fn closes_done(kind: &RoomScopedFrameKind) -> bool {
    matches!(
        kind,
        RoomScopedFrameKind::Close { code, .. } if *code == RoomScopedCloseCode::DONE
    )
}

/// Test round 1, N2: a queued answer of a channel whose access the reader
/// loses is never written, while one of a channel it keeps still is. The
/// owner's writer is held on an answer of `general`; the reader asks for
/// `secret`'s messages behind it, the owner revokes its grant there, and once
/// the reader reads again it gets the whole answer of `general` and nothing
/// of `secret`'s.
#[tokio::test(start_paused = true)]
async fn a_queued_answer_of_a_channel_the_reader_lost_is_never_written() {
    let owner = TestAccount::create("n2-revoke-owner").await;
    let reader = TestAccount::create("n2-revoke-reader").await;
    let (room_id, general) = join_space_with_members(&owner, &[&reader], 1_000);
    let reader_id = reader.account_id();
    let grantee = RoomChannelAccessGrantee::Member {
        account_id: reader_id,
        membership_operation_id: channel_lane(&owner, room_id, general, reader_id),
    };
    let rooms = owner.app.scoped_rooms();
    let secret = rooms
        .create_channel_with_access(
            &owner.device,
            room_id,
            "secret",
            &[(grantee, RoomChannelAccessMode::READ_WRITE)],
            1_500,
        )
        .expect("create the private channel");
    rooms
        .ensure_writer_lane(&owner.device, room_id, secret, 1_510)
        .expect("open the owner's lane in the private channel");
    let hidden = short_messages(&owner, room_id, secret, "secret", 1_520);

    let (mut peer, owner_session) =
        StalledPeer::connect(&owner, &reader, room_id, general, 1_600).await;
    peer.write(want_ops(&hidden)).await;
    settle().await;
    let grant = governance::state(&owner.app, room_id)
        .expect("read the Space's governance")
        .live_access_grants(secret)
        .into_iter()
        .find(|(_, (grantee, _))| {
            matches!(
                grantee,
                RoomChannelAccessGrantee::Member { account_id, .. } if *account_id == reader_id
            )
        })
        .map(|(grant, _)| grant)
        .expect("the reader's grant stands");
    rooms
        .revoke_channel_access(&owner.device, room_id, secret, grant, 2_200)
        .expect("the owner revokes the reader's grant");
    settle().await;

    let (frames, _) = peer.read_all().await;
    let carried = carried(&frames);
    assert!(
        peer.stalling.iter().all(|id| carried.contains(id)),
        "the answer of the channel the reader keeps was dropped"
    );
    assert!(
        hidden.iter().all(|id| !carried.contains(id)),
        "an answer queued before the revoke reached the reader after it"
    );

    let _ = owner_session.stop().await;
}

/// Test round 1, N2: nothing the owner queued for a member it bans is
/// written. The owner's writer is held on an answer; the member asks for
/// more behind it, the owner bans it -- which withholds every topic from the
/// session -- and stops the session as its runtime stops a removed member's.
/// The member, reading again, gets the rest of the frame being written, then
/// the `DONE` close, and nothing it asked for behind it.
#[tokio::test(start_paused = true)]
async fn nothing_queued_for_a_banned_member_is_written() {
    let owner = TestAccount::create("n2-ban-owner").await;
    let member = TestAccount::create("n2-ban-member").await;
    let (room_id, general) = join_space_with_members(&owner, &[&member], 1_000);

    let (mut peer, owner_session) =
        StalledPeer::connect(&owner, &member, room_id, general, 1_600).await;
    let later = short_messages(&owner, room_id, general, "later", 1_700);
    peer.write(want_ops(&later)).await;
    settle().await;
    owner
        .app
        .scoped_rooms()
        .ban_member(&owner.device, room_id, member.account_id(), None, 2_200)
        .expect("the owner bans the member");
    settle().await;

    // The stop cuts the queue before the member reads again.
    let stopping = tokio::spawn(owner_session.stop_revoked());
    settle().await;
    let (frames, ended) = peer.read_all().await;
    let _ = stopping.await.expect("the owner's stop does not panic");
    assert!(ended, "the owner's writer outlived the session");
    assert!(
        frames.last().is_some_and(closes_done),
        "the session's close is the last frame: {:?}",
        frames.last()
    );
    let carried = carried(&frames);
    assert!(
        later.iter().all(|id| !carried.contains(id)),
        "an answer queued before the ban reached the banned member"
    );
}

/// Owner decision 2026-11-19 (SEC-1): a kick stops honest peers serving the
/// removed member at once -- it is in no visible scope -- and the writer
/// drops every frame queued for it.
#[tokio::test(start_paused = true)]
async fn a_kicked_member_is_served_no_scope_and_its_queued_answer_is_cut() {
    use hub_core::room_scope::RoomScopeKind;

    let owner = TestAccount::create("sec1-kick-serve-owner").await;
    let member = TestAccount::create("sec1-kick-serve-member").await;
    let (room_id, general) = join_space_with_members(&owner, &[&member], 1_000);
    let visible = sync::visible_scopes_for_peer(&owner.app, room_id, member.account_id())
        .expect("read the member's visible scopes");
    assert!(
        visible.iter().any(|scope| {
            scope.kind == RoomScopeKind::CHANNEL_AUTHORITY && scope.channel_id == Some(general)
        }),
        "a member reads the channel before the kick: {visible:?}"
    );

    let (mut peer, owner_session) =
        StalledPeer::connect(&owner, &member, room_id, general, 1_600).await;
    let later = short_messages(&owner, room_id, general, "later", 1_700);
    peer.write(want_ops(&later)).await;
    settle().await;
    owner
        .app
        .scoped_rooms()
        .kick_member(&owner.device, room_id, member.account_id(), 2_200)
        .expect("the owner kicks the member");
    settle().await;
    let visible = sync::visible_scopes_for_peer(&owner.app, room_id, member.account_id())
        .expect("read the kicked member's visible scopes");
    assert!(
        visible.is_empty(),
        "a kicked member may see no scope: {visible:?}"
    );

    let stopping = tokio::spawn(owner_session.stop_revoked());
    settle().await;
    let (frames, ended) = peer.read_all().await;
    let _ = stopping.await.expect("the owner's stop does not panic");
    assert!(ended, "the owner's writer outlived the session");
    assert!(
        frames.last().is_some_and(closes_done),
        "the session's close is the last frame: {:?}",
        frames.last()
    );
    let carried = carried(&frames);
    assert!(
        later.iter().all(|id| !carried.contains(id)),
        "an answer queued before the kick reached the kicked member"
    );
}

/// Test round 1, N2: stopping a session for its peer's lost authority -- as
/// the runtime stops a revoked device's, with no topic withheld -- cuts what
/// its writer still holds, whatever its class. The owner's writer is held on
/// an answer, the member asks for more behind it, and the session is stopped
/// so: the member, reading again, gets the rest of the frame being written,
/// then the `DONE` close, and nothing it asked for behind it.
#[tokio::test(start_paused = true)]
async fn a_revoked_stop_cuts_the_queue_and_closes_next() {
    let owner = TestAccount::create("n2-cut-owner").await;
    let member = TestAccount::create("n2-cut-member").await;
    let (room_id, general) = join_space_with_members(&owner, &[&member], 1_000);

    let (mut peer, owner_session) =
        StalledPeer::connect(&owner, &member, room_id, general, 1_600).await;
    let later = short_messages(&owner, room_id, general, "later", 1_700);
    peer.write(want_ops(&later)).await;
    settle().await;

    // The stop cuts the queue before the member reads again.
    let stopping = tokio::spawn(owner_session.stop_revoked());
    settle().await;
    let (frames, ended) = peer.read_all().await;
    let _ = stopping.await.expect("the owner's stop does not panic");
    assert!(ended, "the owner's writer outlived the session");
    assert!(
        frames.last().is_some_and(closes_done),
        "the session's close is the last frame: {:?}",
        frames.last()
    );
    let carried = carried(&frames);
    assert!(
        later.iter().all(|id| !carried.contains(id)),
        "an answer queued before the stop reached the peer"
    );
}

/// Test round 1, N2: a session's writer ends once its session stopped and
/// the wait for it is over, whatever it still holds. The owner's writer is
/// held on an answer, the member asks for more behind it, and the owner stops
/// the session while the member reads nothing; the member, reading only once
/// the wait is over, finds the stream ended and nothing it asked for behind
/// the held answer.
#[tokio::test(start_paused = true)]
async fn a_held_writer_ends_at_its_wait_timeout() {
    let owner = TestAccount::create("n2-timeout-owner").await;
    let member = TestAccount::create("n2-timeout-member").await;
    let (room_id, general) = join_space_with_members(&owner, &[&member], 1_000);

    let (mut peer, owner_session) =
        StalledPeer::connect(&owner, &member, room_id, general, 1_600).await;
    let later = short_messages(&owner, room_id, general, "later", 1_700);
    peer.write(want_ops(&later)).await;
    settle().await;

    let _ = owner_session.stop().await;
    tokio::time::sleep(Duration::from_secs(1)).await;
    let (frames, ended) = peer.read_all().await;
    assert!(ended, "the owner's writer outlived its wait");
    let carried = carried(&frames);
    assert!(
        later.iter().all(|id| !carried.contains(id)),
        "the writer went on writing after its session ended"
    );
}

/// Test round 1, N2: a writer queue takes no frame showing a topic the peer
/// may no longer read -- one naming the topic, or an answer carrying one of
/// its operations -- until the peer reads it again, and still takes frames
/// of every other topic.
#[tokio::test(start_paused = true)]
async fn a_withheld_topic_is_refused_until_released() {
    let owner = TestAccount::create("n2-withheld-owner").await;
    let (room_id, channel_id) = join_space_with_members(&owner, &[], 1_000);
    let (message, objects) = authored(&owner, room_id, channel_id, "withheld", 2_000);
    let topic = channel_topic(room_id, channel_id);
    let frame = |kind: RoomScopedFrameKind| RoomScopedFrame {
        version: WireVersion::new(),
        kind,
    };
    let answer = frame(ops_push(vec![message], objects));
    let prune = frame(RoomScopedFrameKind::GossipPrune { topic });
    let space_prune = frame(RoomScopedFrameKind::GossipPrune {
        topic: space_topic(room_id),
    });

    let (queue, _frames) = sync::WriterQueue::new_for_test();
    queue.withhold_topics(&[topic]);
    assert!(
        !queue
            .enqueue_required(answer.clone())
            .expect("encode the answer"),
        "an answer carrying an operation of a withheld topic was taken"
    );
    assert!(
        !queue
            .enqueue_control(prune.clone())
            .expect("encode the prune"),
        "a frame naming a withheld topic was taken"
    );
    assert!(
        queue
            .enqueue_control(space_prune)
            .expect("encode the prune"),
        "a frame of another topic was refused"
    );

    queue.release_topics(&[topic]);
    assert!(
        queue.enqueue_required(answer).expect("encode the answer"),
        "an answer of a released topic was refused"
    );
    assert!(
        queue.enqueue_control(prune).expect("encode the prune"),
        "a frame naming a released topic was refused"
    );
}

/// A removed peer's session ends with the frames that removed it, written
/// right before the `DONE` close, though every topic of its Space is withheld
/// from it by then.
#[tokio::test(start_paused = true)]
async fn a_removal_cut_writes_its_last_frames_before_the_close_withheld_or_not() {
    let owner = TestAccount::create("removal-cut-owner").await;
    let (room_id, channel_id) = join_space_with_members(&owner, &[], 1_000);
    let (message, objects) = authored(&owner, room_id, channel_id, "removal", 2_000);
    let topic = channel_topic(room_id, channel_id);
    let last = RoomScopedFrame {
        version: WireVersion::new(),
        kind: ops_push(vec![message], objects),
    };

    let (queue, mut written) = sync::WriterQueue::new_for_test();
    queue.withhold_topics(&[topic, space_topic(room_id)]);
    queue.cut_handle().cut_after(vec![last.clone()]);

    let mut frames = Vec::new();
    while let Ok(queued) = written.try_recv() {
        frames.push(queued.frame.kind);
    }
    assert_eq!(frames.len(), 2, "the last frame and the close: {frames:?}");
    assert_eq!(frames[0], last.kind, "the removal is written first");
    assert!(closes_done(&frames[1]), "then the close: {:?}", frames[1]);
}

/// F1: the old session registered before the third member opened its lane.
/// Its graft must get a GossipPush, not an OpsPush from a later repair.
#[tokio::test(start_paused = true)]
async fn a_graft_for_a_lane_opened_after_the_session_registered_is_answered() {
    const LINK: Duration = Duration::from_millis(50);
    const TWO_RTT: Duration = Duration::from_millis(200);
    let owner = TestAccount::create("f1-old-session-owner").await;
    let member = TestAccount::create("f1-old-session-member").await;
    let third = TestAccount::create("f1-new-lane-author").await;
    let (room_id, channel_id) = join_space_with_members(&owner, &[&member, &third], 1_000);
    let network = MemoryNetwork::new().with_link_delay(LINK);
    let mut peer = ManualPeer::connect(&network, &member, &owner, room_id, (180, 181)).await;
    let topic = channel_topic(room_id, channel_id);
    peer.write(graft(topic, None)).await;
    assert!(
        peer.next_frame(LIVE_BOUND, |kind| matches!(
            kind,
            RoomScopedFrameKind::Heads { .. }
        )
        .then_some(()))
            .await
            .is_some()
    );
    settle().await;
    let opened = open_member_lane(&owner, &third, room_id, channel_id, 2_000);
    settle().await;
    let began = tokio::time::Instant::now();
    peer.write(graft(topic, Some(opened))).await;
    assert_eq!(
        peer.next_frame(TWO_RTT.saturating_sub(began.elapsed()), |kind| {
            pushed_round(kind, opened).filter(|round| *round == GRAFT_ROUND)
        })
        .await,
        Some(GRAFT_ROUND),
        "a new lane is answered by the old session's actual GossipPush before repair grace"
    );
    assert!(began.elapsed() <= TWO_RTT);
    assert!(began.elapsed() < GOSSIP_ANNOUNCED_GRACE);
    peer.stop().await;
}

/// An archived channel keeps the authority topic but intentionally no writer
/// lanes. A late signed lane operation must not demand repeated reader refresh.
#[tokio::test(start_paused = true)]
async fn an_archived_channels_authority_only_topic_does_not_refresh_for_late_writer_operations() {
    let owner = TestAccount::create("f1-archived-owner").await;
    let member = TestAccount::create("f1-archived-member").await;
    let (room_id, channel_id) = join_space_with_members(&owner, &[&member], 1_000);
    open_member_lane(&owner, &member, room_id, channel_id, 2_000);
    let (late, _) = authored(&member, room_id, channel_id, "late history", 2_100);
    let scope = late.unsigned.id_body.scope;
    let lane = derive_room_scope_id(&scope).unwrap();
    let topic = channel_topic(room_id, channel_id);
    assert!(super::gossip::writer_lane_channel_is_live(
        &owner.app, &scope
    ));
    assert!(
        sync::visible_scopes_for_peer(&owner.app, room_id, member.account_id())
            .unwrap()
            .iter()
            .any(|visible| derive_room_scope_id(visible).unwrap() == lane)
    );
    owner
        .app
        .scoped_rooms()
        .archive_channel(&owner.device, room_id, channel_id, 2_200)
        .unwrap();
    let visible = sync::visible_scopes_for_peer(&owner.app, room_id, member.account_id()).unwrap();
    assert!(
        visible
            .iter()
            .any(|scope| derive_room_scope_id(scope).unwrap() == topic),
        "deletion authority still travels on the channel topic"
    );
    assert!(
        !visible
            .iter()
            .any(|scope| derive_room_scope_id(scope).unwrap() == lane),
        "archived content is deliberately not readable"
    );
    let state = governance::state(&owner.app, room_id).unwrap();
    assert!(
        state.is_member(member.account_id()),
        "current membership is unchanged"
    );
    assert!(
        state
            .channel_lane_basis(channel_id, member.account_id())
            .is_some(),
        "the access basis remains; archive is the cause"
    );
    for _ in 0..3 {
        assert!(
            !super::gossip::writer_lane_channel_is_live(&owner.app, &late.unsigned.id_body.scope),
            "late writer content cannot request an unproductive reader refresh"
        );
    }
}

/// Cache-only growth cannot send Heads that pull MESSAGE ahead of ANCHORED.
#[tokio::test(start_paused = true)]
async fn a_new_lane_anchor_and_message_are_pushed_without_growth_heads_repair() {
    const LINK: Duration = Duration::from_millis(50);
    const TWO_RTT: Duration = Duration::from_millis(200);
    let owner = TestAccount::create("f1-anchor-order-owner").await;
    let member = TestAccount::create("f1-anchor-order-member").await;
    let (room, channel) = join_space_with_members(&owner, &[&member], 1_000);
    let network = MemoryNetwork::new().with_link_delay(LINK);
    let (member_session, owner_session) =
        session_with_owner(&network, &member, &owner, room, (184, 185)).await;
    let warm = send(&owner, room, channel, "ready");
    assert!(
        arrives(
            &member,
            derive_room_scope_id(&own_lane(&owner, room, channel)).unwrap(),
            warm,
            LIVE_BOUND,
            &[&member_session, &owner_session]
        )
        .await
    );
    // Drain the finite initial handshake/head round, unrelated to new-lane growth.
    tokio::time::sleep(LINK * 4).await;
    let _ = sync::take_written_frames();
    let mut live = owner.app.scoped_room_runtime.subscribe_live(room);
    let began = tokio::time::Instant::now();
    let message = send(&member, room, channel, "new lane");
    let scope = own_lane(&member, room, channel);
    let scope_id = derive_room_scope_id(&scope).unwrap();
    let signed = authoring::find_scope_operation(member.app.store(), scope, message)
        .unwrap()
        .unwrap();
    let previous = signed.unsigned.id_body.previous_operation_id.unwrap();
    let anchor = authoring::find_scope_operation(member.app.store(), scope, previous)
        .unwrap()
        .unwrap();
    assert_eq!(
        hub_core::room_scoped_writer::room_scoped_writer_action_kind(&anchor).unwrap(),
        hub_core::room_scoped_writer::RoomScopedWriterActionKind::ANCHORED
    );
    assert!(
        arrives(
            &owner,
            scope_id,
            message,
            TWO_RTT,
            &[&member_session, &owner_session]
        )
        .await
    );
    assert!(holds(&owner, scope_id, previous));
    assert!(began.elapsed() <= TWO_RTT && began.elapsed() < GOSSIP_ANNOUNCED_GRACE);
    let mut pushed = BTreeSet::new();
    while let Ok(admission) = live.try_recv() {
        for operation in admission.operations {
            if matches!(
                operation.path,
                super::registry::ScopedAdmissionPath::Pushed { .. }
            ) {
                pushed.insert(operation.operation.unsigned.operation_id);
            }
        }
    }
    assert!(
        pushed.contains(&previous) && pushed.contains(&message),
        "both causal entries use actual GossipPush admission"
    );
    let written = sync::take_written_frames();
    assert_eq!(
        written.heads, 0,
        "cache freshness must not advertise store's later message heads"
    );
    assert_eq!(written.wants, 0);
    assert_eq!(written.ops_pushes, 0);
    let _ = member_session.stop().await;
    let _ = owner_session.stop().await;
}

/// Cross-peer first repair: a requester lacks the author's new chain. The
/// responder already holds its initial ANCHORED and message, so the first real
/// WantOps answer must be directly admissible before the slower gossip copy.
#[tokio::test(start_paused = true)]
async fn first_wantops_for_a_message_carries_its_held_initial_anchor() {
    let relay = TestAccount::create("first-anchor-relay").await;
    let author = TestAccount::create("first-anchor-author").await;
    let requester = TestAccount::create("first-anchor-requester").await;
    let (room, channel) = join_space_with_members(&relay, &[&author, &requester], 1_000);
    // Populate only pre-existing prerequisites; neither observer has the author's new lane.
    for observer in [&author, &requester] {
        for scope in [
            authoring::space_scope(room),
            authoring::channel_scope(room, channel),
            own_lane(&relay, room, channel),
        ] {
            let report = observer
                .app
                .scoped_rooms()
                .import_operations(
                    room,
                    authoring::fetch_scope_operations(relay.app.store(), scope).unwrap(),
                    Vec::new(),
                )
                .unwrap();
            assert!(report.rejected.is_empty());
            assert!(report.pending.is_empty());
        }
    }
    let (message, objects) = authored(&author, room, channel, "cross-peer initial reply", 2_500);
    let message_id = message.unsigned.operation_id;
    let previous = message.unsigned.id_body.previous_operation_id.unwrap();
    let scope = own_lane(&author, room, channel);
    let scope_id = derive_room_scope_id(&scope).unwrap();
    let anchor = authoring::find_scope_operation(author.app.store(), scope, previous)
        .unwrap()
        .unwrap();
    assert!(anchor.unsigned.id_body.previous_operation_id.is_none());
    assert_eq!(
        hub_core::room_scoped_writer::room_scoped_writer_action_kind(&anchor).unwrap(),
        hub_core::room_scoped_writer::RoomScopedWriterActionKind::ANCHORED
    );
    let stored_objects = objects
        .into_iter()
        .map(|object| RoomScopedAdmissionObject {
            commitment: object.commitment,
            ciphertext: object.ciphertext.into_inner(),
        })
        .collect();
    let report = relay
        .app
        .scoped_rooms()
        .import_operations(room, vec![anchor, message.clone()], stored_objects)
        .unwrap();
    assert!(report.rejected.is_empty());
    assert!(report.pending.is_empty());
    assert!(!holds(&requester, scope_id, previous));
    assert!(!holds(&requester, scope_id, message_id));
    let network = MemoryNetwork::new().with_link_delay(Duration::from_millis(50));
    let mut peer = ManualPeer::connect(&network, &requester, &relay, room, (186, 187)).await;
    let began = tokio::time::Instant::now();
    peer.write(RoomScopedFrameKind::WantOps {
        operation_ids: RoomScopedWantOpsList::new(vec![message_id]).unwrap(),
    })
    .await;
    let (ops, objects) = peer
        .next_frame(GOSSIP_ANNOUNCED_GRACE, |kind| match kind {
            RoomScopedFrameKind::OpsPush { ops, objects, .. }
                if ops
                    .as_slice()
                    .iter()
                    .any(|op| op.unsigned.operation_id == message_id) =>
            {
                Some((ops.as_slice().to_vec(), objects.as_slice().to_vec()))
            }
            _ => None,
        })
        .await
        .expect("first authenticated WantOps reply");
    assert_eq!(
        ops.iter()
            .map(|op| op.unsigned.operation_id)
            .collect::<Vec<_>>(),
        vec![previous, message_id]
    );
    let objects = objects
        .into_iter()
        .map(|object| RoomScopedAdmissionObject {
            commitment: object.commitment,
            ciphertext: object.ciphertext.into_inner(),
        })
        .collect();
    let report = requester
        .app
        .scoped_rooms()
        .import_operations(room, ops, objects)
        .unwrap();
    assert!(report.rejected.is_empty());
    assert!(
        report.pending.is_empty(),
        "first answer must not wait for another peer's anchor"
    );
    assert!(holds(&requester, scope_id, previous));
    assert!(holds(&requester, scope_id, message_id));
    assert!(began.elapsed() < GOSSIP_ANNOUNCED_GRACE);
    peer.stop().await;
    // The retained body below a new floor must never be used by this shortcut.
    // A new real session has no held/sent positions, so the floor is the guard.
    relay
        .app
        .store()
        .set_room_scoped_lane_floor(
            scope_id,
            message.unsigned.id_body.author_device_id,
            message.unsigned.id_body.author_device_generation,
            hub_store::RoomScopedLaneFloor::at(&message),
        )
        .unwrap();
    assert!(
        holds(&relay, scope_id, previous),
        "fixture keeps anchor bytes to prove the floor guard"
    );
    let mut fresh_peer = ManualPeer::connect(&network, &requester, &relay, room, (188, 189)).await;
    fresh_peer
        .write(RoomScopedFrameKind::WantOps {
            operation_ids: RoomScopedWantOpsList::new(vec![message_id]).unwrap(),
        })
        .await;
    let ids = fresh_peer
        .next_frame(LIVE_BOUND, |kind| match kind {
            RoomScopedFrameKind::OpsPush { ops, .. }
                if ops
                    .as_slice()
                    .iter()
                    .any(|op| op.unsigned.operation_id == message_id) =>
            {
                Some(
                    ops.as_slice()
                        .iter()
                        .map(|op| op.unsigned.operation_id)
                        .collect::<Vec<_>>(),
                )
            }
            _ => None,
        })
        .await
        .expect("reply at held floor");
    assert_eq!(
        ids,
        vec![message_id],
        "first-answer shortcut must not cross the generation's held floor"
    );
    fresh_peer.stop().await;
}

/// Full dispatch, authenticated handshake, have/want, durable receipt and the
/// live local-admission trigger; MemoryNetwork never contacts a real server.
#[tokio::test]
async fn reporting_two_account_session_dispatches_live_report_and_receipt() {
    use hub_core::{
        bounded::{BoundedString, BoundedVec},
        reporting::ReportStatement,
    };
    let owner = TestAccount::create("report-session-owner").await;
    let member = TestAccount::create("report-session-member").await;
    let (room, _channel) = join_space_with_members(&owner, &[&member], 1000);
    let network = MemoryNetwork::new();
    let (member_session, owner_session) =
        session_with_owner(&network, &member, &owner, room, (166, 167)).await;
    settle().await;
    let at = super::voice_presence::presence_now_ms().unwrap();
    let id = member
        .app
        .scoped_rooms()
        .submit_report(
            &member.device,
            ReportStatement {
                version: WireVersion::new(),
                room_id: room,
                reporter: member.account_id(),
                device_id: member.device.device_id(),
                device_generation: member.device.generation(),
                author_manifest_id: member
                    .app
                    .scoped_rooms()
                    .resolve_authority(room, member.account_id())
                    .unwrap()
                    .current_manifest()
                    .manifest_id,
                nonce: [1; 16],
                created_at_ms: at,
                target_kind: 2,
                target_account: Some(AccountId::from_bytes([99; 32])),
                channel_id: None,
                message_id: None,
                reason: 1,
                note: BoundedString::new("session evidence".into()).unwrap(),
                evidence: BoundedVec::new(vec![]).unwrap(),
                ext: Default::default(),
            },
            at,
        )
        .unwrap();
    tokio::time::timeout(Duration::from_secs(15), async {
        loop {
            if owner
                .app
                .store()
                .private_report_meta(room, id)
                .unwrap()
                .is_some()
                && !member
                    .app
                    .store()
                    .private_report_meta(room, id)
                    .unwrap()
                    .unwrap()
                    .receipts
                    .is_empty()
            {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("live report reaches moderator and is durably acknowledged");
    member_session.stop().await.unwrap();
    owner_session.stop().await.unwrap();
}

#[tokio::test]
async fn reporting_tick_does_not_reoffer_and_older_peer_unsupported_stops_admissions() {
    use hub_core::{
        bounded::{BoundedString, BoundedVec},
        reporting::ReportStatement,
    };
    let owner = TestAccount::create("report-tick-owner").await;
    let member = TestAccount::create("report-tick-peer").await;
    let (room, _) = join_space_with_members(&owner, &[&member], 1000);
    owner
        .app
        .scoped_rooms()
        .appoint_admin(&owner.device, room, member.account_id(), 1200)
        .unwrap();
    assert!(super::reporting::is_report_moderator(
        &governance::state(&owner.app, room).unwrap(),
        member.account_id(),
    ));
    let network = MemoryNetwork::new();
    let mut peer = ManualPeer::connect(&network, &member, &owner, room, (168, 169)).await;
    // ManualPeer starts the owner's stream only when it writes its first frame.
    // An unrelated unsupported notice is a harmless, well-formed opener.
    peer.write(RoomScopedFrameKind::Unsupported { kind: 999 })
        .await;
    settle().await;
    let submit = |nonce| {
        let at = super::voice_presence::presence_now_ms().unwrap();
        owner
            .app
            .scoped_rooms()
            .submit_report(
                &owner.device,
                ReportStatement {
                    version: WireVersion::new(),
                    room_id: room,
                    reporter: owner.account_id(),
                    device_id: owner.device.device_id(),
                    device_generation: owner.device.generation(),
                    author_manifest_id: owner
                        .app
                        .scoped_rooms()
                        .resolve_authority(room, owner.account_id())
                        .unwrap()
                        .current_manifest()
                        .manifest_id,
                    nonce: [nonce; 16],
                    created_at_ms: at,
                    target_kind: 2,
                    target_account: Some(AccountId::from_bytes([99; 32])),
                    channel_id: None,
                    message_id: None,
                    reason: 1,
                    note: BoundedString::new(String::new()).unwrap(),
                    evidence: BoundedVec::new(vec![]).unwrap(),
                    ext: Default::default(),
                },
                at,
            )
            .unwrap()
    };
    let first = submit(1);
    peer.next_frame(LIVE_BOUND, |kind| match kind {
        RoomScopedFrameKind::ReportExchange { offers, .. }
            if offers.as_slice().iter().any(|o| o.id == first) =>
        {
            Some(())
        }
        _ => None,
    })
    .await
    .expect("local admission offers its id");
    assert!(!peer.owner_session.is_finished());
    while peer.frames.try_recv().is_ok() {}
    tokio::time::pause();
    tokio::time::advance(sync::SCOPED_SYNC_ANTI_ENTROPY_INTERVAL).await;
    settle().await;
    tokio::time::resume();
    peer.next_frame(LIVE_BOUND, |kind| match kind {
        RoomScopedFrameKind::ReportExchange { .. } | RoomScopedFrameKind::ReportRelay { .. } => {
            panic!("repair tick repeated reports")
        }
        RoomScopedFrameKind::HeadsDigest { .. } => Some(()),
        _ => None,
    })
    .await
    .expect("the ordinary repair tick ran");
    assert!(
        !peer.owner_session.is_finished(),
        "idle assertion requires a live session"
    );
    peer.write(RoomScopedFrameKind::Unsupported { kind: 65 })
        .await;
    settle().await;
    let second = submit(2);
    assert!(
        peer.next_frame(Duration::from_millis(700), |kind| matches!(
            kind,
            RoomScopedFrameKind::ReportExchange { .. } | RoomScopedFrameKind::ReportRelay { .. }
        )
        .then_some(()))
            .await
            .is_none(),
        "an old peer's refusal suppresses later reporting offers"
    );
    assert!(
        owner
            .app
            .store()
            .private_report_meta(room, second)
            .unwrap()
            .is_some(),
        "unsupported peers leave the durable outbox pending"
    );
    peer.stop().await;
}
