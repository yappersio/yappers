//! In-process tests for ADR 0055 plan slice M11c: live fan-out by gossip
//! ([`super::gossip`]) over `hub_net::scoped_link::MemoryNetwork` with a
//! paused clock, every session under test switched to gossip. Most tests
//! drive one member's side of a session by hand ([`ManualPeer`]): a real
//! S11a handshake with the owner, whose own session runs the real sync loop,
//! then gossip frames written straight onto the sync stream and every frame
//! the owner sends read back, so a test sees exactly what the owner's gossip
//! driver answers. The twenty-member test runs full session runtimes
//! instead.
//!
//! `TestAccount`, `dial_pair`, `invite_and_join`, `join_space_with_members`,
//! `channel_lane`, `settle` and `test_now_ms` are trimmed copies of
//! `sync_tests.rs`'s and `session_runtime_tests.rs`'s own helpers, per those
//! modules' convention of copying rather than sharing across sibling test
//! modules. The twenty-member test authors against [`test_now_ms`], since a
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
    room_scoped_operation::SignedRoomScopedOperation,
    room_scoped_session::{
        ROOM_SCOPED_SESSION_ALPN, RoomScopedFrame, RoomScopedFrameKind,
        RoomScopedGossipAnnouncement, RoomScopedGossipAnnouncements, RoomScopedGossipPushEntries,
        RoomScopedGossipPushEntry, RoomScopedObjectBatch, RoomScopedObjectPush,
    },
    wire::{Ed25519Signature, WireVersion},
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
    EstablishedScopedSession, ScopedRoomSessionRuntime, authoring,
    gossip::{ScopedLiveFanout, SeenState},
    scoped_session_accept, scoped_session_initiate, sync,
};

/// Bound on waiting for what the live path delivers: well inside
/// `SCOPED_SYNC_ANTI_ENTROPY_INTERVAL`, so no heads round can be what
/// delivered it.
const LIVE_BOUND: Duration = Duration::from_secs(10);

/// Bound on what the twenty-member test waits for, anti-entropy included,
/// in virtual time.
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

    /// Every session this account starts from now on runs gossip.
    fn run_gossip(&self) {
        self.app
            .scoped_rooms()
            .set_live_fanout(ScopedLiveFanout::Gossip);
    }

    /// How many times arrivals have handed `operation_id` to this account's
    /// admission.
    fn admissions_of(&self, operation_id: RoomOperationId) -> u64 {
        self.app.scoped_room_runtime.admissions_of(operation_id)
    }
}

/// Derives a valid Iroh endpoint identity from a byte seed, along with the
/// raw `hub-core` identity `MemoryNetwork` keys endpoints by.
fn endpoint_id_from_seed(seed: u8) -> (iroh::EndpointId, hub_core::ids::IrohEndpointId) {
    let secret = iroh::SecretKey::from_bytes(&[seed; 32]);
    let public = secret.public();
    let core_id = hub_core::ids::IrohEndpointId::from_bytes(*public.as_bytes());
    (public, core_id)
}

/// One connected pair of `ScopedLink`s over `network`: the dialer's own link
/// and the link the listener accepted.
async fn dial_pair(
    network: &MemoryNetwork,
    dialer_seed: u8,
    listener_seed: u8,
) -> (Arc<dyn ScopedLink>, Arc<dyn ScopedLink>) {
    let (listener_public, listener_id) = endpoint_id_from_seed(listener_seed);
    let (_dialer_public, dialer_id) = endpoint_id_from_seed(dialer_seed);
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
                member.account_id(),
                accept_operation_id,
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
    let state = authoring::fetch_state(
        &account.app,
        room_id,
        &[
            authoring::space_scope(room_id),
            authoring::channel_scope(room_id, channel_id),
        ],
    )
    .expect("fold space and channel state");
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
/// `owner`'s Space and channel history and opens its own writer lane, and
/// `owner` imports that lane's opening, so a message `member` sends next is
/// admissible at `owner` the moment it arrives. Returns the opening's id.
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
    seeds: (u8, u8),
) -> (
    Arc<dyn ScopedLink>,
    EstablishedScopedSession,
    sync::ScopedSyncHandle,
) {
    let (member_link, owner_link) = dial_pair(network, seeds.0, seeds.1).await;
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

    owner.run_gossip();
    third.run_gossip();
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
/// topic's tree. The flood stays the default until switched.
#[tokio::test(start_paused = true)]
async fn duplicate_gossip_push_is_admitted_once_and_prunes_its_sender() {
    let owner = TestAccount::create("m11c-duplicate-owner").await;
    let member = TestAccount::create("m11c-duplicate-member").await;
    let (room_id, channel_id) = join_space_with_members(&owner, &[&member], 1_000);
    open_member_lane(&owner, &member, room_id, channel_id, 2_500);
    let (message, objects) = authored(&member, room_id, channel_id, "twice", 2_600);
    let member_lane = lane_id(&owner, room_id, channel_id, member.account_id());

    assert_eq!(
        owner.app.scoped_room_runtime.live_fanout(),
        ScopedLiveFanout::Flood,
        "the flood is the default"
    );
    owner.run_gossip();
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

    owner.run_gossip();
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

/// ADR 0055 plan slice M11c: a graft for an operation the fan-out core no
/// longer caches -- pushed to the member when the owner authored it, then
/// kept past the core's 30 s message cache -- is answered from the store.
#[tokio::test(start_paused = true)]
async fn stale_gossip_graft_is_served_from_the_store() {
    let owner = TestAccount::create("m11c-graft-owner").await;
    let member = TestAccount::create("m11c-graft-member").await;
    let (room_id, channel_id) = join_space_with_members(&owner, &[&member], 1_000);

    owner.run_gossip();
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

    owner.run_gossip();
    third.run_gossip();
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
    // `second` waits on `first`, which the owner asks the member for.
    let wanted = peer
        .next_frame(LIVE_BOUND, |kind| match kind {
            RoomScopedFrameKind::WantOps { operation_ids } => {
                Some(operation_ids.as_slice().to_vec())
            }
            _ => None,
        })
        .await;
    assert_eq!(wanted, Some(vec![first_id]));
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

/// ADR 0055 plan slice M11c: a Space of 20 members (the owner plus 19), each
/// on its own session runtime under owner decision 24's default fan-out and
/// running gossip, delivers the owner's messages to every member at no more
/// than 1.3 admissions per member per message -- under the flood a member
/// admits each about once per session it holds. An admission is one
/// hand-off of a counted message to a member's admission, by any path, so
/// history a member may still be pulling does not count. A warm-up message
/// comes first, so every member has caught up on the channel's history and
/// the trees have formed from its broadcast; each counted message then
/// reaches every member before the next is sent.
#[tokio::test(start_paused = true)]
async fn twenty_member_space_gossips_within_the_admission_budget() {
    const MEMBERS: usize = 19;
    const MESSAGES: usize = 5;
    let owner = TestAccount::create("m11c-twenty-owner").await;
    let mut members = Vec::with_capacity(MEMBERS);
    for index in 0..MEMBERS {
        members.push(TestAccount::create(&format!("m11c-twenty-member-{index}")).await);
    }
    let member_refs: Vec<&TestAccount> = members.iter().collect();
    let (room_id, channel_id) = join_space_with_members(&owner, &member_refs, test_now_ms());
    for account in std::iter::once(&owner).chain(&members) {
        account.run_gossip();
    }

    let network = MemoryNetwork::new();
    let runtimes: Vec<ScopedRoomSessionRuntime> = std::iter::once(&owner)
        .chain(&members)
        .map(|account| {
            ScopedRoomSessionRuntime::spawn(
                Arc::clone(&account.app),
                account.identity,
                Arc::clone(&account.device),
                network.dialer(account.endpoint_id()) as Arc<dyn ScopedDialer>,
                network.listen(account.endpoint_id(), ROOM_SCOPED_SESSION_ALPN)
                    as Arc<dyn ScopedListener>,
            )
        })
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
