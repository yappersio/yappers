//! In-process tests for ADR 0055 plan slice S46g (the S46 design's sections
//! 3.7 and 6.1): topic pulls, `WantOps` answered per lane chain, and the
//! channel objects a reader holds publications without (O3), over
//! `hub_net::scoped_link::MemoryNetwork` with a paused clock. Two sides of a
//! session each run the real sync loop, bar the tests that drive one side's
//! requests by hand (`sync::PullProbe`, `sync::serve_want_ops_for_test`,
//! and a peer writing frames straight onto the sync stream).
//!
//! `TestAccount`, `dial_pair`, `invite_and_join`, `join_space_with_members`,
//! `handshake_with_owner` and the waits are trimmed copies of
//! `gossip_tests.rs`'s own helpers, per the convention of copying rather
//! than sharing across sibling test modules. The sessions' handshakes pass
//! their own clock, so every test authors against small constants.

use std::{
    collections::BTreeSet,
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
    time::Duration,
};

use hub_core::{
    channel_object::derive_channel_object_commitment_digest,
    channel_publication::decode_scoped_channel_publication,
    codec::{decode_canonical_body, encode_canonical_body},
    ids::{AccountId, RoomChannelId, RoomId, RoomOperationId, RoomScopeId},
    message::MessageType,
    room_operation::RoomOperationKind,
    room_permissions::{RoomHistoryEntitlement, RoomPermissions},
    room_scope::{RoomScopeIdBody, derive_room_scope_id},
    room_scoped_control::{RoomChannelAccessGrantee, RoomChannelAccessMode, RoomChannelType},
    room_scoped_operation::{
        RoomScopedOperationUnsigned, SignedRoomScopedOperation, derive_room_scoped_operation_id,
    },
    room_scoped_session::{
        ROOM_SCOPED_SESSION_ALPN, RoomScopedFrame, RoomScopedFrameKind, RoomScopedHistoryExt,
        RoomScopedHistoryPull, RoomScopedTopicPull, RoomScopedTopicPullPart,
        RoomScopedTopicPullTips,
    },
    room_scoped_writer::RoomScopedWriterOpenedAction,
    wire::WireVersion,
};
use hub_crypto::{DeviceKeyBundle, VaultPassword};
use hub_net::{
    EndpointMode, MemoryNetwork, ScopedDialer, ScopedLink, ScopedListener,
    scoped_link::{MemoryStreamWrite, MemoryWriteTap},
    write_frame_generic,
};
use hub_store::{LANE_CHAIN_KEY_BYTES, LocalIdentity, RoomScopedAdmissionObject};

use crate::{HubApp, InitialVaultProtector};

use super::{
    EstablishedScopedSession, ScopedInviteTicket, ScopedMessageContent, ScopedMessagePageRequest,
    admission::ScopedLaneGap,
    authoring, governance, index, join, objects,
    repair::{self, PullClaim, RepairSession},
    scoped_session_accept, scoped_session_initiate, sync,
};

/// Bound, in virtual time, on waiting for what a session brings: well past
/// several anti-entropy rounds, since a widening's objects wait for one.
const WAIT_BOUND: Duration = Duration::from_secs(600);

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

/// Registers each of `accounts`' account authority for `room_id` with every
/// other, as session handshakes would.
fn register_all(accounts: &[&TestAccount], room_id: RoomId) {
    for a in accounts {
        for b in accounts {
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
    import_scope(owner, member, room_id, authoring::space_scope(room_id));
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
/// in `owner`'s store alone: a member holds the Space's history up to its
/// own join, and nothing of the channel.
fn join_space_with_members(
    owner: &TestAccount,
    members: &[&TestAccount],
    base_ms: u64,
) -> (RoomId, RoomChannelId) {
    let room_id = owner
        .app
        .scoped_rooms()
        .create_space(&owner.device, "Space", base_ms)
        .expect("create space")
        .room_id;
    let mut everyone: Vec<&TestAccount> = vec![owner];
    everyone.extend(members.iter().copied());
    register_all(&everyone, room_id);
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

/// Imports `from`'s whole `scope` into `to`, with the channel objects of its
/// publications, and requires nothing to be rejected.
fn import_scope(from: &TestAccount, to: &TestAccount, room_id: RoomId, scope: RoomScopeIdBody) {
    let operations = authoring::fetch_scope_operations(from.app.store(), scope)
        .expect("read the source scope's operations");
    let objects = operations
        .iter()
        .filter_map(|operation| object_of(from, operation))
        .collect();
    let report = to
        .app
        .scoped_rooms()
        .import_operations(room_id, operations, objects)
        .expect("import the scope");
    assert!(report.rejected.is_empty(), "import rejected: {report:?}");
}

/// The channel object `operation`'s publication names, as `holder` holds
/// it: none for an operation that is no `MESSAGE`, or one `holder` holds
/// without its object.
fn object_of(
    holder: &TestAccount,
    operation: &SignedRoomScopedOperation,
) -> Option<RoomScopedAdmissionObject> {
    if operation.unsigned.id_body.operation_kind != RoomOperationKind::MESSAGE {
        return None;
    }
    let publication = decode_scoped_channel_publication(operation).expect("decode publication");
    let object_id = derive_channel_object_commitment_digest(&publication.commitment)
        .expect("derive channel object id");
    holder
        .app
        .store()
        .room_scoped_object(object_id)
        .expect("read channel object")
}

/// The membership incarnation `account_id` holds in `holder`'s Space state.
fn membership(holder: &TestAccount, room_id: RoomId, account_id: AccountId) -> RoomOperationId {
    governance::state(&holder.app, room_id)
        .expect("read the Space's governance")
        .membership(account_id)
        .expect("the account is a member")
}

/// The writer lane `author` writes in `channel_id`, by `observer`'s state.
fn lane_scope(
    observer: &TestAccount,
    room_id: RoomId,
    channel_id: RoomChannelId,
    author: AccountId,
) -> RoomScopeIdBody {
    let state = governance::state(&observer.app, room_id).expect("read the Space's governance");
    let lane = state
        .channel_lane_basis(channel_id, author)
        .expect("the author holds access to the channel");
    authoring::writer_scope(room_id, channel_id, author, lane)
}

/// The topic a channel's operations travel on: its authority scope's id.
fn channel_topic(room_id: RoomId, channel_id: RoomChannelId) -> RoomScopeId {
    derive_room_scope_id(&authoring::channel_scope(room_id, channel_id))
        .expect("derive the channel's topic")
}

/// Whether `account` shows a message reading `text` among the newest 50 of
/// `channel_id`.
fn has_message_text(
    account: &TestAccount,
    room_id: RoomId,
    channel_id: RoomChannelId,
    text: &str,
) -> bool {
    let Ok(page) = account.app.scoped_rooms().messages(
        &account.device,
        room_id,
        channel_id,
        ScopedMessagePageRequest {
            before: None,
            limit: 50,
        },
    ) else {
        return false;
    };
    page.messages.iter().any(|message| {
        matches!(
            &message.content,
            ScopedMessageContent::Available { text: Some(value), .. } if value == text
        )
    })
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

/// Waits, checking every 10 ms of virtual time, until `condition` holds, for
/// at most [`WAIT_BOUND`], and fails at once should any of `sessions` end
/// first. `false` when the bound passes first.
async fn until(mut condition: impl FnMut() -> bool, sessions: &[&sync::ScopedSyncHandle]) -> bool {
    let deadline = tokio::time::Instant::now() + WAIT_BOUND;
    loop {
        if condition() {
            return true;
        }
        assert!(
            sessions.iter().all(|session| !session.is_finished()),
            "a session ended before the condition held"
        );
        if tokio::time::Instant::now() >= deadline {
            return false;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

/// Completes a real handshake between `member`, dialing, and `owner` over a
/// fresh link pair, and starts `owner`'s sync loop. Returns `member`'s link
/// and established session, and `owner`'s session handle.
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

/// `newcomer` joins `room_id` over a session with `owner`, holding nothing
/// of it but `ticket` (plan slice S11b2's join exchange), and the session
/// goes on as a member's; returns `newcomer`'s handle, then `owner`'s.
async fn join_over_session(
    network: &MemoryNetwork,
    newcomer: &TestAccount,
    owner: &TestAccount,
    room_id: RoomId,
    ticket: &ScopedInviteTicket,
    at_ms: u64,
) -> (sync::ScopedSyncHandle, sync::ScopedSyncHandle) {
    let (newcomer_link, owner_link) =
        dial_between(network, newcomer.endpoint_id(), owner.endpoint_id()).await;
    let (initiated, accepted) = tokio::join!(
        scoped_session_initiate(
            &newcomer.app,
            newcomer_link.clone(),
            room_id,
            &newcomer.device,
            at_ms
        ),
        scoped_session_accept(&owner.app, owner_link.clone(), &owner.device, at_ms),
    );
    let (joined, admitted) = tokio::join!(
        join::establish_and_join_scoped_session(
            Arc::clone(&newcomer.app),
            newcomer_link,
            initiated.expect("the newcomer initiates"),
            Arc::clone(&newcomer.device),
            Some(ticket),
            at_ms + 100,
        ),
        join::establish_and_join_scoped_session(
            Arc::clone(&owner.app),
            owner_link,
            accepted.expect("the owner accepts"),
            Arc::clone(&owner.device),
            None,
            at_ms + 100,
        ),
    );
    (
        joined.expect("the newcomer joins"),
        admitted.expect("the owner admits the join"),
    )
}

/// The greatest position of `lane`'s chains `account` stores.
fn lane_tip(account: &TestAccount, lane: RoomScopeId) -> Option<(u64, RoomOperationId)> {
    index::lane_chain_tips(account.app.store(), lane)
        .expect("read the lane's chains")
        .into_iter()
        .map(|tip| (tip.seq, tip.operation_id))
        .max()
}

/// ADR 0055 plan slice S46g (design section 6.1, the review's M4, the
/// S46efg live-delivery regression): a live `WantOps` for a lane's
/// operation is answered with what it asked for alone, however far behind
/// the peer's last shown position on the chain lies -- gossip brought it the
/// rest. Asked next for a position below one sent, a chase, the answer goes
/// on from the peer's shown position, at most 64 operations, oldest first,
/// and the lane's heads follow while more remains.
#[tokio::test]
async fn lane_want_ops_answer_what_was_asked_and_a_chase_from_the_peers_position() {
    const MESSAGES: u64 = 200;
    let owner = TestAccount::create("s46g-chain-owner").await;
    let member = TestAccount::create("s46g-chain-member").await;
    let (room_id, channel_id) = join_space_with_members(&owner, &[&member], 1_000);
    for index in 0..MESSAGES {
        owner
            .app
            .scoped_rooms()
            .send_text(
                &owner.device,
                room_id,
                channel_id,
                &format!("message {index}"),
                3_000 + index,
            )
            .expect("the owner sends");
    }
    let lane = lane_scope(&owner, room_id, channel_id, owner.account_id());
    let mut chain =
        authoring::fetch_scope_operations(owner.app.store(), lane).expect("read the owner's lane");
    chain.sort_by_key(|operation| operation.unsigned.id_body.author_seq);
    let shown = chain[40].unsigned.operation_id;
    let tip = chain[200].unsigned.operation_id;
    let below_tip = chain[199].unsigned.operation_id;

    let (queue, mut frames) = sync::WriterQueue::new_for_test();
    sync::serve_want_rounds_for_test(
        &owner.app,
        room_id,
        member.account_id(),
        &queue,
        &[(lane, vec![shown])],
        &[vec![tip], vec![below_tip]],
    )
    .await
    .expect("answer the wants");
    let mut sent = Vec::new();
    let mut heads_after = Vec::new();
    while let Ok(queued) = frames.try_recv() {
        match queued.frame.kind {
            RoomScopedFrameKind::OpsPush { ops, .. } => {
                sent.extend(
                    ops.as_slice()
                        .iter()
                        .map(|operation| operation.unsigned.id_body.author_seq),
                );
            }
            RoomScopedFrameKind::Heads { scope, .. } if scope == lane => {
                heads_after.push(sent.len());
            }
            other => panic!("unexpected frame {other:?}"),
        }
    }
    let mut expected = vec![201];
    expected.extend(42..42 + 64);
    assert_eq!(
        sent, expected,
        "what was asked, then the chase from the peer's position"
    );
    assert!(
        !heads_after.is_empty() && heads_after.iter().all(|after| *after == expected.len()),
        "the lane's heads follow the unfinished chase alone: {heads_after:?}"
    );
    // Same-sequence evidence must continue past both the16-row pull read
    // and64-operation WantOps answer, even when the last row is at upto.
    for width in [17usize, 65] {
        let channel = owner
            .app
            .scoped_rooms()
            .create_channel(
                &owner.device,
                room_id,
                &format!("want-forks-{width}"),
                5000 + width as u64,
            )
            .unwrap();
        let (fork_lane, forks) = signed_fork_evidence(&owner, room_id, channel, width, 6000);
        let mut forks = forks;
        forks.sort_by_key(|op| op.unsigned.operation_id);
        let expected_ids: BTreeSet<_> = forks.iter().map(|op| op.unsigned.operation_id).collect();
        let tip = forks[width.min(64) - 1].unsigned.operation_id;
        let last = forks.last().unwrap().unsigned.operation_id;
        let rounds = if width > 64 {
            vec![vec![last], vec![tip, last]]
        } else {
            vec![vec![last]]
        };
        let (queue, mut frames) = sync::WriterQueue::new_for_test();
        sync::serve_want_rounds_for_test(
            &owner.app,
            room_id,
            member.account_id(),
            &queue,
            &[],
            &rounds,
        )
        .await
        .unwrap();
        let mut actual = BTreeSet::new();
        let mut unfinished_seen = false;
        while let Ok(queued) = frames.try_recv() {
            match queued.frame.kind {
                RoomScopedFrameKind::OpsPush { ops, .. } => {
                    for operation in ops.as_slice() {
                        assert_eq!(operation.unsigned.id_body.scope, fork_lane);
                        assert_eq!(
                            operation.unsigned.id_body.author_device_id,
                            owner.device.device_id()
                        );
                        actual.insert(operation.unsigned.operation_id);
                    }
                }
                RoomScopedFrameKind::Heads { scope, .. } if scope == fork_lane => {
                    unfinished_seen = true
                }
                other => panic!("unexpected fork-range frame: {other:?}"),
            }
        }
        assert_eq!(
            actual, expected_ids,
            "exact retained fork union at width{width}, including final tip"
        );
        assert_eq!(
            unfinished_seen,
            width > 64,
            "a full partial page at the same sequence is unfinished"
        );
        let lowest = forks.first().unwrap().unsigned.operation_id;
        let extremes = BTreeSet::from([lowest, last]);
        let (queue, mut frames) = sync::WriterQueue::new_for_test();
        sync::serve_want_rounds_for_test(
            &owner.app,
            room_id,
            member.account_id(),
            &queue,
            &[(fork_lane, vec![lowest, last])],
            &[vec![lowest, last], vec![lowest, last]],
        )
        .await
        .unwrap();
        let mut middle = BTreeSet::new();
        let mut count = 0;
        while let Ok(queued) = frames.try_recv() {
            if let RoomScopedFrameKind::OpsPush { ops, .. } = queued.frame.kind {
                count += ops.len();
                middle.extend(ops.as_slice().iter().map(|op| op.unsigned.operation_id));
            }
        }
        assert_eq!(
            middle,
            expected_ids.difference(&extremes).copied().collect(),
            "held extrema do not prove intermediate fork evidence at width{width}"
        );
        assert_eq!(
            count,
            2 * (width - 2),
            "a repeated sparse-range request resends missing middles instead of trusting previously sent bytes"
        );
    }
}

fn signed_fork_evidence(
    owner: &TestAccount,
    room_id: RoomId,
    channel_id: RoomChannelId,
    width: usize,
    now_ms: u64,
) -> (RoomScopeIdBody, Vec<SignedRoomScopedOperation>) {
    owner
        .app
        .scoped_rooms()
        .ensure_writer_lane(&owner.device, room_id, channel_id, now_ms)
        .unwrap();
    let lane = lane_scope(owner, room_id, channel_id, owner.account_id());
    let original = authoring::fetch_scope_operations(owner.app.store(), lane)
        .unwrap()
        .into_iter()
        .find(|op| {
            op.unsigned.id_body.author_seq == 1
                && op.unsigned.id_body.operation_kind == RoomOperationKind::WRITER_LANE_CONTROL
        })
        .unwrap();
    let mut forks = vec![original.clone()];
    for index in 1..width {
        let mut body = original.unsigned.id_body.clone();
        let mut action =
            decode_canonical_body::<RoomScopedWriterOpenedAction>(body.operation_body.as_slice())
                .unwrap();
        action.next_segment.branch_nonce = [91; 32];
        action.next_segment.branch_nonce[..4].copy_from_slice(&(index as u32).to_le_bytes());
        body.operation_body =
            hub_core::bounded::BoundedBytes::new(encode_canonical_body(&action).unwrap()).unwrap();
        body.created_at_ms = now_ms + index as u64;
        forks.push(
            owner
                .device
                .sign_room_scoped_operation(RoomScopedOperationUnsigned {
                    version: WireVersion::new(),
                    operation_id: derive_room_scoped_operation_id(&body).unwrap(),
                    id_body: body,
                })
                .unwrap(),
        );
    }
    // Reverse arrival order deliberately differs from the canonical cursor.
    let report = owner
        .app
        .scoped_rooms()
        .import_operations(
            room_id,
            forks.iter().skip(1).rev().cloned().collect(),
            Vec::new(),
        )
        .unwrap();
    assert_eq!(
        report.admitted.len(),
        width - 1,
        "actual signed fork records admitted: {report:?}"
    );
    assert!(report.rejected.is_empty());
    (lane, forks)
}

/// ADR 0055 plan slice S46g (design section 6.1, budgets): the Space topic
/// is pulled before any channel's; a pull keeps two windows in flight and
/// no more; at most four pulls run in one session, the rest waiting; and
/// the heads of a topic under pull, or waiting for one, are parked until
/// its last window ends complete.
#[tokio::test]
async fn pulls_run_the_space_first_and_at_most_four_with_two_windows_each() {
    let owner = TestAccount::create("s46g-budget-owner").await;
    let rooms = owner.app.scoped_rooms();
    let room_id = rooms
        .create_space(&owner.device, "Space", 1_000)
        .expect("create space")
        .room_id;
    let mut channels = Vec::new();
    for index in 0..6_u64 {
        let channel_id = rooms
            .create_channel(&owner.device, room_id, &format!("c{index}"), 1_010 + index)
            .expect("create a channel");
        channels.push(channel_id);
    }
    let space = derive_room_scope_id(&authoring::space_scope(room_id)).expect("the Space topic");
    let topics: Vec<RoomScopeId> = channels
        .iter()
        .map(|channel_id| channel_topic(room_id, *channel_id))
        .collect();
    let (queue, mut frames) = sync::WriterQueue::new_for_test();
    let mut probe = sync::PullProbe::new(&owner.app, room_id, &queue);
    let peer = AccountId::from_bytes([0x77; 32]);
    let pulls_written = |frames: &mut tokio::sync::mpsc::UnboundedReceiver<sync::QueuedFrame>| {
        let mut pulls = 0;
        while let Ok(queued) = frames.try_recv() {
            if matches!(queued.frame.kind, RoomScopedFrameKind::TopicPull(_)) {
                pulls += 1;
            }
        }
        pulls
    };

    for topic in &topics {
        probe.want(*topic, RoomScopedTopicPullPart::ALL);
    }
    probe.want(space, RoomScopedTopicPullPart::ALL);
    let channel_scope = authoring::channel_scope(room_id, channels[0]);
    assert!(
        probe
            .parks(owner.app.store(), &channel_scope)
            .expect("park")
    );
    probe
        .advance(&owner.app, room_id, &queue)
        .expect("advance the pulls");
    let running = probe.running();
    assert_eq!(running.len(), 1, "the Space's pull runs alone: {running:?}");
    assert_eq!(running.get(&space), Some(&2), "two windows in flight");
    assert_eq!(pulls_written(&mut frames), 2);

    probe.end(&owner.app, room_id, peer, &owner.device, space, 256, false);
    probe
        .advance(&owner.app, room_id, &queue)
        .expect("advance the pulls");
    assert_eq!(
        probe.running().get(&space),
        Some(&2),
        "a window replaces it"
    );
    assert_eq!(pulls_written(&mut frames), 1);
    probe.end(&owner.app, room_id, peer, &owner.device, space, 12, true);
    probe
        .advance(&owner.app, room_id, &queue)
        .expect("advance the pulls");
    assert_eq!(
        probe.running().get(&space),
        Some(&1),
        "no window follows the last"
    );
    assert_eq!(pulls_written(&mut frames), 0);
    probe.end(&owner.app, room_id, peer, &owner.device, space, 0, true);
    assert!(
        probe
            .parks(owner.app.store(), &channel_scope)
            .expect("park")
    );

    probe
        .advance(&owner.app, room_id, &queue)
        .expect("advance the pulls");
    let running = probe.running();
    assert_eq!(running.len(), 4, "four pulls run at once: {running:?}");
    assert!(running.values().all(|windows| *windows == 2), "{running:?}");
    assert!(!running.contains_key(&space));
    assert_eq!(pulls_written(&mut frames), 8);

    for topic in running.keys() {
        probe.end(&owner.app, room_id, peer, &owner.device, *topic, 1, true);
        probe.end(&owner.app, room_id, peer, &owner.device, *topic, 0, true);
    }
    probe
        .advance(&owner.app, room_id, &queue)
        .expect("advance the pulls");
    let running = probe.running();
    assert_eq!(running.len(), 2, "the two waiting pulls start: {running:?}");
    for (index, topic) in topics.iter().enumerate() {
        let scope = authoring::channel_scope(room_id, channels[index]);
        let parked = probe.parks(owner.app.store(), &scope).expect("park");
        assert_eq!(parked, running.contains_key(topic), "channel {index}");
    }
}

/// ADR 0055 plan slice S46g: a served pull takes its tips page by page, in
/// order. SYNC-ROBUST: a page of a pull this side does not serve -- here one
/// that comes before its first -- ends that pull, empty and not complete,
/// never the session.
#[tokio::test(start_paused = true)]
async fn a_topic_pull_page_before_its_first_ends_the_pull_not_the_session() {
    let owner = TestAccount::create("s46g-page-owner").await;
    let member = TestAccount::create("s46g-page-member").await;
    let (room_id, channel_id) = join_space_with_members(&owner, &[&member], 1_000);
    let network = MemoryNetwork::new();
    let (link, _session, owner_session) =
        handshake_with_owner(&network, &member, &owner, room_id, (20, 21)).await;
    let (mut send, mut recv) = link.open_bi().await.expect("open the sync stream");
    tokio::spawn(async move {
        let _ = tokio::io::copy(&mut recv, &mut tokio::io::sink()).await;
    });
    let pull = RoomScopedTopicPull {
        topic: channel_topic(room_id, channel_id),
        part: RoomScopedTopicPullPart::ALL,
        tips: RoomScopedTopicPullTips::new(Vec::new()).expect("no tips"),
        tips_page: 1,
        last_tips_page: true,
        window: 16,
        continuation: false,
        objects_from: None,
        objects_until: None,
    };
    let frame = RoomScopedFrame {
        version: WireVersion::new(),
        kind: RoomScopedFrameKind::TopicPull(pull),
    };
    let body = encode_canonical_body(&frame).expect("encode the pull");
    write_frame_generic(&mut send, MessageType::RoomScoped, &body, WAIT_BOUND)
        .await
        .expect("write the pull");
    tokio::time::sleep(Duration::from_secs(5)).await;
    assert!(
        !owner_session.is_finished(),
        "the owner's session goes on past a page of a pull it does not serve"
    );
    assert!(owner_session.stop().await.is_ok());
}

/// ADR 0055 plan slice S46g, the end-to-end cold join: a newcomer joins over
/// a session holding nothing of the Space but its ticket, learns the
/// channel from the owner's opening round and pulls it -- its authority
/// part, then the lanes -- in windows, in the same session, until it shows
/// the newest message.
#[tokio::test(start_paused = true)]
async fn a_newcomer_pulls_its_channel_in_windows_over_the_join_session() {
    const MESSAGES: u64 = 600;
    let owner = TestAccount::create("s46g-join-owner").await;
    let newcomer = TestAccount::create("s46g-join-newcomer").await;
    let rooms = owner.app.scoped_rooms();
    let room_id = rooms
        .create_space(&owner.device, "Space", 1_000)
        .expect("create space")
        .room_id;
    let channel_id = rooms
        .create_channel(&owner.device, room_id, "general", 1_010)
        .expect("create channel");
    rooms
        .ensure_writer_lane(&owner.device, room_id, channel_id, 1_020)
        .expect("open the owner's lane");
    for index in 0..MESSAGES {
        rooms
            .send_text(
                &owner.device,
                room_id,
                channel_id,
                &format!("message {index}"),
                1_100 + index,
            )
            .expect("the owner sends");
    }
    let ticket = rooms
        .invite(&owner.device, room_id, newcomer.account_id(), 1_900)
        .expect("invite the newcomer");

    let network = MemoryNetwork::new();
    let _ = sync::take_written_frames();
    let (newcomer_session, owner_session) =
        join_over_session(&network, &newcomer, &owner, room_id, &ticket, 2_000).await;
    let last = format!("message {}", MESSAGES - 1);
    let sessions = [&newcomer_session, &owner_session];
    assert!(
        until(
            || has_message_text(&newcomer, room_id, channel_id, &last),
            &sessions
        )
        .await,
        "the newcomer never showed the newest message"
    );
    let written = sync::take_written_frames();
    assert!(
        written.pulls >= MESSAGES / 256,
        "the channel came in windows: {written:?}"
    );

    let _ = newcomer_session.stop().await;
    let _ = owner_session.stop().await;
    // Drive production pull windows directly after the real-session proof,
    // so gossip cannot accidentally hide the equal-sequence cursor boundary.
    for width in [17usize, 65] {
        let channel = rooms
            .create_channel(
                &owner.device,
                room_id,
                &format!("pull-forks-{width}"),
                7000 + width as u64,
            )
            .unwrap();
        let (lane, _) = signed_fork_evidence(&owner, room_id, channel, width, 8000);
        import_scope(&owner, &newcomer, room_id, authoring::space_scope(room_id));
        import_scope(
            &owner,
            &newcomer,
            room_id,
            authoring::channel_scope(room_id, channel),
        );
        let expected = authoring::fetch_scope_operations(owner.app.store(), lane).unwrap();
        let expected_ids: BTreeSet<_> =
            expected.iter().map(|op| op.unsigned.operation_id).collect();
        let mut alternatives: Vec<_> = expected
            .iter()
            .filter(|op| op.unsigned.id_body.author_seq == 1)
            .cloned()
            .collect();
        alternatives.sort_by_key(|op| op.unsigned.operation_id);
        import_as_is(
            &owner,
            &newcomer,
            room_id,
            vec![
                alternatives.first().unwrap().clone(),
                alternatives.last().unwrap().clone(),
            ],
        );
        let request = |continuation| RoomScopedTopicPull {
            topic: channel_topic(room_id, channel),
            part: RoomScopedTopicPullPart::LANES,
            tips: RoomScopedTopicPullTips::new(Vec::new()).unwrap(),
            tips_page: 0,
            last_tips_page: true,
            window: 16,
            continuation,
            objects_from: None,
            objects_until: None,
        };
        let high = alternatives.last().unwrap();
        let mut sparse_start = request(false);
        sparse_start.tips = RoomScopedTopicPullTips::new(vec![
            hub_core::room_scoped_session::RoomScopedTopicPullTip {
                chain: derive_room_scope_id(&lane).unwrap(),
                device_id: high.unsigned.id_body.author_device_id,
                device_generation: high.unsigned.id_body.author_device_generation,
                seq: 1,
                operation_id: high.unsigned.operation_id,
            },
        ])
        .unwrap();
        let mut pulls = vec![sparse_start];
        pulls.extend((1..expected.len().div_ceil(16)).map(|_| request(true)));
        let (queue, mut frames) = sync::WriterQueue::new_for_test();
        sync::serve_topic_pulls_for_test(&owner.app, room_id, newcomer.account_id(), &queue, pulls)
            .unwrap();
        let mut ends = Vec::new();
        while let Ok(queued) = frames.try_recv() {
            match queued.frame.kind {
                RoomScopedFrameKind::OpsPush { ops, .. } => {
                    import_as_is(&owner, &newcomer, room_id, ops.into_inner())
                }
                RoomScopedFrameKind::TopicPullEnd { complete, .. } => ends.push(complete),
                other => panic!("unexpected fork pull frame: {other:?}"),
            }
        }
        assert_eq!(ends.last(), Some(&true));
        assert!(
            ends[..ends.len() - 1].iter().all(|done| !*done),
            "partial windows cannot complete width{width}"
        );
        let actual: BTreeSet<_> = authoring::fetch_scope_operations(newcomer.app.store(), lane)
            .unwrap()
            .iter()
            .map(|op| op.unsigned.operation_id)
            .collect();
        assert_eq!(
            actual, expected_ids,
            "replica retained evidence union at width{width}"
        );
        // A reconnect with the greatest fork ID already held still resends
        // lower-ID alternatives: one tip is not a complete fork prefix.
        let first = expected
            .iter()
            .filter(|op| op.unsigned.id_body.author_seq == 1)
            .max_by_key(|op| op.unsigned.operation_id)
            .unwrap();
        let mut reconnect = request(false);
        reconnect.tips = RoomScopedTopicPullTips::new(vec![
            hub_core::room_scoped_session::RoomScopedTopicPullTip {
                chain: derive_room_scope_id(&lane).unwrap(),
                device_id: first.unsigned.id_body.author_device_id,
                device_generation: first.unsigned.id_body.author_device_generation,
                seq: 1,
                operation_id: first.unsigned.operation_id,
            },
        ])
        .unwrap();
        let (queue, mut frames) = sync::WriterQueue::new_for_test();
        let mut pulls = vec![reconnect];
        pulls.extend((1..expected.len().div_ceil(16)).map(|_| request(true)));
        sync::serve_topic_pulls_for_test(&owner.app, room_id, newcomer.account_id(), &queue, pulls)
            .unwrap();
        let mut resent = BTreeSet::new();
        while let Ok(queued) = frames.try_recv() {
            if let RoomScopedFrameKind::OpsPush { ops, .. } = queued.frame.kind {
                resent.extend(ops.as_slice().iter().map(|op| op.unsigned.operation_id));
            }
        }
        assert_eq!(
            resent, expected_ids,
            "reconnected arbitrary tip preserves all lower fork evidence"
        );
    }
}

/// Webxdc S6r2 (note 33's lazy lanes): a newcomer joining over a real session
/// pulls a text channel's lanes but none of an app room's -- several
/// anti-entropy rounds later it still holds nothing of the owner's lane there
/// -- and the first open of the room pulls them over the same sessions.
#[tokio::test(start_paused = true)]
async fn an_app_rooms_lanes_are_pulled_on_first_open_not_at_join() {
    let owner = TestAccount::create("s6r2-lazy-owner").await;
    let newcomer = TestAccount::create("s6r2-lazy-newcomer").await;
    let rooms = owner.app.scoped_rooms();
    let room_id = rooms
        .create_space(&owner.device, "Space", 1_000)
        .expect("create space")
        .room_id;
    let app_room = rooms
        .create_channel_of_type(
            &owner.device,
            room_id,
            "game",
            RoomChannelType::APP,
            None,
            &[(
                RoomChannelAccessGrantee::Everyone,
                RoomChannelAccessMode::READ_WRITE,
            )],
            1_010,
        )
        .expect("create the app room");
    let text = rooms
        .create_channel(&owner.device, room_id, "general", 1_020)
        .expect("create the text channel");
    for (index, channel_id) in [app_room, text].into_iter().enumerate() {
        rooms
            .ensure_writer_lane(&owner.device, room_id, channel_id, 1_030 + index as u64)
            .expect("open the owner's lane");
    }
    for index in 0..10_u64 {
        rooms
            .send_text(
                &owner.device,
                room_id,
                app_room,
                &format!("move {index}"),
                1_100 + index,
            )
            .expect("the owner writes in the app room");
    }
    rooms
        .send_text(&owner.device, room_id, text, "hello", 1_200)
        .expect("the owner writes in the text channel");
    let ticket = rooms
        .invite(&owner.device, room_id, newcomer.account_id(), 1_900)
        .expect("invite the newcomer");

    let network = MemoryNetwork::new();
    let (newcomer_session, owner_session) =
        join_over_session(&network, &newcomer, &owner, room_id, &ticket, 2_000).await;
    let sessions = [&newcomer_session, &owner_session];
    assert!(
        until(
            || has_message_text(&newcomer, room_id, text, "hello"),
            &sessions
        )
        .await,
        "the newcomer never pulled the text channel"
    );
    tokio::time::sleep(sync::SCOPED_SYNC_ANTI_ENTROPY_INTERVAL * 3).await;
    let owner_lane = lane_scope(&newcomer, room_id, app_room, owner.account_id());
    let pulled = authoring::fetch_scope_operations(newcomer.app.store(), owner_lane)
        .expect("read the app room lane");
    assert!(
        pulled.is_empty(),
        "a join pulled {} operations of the app room's lane: {:?}",
        pulled.len(),
        pulled
            .iter()
            .map(|op| op.unsigned.id_body.operation_kind)
            .collect::<Vec<_>>()
    );
    assert!(
        !authoring::fetch_scope_operations(
            newcomer.app.store(),
            authoring::channel_scope(room_id, app_room)
        )
        .expect("read the app room's authority scope")
        .is_empty(),
        "the app room's authority part arrives at join"
    );

    newcomer
        .app
        .scoped_rooms()
        .app_room_instance(&newcomer.device, room_id, app_room, 3_000)
        .expect("open the app room");
    // S6r3: the open asks the sessions at once; no anti-entropy round passes first.
    let opened_at = tokio::time::Instant::now();
    assert!(
        until(
            || has_message_text(&newcomer, room_id, app_room, "move 9"),
            &sessions
        )
        .await,
        "the first open never pulled the app room's lanes"
    );
    assert!(
        opened_at.elapsed() < sync::SCOPED_SYNC_ANTI_ENTROPY_INTERVAL,
        "the lanes waited for anti-entropy: {:?}",
        opened_at.elapsed()
    );
    // S6r3: the opened room's topic settles, so the session's opening completes.
    assert!(
        until(
            || newcomer_session.opening_status() == sync::OpeningStatus::Complete,
            &sessions
        )
        .await,
        "the opening stayed {:?}: {}",
        newcomer_session.opening_status(),
        newcomer_session.opening_debug_for_test()
    );
    assert!(
        newcomer
            .app
            .store()
            .webxdc_state()
            .app_room_opened(room_id, app_room)
            .unwrap(),
        "the opened mark is kept in the store"
    );
    let _ = newcomer_session.stop().await;
    let _ = owner_session.stop().await;
}

/// Every writer lane of `channels` that `holder` holds, with its tip there.
fn lane_tips(
    holder: &TestAccount,
    room_id: RoomId,
    channels: &[RoomChannelId],
    authors: &[AccountId],
) -> Vec<(RoomScopeId, (u64, RoomOperationId))> {
    let mut tips = Vec::new();
    for channel_id in channels {
        for author in authors {
            let lane = derive_room_scope_id(&lane_scope(holder, room_id, *channel_id, *author))
                .expect("the lane's scope id");
            tips.push((lane, lane_tip(holder, lane).expect("the lane has a tip")));
        }
    }
    tips
}

/// Joiner visibility (chaos swarm 2026-10-13, s7): a newcomer's join session
/// ends while its topic pulls run -- a double dial resolved against it -- and
/// the sessions it opened with two other members meanwhile, which left the
/// channels to that pull and parked the heads they were shown behind it, ask
/// for the rest the moment the pull's claim comes back: well within one
/// anti-entropy interval, though no frame reaches them in the meantime.
#[tokio::test(start_paused = true)]
async fn the_other_sessions_finish_what_a_cut_join_session_pulled() {
    const MESSAGES: u64 = 200;
    let owner = TestAccount::create("joinvis-owner").await;
    let first_member = TestAccount::create("joinvis-first").await;
    let second_member = TestAccount::create("joinvis-second").await;
    let newcomer = TestAccount::create("joinvis-newcomer").await;
    let members = [&first_member, &second_member];
    let (room_id, first) = join_space_with_members(&owner, &members, 1_000);
    let rooms = owner.app.scoped_rooms();
    let second = rooms
        .create_channel(&owner.device, room_id, "second", 1_500)
        .expect("create the second channel");
    rooms
        .ensure_writer_lane(&owner.device, room_id, second, 1_510)
        .expect("open the owner's second lane");
    for (index, member) in members.iter().enumerate() {
        rooms
            .grant_channel_access(
                &owner.device,
                room_id,
                second,
                RoomChannelAccessGrantee::Member {
                    account_id: member.account_id(),
                    membership_operation_id: membership(&owner, room_id, member.account_id()),
                },
                RoomChannelAccessMode::READ_WRITE,
                1_520 + index as u64,
            )
            .expect("grant the second channel");
    }
    let channels = [first, second];
    // The members take the Space, the channels and the owner's lanes, which
    // seal them the channels' epoch keys.
    for member in members {
        import_scope(&owner, member, room_id, authoring::space_scope(room_id));
        for channel_id in channels {
            import_scope(
                &owner,
                member,
                room_id,
                authoring::channel_scope(room_id, channel_id),
            );
            import_scope(
                &owner,
                member,
                room_id,
                lane_scope(&owner, room_id, channel_id, owner.account_id()),
            );
        }
    }
    let everyone = [&owner, &first_member, &second_member];
    for (index, author) in everyone.iter().enumerate() {
        let author_rooms = author.app.scoped_rooms();
        for channel_id in channels {
            author_rooms
                .ensure_writer_lane(&author.device, room_id, channel_id, 1_600 + index as u64)
                .expect("open the author's lane");
            for message in 0..MESSAGES {
                author_rooms
                    .send_text(
                        &author.device,
                        room_id,
                        channel_id,
                        &format!("{index} {message}"),
                        3_000 + message * 10_000 + index as u64,
                    )
                    .expect("the author sends");
            }
        }
    }
    let ticket = rooms
        .invite(&owner.device, room_id, newcomer.account_id(), 1_900)
        .expect("invite the newcomer");
    // Every member holds every lane: what the join session leaves out, the
    // newcomer's other sessions can bring.
    let share_lanes = || {
        for author in everyone {
            for holder in everyone {
                if author.account_id() == holder.account_id() {
                    continue;
                }
                for channel_id in channels {
                    import_scope(
                        author,
                        holder,
                        room_id,
                        lane_scope(author, room_id, channel_id, author.account_id()),
                    );
                }
            }
        }
    };
    share_lanes();

    // A slow reader, so the join session's pulls run for seconds.
    let network = MemoryNetwork::new().with_link_delay(Duration::from_millis(40));
    network.throttle_reads(newcomer.endpoint_id(), 200_000);
    let (join_session, owner_join_session) = join_over_session(
        &network,
        &newcomer,
        &owner,
        room_id,
        &ticket,
        3_000 + MESSAGES * 10_000,
    )
    .await;
    // The members learn of the join, and of the epoch keys the owner sealed
    // the newcomer with it, as gossip would bring them.
    for member in members {
        import_scope(&owner, member, room_id, authoring::space_scope(room_id));
    }
    share_lanes();
    let ((first_session, first_member_session), (second_session, second_member_session)) = tokio::join!(
        session_with_owner(&network, &newcomer, &first_member, room_id, (52, 53)),
        session_with_owner(&network, &newcomer, &second_member, room_id, (54, 55)),
    );
    let authors: Vec<AccountId> = everyone
        .iter()
        .map(|account| account.account_id())
        .collect();
    let tips = lane_tips(&owner, room_id, &channels, &authors);
    let positions = |account: &TestAccount| {
        tips.iter()
            .map(|(lane, _)| lane_tip(account, *lane).map_or(0, |tip| tip.0))
            .sum::<u64>()
    };
    let all: u64 = tips.iter().map(|(_, tip)| tip.0).sum();
    // The cut: three quarters of the channels' positions arrived.
    assert!(
        until(
            || positions(&newcomer) * 4 >= all * 3,
            &[&join_session, &owner_join_session]
        )
        .await,
        "the join session never brought most of the channels"
    );
    assert!(
        positions(&newcomer) < all,
        "the join session was cut before it brought every lane"
    );
    let _ = join_session.stop().await;
    let _ = owner_join_session.stop().await;
    let cut_at = tokio::time::Instant::now();

    let sessions = [
        &first_session,
        &first_member_session,
        &second_session,
        &second_member_session,
    ];
    assert!(
        until(
            || tips
                .iter()
                .all(|(lane, tip)| holds(&newcomer, *lane, tip.1)),
            &sessions
        )
        .await,
        "the newcomer never held every lane"
    );
    let took = cut_at.elapsed();
    assert!(
        took < sync::SCOPED_SYNC_ANTI_ENTROPY_INTERVAL / 3,
        "the other sessions finished the cut pulls only after {took:?}"
    );
    for session in [
        first_session,
        first_member_session,
        second_session,
        second_member_session,
    ] {
        let _ = session.stop().await;
    }
}

/// Design test 10 (ADR 0055 plan slice S46g): `owner` sends `messages`
/// messages in a channel a member reads and holds nothing of; one session
/// later the member holds every one, pulled in windows of at most 256
/// operations. Prints the rate.
async fn cold_pull_of(messages: u64, label: &str) {
    let owner = TestAccount::create(&format!("{label}-owner")).await;
    let member = TestAccount::create(&format!("{label}-member")).await;
    let (room_id, channel_id) = join_space_with_members(&owner, &[&member], 1_000);
    for index in 0..messages {
        owner
            .app
            .scoped_rooms()
            .send_text(
                &owner.device,
                room_id,
                channel_id,
                &format!("message {index}"),
                3_000 + index,
            )
            .expect("the owner sends");
    }
    let lane = derive_room_scope_id(&lane_scope(&owner, room_id, channel_id, owner.account_id()))
        .expect("the owner's lane");
    let tip = lane_tip(&owner, lane).expect("the owner's lane has a tip");

    let network = MemoryNetwork::new();
    let _ = sync::take_written_frames();
    let started = std::time::Instant::now();
    let (member_session, owner_session) =
        session_with_owner(&network, &member, &owner, room_id, (40, 41)).await;
    let sessions = [&member_session, &owner_session];
    assert!(
        until(|| holds(&member, lane, tip.1), &sessions).await,
        "the member never pulled the owner's lane"
    );
    let elapsed = started.elapsed();
    let written = sync::take_written_frames();
    assert_eq!(lane_tip(&member, lane), Some(tip), "every position arrived");
    assert!(
        written.pulls >= messages / 256,
        "the lane came in windows: {written:?}"
    );
    let rate = u128::from(messages) * 1_000 / elapsed.as_millis().max(1);
    println!(
        "S46G-COLD-PULL messages={messages} ms={} per_s={rate} pulls={}",
        elapsed.as_millis(),
        written.pulls
    );

    let _ = member_session.stop().await;
    let _ = owner_session.stop().await;
}

/// A cold pull of 5,000 messages arrives in bounded windows.
#[tokio::test(start_paused = true)]
async fn a_cold_pull_of_five_thousand_messages() {
    cold_pull_of(5_000, "s46g-cold-5k").await;
}

/// A cold pull of 100,000 messages, a release-mode measurement. Run alone,
/// in release mode:
///
/// ```text
/// cargo test --release -p hub-app --lib -- --ignored --exact --nocapture scoped_room::pull_tests::a_cold_pull_of_one_hundred_thousand_messages
/// ```
#[tokio::test(start_paused = true)]
#[ignore = "release-mode measurement; run alone with --ignored"]
async fn a_cold_pull_of_one_hundred_thousand_messages() {
    cold_pull_of(100_000, "s46g-cold-100k").await;
}

/// Design test 10's governance transfer (ADR 0055 plan slice S46g, design
/// section 6.2): a Space of `members` members besides its owner, whose
/// governance a newcomer joining over a session with the owner -- holding
/// nothing of it but its ticket -- receives whole in that session, every
/// member's authority relayed to it.
async fn governance_transfer_of(members: usize, label: &str) {
    let owner = TestAccount::create(&format!("{label}-owner")).await;
    let mut accounts = Vec::with_capacity(members);
    for index in 0..members {
        accounts.push(TestAccount::create(&format!("{label}-member-{index}")).await);
    }
    let refs: Vec<&TestAccount> = accounts.iter().collect();
    let (room_id, _channel_id) = join_space_with_members(&owner, &refs, 1_000);
    let newcomer = TestAccount::create(&format!("{label}-newcomer")).await;
    let joined_ms = 1_000 + 100 * u64::try_from(members).expect("a member count") + 500;
    let ticket = owner
        .app
        .scoped_rooms()
        .invite(&owner.device, room_id, newcomer.account_id(), joined_ms)
        .expect("invite the newcomer");

    let network = MemoryNetwork::new();
    let started = std::time::Instant::now();
    let (newcomer_session, owner_session) =
        join_over_session(&network, &newcomer, &owner, room_id, &ticket, 2_000).await;
    let sessions = [&newcomer_session, &owner_session];
    let everyone: BTreeSet<AccountId> = accounts
        .iter()
        .map(TestAccount::account_id)
        .chain([owner.account_id(), newcomer.account_id()])
        .collect();
    let transferred = until(
        || {
            governance::state(&newcomer.app, room_id)
                .is_ok_and(|state| everyone.iter().all(|account| state.is_member(*account)))
        },
        &sessions,
    )
    .await;
    assert!(transferred, "the newcomer never held every membership");
    println!(
        "S46G-GOVERNANCE-TRANSFER members={members} ms={}",
        started.elapsed().as_millis()
    );

    let _ = newcomer_session.stop().await;
    let _ = owner_session.stop().await;
}

/// A newcomer receives a 24-member Space's whole governance in one session.
#[tokio::test(start_paused = true)]
async fn governance_transfer_of_a_24_member_space() {
    governance_transfer_of(24, "s46g-gov-24").await;
}

/// The same transfer for a 500-member Space, a release-mode measurement.
/// Run alone, in release mode:
///
/// ```text
/// cargo test --release -p hub-app --lib -- --ignored --exact --nocapture scoped_room::pull_tests::governance_transfer_of_a_500_member_space
/// ```
#[tokio::test(start_paused = true)]
#[ignore = "release-mode measurement; run alone with --ignored"]
async fn governance_transfer_of_a_500_member_space() {
    governance_transfer_of(500, "s46g-gov-500").await;
}

/// Design test 22, `founding_self_grant_once` (ADR 0055 plan slice S46g,
/// the r2 review's M6): a member whose role gives it `manage_channels`
/// founds a private channel, granting itself access in the operation right
/// after the creation. A member that pulls the channel whole from the owner
/// recognizes that founding self-grant; once the owner revoked it, the
/// founder cannot grant itself access again, and the revocation reaches the
/// puller in the same session.
#[tokio::test(start_paused = true)]
async fn founding_self_grant_once() {
    let owner = TestAccount::create("s46g-founding-owner").await;
    let founder = TestAccount::create("s46g-founding-founder").await;
    let observer = TestAccount::create("s46g-founding-observer").await;
    let (room_id, _general) = join_space_with_members(&owner, &[&founder, &observer], 1_000);
    let rooms = owner.app.scoped_rooms();
    let role = rooms
        .define_role(
            &owner.device,
            room_id,
            "managers",
            RoomPermissions::MANAGE_CHANNELS,
            Default::default(),
            3_000,
        )
        .expect("define a role");
    rooms
        .assign_role(&owner.device, room_id, role, founder.account_id(), 3_010)
        .expect("assign the role");
    import_scope(&owner, &founder, room_id, authoring::space_scope(room_id));
    let observer_grantee = RoomChannelAccessGrantee::Member {
        account_id: observer.account_id(),
        membership_operation_id: membership(&owner, room_id, observer.account_id()),
    };
    let founded = founder
        .app
        .scoped_rooms()
        .create_channel_with_access(
            &founder.device,
            room_id,
            "founded",
            &[(observer_grantee, RoomChannelAccessMode::READ_WRITE)],
            3_100,
        )
        .expect("the founder founds a private channel");
    let founded_scope = authoring::channel_scope(room_id, founded);
    import_scope(&founder, &owner, room_id, founded_scope);
    let self_grant = authoring::fetch_scope_operations(founder.app.store(), founded_scope)
        .expect("read the channel")
        .into_iter()
        .find(|operation| {
            let body = &operation.unsigned.id_body;
            body.author_account_id == founder.account_id() && body.author_seq == 2
        })
        .expect("the founding self-grant")
        .unsigned
        .operation_id;

    let founder_reads = |account: &TestAccount| {
        governance::state(&account.app, room_id).is_ok_and(|state| {
            state
                .channel_access(founder.account_id(), founded)
                .is_some()
        })
    };
    let network = MemoryNetwork::new();
    let (observer_session, owner_session) =
        session_with_owner(&network, &observer, &owner, room_id, (60, 61)).await;
    let sessions = [&observer_session, &owner_session];
    assert!(
        until(|| founder_reads(&observer), &sessions).await,
        "the observer never recognized the founding self-grant"
    );

    rooms
        .revoke_channel_access(&owner.device, room_id, founded, self_grant, 3_200)
        .expect("the owner revokes the founding grant");
    import_scope(&owner, &founder, room_id, founded_scope);
    let again = founder.app.scoped_rooms().grant_channel_access(
        &founder.device,
        room_id,
        founded,
        RoomChannelAccessGrantee::Member {
            account_id: founder.account_id(),
            membership_operation_id: membership(&founder, room_id, founder.account_id()),
        },
        RoomChannelAccessMode::READ_WRITE,
        3_300,
    );
    assert!(again.is_err(), "a second self-grant stood: {again:?}");
    assert!(
        until(|| !founder_reads(&observer), &sessions).await,
        "the revocation never reached the observer"
    );

    let _ = observer_session.stop().await;
    let _ = owner_session.stop().await;
}

/// Design test 22, `objects_pull_on_widening` (ADR 0055 plan slice S46g, the
/// S46 design's erratum E7, the S46efg review's M6): a reader whose history
/// of a private channel starts at its grant holds the channel's earlier
/// publications without their objects -- more of them than one objects-only
/// pull names. Once the owner appoints it an Admin, which reads the whole
/// history, its pass of objects-only pulls fetches every object, one pull
/// past the publications the one before named, and the list empties.
#[tokio::test(start_paused = true)]
async fn objects_pull_on_widening() {
    const EARLY: u64 = 300;
    let owner = TestAccount::create("s46g-widen-owner").await;
    let member = TestAccount::create("s46g-widen-member").await;
    let rooms = owner.app.scoped_rooms();
    let room_id = rooms
        .create_space(&owner.device, "Space", 1_000)
        .expect("create space")
        .room_id;
    register_all(&[&owner, &member], room_id);
    let acceptance = invite_and_join(&owner, &member, room_id, 1_100);
    let secret = rooms
        .create_channel_with_access(&owner.device, room_id, "secret", &[], 1_500)
        .expect("create a private channel");
    rooms
        .ensure_writer_lane(&owner.device, room_id, secret, 1_510)
        .expect("open the owner's lane");
    for index in 0..EARLY {
        rooms
            .send_text(
                &owner.device,
                room_id,
                secret,
                &format!("early {index}"),
                2_000 + index,
            )
            .expect("the owner sends before the grant");
    }
    rooms
        .grant_channel_access_with_history(
            &owner.device,
            room_id,
            secret,
            RoomChannelAccessGrantee::Member {
                account_id: member.account_id(),
                membership_operation_id: acceptance,
            },
            RoomChannelAccessMode::READ_WRITE,
            Some(RoomHistoryEntitlement::FROM_GRANT),
            // Past the clock-skew margin after the earlier messages (HUNT-sync-3/4).
            403_000,
        )
        .expect("grant the member access from the grant on");
    rooms
        .send_text(&owner.device, room_id, secret, "after the grant", 403_100)
        .expect("the owner sends after the grant");
    let topic = channel_topic(room_id, secret);
    let listed = || {
        objects::objectless_from(member.app.store(), room_id, topic, 0, 1_024)
            .expect("read the objectless list")
            .len()
    };
    let last_early = format!("early {}", EARLY - 1);

    let network = MemoryNetwork::new();
    let (member_session, owner_session) =
        session_with_owner(&network, &member, &owner, room_id, (70, 71)).await;
    let sessions = [&member_session, &owner_session];
    let early = usize::try_from(EARLY).expect("a message count");
    assert!(
        until(|| listed() == early, &sessions).await,
        "the member never held every early publication without its object"
    );
    assert!(has_message_text(
        &member,
        room_id,
        secret,
        "after the grant"
    ));
    assert!(!has_message_text(&member, room_id, secret, &last_early));

    rooms
        .appoint_admin(&owner.device, room_id, member.account_id(), 403_200)
        .expect("appoint the member an Admin");
    assert!(
        until(|| listed() == 0, &sessions).await,
        "the widened history never fetched every object"
    );
    assert!(has_message_text(&member, room_id, secret, &last_early));

    let _ = member_session.stop().await;
    let _ = owner_session.stop().await;
}

/// ADR 0055 plan slice S46g (O3, the S46 design's section 3.7): a reader
/// whose history of a private channel starts at its grant pulls the channel
/// with the objects of what came after the grant alone: a publication from
/// before it is stored without its object, listed, and never shown. Once
/// the owner appoints the reader an Admin, which reads the whole history,
/// its next round fetches that object, and the publication shows.
#[tokio::test(start_paused = true)]
async fn a_pre_anchor_publication_is_stored_without_its_object_until_the_history_widens() {
    let owner = TestAccount::create("s46g-anchor-owner").await;
    let member = TestAccount::create("s46g-anchor-member").await;
    let rooms = owner.app.scoped_rooms();
    let room_id = rooms
        .create_space(&owner.device, "Space", 1_000)
        .expect("create space")
        .room_id;
    register_all(&[&owner, &member], room_id);
    let acceptance = invite_and_join(&owner, &member, room_id, 1_100);
    let secret = rooms
        .create_channel_with_access(&owner.device, room_id, "secret", &[], 1_500)
        .expect("create a private channel");
    rooms
        .ensure_writer_lane(&owner.device, room_id, secret, 1_510)
        .expect("open the owner's lane");
    let before = rooms
        .send_text(&owner.device, room_id, secret, "before the grant", 1_520)
        .expect("the owner sends before the grant")
        .operation_id;
    rooms
        .grant_channel_access_with_history(
            &owner.device,
            room_id,
            secret,
            RoomChannelAccessGrantee::Member {
                account_id: member.account_id(),
                membership_operation_id: acceptance,
            },
            RoomChannelAccessMode::READ_WRITE,
            Some(RoomHistoryEntitlement::FROM_GRANT),
            // Past the clock-skew margin after the early message (HUNT-sync-3/4).
            401_600,
        )
        .expect("grant the member access from the grant on");
    rooms
        .send_text(&owner.device, room_id, secret, "after the grant", 401_700)
        .expect("the owner sends after the grant");
    let lane = lane_scope(&owner, room_id, secret, owner.account_id());
    let lane_id = derive_room_scope_id(&lane).expect("the owner's lane");
    let topic = channel_topic(room_id, secret);

    let network = MemoryNetwork::new();
    let (member_session, owner_session) =
        session_with_owner(&network, &member, &owner, room_id, (80, 81)).await;
    let sessions = [&member_session, &owner_session];
    assert!(
        until(
            || has_message_text(&member, room_id, secret, "after the grant"),
            &sessions
        )
        .await,
        "the member never showed what came after its grant"
    );
    assert!(holds(&member, lane_id, before), "the publication is stored");
    let publication = authoring::find_scope_operation(member.app.store(), lane, before)
        .expect("read the publication")
        .expect("the member holds the publication");
    assert!(
        object_of(&member, &publication).is_none(),
        "its object never came"
    );
    let listed = || {
        objects::objectless_from(member.app.store(), room_id, topic, 0, 16)
            .expect("read the objectless list")
            .into_iter()
            .map(|objectless| objectless.tip.operation_id)
            .collect::<Vec<_>>()
    };
    assert_eq!(listed(), vec![before]);
    assert!(!has_message_text(
        &member,
        room_id,
        secret,
        "before the grant"
    ));

    rooms
        .appoint_admin(&owner.device, room_id, member.account_id(), 401_800)
        .expect("appoint the member an Admin");
    assert!(
        until(
            || has_message_text(&member, room_id, secret, "before the grant"),
            &sessions
        )
        .await,
        "the widened history never fetched the object"
    );
    assert!(listed().is_empty(), "the list emptied");

    let _ = member_session.stop().await;
    let _ = owner_session.stop().await;
}

/// ADR 0055 plan slice S46g (the S46efg review's M5): a session tracks the
/// lane chain positions of at most 4,096 chains, the least recently used
/// leaving first, so a chain its peer keeps showing stays tracked however
/// many others pass through, and a position only rises.
#[test]
fn chain_positions_keep_the_most_recently_used_of_more_than_4096_chains() {
    let chain = |index: u32| {
        let mut key = [0_u8; LANE_CHAIN_KEY_BYTES];
        key[..4].copy_from_slice(&index.to_be_bytes());
        key
    };
    let tracked = u32::try_from(sync::SCOPED_SYNC_MAX_TRACKED_CHAINS).expect("a chain count");
    let last = tracked + 100;
    let mut positions = sync::ChainPositions::default();
    positions.raise(chain(0), 7);
    for index in 1..=last {
        positions.raise(chain(index), u64::from(index));
        if index.is_multiple_of(1_000) {
            assert_eq!(positions.get(&chain(0)), Some(7), "shown again");
        }
    }
    assert_eq!(positions.get(&chain(0)), Some(7), "the chain in use stays");
    assert_eq!(
        positions.get(&chain(1)),
        None,
        "the least recently used left"
    );
    assert_eq!(positions.get(&chain(101)), None);
    assert_eq!(positions.get(&chain(102)), Some(102));
    positions.raise(chain(last), 3);
    assert_eq!(positions.get(&chain(last)), Some(u64::from(last)));
}

/// ADR 0055 plan slice S46g (the S46efg review's M5): a `WantOps` for
/// positions of a lane chain the session tracks nothing of is answered from
/// the least position asked for up to the greatest, never from the chain's
/// start, and no heads follow an answer sent whole.
#[tokio::test]
async fn a_want_of_an_untracked_chain_starts_at_the_least_position_asked_for() {
    const MESSAGES: u64 = 200;
    let owner = TestAccount::create("s46g-untracked-owner").await;
    let member = TestAccount::create("s46g-untracked-member").await;
    let (room_id, channel_id) = join_space_with_members(&owner, &[&member], 1_000);
    for index in 0..MESSAGES {
        owner
            .app
            .scoped_rooms()
            .send_text(
                &owner.device,
                room_id,
                channel_id,
                &format!("message {index}"),
                3_000 + index,
            )
            .expect("the owner sends");
    }
    let lane = lane_scope(&owner, room_id, channel_id, owner.account_id());
    let mut chain =
        authoring::fetch_scope_operations(owner.app.store(), lane).expect("read the owner's lane");
    chain.sort_by_key(|operation| operation.unsigned.id_body.author_seq);
    let asked = [
        chain[159].unsigned.operation_id,
        chain[149].unsigned.operation_id,
    ];

    let (queue, mut frames) = sync::WriterQueue::new_for_test();
    sync::serve_want_ops_for_test(
        &owner.app,
        room_id,
        member.account_id(),
        &queue,
        &[],
        &asked,
    )
    .await
    .expect("answer the want");
    let mut sent = Vec::new();
    while let Ok(queued) = frames.try_recv() {
        match queued.frame.kind {
            RoomScopedFrameKind::OpsPush { ops, .. } => {
                sent.extend(
                    ops.as_slice()
                        .iter()
                        .map(|operation| operation.unsigned.id_body.author_seq),
                );
            }
            other => panic!("unexpected frame {other:?}"),
        }
    }
    let expected: Vec<u64> = (150..=160).collect();
    assert_eq!(sent, expected);
}

/// ADR 0055 plan slice S46g (O3, the S46efg review's untested paths): a
/// `WantOps` answer to a reader whose history of a private channel starts
/// at its grant carries every publication asked for, and the channel
/// objects of those created from the grant on alone.
#[tokio::test]
async fn a_want_ops_answer_carries_no_object_from_before_a_from_grant_readers_anchor() {
    let owner = TestAccount::create("s46g-o3-want-owner").await;
    let member = TestAccount::create("s46g-o3-want-member").await;
    let (room_id, secret) = private_channel_read_from_its_grant(&owner, &member);
    let rooms = owner.app.scoped_rooms();
    rooms
        .send_text(&owner.device, room_id, secret, "after the grant", 401_700)
        .expect("the owner sends after the grant");
    let lane = lane_scope(&owner, room_id, secret, owner.account_id());
    let publications: Vec<SignedRoomScopedOperation> =
        authoring::fetch_scope_operations(owner.app.store(), lane)
            .expect("read the owner's lane")
            .into_iter()
            .filter(|operation| {
                operation.unsigned.id_body.operation_kind == RoomOperationKind::MESSAGE
            })
            .collect();
    let (before, after): (Vec<_>, Vec<_>) = publications
        .iter()
        .partition(|operation| operation.unsigned.id_body.created_at_ms < 401_600);
    assert_eq!((before.len(), after.len()), (1, 1));
    let object_id = |operation: &SignedRoomScopedOperation| {
        let publication =
            decode_scoped_channel_publication(operation).expect("decode the publication");
        derive_channel_object_commitment_digest(&publication.commitment)
            .expect("derive the object id")
    };
    let asked: Vec<RoomOperationId> = publications
        .iter()
        .map(|operation| operation.unsigned.operation_id)
        .collect();

    let (queue, mut frames) = sync::WriterQueue::new_for_test();
    sync::serve_want_ops_for_test(
        &owner.app,
        room_id,
        member.account_id(),
        &queue,
        &[],
        &asked,
    )
    .await
    .expect("answer the want");
    let mut sent = BTreeSet::new();
    let mut objects_sent = BTreeSet::new();
    while let Ok(queued) = frames.try_recv() {
        if let RoomScopedFrameKind::OpsPush { ops, objects, .. } = queued.frame.kind {
            sent.extend(
                ops.as_slice()
                    .iter()
                    .map(|operation| operation.unsigned.operation_id),
            );
            objects_sent.extend(objects.as_slice().iter().map(|object| {
                derive_channel_object_commitment_digest(&object.commitment)
                    .expect("derive the object id")
            }));
        }
    }
    assert!(asked.iter().all(|operation_id| sent.contains(operation_id)));
    assert!(!objects_sent.contains(&object_id(before[0])), "O3");
    assert!(objects_sent.contains(&object_id(after[0])));
}

/// ADR 0055 plan slice S46g (O3, the S46efg review's untested paths): a
/// publication a writer created before a reader's grant anchor, which the
/// owner admits only while the reader's session runs, reaches the reader by
/// the session's live paths -- gossip, or anti-entropy after it -- without
/// its object: stored, listed without its object, and never shown.
#[tokio::test(start_paused = true)]
async fn a_pre_anchor_publication_admitted_live_reaches_a_from_grant_reader_without_its_object() {
    let owner = TestAccount::create("s46g-o3-live-owner").await;
    let member = TestAccount::create("s46g-o3-live-member").await;
    let writer = TestAccount::create("s46g-o3-live-writer").await;
    let rooms = owner.app.scoped_rooms();
    let room_id = rooms
        .create_space(&owner.device, "Space", 1_000)
        .expect("create space")
        .room_id;
    register_all(&[&owner, &member, &writer], room_id);
    let member_acceptance = invite_and_join(&owner, &member, room_id, 1_100);
    let writer_acceptance = invite_and_join(&owner, &writer, room_id, 1_200);
    let writer_grantee = RoomChannelAccessGrantee::Member {
        account_id: writer.account_id(),
        membership_operation_id: writer_acceptance,
    };
    let secret = rooms
        .create_channel_with_access(
            &owner.device,
            room_id,
            "secret",
            &[(writer_grantee, RoomChannelAccessMode::READ_WRITE)],
            1_500,
        )
        .expect("create a private channel the writer reads");
    import_scope(&owner, &writer, room_id, authoring::space_scope(room_id));
    import_scope(
        &owner,
        &writer,
        room_id,
        authoring::channel_scope(room_id, secret),
    );
    // The channel's key rides the owner's lane (ADR 0055 plan slice S46a).
    let owner_lane = lane_scope(&owner, room_id, secret, owner.account_id());
    import_scope(&owner, &writer, room_id, owner_lane);
    let writer_rooms = writer.app.scoped_rooms();
    writer_rooms
        .ensure_writer_lane(&writer.device, room_id, secret, 1_540)
        .expect("open the writer's lane");
    let early = writer_rooms
        .send_text(&writer.device, room_id, secret, "written early", 1_550)
        .expect("the writer sends before the member's grant")
        .operation_id;
    rooms
        .grant_channel_access_with_history(
            &owner.device,
            room_id,
            secret,
            RoomChannelAccessGrantee::Member {
                account_id: member.account_id(),
                membership_operation_id: member_acceptance,
            },
            RoomChannelAccessMode::READ_WRITE,
            Some(RoomHistoryEntitlement::FROM_GRANT),
            // Past the clock-skew margin after the early message (HUNT-sync-3/4).
            401_600,
        )
        .expect("grant the member access from the grant on");
    rooms
        .ensure_writer_lane(&owner.device, room_id, secret, 401_650)
        .expect("open the owner's lane");
    rooms
        .send_text(&owner.device, room_id, secret, "after the grant", 401_700)
        .expect("the owner sends after the grant");

    let network = MemoryNetwork::new();
    let (member_session, owner_session) =
        session_with_owner(&network, &member, &owner, room_id, (90, 91)).await;
    let sessions = [&member_session, &owner_session];
    assert!(
        until(
            || has_message_text(&member, room_id, secret, "after the grant"),
            &sessions
        )
        .await,
        "the member never showed what came after its grant"
    );
    let writer_lane = lane_scope(&writer, room_id, secret, writer.account_id());
    let writer_lane_id = derive_room_scope_id(&writer_lane).expect("the writer's lane");
    import_scope(&writer, &owner, room_id, writer_lane);
    assert!(
        until(|| holds(&member, writer_lane_id, early), &sessions).await,
        "the writer's publication never reached the member"
    );
    let publication = authoring::find_scope_operation(member.app.store(), writer_lane, early)
        .expect("read the publication")
        .expect("the member holds the publication");
    assert!(object_of(&member, &publication).is_none(), "O3");
    let listed: Vec<RoomOperationId> = objects::objectless_from(
        member.app.store(),
        room_id,
        channel_topic(room_id, secret),
        0,
        16,
    )
    .expect("read the objectless list")
    .into_iter()
    .map(|objectless| objectless.tip.operation_id)
    .collect();
    assert!(listed.contains(&early), "{listed:?}");
    assert!(!has_message_text(&member, room_id, secret, "written early"));

    let _ = member_session.stop().await;
    let _ = owner_session.stop().await;
}

/// ADR 0055 plan slice S46g (the S46efg review's B1): a `TopicPull` of a
/// channel its peer may not read, and a continuation of a pull this side
/// does not serve, each end at once, empty and not complete -- nothing was
/// served -- and send nothing of the channel.
#[tokio::test]
async fn a_topic_pull_of_a_channel_the_peer_cannot_read_ends_empty_and_not_complete() {
    let owner = TestAccount::create("s46g-hidden-owner").await;
    let member = TestAccount::create("s46g-hidden-member").await;
    let rooms = owner.app.scoped_rooms();
    let room_id = rooms
        .create_space(&owner.device, "Space", 1_000)
        .expect("create space")
        .room_id;
    register_all(&[&owner, &member], room_id);
    invite_and_join(&owner, &member, room_id, 1_100);
    let secret = rooms
        .create_channel_with_access(&owner.device, room_id, "secret", &[], 1_500)
        .expect("create a private channel");
    rooms
        .ensure_writer_lane(&owner.device, room_id, secret, 1_510)
        .expect("open the owner's lane");
    rooms
        .send_text(&owner.device, room_id, secret, "hidden", 1_520)
        .expect("the owner sends");
    let topic = channel_topic(room_id, secret);
    let pull = |continuation: bool| RoomScopedTopicPull {
        topic,
        part: RoomScopedTopicPullPart::ALL,
        tips: RoomScopedTopicPullTips::new(Vec::new()).expect("no tips"),
        tips_page: 0,
        last_tips_page: true,
        window: 16,
        continuation,
        objects_from: None,
        objects_until: None,
    };

    let (queue, mut frames) = sync::WriterQueue::new_for_test();
    sync::serve_topic_pulls_for_test(
        &owner.app,
        room_id,
        member.account_id(),
        &queue,
        vec![pull(false), pull(true)],
    )
    .expect("serve the pulls");
    let mut ends = Vec::new();
    while let Ok(queued) = frames.try_recv() {
        match queued.frame.kind {
            RoomScopedFrameKind::TopicPullEnd {
                topic,
                sent,
                complete,
            } => ends.push((topic, sent, complete)),
            other => panic!("unexpected frame {other:?}"),
        }
    }
    assert_eq!(ends, vec![(topic, 0, false), (topic, 0, false)]);
}

/// ADR 0055 plan slice S46g (the S46efg review's B1 and its minor): a
/// window that ends empty and not complete -- a pull its peer does not
/// serve -- gives the pull up at once, counts as no progress and notes no
/// catch-up; the heads it parked are free again.
#[tokio::test]
async fn an_empty_end_that_is_not_complete_gives_the_pull_up() {
    let owner = TestAccount::create("s46g-unserved-owner").await;
    let room_id = owner
        .app
        .scoped_rooms()
        .create_space(&owner.device, "Space", 1_000)
        .expect("create space")
        .room_id;
    let space_scope = authoring::space_scope(room_id);
    let space = derive_room_scope_id(&space_scope).expect("the Space topic");
    let (queue, _frames) = sync::WriterQueue::new_for_test();
    let mut probe = sync::PullProbe::new(&owner.app, room_id, &queue);
    let peer = AccountId::from_bytes([0x77; 32]);
    probe.want(space, RoomScopedTopicPullPart::ALL);
    probe
        .advance(&owner.app, room_id, &queue)
        .expect("start the pull");
    assert_eq!(probe.running().get(&space), Some(&2));
    assert!(probe.parks(owner.app.store(), &space_scope).expect("park"));

    probe.end(&owner.app, room_id, peer, &owner.device, space, 0, false);
    assert!(probe.running().is_empty(), "the pull was given up");
    assert!(!probe.parks(owner.app.store(), &space_scope).expect("park"));
    assert!(!owner.app.scoped_room_runtime.caught_up(room_id, space));
}

/// A Space `owner` creates with a private channel, holding one publication
/// of the owner's from before `member`'s grant, which reads the channel
/// from its grant on (`FROM_GRANT`, at 1,600); `member` holds the Space's
/// history up to its join. Returns the Space and the channel.
fn private_channel_read_from_its_grant(
    owner: &TestAccount,
    member: &TestAccount,
) -> (RoomId, RoomChannelId) {
    let rooms = owner.app.scoped_rooms();
    let room_id = rooms
        .create_space(&owner.device, "Space", 1_000)
        .expect("create space")
        .room_id;
    register_all(&[owner, member], room_id);
    let acceptance = invite_and_join(owner, member, room_id, 1_100);
    let secret = rooms
        .create_channel_with_access(&owner.device, room_id, "secret", &[], 1_500)
        .expect("create a private channel");
    rooms
        .ensure_writer_lane(&owner.device, room_id, secret, 1_510)
        .expect("open the owner's lane");
    rooms
        .send_text(&owner.device, room_id, secret, "before the grant", 1_520)
        .expect("the owner sends before the grant");
    rooms
        .grant_channel_access_with_history(
            &owner.device,
            room_id,
            secret,
            RoomChannelAccessGrantee::Member {
                account_id: member.account_id(),
                membership_operation_id: acceptance,
            },
            RoomChannelAccessMode::READ_WRITE,
            Some(RoomHistoryEntitlement::FROM_GRANT),
            // Past the clock-skew margin after the early message (HUNT-sync-3/4).
            401_600,
        )
        .expect("grant the member access from the grant on");
    (room_id, secret)
}

/// This account's own view of `channel_id`'s unread count, in `room_id`.
fn unread_count(account: &TestAccount, room_id: RoomId, channel_id: RoomChannelId) -> u32 {
    account
        .app
        .scoped_rooms()
        .channels(room_id)
        .expect("list the Space's channels")
        .into_iter()
        .find(|summary| summary.channel_id == channel_id)
        .expect("channel listed")
        .unread_count
}

/// ADR 0055 plan slice S46e fix round 1 (review M1): the M8 catch-up marker
/// must never fire for a Space this device joined or created itself -- only
/// for one a sibling device synced it into
/// ([`hub_store::RoomScopedRoomOrigin::Synced`]). A member's ordinary
/// session with the owner -- which both exchanges an equal digest and pulls
/// the channel it holds nothing of -- must leave its real unread count
/// alone either way.
#[tokio::test(start_paused = true)]
async fn a_joined_space_keeps_its_unread_counts_through_a_real_session() {
    let owner = TestAccount::create("s46e-m1-joined-owner").await;
    let member = TestAccount::create("s46e-m1-joined-member").await;
    let (room_id, channel_id) = join_space_with_members(&owner, &[&member], 1_000);
    for (text, now_ms) in [("one", 3_000), ("two", 3_010), ("three", 3_020)] {
        owner
            .app
            .scoped_rooms()
            .send_text(&owner.device, room_id, channel_id, text, now_ms)
            .expect("the owner sends");
    }

    let network = MemoryNetwork::new();
    let (member_session, owner_session) =
        session_with_owner(&network, &member, &owner, room_id, (90, 91)).await;
    let sessions = [&member_session, &owner_session];
    assert!(
        until(
            || has_message_text(&member, room_id, channel_id, "three"),
            &sessions
        )
        .await,
        "the member never caught up on the channel"
    );

    let origin = member
        .app
        .store()
        .room_scoped_room_origin(room_id)
        .expect("read the origin");
    assert!(
        origin.is_none_or(|record| record.origin != hub_store::RoomScopedRoomOrigin::Synced),
        "an ordinary join is never recorded as Synced"
    );
    assert_eq!(
        unread_count(&member, room_id, channel_id),
        3,
        "an equal digest and a completed pull must not mark a joined Space read"
    );

    let _ = member_session.stop().await;
    let _ = owner_session.stop().await;
}

/// ADR 0055 plan slice S46e fix round 1 (review M1): a device that synced a
/// Space from a sibling ([`hub_store::RoomScopedRoomOrigin::Synced`]) gets
/// its first-catch-up marker once its `TopicPull` of a channel it holds
/// nothing of ends complete, bounding its badge instead of counting the
/// whole backlog it just pulled in. `record_space_origin` stands in for the
/// sibling device's own account-core sync (design section 3.7): only the
/// stored origin matters to the gate, not how a real pairing set it -- but
/// it must land *before* `sibling` ever admits its own join acceptance,
/// since [`hub_store::Store::record_room_scoped_room_origin`]'s first record
/// is final, and an ordinary `accept_join` would otherwise record `Joined`
/// first (this file has no true second-device-of-one-account harness;
/// `same_account_tests.rs` does, but owns none of the pull machinery this
/// test also needs).
///
/// Review round 1, fix round 2: this also covers the same-account catch-up
/// fix (`sync.rs`'s `note_topic_exchange` now fires for any peer, not only
/// another account) end to end, over the pull path, even though `owner` and
/// `sibling` are technically different accounts here -- the gate under test
/// is the Synced origin, not the peer's account, and this file has no way
/// to make them the same account and still drive a real pull between them.
#[tokio::test(start_paused = true)]
async fn a_synced_devices_first_pull_bounds_its_badge() {
    const MESSAGES: u64 = 300;
    let owner = TestAccount::create("s46e-m1-synced-owner").await;
    let sibling = TestAccount::create("s46e-m1-synced-sibling").await;
    let room_id = owner
        .app
        .scoped_rooms()
        .create_space(&owner.device, "Space", 1_000)
        .expect("create space")
        .room_id;
    register_all(&[&owner, &sibling], room_id);
    // Before any join activity: the first origin record for this room on
    // `sibling`'s own store, so the ordinary `Joined` record `accept_join`
    // makes below never lands.
    sibling
        .app
        .scoped_rooms()
        .record_space_origin(room_id, hub_store::RoomScopedRoomOrigin::Synced);
    let channel_id = owner
        .app
        .scoped_rooms()
        .create_channel(&owner.device, room_id, "general", 1_010)
        .expect("create channel");
    owner
        .app
        .scoped_rooms()
        .ensure_writer_lane(&owner.device, room_id, channel_id, 1_020)
        .expect("open the owner's lane");
    let accepted = invite_and_join(&owner, &sibling, room_id, 1_100);
    owner
        .app
        .scoped_rooms()
        .grant_channel_access(
            &owner.device,
            room_id,
            channel_id,
            RoomChannelAccessGrantee::Member {
                account_id: sibling.account_id(),
                membership_operation_id: accepted,
            },
            RoomChannelAccessMode::READ_WRITE,
            1_200,
        )
        .expect("grant the sibling channel access");
    let origin = sibling
        .app
        .store()
        .room_scoped_room_origin(room_id)
        .expect("read the origin")
        .expect("an origin is recorded");
    assert_eq!(
        origin.origin,
        hub_store::RoomScopedRoomOrigin::Synced,
        "the ordinary join must not have overwritten it"
    );
    for index in 0..MESSAGES {
        owner
            .app
            .scoped_rooms()
            .send_text(
                &owner.device,
                room_id,
                channel_id,
                &format!("message {index}"),
                3_000 + index,
            )
            .expect("the owner sends");
    }

    let network = MemoryNetwork::new();
    let (sibling_session, owner_session) =
        session_with_owner(&network, &sibling, &owner, room_id, (92, 93)).await;
    let sessions = [&sibling_session, &owner_session];
    let last = format!("message {}", MESSAGES - 1);
    assert!(
        until(
            || has_message_text(&sibling, room_id, channel_id, &last),
            &sessions
        )
        .await,
        "the sibling never pulled the channel"
    );
    assert!(
        until(
            || {
                sibling
                    .app
                    .scoped_rooms()
                    .channel_read_marker(room_id, channel_id)
                    .expect("read the marker")
                    .is_some()
            },
            &sessions
        )
        .await,
        "the completed pull never wrote a catch-up marker"
    );
    assert_eq!(
        unread_count(&sibling, room_id, channel_id),
        0,
        "the marker lands on the newest pulled row"
    );

    let _ = sibling_session.stop().await;
    let _ = owner_session.stop().await;
}

/// ADR 0055 plan slice S46m regression: the owner's revocation of a
/// founding self-grant names the founder's seal of the channel's first
/// epoch as a causal parent, while that seal rests on the self-grant the
/// revocation takes. A member admitting both in one batch reaches a fixed
/// point -- the revocation keeps what its own causal past holds, so the
/// seal stands and the revocation stands on it -- rather than their
/// verdicts flipping each other's.
#[tokio::test(start_paused = true)]
async fn a_revoked_founding_self_grant_and_its_seal_settle_in_one_batch() {
    let owner = TestAccount::create("s46m-settle-owner").await;
    let founder = TestAccount::create("s46m-settle-founder").await;
    let observer = TestAccount::create("s46m-settle-observer").await;
    let (room_id, _general) = join_space_with_members(&owner, &[&founder, &observer], 1_000);
    let rooms = owner.app.scoped_rooms();
    let role = rooms
        .define_role(
            &owner.device,
            room_id,
            "managers",
            RoomPermissions::MANAGE_CHANNELS,
            Default::default(),
            3_000,
        )
        .expect("define a role");
    rooms
        .assign_role(&owner.device, room_id, role, founder.account_id(), 3_010)
        .expect("assign the role");
    import_scope(&owner, &founder, room_id, authoring::space_scope(room_id));
    import_scope(&owner, &observer, room_id, authoring::space_scope(room_id));
    let observer_grantee = RoomChannelAccessGrantee::Member {
        account_id: observer.account_id(),
        membership_operation_id: membership(&owner, room_id, observer.account_id()),
    };
    let founded = founder
        .app
        .scoped_rooms()
        .create_channel_with_access(
            &founder.device,
            room_id,
            "founded",
            &[(observer_grantee, RoomChannelAccessMode::READ_WRITE)],
            3_100,
        )
        .expect("the founder founds a private channel");
    let founded_scope = authoring::channel_scope(room_id, founded);
    import_scope(&founder, &owner, room_id, founded_scope);
    let self_grant = authoring::fetch_scope_operations(founder.app.store(), founded_scope)
        .expect("read the channel")
        .into_iter()
        .find(|operation| {
            let body = &operation.unsigned.id_body;
            body.author_account_id == founder.account_id() && body.author_seq == 2
        })
        .expect("the founding self-grant")
        .unsigned
        .operation_id;
    rooms
        .revoke_channel_access(&owner.device, room_id, founded, self_grant, 3_200)
        .expect("the owner revokes the founding grant");

    // The founder's creation, grants, epoch and seal, and the owner's
    // revocation naming the seal as a parent, all in one batch.
    import_scope(&owner, &observer, room_id, founded_scope);
    let state = governance::state(&observer.app, room_id).expect("the observer's governance");
    assert!(
        state
            .channel_access(founder.account_id(), founded)
            .is_none(),
        "the revocation took the founder's only access"
    );
    assert!(
        state.channel_key_epoch(founded).is_some(),
        "the founder's epoch, sealed before the revocation, stands"
    );
    assert!(
        state
            .channel_access(observer.account_id(), founded)
            .is_some(),
        "the observer's own grant stands"
    );
}

/// The owner's writer lane of `channel_id` in `owner`'s store, and its chain
/// in order.
fn owner_chain(
    owner: &TestAccount,
    room_id: RoomId,
    channel_id: RoomChannelId,
) -> (RoomScopeIdBody, Vec<SignedRoomScopedOperation>) {
    let lane = lane_scope(owner, room_id, channel_id, owner.account_id());
    let mut chain =
        authoring::fetch_scope_operations(owner.app.store(), lane).expect("read the owner's lane");
    chain.sort_by_key(|operation| operation.unsigned.id_body.author_seq);
    (lane, chain)
}

/// Imports `operations`, with the channel objects `from` holds of them, into
/// `to` as they are, whatever admission makes of them.
fn import_as_is(
    from: &TestAccount,
    to: &TestAccount,
    room_id: RoomId,
    operations: Vec<SignedRoomScopedOperation>,
) {
    let objects = operations
        .iter()
        .filter_map(|operation| object_of(from, operation))
        .collect();
    to.app
        .scoped_rooms()
        .import_operations(room_id, operations, objects)
        .expect("import the operations");
}

/// The operation ids of every `WantOps` frame `frames` took since last
/// drained, frame by frame.
fn wants_written(
    frames: &mut tokio::sync::mpsc::UnboundedReceiver<sync::QueuedFrame>,
) -> Vec<Vec<RoomOperationId>> {
    let mut wants = Vec::new();
    while let Ok(queued) = frames.try_recv() {
        if let RoomScopedFrameKind::WantOps { operation_ids } = queued.frame.kind {
            wants.push(operation_ids.as_slice().to_vec());
        }
    }
    wants
}

/// SR-A1: a chain delivered backwards overflows the pending buffer, which
/// drops what it cannot hold and schedules the chain's range repair; once a
/// session runs, every message of the chain arrives, nothing lost for good.
/// The repair the drop opened is what brings it: the session opens no repair
/// of its own, and the chain is whole before its first anti-entropy round.
#[tokio::test(start_paused = true)]
async fn a_pending_buffer_overflow_converges() {
    pending_buffer_overflow_converges(true, "sr-a1-overflow", 400).await;
}

/// G4: the same convergence on the default 30-day window a join now stores,
/// with the whole chain inside it.
#[tokio::test(start_paused = true)]
async fn a_pending_buffer_overflow_converges_on_the_default_window() {
    pending_buffer_overflow_converges(false, "sr-a1-overflow-30", 400).await;
}

async fn pending_buffer_overflow_converges(hold_all: bool, label: &str, messages: u64) {
    let owner = TestAccount::create(&format!("{label}-owner")).await;
    let member = TestAccount::create(&format!("{label}-member")).await;
    let (room_id, channel_id) = join_space_with_members(&owner, &[&member], 1_000);
    if hold_all {
        // Ordinary repair, not a join window (G4): hold it all.
        member
            .app
            .scoped_rooms()
            .set_device_history_window(room_id, hub_store::RoomScopedHistoryChoice::All, 1_100)
            .unwrap();
    } else {
        assert_eq!(
            member
                .app
                .store()
                .room_scoped_history_window(room_id)
                .unwrap()
                .choice,
            hub_store::RoomScopedHistoryChoice::Last30Days,
            "a join stores the default window"
        );
    }
    for index in 0..messages {
        owner
            .app
            .scoped_rooms()
            .send_text(
                &owner.device,
                room_id,
                channel_id,
                &format!("message {index}"),
                3_000 + index,
            )
            .expect("the owner sends");
    }
    import_scope(
        &owner,
        &member,
        room_id,
        authoring::channel_scope(room_id, channel_id),
    );
    let (lane, chain) = owner_chain(&owner, room_id, channel_id);
    let runtime = &member.app.scoped_room_runtime;
    if !hold_all {
        // A windowed channel's lanes come from its history pass, not from
        // the ordinary pulls the All variant drives; the pass brings the
        // 400-message chain whole.
        let pages = drive_windowed_pass(&owner, &member, room_id, channel_id).await;
        assert!(!pages.is_empty(), "the window's pass ran");
        let lane_id = derive_room_scope_id(&lane).expect("the lane's scope id");
        for operation in &chain {
            assert!(
                holds(&member, lane_id, operation.unsigned.operation_id),
                "position {} arrives",
                operation.unsigned.id_body.author_seq
            );
        }
        return;
    }
    // The lane's opening and first message arrive in order, the ten after
    // them never, and the rest backwards, a hundred at a time, so nothing
    // lets the buffer drain.
    import_as_is(&owner, &member, room_id, chain[..2].to_vec());
    for chunk in chain[12..].rchunks(100) {
        let mut backwards = chunk.to_vec();
        backwards.reverse();
        import_as_is(&owner, &member, room_id, backwards);
    }
    assert!(
        runtime.pending_drops(room_id) > 0,
        "the pending buffer overflowed"
    );
    let opened = runtime.repairs().stats(room_id).opened;
    assert!(opened > 0, "what it dropped waits for a repair");

    let network = MemoryNetwork::new();
    let started = tokio::time::Instant::now();
    let (member_session, owner_session) =
        session_with_owner(&network, &member, &owner, room_id, (40, 41)).await;
    let lane_id = derive_room_scope_id(&lane).expect("the lane's scope id");
    let converged = until(
        || {
            chain
                .iter()
                .all(|operation| holds(&member, lane_id, operation.unsigned.operation_id))
        },
        &[&member_session, &owner_session],
    )
    .await;
    assert!(converged, "every message of the chain arrived");
    assert!(
        started.elapsed() < sync::SCOPED_SYNC_ANTI_ENTROPY_INTERVAL,
        "the chain arrived before any anti-entropy round, in {:?}",
        started.elapsed()
    );
    let stats = runtime.repairs().stats(room_id);
    assert!(stats.requests > 0, "the repair asked the owner");
    assert_eq!(
        stats.opened, opened,
        "no repair but the drop's own brought the chain"
    );
    let _ = member_session.stop().await;
    let _ = owner_session.stop().await;
}

/// SR-A1: a range repair goes to exactly one of the peers that showed they
/// hold it, the same range wanted again asks nobody more, and a request that
/// makes no progress within its timeout goes to the next peer. Once the
/// range lands by another path, nobody is asked again.
#[tokio::test(start_paused = true)]
async fn a_range_is_requested_once_and_reassigned_after_a_timeout() {
    const MESSAGES: u64 = 20;
    let owner = TestAccount::create("sr-a1-single-flight-owner").await;
    let member = TestAccount::create("sr-a1-single-flight-member").await;
    let (room_id, channel_id) = join_space_with_members(&owner, &[&member], 1_000);
    for index in 0..MESSAGES {
        owner
            .app
            .scoped_rooms()
            .send_text(
                &owner.device,
                room_id,
                channel_id,
                &format!("message {index}"),
                3_000 + index,
            )
            .expect("the owner sends");
    }
    import_scope(
        &owner,
        &member,
        room_id,
        authoring::channel_scope(room_id, channel_id),
    );
    let (lane, chain) = owner_chain(&owner, room_id, channel_id);
    import_as_is(&owner, &member, room_id, chain[..3].to_vec());
    let tip = chain[2].unsigned.operation_id;
    let wanted = &chain[9].unsigned;
    let gap = ScopedLaneGap {
        scope: lane,
        device_id: wanted.id_body.author_device_id,
        device_generation: wanted.id_body.author_device_generation,
        seq: wanted.id_body.author_seq,
        operation_id: wanted.operation_id,
    };
    let mut named = vec![tip, gap.operation_id];
    named.sort_unstable();

    let repairs = member.app.scoped_room_runtime.repairs();
    let (first_queue, mut first_frames) = sync::WriterQueue::new_for_test();
    let (second_queue, mut second_frames) = sync::WriterQueue::new_for_test();
    let first = repairs.join(
        room_id,
        AccountId::from_bytes([0x61; 32]),
        &first_queue,
        None,
    );
    let second = repairs.join(
        room_id,
        AccountId::from_bytes([0x62; 32]),
        &second_queue,
        None,
    );
    first
        .want_lanes(member.app.store(), &[&gap], |_| true, |_| false)
        .expect("want the range");
    second
        .want_lanes(member.app.store(), &[&gap], |_| true, |_| false)
        .expect("want it again");
    assert_eq!(
        wants_written(&mut first_frames),
        vec![named.clone()],
        "the first peer is asked for the range from the tip, once"
    );
    assert!(
        wants_written(&mut second_frames).is_empty(),
        "the second peer is not asked while the first is"
    );

    // Past the first peer's timeout, with nothing arrived.
    tokio::time::sleep(Duration::from_millis(2_100)).await;
    assert!(wants_written(&mut first_frames).is_empty());
    assert_eq!(
        wants_written(&mut second_frames),
        vec![named],
        "the range went to the second peer"
    );
    assert_eq!(repairs.stats(room_id).timeouts, 1);

    // The range lands by another path: nobody is asked again.
    import_as_is(&owner, &member, room_id, chain[3..10].to_vec());
    tokio::time::sleep(Duration::from_secs(60)).await;
    assert!(wants_written(&mut first_frames).is_empty());
    assert!(wants_written(&mut second_frames).is_empty());
    assert_eq!(
        repairs.stats(room_id).timeouts,
        1,
        "no request timed out again"
    );
    drop(first);
    drop(second);
}

/// SR-A1: a range the one session of a room kept failing, given up.
struct GivenUp {
    owner: TestAccount,
    member: TestAccount,
    room_id: RoomId,
    /// The owner's lane, and its chain in order.
    lane_id: RoomScopeId,
    chain: Vec<SignedRoomScopedOperation>,
    gap: ScopedLaneGap,
    /// The ids a request of the range names.
    named: Vec<RoomOperationId>,
    lone: RepairSession,
    _queue: sync::WriterQueue,
    frames: tokio::sync::mpsc::UnboundedReceiver<sync::QueuedFrame>,
}

/// SR-A1: a member storing the first three of twenty messages of the
/// owner's lane wants the range up to the tenth of its one session, whose
/// peer (`0x63`) never answers: the range is asked of it again, its timeout
/// doubling, until it is given up after `REPAIR_MAX_ATTEMPTS` failures.
async fn a_range_given_up_by_its_lone_candidate(name: &str) -> GivenUp {
    const MESSAGES: u64 = 20;
    let owner = TestAccount::create(&format!("{name}-owner")).await;
    let member = TestAccount::create(&format!("{name}-member")).await;
    let (room_id, channel_id) = join_space_with_members(&owner, &[&member], 1_000);
    for index in 0..MESSAGES {
        owner
            .app
            .scoped_rooms()
            .send_text(
                &owner.device,
                room_id,
                channel_id,
                &format!("message {index}"),
                3_000 + index,
            )
            .expect("the owner sends");
    }
    import_scope(
        &owner,
        &member,
        room_id,
        authoring::channel_scope(room_id, channel_id),
    );
    let (lane, chain) = owner_chain(&owner, room_id, channel_id);
    import_as_is(&owner, &member, room_id, chain[..3].to_vec());
    let wanted = &chain[9].unsigned;
    let gap = ScopedLaneGap {
        scope: lane,
        device_id: wanted.id_body.author_device_id,
        device_generation: wanted.id_body.author_device_generation,
        seq: wanted.id_body.author_seq,
        operation_id: wanted.operation_id,
    };
    let mut named = vec![chain[2].unsigned.operation_id, gap.operation_id];
    named.sort_unstable();

    let repairs = member.app.scoped_room_runtime.repairs();
    let (queue, mut frames) = sync::WriterQueue::new_for_test();
    let lone = repairs.join(room_id, AccountId::from_bytes([0x63; 32]), &queue, None);
    lone.want_lanes(member.app.store(), &[&gap], |_| true, |_| false)
        .expect("want the range");
    // Timeouts of 2, 4, 8 and then 16 seconds: 78 seconds for seven.
    tokio::time::sleep(Duration::from_secs(100)).await;
    let asked = wants_written(&mut frames);
    assert_eq!(
        asked.len(),
        7,
        "asked once, and again after each of six failures"
    );
    assert!(asked.iter().all(|ids| *ids == named), "{asked:?}");
    let stats = repairs.stats(room_id);
    assert_eq!((stats.timeouts, stats.given_up), (7, 1));
    GivenUp {
        owner,
        member,
        room_id,
        lane_id: derive_room_scope_id(&lane).expect("the lane's scope id"),
        chain,
        gap,
        named,
        lone,
        _queue: queue,
        frames,
    }
}

/// SR-A1: a range whose one candidate keeps failing is given up; wanted
/// again by that same peer within its hold, it stays given up, asking
/// nobody, while no peer that did not fail it shows the gap. Past the hold,
/// that same peer showing it again opens it for one more round, asked of it
/// at once.
#[tokio::test(start_paused = true)]
async fn a_lone_failing_candidate_is_given_up_and_held_back() {
    let mut given_up = a_range_given_up_by_its_lone_candidate("sr-a1-lone").await;
    let repairs = given_up.member.app.scoped_room_runtime.repairs();
    let opened = repairs.stats(given_up.room_id).opened;
    let store = given_up.member.app.store();
    // Given up 78 seconds into the helper's 100: 22 seconds of its 30 held.
    given_up
        .lone
        .want_lanes(store, &[&given_up.gap], |_| true, |_| false)
        .expect("want the range again");
    tokio::time::sleep(Duration::from_secs(7)).await;
    assert!(
        wants_written(&mut given_up.frames).is_empty(),
        "a range given up lately is not asked for again within its hold"
    );
    assert_eq!(repairs.stats(given_up.room_id).opened, opened);
    tokio::time::sleep(Duration::from_secs(2)).await;
    given_up
        .lone
        .want_lanes(store, &[&given_up.gap], |_| true, |_| false)
        .expect("want the range past the hold");
    assert_eq!(
        wants_written(&mut given_up.frames),
        vec![given_up.named.clone()],
        "past its hold the peer that failed the range is asked for it again"
    );
    assert_eq!(repairs.stats(given_up.room_id).opened, opened + 1);
}

/// Joiner visibility (chaos swarm 2026-10-13, s7): a range a joiner gave up
/// while the peer that showed it was too slow to answer -- a cut, throttled
/// cold join -- opens again to that same peer once its hold ends. The peer,
/// slow no more, shows the gap at each anti-entropy round and answers what
/// it is asked: the range arrives within about one hold after the hold
/// ended, with no session of a new peer, rather than after
/// `REPAIR_ABANDON_RECALL`.
#[tokio::test(start_paused = true)]
async fn a_range_given_up_by_a_slow_peer_opens_again_to_it_after_its_hold() {
    let mut given_up = a_range_given_up_by_its_lone_candidate("joinvis-hold").await;
    let store = given_up.member.app.store();
    let wanted = given_up.chain[9].unsigned.operation_id;
    let started = tokio::time::Instant::now();
    let mut arrived = None;
    while started.elapsed() <= Duration::from_secs(330) {
        given_up
            .lone
            .want_lanes(store, &[&given_up.gap], |_| true, |_| false)
            .expect("the peer's heads round shows the gap");
        if !wants_written(&mut given_up.frames).is_empty() {
            import_as_is(
                &given_up.owner,
                &given_up.member,
                given_up.room_id,
                given_up.chain[3..10].to_vec(),
            );
        }
        if holds(&given_up.member, given_up.lane_id, wanted) {
            arrived = Some(started.elapsed());
            break;
        }
        tokio::time::sleep(sync::SCOPED_SYNC_ANTI_ENTROPY_INTERVAL).await;
    }
    let took = arrived.expect("the range never arrived");
    assert!(
        took <= 2 * repair::abandon_hold(1),
        "the range given up arrived only after {took:?}"
    );
}

/// SR-A1: a position nobody holds -- a forged one's -- that its one peer
/// shows every few seconds is asked for one round of requests past each
/// hold, given up again and held twice as long as before: over ten minutes
/// after its first give-up, rounds after holds of 30, 60 and 120 seconds,
/// never more often.
#[tokio::test(start_paused = true)]
async fn a_forged_position_is_asked_for_again_only_as_its_hold_doubles() {
    let mut given_up = a_range_given_up_by_its_lone_candidate("sr-a1-forged").await;
    let store = given_up.member.app.store();
    let started = tokio::time::Instant::now();
    let mut asked: Vec<Duration> = Vec::new();
    while started.elapsed() < Duration::from_secs(600) {
        given_up
            .lone
            .want_lanes(store, &[&given_up.gap], |_| true, |_| false)
            .expect("the peer shows the gap");
        for _ in 0..5 {
            for _ in wants_written(&mut given_up.frames) {
                asked.push(started.elapsed());
            }
            tokio::time::sleep(Duration::from_secs(1)).await;
        }
    }
    // A round's requests follow one another within a timeout (16 s); a hold
    // parts two rounds.
    let mut rounds: Vec<Vec<Duration>> = Vec::new();
    for at in asked {
        match rounds.last_mut() {
            Some(round)
                if at - *round.last().expect("a round has a request")
                    <= Duration::from_secs(20) =>
            {
                round.push(at);
            }
            _ => rounds.push(vec![at]),
        }
    }
    assert_eq!(
        rounds.iter().map(Vec::len).collect::<Vec<_>>(),
        vec![7, 7, 7],
        "one round of requests past each of three holds: {rounds:?}"
    );
    // The helper's round was the first; the first seen here is the second,
    // given up once more before each later one.
    for (index, pair) in rounds.windows(2).enumerate() {
        let quiet = pair[1][0] - *pair[0].last().expect("a round has a request");
        let hold = repair::abandon_hold(u32::try_from(index).expect("a few rounds") + 2);
        assert!(
            quiet >= hold,
            "round {} came {quiet:?} after the one before, within its hold of {hold:?}",
            index + 3
        );
    }
}

/// SR-A1: a range given up opens again the moment a peer that did not fail
/// it shows its gap, well within the hold, and is asked of that peer at once.
#[tokio::test(start_paused = true)]
async fn an_honest_late_advertiser_lifts_a_hold() {
    let mut given_up = a_range_given_up_by_its_lone_candidate("sr-a1-late").await;
    let repairs = given_up.member.app.scoped_room_runtime.repairs();
    let opened = repairs.stats(given_up.room_id).opened;
    let (queue, mut frames) = sync::WriterQueue::new_for_test();
    let late = repairs.join(
        given_up.room_id,
        AccountId::from_bytes([0x64; 32]),
        &queue,
        None,
    );
    assert!(wants_written(&mut frames).is_empty());
    late.want_lanes(
        given_up.member.app.store(),
        &[&given_up.gap],
        |_| true,
        |_| false,
    )
    .expect("want the range of the late peer");
    assert_eq!(
        wants_written(&mut frames),
        vec![given_up.named.clone()],
        "the late peer is asked for the range at once"
    );
    assert!(wants_written(&mut given_up.frames).is_empty());
    assert_eq!(repairs.stats(given_up.room_id).opened, opened + 1);
    drop(late);
}

/// SR-A1 (M5): a topic pull of large operations, each of its windows ending
/// within `REPAIR_PULL_GRACE` however few operations it brings, keeps its
/// claim for as long as it runs, as it does while the room's pending buffer
/// takes nothing; no other session of the room takes the topic over. Once a
/// window asked for does not end in time, the claim goes.
#[tokio::test(start_paused = true)]
async fn a_slow_media_sized_pull_keeps_its_claim() {
    let member = TestAccount::create("sr-a1-slow-pull").await;
    let room_id = RoomId::from_bytes([0x71; 32]);
    let topic = RoomScopeId::from_bytes([0x72; 32]);
    let repairs = member.app.scoped_room_runtime.repairs();
    let (first_queue, _first_frames) = sync::WriterQueue::new_for_test();
    let (second_queue, _second_frames) = sync::WriterQueue::new_for_test();
    let first = repairs.join(
        room_id,
        AccountId::from_bytes([0x65; 32]),
        &first_queue,
        None,
    );
    let second = repairs.join(
        room_id,
        AccountId::from_bytes([0x66; 32]),
        &second_queue,
        None,
    );
    assert_eq!(first.claim_pull(topic), PullClaim::Granted);
    first.pull_asked(&topic);
    first.pull_asked(&topic);
    // A window of a few large operations ends every eight seconds, and the
    // next is asked for: over a minute and a half, far below any rate of
    // operations.
    for _ in 0..12 {
        tokio::time::sleep(Duration::from_secs(8)).await;
        assert!(first.pull_progress(&topic, true));
        first.pull_asked(&topic);
        assert_eq!(second.claim_pull(topic), PullClaim::Elsewhere);
        assert!(second.pulls_elsewhere().contains(&topic));
    }
    // The pending buffer takes nothing for half a minute: no window ends,
    // and the claim does not age.
    for _ in 0..6 {
        tokio::time::sleep(Duration::from_secs(5)).await;
        first.pull_paused();
    }
    assert_eq!(second.claim_pull(topic), PullClaim::Elsewhere);
    assert!(first.pull_holds(&topic));
    // A window asked for that does not end loses the claim.
    tokio::time::sleep(Duration::from_secs(10)).await;
    assert_eq!(second.claim_pull(topic), PullClaim::Granted);
    assert!(!first.pull_holds(&topic));
    drop(first);
    drop(second);
}

/// H1: a peer whose every window "ends" with a declared `sent` but nothing new
/// stored keeps no topic claim: after a few such windows the claim goes back,
/// another session of the room takes the topic, and the idle session may not
/// claim it again while that one could. A claim that keeps storing loses it
/// too once its budget ran out, and the room's other session takes over.
#[tokio::test(start_paused = true)]
async fn a_peer_declaring_sent_without_storing_anything_loses_its_pull_claim() {
    let member = TestAccount::create("h1-idle-pull").await;
    let room_id = RoomId::from_bytes([0x73; 32]);
    let topic = RoomScopeId::from_bytes([0x74; 32]);
    let repairs = member.app.scoped_room_runtime.repairs();
    let (first_queue, _first_frames) = sync::WriterQueue::new_for_test();
    let (second_queue, _second_frames) = sync::WriterQueue::new_for_test();
    let liar = repairs.join(
        room_id,
        AccountId::from_bytes([0x67; 32]),
        &first_queue,
        None,
    );
    let honest = repairs.join(
        room_id,
        AccountId::from_bytes([0x68; 32]),
        &second_queue,
        None,
    );
    assert_eq!(liar.claim_pull(topic), PullClaim::Granted);
    // Every window ends at once, claiming operations were sent; none stored.
    let mut held = true;
    let mut windows = 0;
    while held {
        liar.pull_asked(&topic);
        tokio::time::sleep(Duration::from_secs(1)).await;
        held = liar.pull_progress(&topic, false);
        windows += 1;
        assert!(windows <= 8, "an idle pull keeps its claim");
    }
    assert!(!liar.pull_holds(&topic));
    assert!(
        !honest.pulls_elsewhere().contains(&topic),
        "no heads stay parked"
    );
    // S6: a loser is barred only while another session wants the topic.
    assert_eq!(
        liar.claim_pull(topic),
        PullClaim::Granted,
        "without another waiter the idle session may retry"
    );
    assert!(liar.pull_holds(&topic));
    liar.release_pull(&topic);
    honest.set_pull_wants([topic]);
    assert_eq!(
        liar.claim_pull(topic),
        PullClaim::Barred,
        "the idle session is barred while another wants the topic"
    );
    assert_eq!(honest.claim_pull(topic), PullClaim::Granted);

    // The honest pull stores every window, but its claim has a budget.
    let mut minutes = 0;
    while honest.pull_holds(&topic) {
        honest.pull_asked(&topic);
        tokio::time::sleep(Duration::from_secs(5)).await;
        assert!(honest.pull_progress(&topic, true) || !honest.pull_holds(&topic));
        minutes += 1;
        assert!(minutes <= 200, "a claim outlives its budget");
    }
    drop(liar);
    drop(honest);
}

/// C1: a want whose claim the session lost is not retried inside the same
/// [`sync::PullProbe::advance`] call while another session wants the topic:
/// the loop moves on (or ends) and the next tick retries the want, instead of
/// re-inserting it and finding the same barred topic again forever.
#[tokio::test(start_paused = true)]
async fn a_barred_pull_want_does_not_loop_inside_advance_pulls() {
    let member = TestAccount::create("c1-barred-want").await;
    let rooms = member.app.scoped_rooms();
    let room_id = rooms
        .create_space(&member.device, "Space", 1_000)
        .expect("create space")
        .room_id;
    let channel_id = rooms
        .create_channel(&member.device, room_id, "general", 1_010)
        .expect("create channel");
    let topic = channel_topic(room_id, channel_id);
    let repairs = member.app.scoped_room_runtime.repairs();
    let (queue, _frames) = sync::WriterQueue::new_for_test();
    let (other_queue, _other_frames) = sync::WriterQueue::new_for_test();
    let mut probe = sync::PullProbe::new(&member.app, room_id, &queue);
    let other = repairs.join(
        room_id,
        AccountId::from_bytes([0x69; 32]),
        &other_queue,
        None,
    );
    // The probe takes the channel's claim, then loses it after four windows
    // with nothing new stored; another session wants the topic meanwhile.
    probe.want(topic, RoomScopedTopicPullPart::ALL);
    probe
        .advance(&member.app, room_id, &queue)
        .expect("the pull claims the topic");
    assert_eq!(probe.running().get(&topic), Some(&2));
    other.set_pull_wants([topic]);
    for _ in 0..4 {
        probe.end(
            &member.app,
            room_id,
            member.account_id(),
            &member.device,
            topic,
            1,
            false,
        );
        // A window asked for keeps the next one in flight, so every ended
        // window counts as an idle one.
        probe
            .advance(&member.app, room_id, &queue)
            .expect("the pull asks for its next window");
    }
    assert!(probe.running().is_empty(), "the idle pull lost its claim");
    // A later event wants the topic again; the probe is barred while the
    // other session wants it, and must return instead of spinning here.
    probe.want(topic, RoomScopedTopicPullPart::ALL);
    let (done, finished) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let outcome = probe.advance(&member.app, room_id, &queue);
        let _ = done.send(outcome.is_ok());
    });
    assert!(
        finished
            .recv_timeout(Duration::from_secs(2))
            .is_ok_and(|ok| ok),
        "a barred want is retried on the next tick, never inside this call"
    );
    drop(other);
}

/// SR-A1 (M1): a range asked for again, farther -- the peer lost what the
/// first answer brought -- is answered again, whole, from the tip: what was
/// sent is never taken for held there, only the requester's tip, which it
/// showed it holds.
#[tokio::test]
async fn a_range_asked_again_is_answered_again() {
    const MESSAGES: u64 = 30;
    let owner = TestAccount::create("sr-a1-again-owner").await;
    let member = TestAccount::create("sr-a1-again-member").await;
    let (room_id, channel_id) = join_space_with_members(&owner, &[&member], 1_000);
    for index in 0..MESSAGES {
        owner
            .app
            .scoped_rooms()
            .send_text(
                &owner.device,
                room_id,
                channel_id,
                &format!("message {index}"),
                3_000 + index,
            )
            .expect("the owner sends");
    }
    let (lane, chain) = owner_chain(&owner, room_id, channel_id);
    let tip = &chain[4].unsigned;
    let first = &chain[10].unsigned;
    let upto = &chain[20].unsigned;
    let range = |upto: RoomOperationId| {
        let mut range = vec![tip.operation_id, upto];
        range.sort_unstable();
        range
    };

    let (queue, mut frames) = sync::WriterQueue::new_for_test();
    sync::serve_want_rounds_for_test(
        &owner.app,
        room_id,
        member.account_id(),
        &queue,
        &[(lane, vec![tip.operation_id])],
        &[range(first.operation_id), range(upto.operation_id)],
    )
    .await
    .expect("answer both rounds");
    // Each round's answer starts again at the chain's lowest position sent.
    let mut rounds: Vec<Vec<u64>> = Vec::new();
    while let Ok(queued) = frames.try_recv() {
        if let RoomScopedFrameKind::OpsPush { ops, .. } = queued.frame.kind {
            for operation in ops.as_slice() {
                let seq = operation.unsigned.id_body.author_seq;
                match rounds.last_mut() {
                    Some(round) if round.last().is_some_and(|last| *last < seq) => {
                        round.push(seq);
                    }
                    _ => rounds.push(vec![seq]),
                }
            }
        }
    }
    let from = tip.id_body.author_seq + 1;
    assert_eq!(
        rounds,
        vec![
            (from..=first.id_body.author_seq).collect::<Vec<u64>>(),
            (from..=upto.id_body.author_seq).collect::<Vec<u64>>(),
        ],
        "each round answered whole, from the tip"
    );
}

/// SR-A1: the most bytes a session's own frames -- neither operations nor
/// channel objects -- may take over one catch-up: heads and digests of the
/// Space's few topics, gossip control, presence, profile cards and authority
/// pages, each a few KiB at most, and none growing with what was missed.
const SESSION_OVERHEAD_BYTES: u64 = 64 * 1024;

/// SR-A1: a device that missed a stretch of a chain while away catches up
/// over one session with little more than it missed. The required opening
/// catalog precedes its digests and queues an ALL topic pull from the
/// device's actual held tip, a page at a time. Its heads wait behind that
/// pull, so the lane head is not fetched separately by id and repeated.
/// Every operation it pulls is one it missed, and only once; no page brings
/// the unforked tip it resumes from again. The frames carrying operations
/// and channel objects take at most 1.2 times the bytes of what it missed
/// as it travels -- each
/// operation, each object's commitment and ciphertext -- and the rest of the
/// sync stream, every byte the peer wrote it, at most
/// [`SESSION_OVERHEAD_BYTES`] more.
#[tokio::test(start_paused = true)]
async fn a_returning_peer_catches_up_with_little_more_than_it_missed() {
    returning_peer_catches_up(true, "sr-a1-returning").await;
}

/// G4: the same catch-up on the default 30-day window a join now stores,
/// with the missed stretch inside it.
#[tokio::test(start_paused = true)]
async fn a_returning_peer_catches_up_on_the_default_window() {
    returning_peer_catches_up(false, "sr-a1-returning-30").await;
}

async fn returning_peer_catches_up(hold_all: bool, label: &str) {
    const MISSED: u64 = 200;
    let owner = TestAccount::create(&format!("{label}-owner")).await;
    let member = TestAccount::create(&format!("{label}-member")).await;
    let (room_id, channel_id) = join_space_with_members(&owner, &[&member], 1_000);
    if hold_all {
        // Ordinary repair, not a join window (G4): hold it all.
        member
            .app
            .scoped_rooms()
            .set_device_history_window(room_id, hub_store::RoomScopedHistoryChoice::All, 1_100)
            .unwrap();
    } else {
        assert_eq!(
            member
                .app
                .store()
                .room_scoped_history_window(room_id)
                .unwrap()
                .choice,
            hub_store::RoomScopedHistoryChoice::Last30Days,
            "a join stores the default window"
        );
    }
    let channel = authoring::channel_scope(room_id, channel_id);
    let (lane, _) = owner_chain(&owner, room_id, channel_id);
    import_scope(&owner, &member, room_id, channel);
    if hold_all {
        import_scope(&owner, &member, room_id, lane);
    }

    // Away, the member misses what the owner sends.
    for index in 0..MISSED {
        owner
            .app
            .scoped_rooms()
            .send_text(
                &owner.device,
                room_id,
                channel_id,
                &format!("message {index}"),
                3_000 + index,
            )
            .expect("the owner sends");
    }
    let mut missed = Vec::new();
    for scope in [channel, lane] {
        let scope_id = derive_room_scope_id(&scope).expect("a scope id");
        missed.extend(
            authoring::fetch_scope_operations(owner.app.store(), scope)
                .expect("read the owner's scope")
                .into_iter()
                .filter(|operation| !holds(&member, scope_id, operation.unsigned.operation_id))
                .map(|operation| (scope_id, operation)),
        );
    }
    assert!(missed.len() >= usize::try_from(MISSED).expect("a count"));
    let missed_bytes: usize = missed
        .iter()
        .map(|(_, operation)| {
            let encoded = encode_canonical_body(operation).expect("encode an operation");
            // An object travels as its commitment, again, and its ciphertext.
            let object = object_of(&owner, operation).map_or(0, |object| {
                let publication =
                    decode_scoped_channel_publication(operation).expect("decode publication");
                let commitment =
                    encode_canonical_body(&publication.commitment).expect("encode a commitment");
                commitment.len() + object.ciphertext.len()
            });
            encoded.len() + object
        })
        .sum();
    if !hold_all {
        // A windowed channel's lanes come from its history pass; once it is
        // done the member holds what it missed.
        let pages = drive_windowed_pass(&owner, &member, room_id, channel_id).await;
        assert!(!pages.is_empty(), "the window's pass ran");
        let (queue, mut requests) = sync::WriterQueue::new_for_test();
        let mut reader = sync::HistoryReadProbe::new(&member.app, room_id, owner.account_id());
        reader
            .select(&member.app, room_id, channel_id, &queue)
            .unwrap();
        land_every_page(&owner, &member, room_id, &mut reader, &queue, &mut requests).await;
        for (scope_id, operation) in &missed {
            assert!(
                holds(&member, *scope_id, operation.unsigned.operation_id),
                "position {} arrives",
                operation.unsigned.id_body.author_seq
            );
        }
        return;
    }

    // Every byte the member reads on its sync stream -- a link's first
    // stream carries the handshake.
    let member_endpoint = member.endpoint_id();
    let read = Arc::new(AtomicU64::new(0));
    let counted = Arc::clone(&read);
    let tap: MemoryWriteTap = Arc::new(move |write: MemoryStreamWrite<'_>| {
        if write.reader == member_endpoint && write.stream != 0 {
            let bytes = u64::try_from(write.bytes.len()).unwrap_or(u64::MAX);
            counted.fetch_add(bytes, Ordering::Relaxed);
        }
    });
    let network = MemoryNetwork::new().with_write_tap(tap);
    let (member_session, owner_session) =
        session_with_owner(&network, &member, &owner, room_id, (42, 43)).await;
    let caught_up = until(
        || {
            missed.iter().all(|(scope_id, operation)| {
                holds(&member, *scope_id, operation.unsigned.operation_id)
            })
        },
        &[&member_session, &owner_session],
    )
    .await;
    assert!(caught_up, "the member caught up on everything it missed");
    let stats = member.app.scoped_room_runtime.repairs().stats(room_id);
    let read = read.load(Ordering::Relaxed);
    let overhead = read.saturating_sub(stats.carrying_frame_bytes);
    println!(
        "returning peer: missed {} operations, {missed_bytes} bytes; pulled {} operations; \
         read {read} bytes: {} in operation frames, {} in other frames, {overhead} beyond \
         operation frames",
        missed.len(),
        stats.pulled_operations,
        stats.carrying_frame_bytes,
        stats.other_frame_bytes,
    );
    // What it missed, all on the owner's lane. The opening-catalog ALL
    // pull makes the old digest-first lane-head replay unnecessary.
    let lane_id = derive_room_scope_id(&lane).expect("a scope id");
    assert!(missed.iter().all(|(scope_id, _)| *scope_id == lane_id));
    let exact = u64::try_from(missed.len()).expect("a count");
    assert_eq!(
        stats.pulled_operations,
        exact,
        "the member pulled {} operations for the {} it missed",
        stats.pulled_operations,
        missed.len()
    );
    let bound = missed_bytes as f64 * 1.2;
    assert!(
        stats.carrying_frame_bytes as f64 <= bound,
        "the member read {} bytes of operation frames for the {missed_bytes} it missed",
        stats.carrying_frame_bytes
    );
    assert!(
        overhead <= SESSION_OVERHEAD_BYTES,
        "the member read {overhead} bytes beyond its operation frames"
    );
    let _ = member_session.stop().await;
    let _ = owner_session.stop().await;
}

/// PB-E: a member storing the first three messages of the owner's lane,
/// thirty long, with the owner's chain of it.
struct ChainFixture {
    owner: TestAccount,
    member: TestAccount,
    room_id: RoomId,
    lane: RoomScopeIdBody,
    chain: Vec<SignedRoomScopedOperation>,
}

impl ChainFixture {
    async fn new(name: &str) -> Self {
        const MESSAGES: u64 = 30;
        let owner = TestAccount::create(&format!("{name}-owner")).await;
        let member = TestAccount::create(&format!("{name}-member")).await;
        let (room_id, channel_id) = join_space_with_members(&owner, &[&member], 1_000);
        for index in 0..MESSAGES {
            owner
                .app
                .scoped_rooms()
                .send_text(
                    &owner.device,
                    room_id,
                    channel_id,
                    &format!("message {index}"),
                    3_000 + index,
                )
                .expect("the owner sends");
        }
        import_scope(
            &owner,
            &member,
            room_id,
            authoring::channel_scope(room_id, channel_id),
        );
        let (lane, chain) = owner_chain(&owner, room_id, channel_id);
        import_as_is(&owner, &member, room_id, chain[..3].to_vec());
        Self {
            owner,
            member,
            room_id,
            lane,
            chain,
        }
    }

    /// The lane gap of the chain's position `index`, as a pending operation
    /// just above it shows it.
    fn gap(&self, index: usize) -> ScopedLaneGap {
        let wanted = &self.chain[index].unsigned;
        ScopedLaneGap {
            scope: self.lane,
            device_id: wanted.id_body.author_device_id,
            device_generation: wanted.id_body.author_device_generation,
            seq: wanted.id_body.author_seq,
            operation_id: wanted.operation_id,
        }
    }

    /// Stores the chain's positions `range` in the member.
    fn store(&self, range: std::ops::Range<usize>) {
        import_as_is(
            &self.owner,
            &self.member,
            self.room_id,
            self.chain[range].to_vec(),
        );
    }
}

/// PB-E: a peer that answers slowly but surely is timed by its late answer.
/// Its first request times out and goes to another peer, but its answer,
/// admitted a second past that deadline, still times its round trip and
/// ends its backoff, so its next request is not asked of another peer
/// before an answer that slow could come.
#[tokio::test(start_paused = true)]
async fn a_slow_but_live_peer_is_not_asked_again_early() {
    let fixture = ChainFixture::new("pb-e-slow").await;
    let store = fixture.member.app.store();
    let repairs = fixture.member.app.scoped_room_runtime.repairs();
    let slow_account = AccountId::from_bytes([0x61; 32]);
    let (slow_queue, mut slow_frames) = sync::WriterQueue::new_for_test();
    let (fast_queue, mut fast_frames) = sync::WriterQueue::new_for_test();
    let slow = repairs.join(fixture.room_id, slow_account, &slow_queue, None);
    let fast = repairs.join(
        fixture.room_id,
        AccountId::from_bytes([0x62; 32]),
        &fast_queue,
        None,
    );
    slow.want_lanes(store, &[&fixture.gap(9)], |_| true, |_| false)
        .expect("want the range");
    assert_eq!(wants_written(&mut slow_frames).len(), 1);
    // M5: the other peer shows the chain too, so the range may go to it.
    fast.want_lanes(store, &[&fixture.gap(9)], |_| true, |_| false)
        .expect("the other peer shows the range");

    // Past the slow peer's first timeout: the range goes to the other peer,
    // and the slow peer's timeout doubles.
    tokio::time::sleep(Duration::from_millis(2_100)).await;
    assert_eq!(wants_written(&mut fast_frames).len(), 1);
    assert_eq!(slow.timeout(), Duration::from_secs(4));

    // The slow peer's answer lands three seconds after it was asked.
    tokio::time::sleep(Duration::from_millis(900)).await;
    fixture.store(3..10);
    repairs.admitted(fixture.room_id, &fixture.chain[3..10], Some(slow_account));
    // Three seconds, plus four times half of it.
    let timeout = slow.timeout();
    assert!(
        (Duration::from_millis(8_500)..=Duration::from_millis(9_500)).contains(&timeout),
        "the late answer timed the slow peer: {timeout:?}"
    );

    slow.want_lanes(store, &[&fixture.gap(19)], |_| true, |_| false)
        .expect("want the next range");
    assert_eq!(wants_written(&mut slow_frames).len(), 1);
    tokio::time::sleep(Duration::from_secs(8)).await;
    assert!(
        wants_written(&mut fast_frames).is_empty(),
        "the slow peer's range is not asked of another peer early"
    );
    assert!(wants_written(&mut slow_frames).is_empty());
    assert_eq!(repairs.stats(fixture.room_id).timeouts, 1);
    drop(slow);
    drop(fast);
}

/// PB-E: a session's timeout doubles with each of its timeouts without
/// progress (RFC 6298, section 5.5) and falls back to its round trip once
/// an answer to a request asked of it once times one.
#[tokio::test(start_paused = true)]
async fn a_sessions_backoff_doubles_and_resets() {
    let fixture = ChainFixture::new("pb-e-backoff").await;
    let repairs = fixture.member.app.scoped_room_runtime.repairs();
    let account = AccountId::from_bytes([0x61; 32]);
    let (queue, mut frames) = sync::WriterQueue::new_for_test();
    let lone = repairs.join(fixture.room_id, account, &queue, None);
    lone.want_lanes(
        fixture.member.app.store(),
        &[&fixture.gap(9)],
        |_| true,
        |_| false,
    )
    .expect("want the range");
    assert_eq!(lone.timeout(), Duration::from_secs(2));
    tokio::time::sleep(Duration::from_millis(2_100)).await;
    assert_eq!(lone.timeout(), Duration::from_secs(4));
    tokio::time::sleep(Duration::from_secs(4)).await;
    assert_eq!(lone.timeout(), Duration::from_secs(8));
    assert_eq!(wants_written(&mut frames).len(), 3);

    // An operation asked of it once, answered a second later: its round
    // trip, one second plus four times half of it, and no backoff.
    let asked = &fixture.chain[15];
    lone.want_operations([(Some(fixture.lane), asked.unsigned.operation_id)]);
    assert_eq!(wants_written(&mut frames).len(), 1);
    tokio::time::sleep(Duration::from_secs(1)).await;
    repairs.admitted(fixture.room_id, std::slice::from_ref(asked), Some(account));
    assert_eq!(lone.timeout(), Duration::from_secs(3));
    drop(lone);
}

/// PB-E: a lane gap of one position waits for the live path's reordering
/// before it is asked for; the missing position arriving within the grace
/// closes it with no request. A gap of more positions is asked for at once.
#[tokio::test(start_paused = true)]
async fn a_lane_gap_closed_by_reordering_asks_nobody() {
    let fixture = ChainFixture::new("pb-e-reorder").await;
    let store = fixture.member.app.store();
    let repairs = fixture.member.app.scoped_room_runtime.repairs();
    let (queue, mut frames) = sync::WriterQueue::new_for_test();
    let lone = repairs.join(
        fixture.room_id,
        AccountId::from_bytes([0x61; 32]),
        &queue,
        None,
    );
    lone.want_lanes(store, &[&fixture.gap(3)], |_| true, |_| false)
        .expect("want the gap");
    assert!(
        wants_written(&mut frames).is_empty(),
        "a one-position gap waits for reordering"
    );
    // Within the grace, `REPAIR_REORDER_MIN` before any round trip.
    tokio::time::sleep(Duration::from_millis(50)).await;
    fixture.store(3..4);
    tokio::time::sleep(Duration::from_secs(5)).await;
    assert!(
        wants_written(&mut frames).is_empty(),
        "a gap reordering closed asks nobody"
    );
    assert_eq!(repairs.stats(fixture.room_id).requests, 0);

    lone.want_lanes(store, &[&fixture.gap(9)], |_| true, |_| false)
        .expect("want a longer gap");
    assert_eq!(
        wants_written(&mut frames).len(),
        1,
        "a gap of six positions is asked for at once"
    );
    drop(lone);
}

/// Every operation `server`'s pages of `pull` carry for `reader`, page by
/// page to the last, each page asked afresh from the one before's cursor;
/// only a page starting a chain names a seed.
fn serve_all(
    server: &TestAccount,
    room_id: RoomId,
    reader: AccountId,
    pull: &hub_core::room_scoped_session::RoomScopedHistoryPull,
    probe: &mut sync::HistoryServeProbe,
) -> Vec<RoomOperationId> {
    let mut served = Vec::new();
    let mut continuation = pull.clone();
    loop {
        let (queue, mut frames) = sync::WriterQueue::new_for_test();
        probe
            .request(&server.app, room_id, reader, &queue, continuation.clone())
            .unwrap();
        let RoomScopedFrameKind::HistoryPage(page) = frames.try_recv().unwrap().frame.kind else {
            panic!("expected a page");
        };
        assert!(page.operations.len() <= usize::from(pull.max_ops));
        assert!(page.floors.len() <= hub_core::limits::ROOM_SCOPED_SESSION_HISTORY_PAGE_FLOORS);
        served.extend(
            page.operations
                .as_slice()
                .iter()
                .map(|operation| operation.unsigned.operation_id),
        );
        match page.next {
            Some(next) => continuation.before = Some(next),
            None => return served,
        }
    }
}

/// RH3: serving is on. A readable member's pull is answered with a page, an
/// outsider's with `Unsupported` at once, which keeps its full-history
/// fallback. A session served past its budget gets no answer until its rate
/// earns one back -- never `Unsupported` -- and then the same page.
#[tokio::test(start_paused = true)]
async fn history_pulls_are_served_within_a_per_session_budget() {
    use hub_core::room_scoped_session::RoomScopedHistoryPull;
    let owner = TestAccount::create("rh3-budget-owner").await;
    let member = TestAccount::create("rh3-budget-member").await;
    let outsider = TestAccount::create("rh3-budget-outsider").await;
    let (room_id, channel_id) = join_space_with_members(&owner, &[&member], 1000);
    owner
        .app
        .scoped_rooms()
        .send_text(&owner.device, room_id, channel_id, "history", 3000)
        .unwrap();
    let pull = RoomScopedHistoryPull {
        topic: channel_topic(room_id, channel_id),
        since_ms: 0,
        before: None,
        max_ops: 32,
        ext: hub_core::room_scoped_session::RoomScopedHistoryExt {
            request_nonce: Some([0x75; 16]),
            order: Some(1),
            ..Default::default()
        },
    };
    let (queue, mut frames) = sync::WriterQueue::new_for_test();
    let mut probe = sync::HistoryServeProbe::new();
    probe
        .answer(
            &owner.app,
            room_id,
            outsider.account_id(),
            &queue,
            pull.clone(),
        )
        .unwrap();
    assert!(matches!(
        frames.try_recv().unwrap().frame.kind,
        RoomScopedFrameKind::Unsupported { kind: 54 }
    ));
    probe
        .answer(
            &owner.app,
            room_id,
            member.account_id(),
            &queue,
            pull.clone(),
        )
        .unwrap();
    let RoomScopedFrameKind::HistoryPage(first) = frames.try_recv().unwrap().frame.kind else {
        panic!("a readable member is served a page");
    };
    assert!(first.next.is_none());
    assert!(
        first.operations.as_slice().iter().any(|operation| operation
            .unsigned
            .id_body
            .created_at_ms
            == 3000)
    );
    probe.charge(hub_core::limits::ROOM_SCOPED_SESSION_HISTORY_PAGE_BYTES as u64 + 1);
    probe
        .answer(
            &owner.app,
            room_id,
            member.account_id(),
            &queue,
            pull.clone(),
        )
        .unwrap();
    assert!(
        frames.try_recv().is_err(),
        "a session past its budget waits: no page and no Unsupported"
    );
    tokio::time::advance(Duration::from_secs(1)).await;
    probe
        .answer(&owner.app, room_id, member.account_id(), &queue, pull)
        .unwrap();
    match frames.try_recv().unwrap().frame.kind {
        RoomScopedFrameKind::HistoryPage(again) => assert_eq!(again, first),
        other => panic!("expected the page once the rate earned it back, got {other:?}"),
    }
}

/// RH3: real durable chain positions, objects and WriterQueue. A page serves
/// the owner's chain from its seed -- its highest anchor created at or
/// before the window's start -- up its link, oldest first. A retry is read
/// afresh and identical; its continuation goes on up the chain; only the
/// page that starts the chain names its seed; unreadable topics never yield
/// a page; lanes the channel lists without a stored chain are passed over.
#[tokio::test]
async fn history_pull_serves_seeded_runs_replays_exactly_and_preserves_read_gates() {
    use hub_core::room_scoped_session::{RoomScopedHistoryPage, RoomScopedHistoryPull};
    let owner = TestAccount::create("rh3a-owner").await;
    let member = TestAccount::create("rh3a-member").await;
    let outsider = TestAccount::create("rh3a-outsider").await;
    let (room_id, channel_id) = join_space_with_members(&owner, &[&member], 1000);
    for index in 0..6 {
        owner
            .app
            .scoped_rooms()
            .send_text(
                &owner.device,
                room_id,
                channel_id,
                &format!("history {index}"),
                3000 + index,
            )
            .unwrap();
    }
    let lane = lane_scope(&owner, room_id, channel_id, owner.account_id());
    let mut chain = authoring::fetch_scope_operations(owner.app.store(), lane).unwrap();
    chain.sort_by_key(|operation| operation.unsigned.id_body.author_seq);
    let seed = chain
        .iter()
        .filter(|operation| {
            index::carries_anchor(operation) && operation.unsigned.id_body.created_at_ms <= 3000
        })
        .next_back()
        .expect("the lane is anchored before the window")
        .clone();
    let expected: Vec<RoomOperationId> = chain
        .iter()
        .skip_while(|operation| operation.unsigned.operation_id != seed.unsigned.operation_id)
        .map(|operation| operation.unsigned.operation_id)
        .collect();
    assert!(
        expected.len() >= 7,
        "the seed and the six messages above it"
    );
    let topic = channel_topic(room_id, channel_id);
    let pull = RoomScopedHistoryPull {
        topic,
        since_ms: 3000,
        before: None,
        max_ops: 2,
        ext: hub_core::room_scoped_session::RoomScopedHistoryExt {
            request_nonce: Some([0x71; 16]),
            order: Some(2),
            ..Default::default()
        },
    };
    let ids = |page: &RoomScopedHistoryPage| -> Vec<RoomOperationId> {
        page.operations
            .as_slice()
            .iter()
            .map(|operation| operation.unsigned.operation_id)
            .collect()
    };
    let (queue, mut frames) = sync::WriterQueue::new_for_test();
    let mut probe = sync::HistoryServeProbe::new();
    probe
        .request(
            &owner.app,
            room_id,
            member.account_id(),
            &queue,
            pull.clone(),
        )
        .unwrap();
    let first: RoomScopedHistoryPage = match frames.try_recv().unwrap().frame.kind {
        RoomScopedFrameKind::HistoryPage(page) => page,
        other => panic!("expected history page, got {other:?}"),
    };
    assert_eq!(
        first.ext.request_nonce, pull.ext.request_nonce,
        "a page echoes its request selector"
    );
    assert_eq!(ids(&first), expected[..2].to_vec());
    assert_eq!(
        first.floors.len(),
        1,
        "the page starting the chain seeds it"
    );
    assert_eq!(
        first.floors.as_slice()[0].operation_id,
        seed.unsigned.operation_id
    );
    assert_eq!(
        first.floors.as_slice()[0].seq,
        seed.unsigned.id_body.author_seq
    );
    let last = first.operations.as_slice().last().unwrap();
    assert_eq!(
        first.next,
        Some((last.unsigned.id_body.author_seq, last.unsigned.operation_id))
    );
    assert_eq!(
        first.objects.len(),
        first
            .operations
            .as_slice()
            .iter()
            .filter(
                |operation| operation.unsigned.id_body.operation_kind == RoomOperationKind::MESSAGE
            )
            .count(),
        "each entitled message's object rides with it"
    );
    for nonce in [[0x72; 16], [0x73; 16]] {
        let mut bound = pull.clone();
        bound.ext.request_nonce = Some(nonce);
        probe
            .request(&owner.app, room_id, member.account_id(), &queue, bound)
            .unwrap();
        let RoomScopedFrameKind::HistoryPage(mut response) = frames.try_recv().unwrap().frame.kind
        else {
            panic!("bound retry");
        };
        assert_eq!(
            response.ext.request_nonce,
            Some(nonce),
            "a retry echoes THIS accepted request selector"
        );
        response.ext.request_nonce = first.ext.request_nonce;
        assert_eq!(
            response, first,
            "request binding changes no Original/object/floor contents"
        );
    }
    probe
        .request(
            &owner.app,
            room_id,
            member.account_id(),
            &queue,
            pull.clone(),
        )
        .unwrap();
    match frames.try_recv().unwrap().frame.kind {
        RoomScopedFrameKind::HistoryPage(replay) => assert_eq!(replay, first),
        other => panic!("expected replay, got {other:?}"),
    }
    assert_eq!(
        serve_all(&owner, room_id, member.account_id(), &pull, &mut probe),
        expected
    );
    assert!(
        probe
            .request(
                &owner.app,
                room_id,
                outsider.account_id(),
                &queue,
                pull.clone()
            )
            .is_err()
    );
    assert!(frames.try_recv().is_err());

    // The selected channel never scans another readable channel's member lanes.
    // A malformed oversized raw row there would make a whole-room traversal
    // fail (and allocate before its bound).
    let other_channel = owner
        .app
        .scoped_rooms()
        .create_channel(&owner.device, room_id, "unrelated", 4000)
        .unwrap();
    let other_topic = channel_topic(room_id, other_channel);
    let mut poison = hub_store::RoomScopedIndexDelta::for_room(room_id);
    let mut malformed = other_topic.as_bytes().to_vec();
    malformed.push(1);
    poison.put(
        hub_store::RoomScopedIndexTable::Lanes,
        &malformed,
        &vec![0; hub_core::peer_governance_exchange::MAX_PEER_GOVERNANCE_SELECTED_BODY_BYTES + 1],
    );
    owner.app.store().commit_room_scoped_index(&poison).unwrap();
    let mut fresh = sync::HistoryServeProbe::new();
    assert_eq!(
        serve_all(&owner, room_id, member.account_id(), &pull, &mut fresh),
        expected
    );

    // Nine more lanes the channel lists, with no chain stored, are passed
    // over: pages go on past them, and no signed original changes.
    let mut overfull = hub_store::RoomScopedIndexDelta::for_room(room_id);
    for marker in 30..39u8 {
        let account = AccountId::from_bytes([marker; 32]);
        let membership = RoomOperationId::from_bytes([marker + 100; 32]);
        let key = hub_store::lanes_key(topic, account, membership);
        let scope = derive_room_scope_id(&authoring::writer_scope(
            room_id, channel_id, account, membership,
        ))
        .unwrap();
        overfull.put(
            hub_store::RoomScopedIndexTable::Lanes,
            &key,
            scope.as_bytes(),
        );
    }
    owner
        .app
        .store()
        .commit_room_scoped_index(&overfull)
        .unwrap();
    let mut past = sync::HistoryServeProbe::new();
    assert_eq!(
        serve_all(&owner, room_id, member.account_id(), &pull, &mut past),
        expected
    );
    for operation in &chain {
        let scope = derive_room_scope_id(&operation.unsigned.id_body.scope).unwrap();
        assert_eq!(
            owner
                .app
                .store()
                .room_scoped_durable_operation(scope, operation.unsigned.operation_id)
                .unwrap()
                .as_ref(),
            Some(operation)
        );
    }
}

/// Real two-store serving/receiver path: a forged unsigned final floor
/// rolls back Originals and cursor, then the same owned request can accept
/// the exact signed page. A completed scope matches the normal content view.
#[tokio::test(start_paused = true)]
async fn matched_history_receiver_commits_exact_originals_and_rejects_forged_floor_atomically() {
    let owner = TestAccount::create("rh3b-match-owner").await;
    let member = TestAccount::create("rh3b-match-member").await;
    let (room, channel) = join_space_with_members(&owner, &[&member], 1000);
    import_scope(&owner, &member, room, authoring::space_scope(room));
    import_scope(
        &owner,
        &member,
        room,
        authoring::channel_scope(room, channel),
    );
    let lane = lane_scope(&owner, room, channel, owner.account_id());
    // Keep real signed OPENED/ANCHORED/key controls through normal admission.
    import_scope(&owner, &member, room, lane);
    let message = owner
        .app
        .scoped_rooms()
        .send_text(&owner.device, room, channel, "bound source", 3000)
        .unwrap()
        .operation_id;
    // A window's pass, reaching back past the Space's start: it keeps its
    // completed cursor, which an `All` Space's pass to the start removes.
    member
        .app
        .scoped_rooms()
        .set_device_history_window(room, hub_store::RoomScopedHistoryChoice::Last30Days, 3000)
        .unwrap();
    let (request_queue, mut requests) = sync::WriterQueue::new_for_test();
    let (response_queue, mut responses) = sync::WriterQueue::new_for_test();
    let mut reader = sync::HistoryReadProbe::new(&member.app, room, owner.account_id());
    reader
        .select(&member.app, room, channel, &request_queue)
        .unwrap();
    let RoomScopedFrameKind::HistoryPull(pull) = request_queue
        .written_for_test(requests.try_recv().unwrap())
        .kind
    else {
        panic!("bound request")
    };
    assert!(pull.ext.request_nonce.is_some());
    let mut server = sync::HistoryServeProbe::new();
    server
        .request(
            &owner.app,
            room,
            member.account_id(),
            &response_queue,
            pull.clone(),
        )
        .unwrap();
    let RoomScopedFrameKind::HistoryPage(page) = response_queue
        .written_for_test(responses.try_recv().unwrap())
        .kind
    else {
        panic!("bound page")
    };
    assert_eq!(page.ext.request_nonce, pull.ext.request_nonce);
    assert!(page.next.is_none());
    assert!(!page.floors.is_empty());
    let mut forged = page.clone();
    let mut floors = forged.floors.as_slice().to_vec();
    floors[0].seq += 1;
    forged.floors = hub_core::bounded::BoundedVec::new(floors).unwrap();
    assert!(
        reader
            .receive(&member.app, room, &request_queue, forged)
            .is_err()
    );
    assert!(
        member
            .app
            .store()
            .room_scoped_durable_operation(derive_room_scope_id(&lane).unwrap(), message)
            .unwrap()
            .is_none()
    );
    assert_eq!(
        member
            .app
            .store()
            .room_scoped_backfill_cursor(room, channel)
            .unwrap(),
        None
    );
    assert!(
        reader
            .receive(&member.app, room, &request_queue, page.clone())
            .unwrap()
    );
    assert_eq!(
        member
            .app
            .store()
            .room_scoped_backfill_cursor(room, channel)
            .unwrap(),
        Some(hub_store::RoomScopedBackfillCursor {
            before: None,
            done: false,
            full: false,
            within: None,
            phase: hub_store::RoomScopedBackfillPhase::Tails,
        })
    );
    assert!(has_message_text(&member, room, channel, "bound source"));
    for operation in page.operations.as_slice() {
        let scope = derive_room_scope_id(&operation.unsigned.id_body.scope).unwrap();
        assert_eq!(
            member
                .app
                .store()
                .room_scoped_durable_operation(scope, operation.unsigned.operation_id)
                .unwrap(),
            Some(operation.clone())
        );
    }
}

/// Changing the actual device policy cancels the owned old nonce. Its
/// delayed final page cannot complete the new window or advance its cursor.
#[tokio::test(start_paused = true)]
async fn widened_history_ignores_the_delayed_bound_final_page_of_an_old_window() {
    let owner = TestAccount::create("rh3b-window-owner").await;
    let member = TestAccount::create("rh3b-window-member").await;
    let (room, channel) = join_space_with_members(&owner, &[&member], 1000);
    import_scope(&owner, &member, room, authoring::space_scope(room));
    import_scope(
        &owner,
        &member,
        room,
        authoring::channel_scope(room, channel),
    );
    import_scope(
        &owner,
        &member,
        room,
        lane_scope(&owner, room, channel, owner.account_id()),
    );
    member
        .app
        .scoped_rooms()
        .set_device_history_window(
            room,
            hub_store::RoomScopedHistoryChoice::Last7Days,
            8 * 86_400_000,
        )
        .unwrap();
    let (queue, mut requests) = sync::WriterQueue::new_for_test();
    let (reply, mut pages) = sync::WriterQueue::new_for_test();
    let mut reader = sync::HistoryReadProbe::new(&member.app, room, owner.account_id());
    reader.select(&member.app, room, channel, &queue).unwrap();
    let RoomScopedFrameKind::HistoryPull(old) =
        queue.written_for_test(requests.try_recv().unwrap()).kind
    else {
        panic!("request")
    };
    let mut server = sync::HistoryServeProbe::new();
    server
        .request(&owner.app, room, member.account_id(), &reply, old.clone())
        .unwrap();
    let RoomScopedFrameKind::HistoryPage(stale) =
        reply.written_for_test(pages.try_recv().unwrap()).kind
    else {
        panic!("page")
    };
    member
        .app
        .scoped_rooms()
        .set_device_history_window(
            room,
            hub_store::RoomScopedHistoryChoice::All,
            8 * 86_400_000,
        )
        .unwrap();
    reader.select(&member.app, room, channel, &queue).unwrap();
    let RoomScopedFrameKind::HistoryPull(new) =
        queue.written_for_test(requests.try_recv().unwrap()).kind
    else {
        panic!("fresh request")
    };
    assert_ne!(new.ext.request_nonce, old.ext.request_nonce);
    assert!(!reader.receive(&member.app, room, &queue, stale).unwrap());
    assert_eq!(
        member
            .app
            .store()
            .room_scoped_backfill_cursor(room, channel)
            .unwrap(),
        None
    );
}

/// One real Space budget/selection is shared by two authenticated sessions.
/// A newly admitted live publication postpones the held page, and legacy
/// fallback waits while the other live session still supports bound pages.
#[tokio::test(start_paused = true)]
async fn two_history_sessions_share_ownership_bytes_and_yield_to_actual_live_admission() {
    let owner = TestAccount::create("rh3b-budget-owner").await;
    let member = TestAccount::create("rh3b-budget-member").await;
    let peer = TestAccount::create("rh3b-budget-peer").await;
    let (room, channel) = join_space_with_members(&owner, &[&member, &peer], 1000);
    import_scope(&owner, &member, room, authoring::space_scope(room));
    import_scope(
        &owner,
        &member,
        room,
        authoring::channel_scope(room, channel),
    );
    import_scope(
        &owner,
        &member,
        room,
        lane_scope(&owner, room, channel, owner.account_id()),
    );
    // A window's pass, reaching back past the Space's start: it keeps its
    // completed cursor, which an `All` Space's pass to the start removes.
    member
        .app
        .scoped_rooms()
        .set_device_history_window(room, hub_store::RoomScopedHistoryChoice::Last30Days, 3000)
        .unwrap();
    for index in 0..20 {
        owner
            .app
            .scoped_rooms()
            .send_text(
                &owner.device,
                room,
                channel,
                // The largest text a message carries, so pages are heavy.
                &super::test_support::text_of_bytes(
                    "",
                    hub_core::channel_message_payload::CHANNEL_MESSAGE_TEXT_BYTES,
                ),
                3000 + index,
            )
            .unwrap();
    }
    let (one, mut first) = sync::WriterQueue::new_for_test();
    let (two, mut second) = sync::WriterQueue::new_for_test();
    let mut reader = sync::HistoryReadProbe::new(&member.app, room, owner.account_id());
    let mut sibling = sync::HistoryReadProbe::new(&member.app, room, peer.account_id());
    reader.select(&member.app, room, channel, &one).unwrap();
    let RoomScopedFrameKind::HistoryPull(pull) =
        one.written_for_test(first.try_recv().unwrap()).kind
    else {
        panic!("request")
    };
    sibling.select(&member.app, room, channel, &two).unwrap();
    assert!(second.try_recv().is_err(), "one accepted request per Space");
    // A real authoring commit publishes newly admitted live bytes.
    member
        .app
        .scoped_rooms()
        .ensure_writer_lane(&member.device, room, channel, 2000)
        .unwrap();
    member
        .app
        .scoped_rooms()
        .send_text(&member.device, room, channel, "live wins", 2100)
        .unwrap();
    let (reply, mut responses) = sync::WriterQueue::new_for_test();
    let mut server = sync::HistoryServeProbe::new();
    server
        .request(&owner.app, room, member.account_id(), &reply, pull.clone())
        .unwrap();
    let RoomScopedFrameKind::HistoryPage(page) =
        reply.written_for_test(responses.try_recv().unwrap()).kind
    else {
        panic!("page")
    };
    assert!(reader.receive(&member.app, room, &one, page).unwrap());
    assert_eq!(
        member
            .app
            .store()
            .room_scoped_backfill_cursor(room, channel)
            .unwrap(),
        None,
        "actual live push pauses page admission"
    );
    let due = reader.due(&member.app, room).unwrap();
    assert!(due >= tokio::time::Instant::now() + Duration::from_secs(1));
    tokio::time::advance(Duration::from_secs(1)).await;
    reader.drive(&member.app, room, &one).unwrap();
    assert!(
        member
            .app
            .store()
            .room_scoped_backfill_cursor(room, channel)
            .unwrap()
            .is_some_and(|cursor| { cursor.phase == hub_store::RoomScopedBackfillPhase::Tails })
    );
    // Register another real scope and retain the still-bound session.
    let another = owner
        .app
        .scoped_rooms()
        .create_channel(&owner.device, room, "next scope", 5000)
        .unwrap();
    owner
        .app
        .scoped_rooms()
        .grant_channel_access(
            &owner.device,
            room,
            another,
            RoomChannelAccessGrantee::Member {
                account_id: member.account_id(),
                membership_operation_id: membership(&owner, room, member.account_id()),
            },
            RoomChannelAccessMode::READ_WRITE,
            5100,
        )
        .unwrap();
    import_scope(&owner, &member, room, authoring::space_scope(room));
    import_scope(
        &owner,
        &member,
        room,
        authoring::channel_scope(room, another),
    );
    reader.select(&member.app, room, another, &one).unwrap();
    assert!(
        first.try_recv().is_err(),
        "owned canonical page bytes delay the next Scope request"
    );
    assert!(
        reader.due(&member.app, room).unwrap() > tokio::time::Instant::now(),
        "one shared Space byte debt remains after the live pause"
    );
    let book = member.app.scoped_room_runtime.history_backfill();
    assert!(book.select(room, another, 1).unwrap());
    sibling.unsupported(&member.app, room);
    assert!(
        book.fallback(room).is_empty(),
        "a live bound peer preserves ranged mode"
    );
    reader.unsupported(&member.app, room);
    assert!(
        book.fallback(room).contains(&channel_topic(room, another)),
        "the unsupported channel falls back"
    );
}

/// Actual cryptographically verified boundary bytes, a stale real window,
/// and a second store demonstrate first-floor/Original/cursor atomicity. A
/// chain held nothing of lands only with a seed naming its lowest signed
/// operation: no seed, or a claim off that operation, lands nothing.
#[tokio::test]
async fn a_verified_history_first_floor_rolls_back_with_a_stale_window_and_commits_with_its_original()
 {
    let owner = TestAccount::create("rh3b-floor-owner").await;
    let member = TestAccount::create("rh3b-floor-member").await;
    let (room, channel) = join_space_with_members(&owner, &[&member], 1000);
    let id = owner
        .app
        .scoped_rooms()
        .send_text(&owner.device, room, channel, "signed boundary", 3000)
        .unwrap()
        .operation_id;
    let lane = lane_scope(&owner, room, channel, owner.account_id());
    let scope = derive_room_scope_id(&lane).unwrap();
    let operation = owner
        .app
        .store()
        .room_scoped_durable_operation(scope, id)
        .unwrap()
        .unwrap();
    assert!(operation.unsigned.id_body.author_seq > 1);
    let authority = owner
        .app
        .scoped_rooms()
        .local_account_authority(room)
        .unwrap();
    let record = hub_core::room_scoped_support::RoomScopedSupportOperation {
        version: WireVersion::new(),
        scope: lane,
        operation_id: id,
    };
    let token = hub_room::verify_scoped_support_signature(&record, &operation, &authority)
        .unwrap()
        .into_owned_token();
    let dir = tempfile::tempdir().unwrap();
    let store = hub_store::Store::open(Some(dir.path())).unwrap();
    let batch = hub_store::RoomScopedAdmissionBatch {
        room_id: room,
        operations: hub_core::bounded::BoundedVec::new(vec![token.clone()]).unwrap(),
        objects: hub_core::bounded::BoundedVec::new(Vec::new()).unwrap(),
        index: hub_store::RoomScopedIndexDelta::for_room(room),
        deletion_work: false,
        key_bundle_listings: Vec::new(),
    };
    let claim = hub_core::room_scoped_session::RoomScopedHistoryFloor {
        chain: hub_core::room_scoped_governance::derive_room_scoped_chain_ref(
            &hub_core::room_scoped_governance::RoomScopedChainRefIdBody {
                version: WireVersion::new(),
                scope: lane,
                account_id: operation.unsigned.id_body.author_account_id,
                device_id: operation.unsigned.id_body.author_device_id,
                device_generation: operation.unsigned.id_body.author_device_generation,
            },
        )
        .unwrap(),
        seq: operation.unsigned.id_body.author_seq,
        operation_id: id,
    };
    let context = hub_store::RoomScopedHistoryAdmissionContext {
        room,
        channel,
        window: Default::default(),
        expected_cursor: None,
        next: hub_store::RoomScopedBackfillCursor {
            before: None,
            done: true,
            full: false,
            within: None,
            phase: hub_store::RoomScopedBackfillPhase::Walk,
        },
        expected_room_revision: 0,
        keep_cursor: false,
        required_operations: vec![id],
        required_scopes: std::collections::BTreeMap::from([(id, scope)]),
        seeds: vec![claim],
    };
    let seeds = [token];
    store
        .put_room_scoped_history_window(
            room,
            hub_store::RoomScopedHistoryWindow::at(
                hub_store::RoomScopedHistoryChoice::Last7Days,
                7 * 86_400_000,
            ),
        )
        .unwrap();
    assert!(matches!(
        store.commit_room_scoped_history_admission(&batch, &context, &seeds, 64),
        Err(hub_store::RoomScopedAdmissionError::StaleHistoryContext)
    ));
    let body = &operation.unsigned.id_body;
    assert!(
        store
            .room_scoped_durable_operation(scope, id)
            .unwrap()
            .is_none()
    );
    assert!(
        store
            .room_scoped_lane_floor(scope, body.author_device_id, body.author_device_generation)
            .unwrap()
            .is_none()
    );
    assert_eq!(
        store.room_scoped_backfill_cursor(room, channel).unwrap(),
        None
    );
    store
        .put_room_scoped_history_window(room, Default::default())
        .unwrap();
    let unseeded = hub_store::RoomScopedHistoryAdmissionContext {
        seeds: Vec::new(),
        ..context.clone()
    };
    let off = hub_store::RoomScopedHistoryAdmissionContext {
        seeds: vec![hub_core::room_scoped_session::RoomScopedHistoryFloor {
            seq: claim.seq + 1,
            ..claim
        }],
        ..context.clone()
    };
    for (forged, tokens) in [(&unseeded, &[][..]), (&off, &seeds[..])] {
        assert!(matches!(
            store.commit_room_scoped_history_admission(&batch, forged, tokens, 64),
            Err(hub_store::RoomScopedAdmissionError::InvalidHistoryContext)
        ));
        assert!(
            store
                .room_scoped_durable_operation(scope, id)
                .unwrap()
                .is_none()
        );
        assert!(
            store
                .room_scoped_lane_floor(scope, body.author_device_id, body.author_device_generation)
                .unwrap()
                .is_none()
        );
        assert_eq!(
            store.room_scoped_backfill_cursor(room, channel).unwrap(),
            None
        );
    }
    store
        .commit_room_scoped_history_admission(&batch, &context, &seeds, 64)
        .unwrap();
    assert_eq!(
        store.room_scoped_durable_operation(scope, id).unwrap(),
        Some(operation.clone())
    );
    assert_eq!(
        store
            .room_scoped_lane_floor(scope, body.author_device_id, body.author_device_generation)
            .unwrap(),
        hub_store::RoomScopedLaneFloor::at(&operation)
    );
    assert_eq!(
        store.room_scoped_backfill_cursor(room, channel).unwrap(),
        Some(context.next)
    );
}

#[tokio::test(start_paused = true)]
async fn a_refused_history_request_records_no_shared_nonce_cursor_or_phase() {
    let owner = TestAccount::create("rh3b-refuse-owner").await;
    let member = TestAccount::create("rh3b-refuse-member").await;
    let (room, channel) = join_space_with_members(&owner, &[&member], 1000);
    import_scope(&owner, &member, room, authoring::space_scope(room));
    import_scope(
        &owner,
        &member,
        room,
        authoring::channel_scope(room, channel),
    );
    let closing = sync::WriterQueue::new();
    closing.enqueue_close(hub_core::room_scoped_session::RoomScopedCloseCode::DONE);
    let mut rejected = sync::HistoryReadProbe::new(&member.app, room, owner.account_id());
    rejected
        .select(&member.app, room, channel, &closing)
        .unwrap();
    assert!(
        rejected.due(&member.app, room).is_none(),
        "queue refusal waits for real capacity/session work"
    );
    assert_eq!(
        member
            .app
            .store()
            .room_scoped_backfill_cursor(room, channel)
            .unwrap(),
        None
    );
    let (queue, mut frames) = sync::WriterQueue::new_for_test();
    let mut other = sync::HistoryReadProbe::new(&member.app, room, owner.account_id());
    other.select(&member.app, room, channel, &queue).unwrap();
    assert!(
        matches!(
            queue.written_for_test(frames.try_recv().unwrap()).kind,
            RoomScopedFrameKind::HistoryPull(_)
        ),
        "the other session can own the first accepted request after the real refusal"
    );
}

#[tokio::test(start_paused = true)]
async fn ranged_history_waits_for_pending_permission_reconciliation_without_recording_a_request() {
    let owner = TestAccount::create("rh7f-pending-owner").await;
    let member = TestAccount::create("rh7f-pending-member").await;
    let (room, channel) = join_space_with_members(&owner, &[&member], 1000);
    owner
        .app
        .scoped_rooms()
        .send_text(&owner.device, room, channel, "real source", 2000)
        .unwrap();
    owner
        .app
        .scoped_rooms()
        .set_channel_permission_override(
            &owner.device,
            room,
            channel,
            hub_core::room_permission_controls::RoomPermissionOverrideTarget::Everyone,
            RoomPermissions::NONE,
            RoomPermissions::ADD_REACTIONS,
            2100,
        )
        .unwrap();
    assert!(matches!(
        index::require_scope_permission_fresh(owner.app.store(), room, channel),
        Err(super::ScopedRoomError::Pending { .. })
    ));
    let (queue, mut frames) = sync::WriterQueue::new_for_test();
    let mut reader = sync::HistoryReadProbe::new(&owner.app, room, member.account_id());
    reader.select(&owner.app, room, channel, &queue).unwrap();
    assert!(
        frames.try_recv().is_err(),
        "dirty 7f scope emits no request or nonce"
    );
    assert!(
        reader.due(&owner.app, room).is_none(),
        "only the actual owned upgrade event retries Pending"
    );
    assert_eq!(
        owner
            .app
            .store()
            .room_scoped_backfill_cursor(room, channel)
            .unwrap(),
        None
    );
    for _ in 0..64 {
        index::ensure_index_ready(&owner.app, room).unwrap();
        if index::require_scope_permission_fresh(owner.app.store(), room, channel).is_ok() {
            break;
        }
    }
    index::require_scope_permission_fresh(owner.app.store(), room, channel).unwrap();
    reader.drive(&owner.app, room, &queue).unwrap();
    assert!(
        matches!(
            queue.written_for_test(frames.try_recv().unwrap()).kind,
            RoomScopedFrameKind::HistoryPull(_)
        ),
        "completed current source work permits the first actual queued request"
    );
}

#[tokio::test(start_paused = true)]
async fn ranged_history_wakes_when_room_permission_work_changes_no_channel() {
    let owner = TestAccount::create("history-index-wake-owner").await;
    let member = TestAccount::create("history-index-wake-member").await;
    let (room, channel) = join_space_with_members(&owner, &[&member], 1000);
    owner
        .app
        .scoped_rooms()
        .send_text(&owner.device, room, channel, "seed", 2000)
        .unwrap();
    let state = governance::state(&owner.app, room).unwrap();
    let mask = hub_room::GovernanceView::everyone_permissions(&*state).standing;
    owner
        .app
        .scoped_rooms()
        .set_everyone_permissions(&owner.device, room, mask, 2100)
        .unwrap();
    assert!(index::require_scope_permission_fresh(owner.app.store(), room, channel).is_err());
    let (queue, mut frames) = sync::WriterQueue::new_for_test();
    let mut reader = sync::HistoryReadProbe::new(&owner.app, room, member.account_id());
    reader.select(&owner.app, room, channel, &queue).unwrap();
    assert!(reader.due(&owner.app, room).is_none());
    assert!(frames.try_recv().is_err());
    for _ in 0..64 {
        index::ensure_index_ready(&owner.app, room).unwrap();
        if index::require_scope_permission_fresh(owner.app.store(), room, channel).is_ok() {
            break;
        }
    }
    index::require_scope_permission_fresh(owner.app.store(), room, channel).unwrap();
    assert!(
        reader.due(&owner.app, room).is_some(),
        "finished room-wide index work must rearm history even without changed channel rows"
    );
    reader.drive(&owner.app, room, &queue).unwrap();
    assert!(matches!(
        queue.written_for_test(frames.try_recv().unwrap()).kind,
        RoomScopedFrameKind::HistoryPull(_)
    ));
}

const DAY_MS: u64 = 86_400_000;

/// `member` opens its writer lane in `channel_id` at `from_ms` and writes
/// `texts` messages a millisecond apart in its own store, holding the
/// Space's governance and the channel, and `owner` imports the lane.
fn member_writes(
    owner: &TestAccount,
    member: &TestAccount,
    room_id: RoomId,
    channel_id: RoomChannelId,
    texts: u64,
    from_ms: u64,
) {
    import_scope(owner, member, room_id, authoring::space_scope(room_id));
    import_scope(
        owner,
        member,
        room_id,
        authoring::channel_scope(room_id, channel_id),
    );
    // The owner's lane holds the channel key sealed for the member.
    import_scope(
        owner,
        member,
        room_id,
        lane_scope(owner, room_id, channel_id, owner.account_id()),
    );
    member
        .app
        .scoped_rooms()
        .ensure_writer_lane(&member.device, room_id, channel_id, from_ms)
        .unwrap();
    for index in 0..texts {
        member
            .app
            .scoped_rooms()
            .send_text(
                &member.device,
                room_id,
                channel_id,
                &format!("written {index}"),
                from_ms + 1 + index,
            )
            .unwrap();
    }
    import_scope(
        member,
        owner,
        room_id,
        lane_scope(owner, room_id, channel_id, member.account_id()),
    );
}

/// RH (P2.8): a channel of eleven writer chains -- more than one page's
/// eight seeds -- is served page after page, each read afresh from its
/// cursor with no page kept: every chain once, every stored operation of
/// it once, and each page's floors naming only chains that page starts.
#[tokio::test]
async fn history_pages_go_on_past_eight_chains_and_seed_each_chain_once() {
    use hub_core::room_scoped_session::RoomScopedHistoryPull;
    let owner = TestAccount::create("rh6b-chains-owner").await;
    let mut members = Vec::new();
    for index in 0..10 {
        members.push(TestAccount::create(&format!("rh6b-chains-{index}")).await);
    }
    let joined: Vec<&TestAccount> = members.iter().collect();
    let (room_id, channel_id) = join_space_with_members(&owner, &joined, 1000);
    for (index, member) in (0_u64..).zip(&members) {
        member_writes(&owner, member, room_id, channel_id, 2, 5_000 + index * 100);
    }
    owner
        .app
        .scoped_rooms()
        .send_text(&owner.device, room_id, channel_id, "owner", 7_000)
        .unwrap();
    let mut expected = BTreeSet::new();
    for author in std::iter::once(&owner).chain(&members) {
        let lane = lane_scope(&owner, room_id, channel_id, author.account_id());
        for operation in authoring::fetch_scope_operations(owner.app.store(), lane).unwrap() {
            expected.insert(operation.unsigned.operation_id);
        }
    }
    let mut pull = RoomScopedHistoryPull {
        topic: channel_topic(room_id, channel_id),
        since_ms: 0,
        before: None,
        max_ops: 32,
        ext: hub_core::room_scoped_session::RoomScopedHistoryExt {
            request_nonce: Some([0x74; 16]),
            order: Some(1),
            ..Default::default()
        },
    };
    let mut served = BTreeSet::new();
    let mut seeded = BTreeSet::new();
    let mut pages = 0;
    loop {
        let (queue, mut frames) = sync::WriterQueue::new_for_test();
        // A fresh session each page: nothing of the walk is kept.
        sync::HistoryServeProbe::new()
            .request(
                &owner.app,
                room_id,
                members[0].account_id(),
                &queue,
                pull.clone(),
            )
            .unwrap();
        let RoomScopedFrameKind::HistoryPage(page) = frames.try_recv().unwrap().frame.kind else {
            panic!("expected a page");
        };
        pages += 1;
        assert!(page.floors.len() <= hub_core::limits::ROOM_SCOPED_SESSION_HISTORY_PAGE_FLOORS);
        let first_ops: BTreeSet<RoomOperationId> = page
            .operations
            .as_slice()
            .iter()
            .map(|operation| operation.unsigned.operation_id)
            .collect();
        for floor in page.floors.as_slice() {
            assert!(seeded.insert(floor.chain), "a chain is seeded once");
            assert!(
                first_ops.contains(&floor.operation_id),
                "a page seeds only chains it reaches"
            );
        }
        for operation in page.operations.as_slice() {
            assert!(
                served.insert(operation.unsigned.operation_id),
                "an operation is served once"
            );
        }
        match page.next {
            Some(next) => pull.before = Some(next),
            None => break,
        }
    }
    assert_eq!(served, expected);
    assert_eq!(seeded.len(), 11, "the owner's chain and ten members'");
    assert!(pages >= 2, "eleven seeds need more than one page");
}

/// A Space whose owner wrote its channel on days 2, 5 and 9 -- each more
/// than a day after its lane's last anchor, so each on a fresh anchor --
/// before `members` joined, half a
/// day later, each granted the channel and holding the Space's governance
/// and the channel's but none of its lanes: a joiner's state.
fn space_written_over_days(
    owner: &TestAccount,
    members: &[&TestAccount],
) -> (RoomId, RoomChannelId) {
    space_written_over_days_after(owner, members, &[], &OVER_DAYS)
}

/// The days [`space_written_over_days`]'s owner writes on, and what.
const OVER_DAYS: [(u64, &str); 3] = [(2, "day two"), (5, "day five"), (9, "day nine")];

/// [`space_written_over_days`] whose owner first writes `bursts`, each
/// `(at_ms, count)` messages a millisecond apart, texts `early 0` and on,
/// and then writes on `days`, each `(day, text)` at `day` days and a second.
fn space_written_over_days_after(
    owner: &TestAccount,
    members: &[&TestAccount],
    bursts: &[(u64, u64)],
    days: &[(u64, &str)],
) -> (RoomId, RoomChannelId) {
    space_written_over_days_with(owner, members, bursts, days, false)
}

/// [`space_written_over_days_after`] whose bursts are authored directly when
/// `direct_bursts` is set, without A1's anchor every twenty-four operations:
/// pre-A1 data, where one segment is longer than a history page.
fn space_written_over_days_with(
    owner: &TestAccount,
    members: &[&TestAccount],
    bursts: &[(u64, u64)],
    days: &[(u64, &str)],
    direct_bursts: bool,
) -> (RoomId, RoomChannelId) {
    let room_id = owner
        .app
        .scoped_rooms()
        .create_space(&owner.device, "Space", 1000)
        .expect("create space")
        .room_id;
    let mut everyone: Vec<&TestAccount> = vec![owner];
    everyone.extend(members.iter().copied());
    register_all(&everyone, room_id);
    let channel_id = owner
        .app
        .scoped_rooms()
        .create_channel(&owner.device, room_id, "general", 1010)
        .expect("create channel");
    owner
        .app
        .scoped_rooms()
        .ensure_writer_lane(&owner.device, room_id, channel_id, 1020)
        .expect("open owner's writer lane");
    let mut written = 0;
    for (at_ms, count) in bursts {
        for index in 0..*count {
            let text = format!("early {written}");
            if direct_bursts {
                author_message_without_anchor(owner, room_id, channel_id, &text, at_ms + index);
            } else {
                owner
                    .app
                    .scoped_rooms()
                    .send_text(&owner.device, room_id, channel_id, &text, at_ms + index)
                    .unwrap();
            }
            written += 1;
        }
    }
    for (day, text) in days.iter().copied() {
        owner
            .app
            .scoped_rooms()
            .send_text(
                &owner.device,
                room_id,
                channel_id,
                text,
                day * DAY_MS + 1000,
            )
            .unwrap();
    }
    let mut step_ms = 9 * DAY_MS + DAY_MS / 2;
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
    for member in members {
        import_scope(owner, member, room_id, authoring::space_scope(room_id));
        import_scope(
            owner,
            member,
            room_id,
            authoring::channel_scope(room_id, channel_id),
        );
    }
    (room_id, channel_id)
}

/// Authors one message in `owner`'s lane directly, without
/// [`ScopedRoomUseCases::anchor_lane`]'s A1 anchor, as pre-A1 data: a chain
/// written this way can hold a segment longer than one history page.
fn author_message_without_anchor(
    owner: &TestAccount,
    room_id: RoomId,
    channel_id: RoomChannelId,
    text: &str,
    now_ms: u64,
) {
    use hub_core::{
        bounded::BoundedBytes,
        channel_message_payload::ChannelMessageBody,
        channel_object::{ChannelObjectIdentity, ChannelObjectKind},
        channel_publication::{ChannelObjectPublication, ChannelPublicationKind},
        room_scoped_operation::RoomScopedOperationIdBody,
    };
    use hub_crypto::{EntropySource, OsEntropy};

    let rooms = owner.app.scoped_rooms();
    let store = owner.app.store();
    let local_authority = rooms.local_account_authority(room_id).unwrap();
    let account_id = local_authority.account_id();
    let manifest_id = local_authority.current_manifest().manifest_id;
    let state = governance::state(&owner.app, room_id).unwrap();
    let membership = state.channel_lane_basis(channel_id, account_id).unwrap();
    let writer = authoring::writer_scope(room_id, channel_id, account_id, membership);
    let epoch_id = state.channel_key_epoch(channel_id).unwrap().epoch_id;
    let epoch_key = rooms
        .resolve_channel_epoch_key(room_id, channel_id, &owner.device, epoch_id)
        .unwrap()
        .unwrap();
    let (author_seq, previous) = authoring::next_author_step(
        store,
        writer,
        account_id,
        owner.device.device_id(),
        owner.device.generation(),
    )
    .unwrap();
    let causal_parents = authoring::causal_parents_excluding(store, writer, previous).unwrap();
    let mut entropy = OsEntropy;
    let mut message_nonce = [0_u8; 32];
    entropy.fill(&mut message_nonce).unwrap();
    let mut object_nonce = [0_u8; 32];
    entropy.fill(&mut object_nonce).unwrap();
    let message_id_body = hub_core::channel_object::RoomScopedMessageIdBody {
        version: WireVersion::new(),
        room_id,
        channel_id,
        author_account_id: account_id,
        nonce: message_nonce,
    };
    let object_identity = ChannelObjectIdentity {
        version: WireVersion::new(),
        scope: writer,
        kind: ChannelObjectKind::MESSAGE_REVISION,
        author_account_id: account_id,
        author_device_id: owner.device.device_id(),
        author_device_generation: owner.device.generation(),
        object_nonce,
        message: Some(message_id_body),
    };
    let body = ChannelMessageBody {
        payload: super::channel_message_payload(text, &[]).unwrap(),
        reply_to: None,
    };
    let encrypted = hub_crypto::encrypt_channel_object_with_epoch(
        &epoch_key,
        &object_identity,
        &body.encode().unwrap(),
        &mut entropy,
    )
    .unwrap();
    let publication = ChannelObjectPublication {
        ext: Default::default(),
        version: WireVersion::new(),
        kind: ChannelPublicationKind::MESSAGE_CREATED,
        commitment: encrypted.commitment.clone(),
        original_create_operation_id: None,
        epoch_id,
    };
    let id_body = RoomScopedOperationIdBody {
        ext: Default::default(),
        version: WireVersion::new(),
        scope: writer,
        author_account_id: account_id,
        author_device_id: owner.device.device_id(),
        author_device_generation: owner.device.generation(),
        author_manifest_id: manifest_id,
        author_seq,
        previous_operation_id: previous,
        causal_parents,
        authority: authoring::writer_authority(room_id, channel_id, membership).unwrap(),
        created_at_ms: now_ms,
        operation_kind: RoomOperationKind::MESSAGE,
        operation_body: BoundedBytes::new(encode_canonical_body(&publication).unwrap()).unwrap(),
    };
    let operation_id = derive_room_scoped_operation_id(&id_body).unwrap();
    let signed = owner
        .device
        .sign_room_scoped_operation(RoomScopedOperationUnsigned {
            version: WireVersion::new(),
            operation_id,
            id_body,
        })
        .unwrap();
    index::require_content(&owner.app, room_id, &signed).unwrap();
    let mut authorities = std::collections::BTreeMap::new();
    authorities.insert((room_id, account_id), local_authority);
    let object = RoomScopedAdmissionObject {
        commitment: encrypted.commitment.clone(),
        ciphertext: encrypted.ciphertext.clone(),
    };
    rooms
        .commit_operations_inner(
            room_id,
            vec![signed],
            vec![object],
            &authorities,
            vec![crate::StateInvalidationScope::SpaceChannel {
                room_id,
                channel_id,
            }],
            None,
            None,
            None,
            None,
        )
        .unwrap();
}

/// Authors one ANCHORED operation in `owner`'s lane directly at `now_ms`,
/// whatever the clock says: a chain whose anchor times are out of order.
fn author_anchor_without_wait(
    owner: &TestAccount,
    room_id: RoomId,
    channel_id: RoomChannelId,
    now_ms: u64,
) {
    let rooms = owner.app.scoped_rooms();
    let store = owner.app.store();
    let local_authority = rooms.local_account_authority(room_id).unwrap();
    let account_id = local_authority.account_id();
    let state = governance::state(&owner.app, room_id).unwrap();
    let membership = state.channel_lane_basis(channel_id, account_id).unwrap();
    let writer = authoring::writer_scope(room_id, channel_id, account_id, membership);
    let anchor = authoring::current_anchor(store, &state, room_id, Some(channel_id)).unwrap();
    let step = authoring::next_step_after(store, writer, account_id, &owner.device, &[]).unwrap();
    let signed = authoring::sign_writer_anchored(
        &owner.device,
        &local_authority,
        writer,
        step,
        anchor,
        now_ms,
    )
    .unwrap();
    index::require_content(&owner.app, room_id, &signed).unwrap();
    let mut authorities = std::collections::BTreeMap::new();
    authorities.insert((room_id, account_id), local_authority);
    rooms
        .commit_operations_inner(
            room_id,
            vec![signed],
            Vec::new(),
            &authorities,
            Vec::new(),
            None,
            None,
            None,
            None,
        )
        .unwrap();
}

/// `account`'s view of the newest messages of `channel_id`: each message's
/// text, or how its content reads when it shows none.
fn message_texts(account: &TestAccount, room_id: RoomId, channel_id: RoomChannelId) -> Vec<String> {
    account
        .app
        .scoped_rooms()
        .messages(
            &account.device,
            room_id,
            channel_id,
            ScopedMessagePageRequest {
                before: None,
                limit: 50,
            },
        )
        .expect("read the channel")
        .messages
        .iter()
        .map(|message| match &message.content {
            ScopedMessageContent::Available {
                text: Some(text), ..
            } => text.clone(),
            other => format!("{other:?}"),
        })
        .collect()
}

/// The owner's chain in `channel_id`, by position, and its seed for a window
/// starting at `since_ms`: the highest operation carrying an anchor created
/// at or before it.
fn owner_chain_and_seed(
    owner: &TestAccount,
    room_id: RoomId,
    channel_id: RoomChannelId,
    since_ms: u64,
) -> (Vec<SignedRoomScopedOperation>, SignedRoomScopedOperation) {
    let lane = lane_scope(owner, room_id, channel_id, owner.account_id());
    let mut chain = authoring::fetch_scope_operations(owner.app.store(), lane).unwrap();
    chain.sort_by_key(|operation| operation.unsigned.id_body.author_seq);
    let seed = chain
        .iter()
        .filter(|operation| {
            index::carries_anchor(operation) && operation.unsigned.id_body.created_at_ms <= since_ms
        })
        .next_back()
        .expect("an anchor at or before the window's start")
        .clone();
    (chain, seed)
}

/// `member`'s bound request for `channel_id` under its window, and the page
/// `owner` answers it with.
fn requested_page(
    owner: &TestAccount,
    member: &TestAccount,
    room_id: RoomId,
    channel_id: RoomChannelId,
    reader: &mut sync::HistoryReadProbe,
) -> (
    hub_core::room_scoped_session::RoomScopedHistoryPull,
    hub_core::room_scoped_session::RoomScopedHistoryPage,
) {
    let (queue, mut requests) = sync::WriterQueue::new_for_test();
    reader
        .select(&member.app, room_id, channel_id, &queue)
        .unwrap();
    let RoomScopedFrameKind::HistoryPull(pull) =
        queue.written_for_test(requests.try_recv().unwrap()).kind
    else {
        panic!("a bound request");
    };
    let (reply, mut pages) = sync::WriterQueue::new_for_test();
    sync::HistoryServeProbe::new()
        .request(
            &owner.app,
            room_id,
            member.account_id(),
            &reply,
            pull.clone(),
        )
        .unwrap();
    let RoomScopedFrameKind::HistoryPage(page) =
        reply.written_for_test(pages.try_recv().unwrap()).kind
    else {
        panic!("a page");
    };
    (pull, page)
}

/// One page's worth of a windowed pass as this test drives it.
struct DrivenPage {
    pull: hub_core::room_scoped_session::RoomScopedHistoryPull,
    page: hub_core::room_scoped_session::RoomScopedHistoryPage,
}

/// Drives `member`'s windowed pass of `channel_id` against `owner` page by
/// page to its end, through the real reader and responder probes, and
/// returns every page as it was served.
async fn drive_windowed_pass(
    owner: &TestAccount,
    member: &TestAccount,
    room_id: RoomId,
    channel_id: RoomChannelId,
) -> Vec<DrivenPage> {
    let (queue, mut requests) = sync::WriterQueue::new_for_test();
    let mut reader = sync::HistoryReadProbe::new(&member.app, room_id, owner.account_id());
    reader
        .select(&member.app, room_id, channel_id, &queue)
        .unwrap();
    let mut pages = Vec::new();
    for _ in 0..64 {
        let Some(request) = requests.try_recv().ok() else {
            break;
        };
        let RoomScopedFrameKind::HistoryPull(pull) = queue.written_for_test(request).kind else {
            panic!("a bound request");
        };
        let (reply, mut served) = sync::WriterQueue::new_for_test();
        sync::HistoryServeProbe::new()
            .request(
                &owner.app,
                room_id,
                member.account_id(),
                &reply,
                pull.clone(),
            )
            .unwrap();
        let RoomScopedFrameKind::HistoryPage(page) =
            reply.written_for_test(served.try_recv().unwrap()).kind
        else {
            panic!("a page");
        };
        assert!(
            reader
                .receive(&member.app, room_id, &queue, page.clone())
                .unwrap(),
            "a page lands"
        );
        pages.push(DrivenPage { pull, page });
        let after = member
            .app
            .store()
            .room_scoped_backfill_cursor(room_id, channel_id)
            .unwrap();
        if after.is_some_and(|cursor| cursor.done) {
            break;
        }
        // The Space byte debt paces the next request; a second is plenty.
        tokio::time::advance(Duration::from_secs(1)).await;
        reader.drive(&member.app, room_id, &queue).unwrap();
    }
    pages
}

/// H2: `within` belongs to a walk; a cursor poisoned with one under tails is
/// read without it, so the next request cannot ask a responder for a
/// within page under order 2 -- and a tails page carrying one is refused
/// rather than persisted again.
#[tokio::test(start_paused = true)]
async fn a_tails_cursor_with_a_within_sends_none_and_refuses_a_within_page() {
    let owner = TestAccount::create("h2-within-owner").await;
    let member = TestAccount::create("h2-within-member").await;
    let (room_id, channel_id) = history_over_days(&owner, &[&member], 2, 5);
    member
        .app
        .scoped_rooms()
        .set_device_history_window(
            room_id,
            hub_store::RoomScopedHistoryChoice::Last7Days,
            5 * DAY_MS,
        )
        .unwrap();
    let store = member.app.store();
    let window = store.room_scoped_history_window(room_id).unwrap();
    let position = (7_u64, RoomOperationId::from_bytes([0x42; 32]));
    assert!(
        store
            .compare_and_put_room_scoped_backfill_cursor(
                room_id,
                channel_id,
                window,
                None,
                hub_store::RoomScopedBackfillCursor {
                    before: Some(position),
                    within: Some(position),
                    phase: hub_store::RoomScopedBackfillPhase::Tails,
                    done: false,
                    full: false,
                },
            )
            .unwrap()
    );
    let (queue, mut requests) = sync::WriterQueue::new_for_test();
    let mut reader = sync::HistoryReadProbe::new(&member.app, room_id, owner.account_id());
    reader
        .select(&member.app, room_id, channel_id, &queue)
        .unwrap();
    let pull = next_history_pull(&mut reader, &member, room_id, &queue, &mut requests).await;
    assert_eq!(pull.ext.order, Some(2));
    assert_eq!(
        pull.ext.within, None,
        "a tails request never carries a within continuation"
    );
    let mut page = served_page(&owner, &member, room_id, pull);
    page.ext.within = Some((7, RoomOperationId::from_bytes([0x42; 32])));
    assert!(
        reader.receive(&member.app, room_id, &queue, page).is_err(),
        "a tails page carrying a within continuation is a protocol error"
    );
}

/// H1: a walk page whose read left out the lowest run keeps a `next` naming
/// the left-out seed; the remaining runs still land instead of the session
/// closing with "continuation is not the lowest seed".
#[tokio::test(start_paused = true)]
async fn a_walk_page_whose_lowest_run_was_left_out_lands() {
    const DAY_MS: u64 = 24 * 60 * 60 * 1_000;
    let owner = TestAccount::create("h1-unknown-owner").await;
    let member = TestAccount::create("h1-unknown-member").await;
    let second = TestAccount::create("h1-unknown-second").await;
    let rooms = owner.app.scoped_rooms();
    let room_id = rooms
        .create_space(&owner.device, "Space", 1_000)
        .expect("create space")
        .room_id;
    register_all(&[&owner, &member, &second], room_id);
    let channel_id = rooms
        .create_channel(&owner.device, room_id, "general", 1_010)
        .expect("create channel");
    rooms
        .ensure_writer_lane(&owner.device, room_id, channel_id, 1_020)
        .expect("open the owner's writer lane");
    let mut at = 1_100;
    for author in [&member, &second] {
        let membership = invite_and_join(&owner, author, room_id, at);
        rooms
            .grant_channel_access(
                &owner.device,
                room_id,
                channel_id,
                RoomChannelAccessGrantee::Member {
                    account_id: author.account_id(),
                    membership_operation_id: membership,
                },
                RoomChannelAccessMode::READ_WRITE,
                at + 40,
            )
            .expect("grant the member the channel");
        import_scope(
            &owner,
            author,
            room_id,
            authoring::channel_scope(room_id, channel_id),
        );
        import_scope(
            &owner,
            author,
            room_id,
            lane_scope(&owner, room_id, channel_id, owner.account_id()),
        );
        author
            .app
            .scoped_rooms()
            .ensure_writer_lane(&author.device, room_id, channel_id, 2 * DAY_MS + at)
            .expect("open the member's writer lane");
        at += 100;
    }
    // More operations than one walk page carries, so the page has a falling
    // continuation below the oldest run.
    for index in 0..40 {
        owner
            .app
            .scoped_rooms()
            .send_text(
                &owner.device,
                room_id,
                channel_id,
                &format!("owner {index}"),
                2 * DAY_MS + 1_000 + index,
            )
            .expect("the owner writes");
    }
    for index in 0..3 {
        member
            .app
            .scoped_rooms()
            .send_text(
                &member.device,
                room_id,
                channel_id,
                &format!("member {index}"),
                2 * DAY_MS + 3_000 + index,
            )
            .expect("the member writes");
        second
            .app
            .scoped_rooms()
            .send_text(
                &second.device,
                room_id,
                channel_id,
                &format!("second {index}"),
                2 * DAY_MS + 4_000 + index,
            )
            .expect("the second member writes");
    }
    for author in [&member, &second] {
        import_scope(
            author,
            &owner,
            room_id,
            lane_scope(&owner, room_id, channel_id, author.account_id()),
        );
    }
    member
        .app
        .scoped_rooms()
        .set_device_history_window(
            room_id,
            hub_store::RoomScopedHistoryChoice::AllNewestFirst,
            2 * DAY_MS + 6_000,
        )
        .unwrap();
    let (queue, mut requests) = sync::WriterQueue::new_for_test();
    let mut reader = sync::HistoryReadProbe::new(&member.app, room_id, owner.account_id());
    reader
        .select(&member.app, room_id, channel_id, &queue)
        .unwrap();
    let pull = next_history_pull(&mut reader, &member, room_id, &queue, &mut requests).await;
    assert_eq!(pull.ext.order, Some(1));
    let page = served_page(&owner, &member, room_id, pull);
    // The page reads as if the tolerant reader left out the oldest run: its
    // operations and floor go, its seed stays in `next` and in the read's
    // not-understood list. The oldest seed is the one whose operation has
    // the lowest creation time, as validation compares it.
    let floor_seed = |floor: &hub_core::room_scoped_session::RoomScopedHistoryFloor| {
        page.operations
            .as_slice()
            .iter()
            .find(|operation| operation.unsigned.operation_id == floor.operation_id)
            .expect("a floor is in its page")
            .unsigned
            .id_body
            .created_at_ms
    };
    assert!(
        page.floors.len() >= 2,
        "the page carries both authors' runs: {page:?}"
    );
    let seed = *page
        .floors
        .as_slice()
        .iter()
        .min_by_key(|floor| (floor_seed(floor), floor.operation_id))
        .expect("a lowest floor");
    // The run is the seed's whole link: the contiguous operations from the
    // seed until the page's next chain.
    let seed_at = page
        .operations
        .as_slice()
        .iter()
        .position(|operation| operation.unsigned.operation_id == seed.operation_id)
        .expect("the seed is in its page");
    let first = &page.operations.as_slice()[seed_at].unsigned.id_body;
    let chain = (
        first.scope,
        first.author_device_id,
        first.author_device_generation,
    );
    let dropped: BTreeSet<RoomOperationId> = page
        .operations
        .as_slice()
        .iter()
        .skip(seed_at)
        .take_while(|operation| {
            let body = &operation.unsigned.id_body;
            (
                body.scope,
                body.author_device_id,
                body.author_device_generation,
            ) == chain
        })
        .map(|operation| operation.unsigned.operation_id)
        .collect();
    assert!(!dropped.is_empty());
    let operations: Vec<_> = page
        .operations
        .as_slice()
        .iter()
        .filter(|operation| !dropped.contains(&operation.unsigned.operation_id))
        .cloned()
        .collect();
    let floors: Vec<_> = page
        .floors
        .as_slice()
        .iter()
        .filter(|floor| floor.operation_id != seed.operation_id)
        .copied()
        .collect();
    // The tolerant read keeps only the objects of the operations it kept.
    let commitments: Vec<_> = operations
        .iter()
        .filter_map(|operation| {
            decode_scoped_channel_publication(operation)
                .ok()
                .map(|publication| publication.commitment)
        })
        .collect();
    let objects: Vec<_> = page
        .objects
        .as_slice()
        .iter()
        .filter(|object| commitments.contains(&object.commitment))
        .cloned()
        .collect();
    let mut page = page;
    page.operations = hub_core::bounded::BoundedVec::new(operations).unwrap();
    page.objects = hub_core::room_scoped_session::RoomScopedObjectBatch::new(objects).unwrap();
    page.floors = hub_core::bounded::BoundedVec::new(floors).unwrap();
    assert!(
        reader
            .receive_with_not_understood(
                &member.app,
                room_id,
                &queue,
                page,
                vec![seed.operation_id],
            )
            .unwrap(),
        "the remaining runs land; the lower continuation is left out"
    );
}

/// M5: a walk whose remaining anchors all lie below the responder's floor
/// reads a bounded number of them and ends with a falling cursor, never an
/// `ActionAdmissionUnavailable` that answers `Unsupported` and disables the
/// session for every channel.
#[tokio::test(start_paused = true)]
async fn a_walk_below_the_responders_floor_ends_with_a_falling_cursor() {
    const DAY_MS: u64 = 24 * 60 * 60 * 1_000;
    let owner = TestAccount::create("m5-walk-owner").await;
    let member = TestAccount::create("m5-walk-member").await;
    let rooms = owner.app.scoped_rooms();
    let room_id = rooms
        .create_space(&owner.device, "Space", 1_000)
        .expect("create space")
        .room_id;
    register_all(&[&owner, &member], room_id);
    let channel_id = rooms
        .create_channel(&owner.device, room_id, "general", 1_010)
        .expect("create a channel");
    rooms
        .ensure_writer_lane(&owner.device, room_id, channel_id, 1_020)
        .expect("open the owner's lane");
    // A burst carrying several anchors, then one message the member's floor
    // is pinned to: the member holds the anchors below it but serves from the
    // floor up.
    for index in 0..110 {
        rooms
            .send_text(
                &owner.device,
                room_id,
                channel_id,
                &format!("early {index}"),
                1_100 + index,
            )
            .expect("the owner writes");
    }
    rooms
        .send_text(
            &owner.device,
            room_id,
            channel_id,
            "day two",
            2 * DAY_MS + 1_000,
        )
        .expect("the owner writes");
    let membership = invite_and_join(&owner, &member, room_id, 1_100);
    rooms
        .grant_channel_access(
            &owner.device,
            room_id,
            channel_id,
            RoomChannelAccessGrantee::Member {
                account_id: member.account_id(),
                membership_operation_id: membership,
            },
            RoomChannelAccessMode::READ_WRITE,
            1_140,
        )
        .expect("grant the member the channel");
    let lane_body = lane_scope(&owner, room_id, channel_id, owner.account_id());
    import_scope(
        &owner,
        &member,
        room_id,
        authoring::channel_scope(room_id, channel_id),
    );
    import_scope(&owner, &member, room_id, lane_body);
    let chain =
        authoring::fetch_scope_operations(owner.app.store(), lane_body).expect("the owner's lane");
    let seed = chain
        .iter()
        .find(|operation| operation.unsigned.id_body.created_at_ms == 2 * DAY_MS + 1_000)
        .expect("the day two message");
    let lane = derive_room_scope_id(&lane_body).unwrap();
    member
        .app
        .store()
        .set_room_scoped_lane_floor(
            lane,
            seed.unsigned.id_body.author_device_id,
            seed.unsigned.id_body.author_device_generation,
            hub_store::RoomScopedLaneFloor::at(seed),
        )
        .expect("pin the member's floor");
    let before = (
        seed.unsigned.id_body.created_at_ms,
        seed.unsigned.operation_id,
    );
    let pull = RoomScopedHistoryPull {
        topic: channel_topic(room_id, channel_id),
        since_ms: 0,
        before: Some(before),
        max_ops: 32,
        ext: RoomScopedHistoryExt {
            request_nonce: Some([0x11; 16]),
            order: Some(1),
            ..Default::default()
        },
    };
    let (operations, next) = sync::serve_history_walk_for_test(member.app.store(), &pull, 0, 32, 4)
        .expect("the work bound ends the page, it does not refuse the pull");
    assert_eq!(operations, 0, "every remaining anchor is below the floor");
    let next = next.expect("the cursor falls to the lowest anchor inspected");
    assert!(next < before, "the continuation strictly falls");
}

/// Opus H1: an order-2 page whose scan hits the work bound before it finds a
/// seed ends at the skipped chain's tip instead of answering `Unsupported`
/// and disabling ranged history for the session.
#[tokio::test(start_paused = true)]
async fn a_tails_page_below_the_work_bound_keeps_a_falling_cursor() {
    let owner = TestAccount::create("h1-tails-owner").await;
    let rooms = owner.app.scoped_rooms();
    let room_id = rooms
        .create_space(&owner.device, "Space", 1_000)
        .expect("create space")
        .room_id;
    let channel_id = rooms
        .create_channel(&owner.device, room_id, "general", 1_010)
        .expect("create a channel");
    rooms
        .ensure_writer_lane(&owner.device, room_id, channel_id, 1_020)
        .expect("open the owner's lane");
    rooms
        .send_text(
            &owner.device,
            room_id,
            channel_id,
            "after the window",
            2_000,
        )
        .expect("the owner writes");
    let pull = RoomScopedHistoryPull {
        topic: channel_topic(room_id, channel_id),
        since_ms: 1_500,
        before: None,
        max_ops: 32,
        ext: RoomScopedHistoryExt {
            request_nonce: Some([0x22; 16]),
            order: Some(2),
            ..Default::default()
        },
    };
    let (operations, _next) = sync::serve_history_tails_for_test(
        owner.app.store(),
        room_id,
        channel_id,
        &pull,
        1_500,
        32,
        1,
    )
    .expect("the work bound ends the page, it does not refuse the pull");
    assert_eq!(operations, 0, "the chain has no anchor in the window");
}

/// Puts `member`'s channel cursor at the tails phase, so the next request
/// asks order 2 for the one segment that crosses the window's start.
fn start_at_tails(member: &TestAccount, room_id: RoomId, channel_id: RoomChannelId) {
    let store = member.app.store();
    let window = store.room_scoped_history_window(room_id).unwrap();
    assert!(window.windowed());
    let current = store
        .room_scoped_backfill_cursor(room_id, channel_id)
        .unwrap();
    assert!(
        store
            .compare_and_put_room_scoped_backfill_cursor(
                room_id,
                channel_id,
                window,
                current,
                hub_store::RoomScopedBackfillCursor {
                    before: None,
                    within: None,
                    phase: hub_store::RoomScopedBackfillPhase::Tails,
                    done: false,
                    full: false,
                },
            )
            .unwrap()
    );
}

/// The join history window (P2.8): a device choosing the last 7 days on day
/// 10 asks from day 3 on and holds the owner's chain from its anchor of day
/// two, the highest at or before the window's start: day two's message, a
/// day below the window, is kept with it, and nothing below the seed is.
/// The floor comes from the seed's signed operation, the cursor completes,
/// and the channel reads as on the owner's device, which holds it all.
#[tokio::test(start_paused = true)]
async fn a_seven_day_window_holds_each_chain_from_its_anchor_at_the_window_start() {
    let owner = TestAccount::create("rh6b-window-owner").await;
    let member = TestAccount::create("rh6b-window-member").await;
    let (room_id, channel_id) = space_written_over_days(&owner, &[&member]);
    member
        .app
        .scoped_rooms()
        .set_device_history_window(
            room_id,
            hub_store::RoomScopedHistoryChoice::Last7Days,
            10 * DAY_MS,
        )
        .unwrap();
    let (chain, seed) = owner_chain_and_seed(&owner, room_id, channel_id, 3 * DAY_MS);
    assert!(
        seed.unsigned.id_body.author_seq > 1 && seed.unsigned.id_body.created_at_ms >= 2 * DAY_MS,
        "the seed is day two's anchor, not the lane's opening"
    );
    let lane_id = derive_room_scope_id(&seed.unsigned.id_body.scope).unwrap();
    let pages = drive_windowed_pass(&owner, &member, room_id, channel_id).await;
    let summary: Vec<_> = pages
        .iter()
        .map(|driven| {
            (
                driven.pull.ext.order,
                driven.pull.before,
                driven.page.next,
                driven
                    .page
                    .operations
                    .as_slice()
                    .iter()
                    .map(|operation| operation.unsigned.id_body.author_seq)
                    .collect::<Vec<_>>(),
            )
        })
        .collect();
    assert!(
        pages.len() >= 2,
        "the walk and the tails both run: {summary:?}"
    );
    assert_eq!(
        pages[0].pull.since_ms,
        3 * DAY_MS,
        "seven days before day 10"
    );
    assert_eq!(pages[0].pull.ext.order, Some(1));
    assert!(
        pages.iter().any(|driven| driven.pull.ext.order == Some(2)),
        "the window's crossing segment arrives in the tails phase"
    );
    let expected: BTreeSet<RoomOperationId> = chain
        .iter()
        .filter(|operation| {
            operation.unsigned.id_body.author_seq >= seed.unsigned.id_body.author_seq
        })
        .map(|operation| operation.unsigned.operation_id)
        .collect();
    let mut served = BTreeSet::new();
    for driven in &pages {
        for operation in driven.page.operations.as_slice() {
            assert!(
                served.insert(operation.unsigned.operation_id),
                "an operation is served once"
            );
        }
    }
    assert_eq!(served, expected, "the pass holds from the seed up");
    assert!(pages.iter().any(|driven| {
        driven
            .page
            .floors
            .as_slice()
            .iter()
            .any(|floor| floor.operation_id == seed.unsigned.operation_id)
    }));
    let body = &seed.unsigned.id_body;
    assert_eq!(
        member
            .app
            .store()
            .room_scoped_lane_floor(
                lane_id,
                body.author_device_id,
                body.author_device_generation
            )
            .unwrap(),
        hub_store::RoomScopedLaneFloor::at(&seed)
    );
    assert_eq!(
        member
            .app
            .store()
            .room_scoped_backfill_cursor(room_id, channel_id)
            .unwrap(),
        Some(hub_store::RoomScopedBackfillCursor {
            before: None,
            done: true,
            full: false,
            within: None,
            phase: hub_store::RoomScopedBackfillPhase::Tails,
        })
    );
    for operation in &chain {
        assert_eq!(
            holds(&member, lane_id, operation.unsigned.operation_id),
            operation.unsigned.id_body.author_seq >= body.author_seq,
            "held exactly from the seed up"
        );
    }
    let texts = message_texts(&member, room_id, channel_id);
    for text in ["day two", "day five", "day nine"] {
        assert!(texts.iter().any(|shown| shown == text), "{text} shows");
    }
    assert_eq!(texts, message_texts(&owner, room_id, channel_id));
}

/// C3-02: the member of
/// [`a_seven_day_window_holds_each_chain_from_its_anchor_at_the_window_start`]
/// holds the owner's chain only from day two's anchor, yet names its newest
/// operation as a head: that proves nothing of the owner's messages below the
/// floor, so the owner's watermark stays below the seed instead of marking day
/// one's messages delivered. The same chain named one position at a time from
/// its start, as a peer holding all of it acknowledges what it pulled, does
/// raise the watermark past every anchor to the newest.
#[tokio::test(start_paused = true)]
async fn a_partial_history_peers_newest_head_marks_nothing_below_its_floor_delivered() {
    let owner = TestAccount::create("c302-window-owner").await;
    let member = TestAccount::create("c302-window-member").await;
    let (room_id, channel_id) = space_written_over_days(&owner, &[&member]);
    member
        .app
        .scoped_rooms()
        .set_device_history_window(
            room_id,
            hub_store::RoomScopedHistoryChoice::Last7Days,
            10 * DAY_MS,
        )
        .unwrap();
    let (chain, seed) = owner_chain_and_seed(&owner, room_id, channel_id, 3 * DAY_MS);
    let lane_id = derive_room_scope_id(&seed.unsigned.id_body.scope).unwrap();
    let (queue, _requests) = sync::WriterQueue::new_for_test();
    let mut reader = sync::HistoryReadProbe::new(&member.app, room_id, owner.account_id());
    let (_, page) = requested_page(&owner, &member, room_id, channel_id, &mut reader);
    assert!(reader.receive(&member.app, room_id, &queue, page).unwrap());
    let newest = chain.last().unwrap().clone();
    assert!(holds(&member, lane_id, newest.unsigned.operation_id));
    assert!(!holds(&member, lane_id, chain[0].unsigned.operation_id));
    let body = &newest.unsigned.id_body;
    let delivery_chain = hub_store::RoomScopedDeliveryChain {
        room_id,
        scope_id: lane_id,
        author_device_id: body.author_device_id,
        author_device_generation: body.author_device_generation,
    };
    let watermark = || {
        owner
            .app
            .store()
            .room_scoped_delivery_watermarks(&[delivery_chain])
            .unwrap()
            .get(&delivery_chain)
            .copied()
            .unwrap_or(0)
    };

    let mut heads =
        super::delivery::SessionDelivery::new(room_id, owner.account_id(), member.account_id());
    heads
        .held_by_peer(&owner.app, vec![newest.clone()])
        .unwrap();
    assert!(
        watermark() < seed.unsigned.id_body.author_seq,
        "a head above a possible floor proves nothing below it"
    );

    let mut admitted =
        super::delivery::SessionDelivery::new(room_id, owner.account_id(), member.account_id());
    admitted.held_by_peer(&owner.app, chain.clone()).unwrap();
    assert_eq!(watermark(), body.author_seq);
}

/// SW-24: the Space of [`space_written_over_days`] with one member, whose
/// owner then sends a message with an attachment on day 9.75, after the
/// member's grant; the member chooses a 7-day window on day 10. Returns the
/// Space, its channel, the owner's lane chain and its attachment origin with
/// the commitment it names.
async fn space_with_an_attachment_after_the_grant(
    owner: &TestAccount,
    member: &TestAccount,
) -> (
    RoomId,
    RoomChannelId,
    Vec<SignedRoomScopedOperation>,
    RoomOperationId,
    hub_core::channel_object::ChannelObjectCommitment,
) {
    use hub_core::{
        channel_publication::ChannelPublicationKind, content::ContentFileName, wire::ContentType,
    };
    let (room_id, channel_id) = space_written_over_days(owner, &[member]);
    let blobs_dir = tempfile::tempdir().unwrap();
    let blobs = hub_net::FilesystemBlobStore::load(blobs_dir.path().join("blobs"))
        .await
        .unwrap();
    let source_path = blobs_dir.path().join("note.txt");
    std::fs::write(&source_path, b"an attached note").unwrap();
    owner
        .app
        .scoped_rooms()
        .send_with_attachments(
            &owner.device,
            &blobs,
            room_id,
            channel_id,
            "with a file",
            vec![super::ScopedOutgoingAttachment {
                source_path,
                file_name: ContentFileName::new("note.txt".to_owned()).unwrap(),
                media_type: ContentType::new("text/plain".to_owned()).unwrap(),
            }],
            9 * DAY_MS + 3 * DAY_MS / 4,
        )
        .await
        .unwrap();
    member
        .app
        .scoped_rooms()
        .set_device_history_window(
            room_id,
            hub_store::RoomScopedHistoryChoice::Last7Days,
            10 * DAY_MS,
        )
        .unwrap();
    let (chain, _) = owner_chain_and_seed(owner, room_id, channel_id, 3 * DAY_MS);
    let (origin, commitment) = chain
        .iter()
        .filter(|operation| operation.unsigned.id_body.operation_kind == RoomOperationKind::MESSAGE)
        .find_map(|operation| {
            let publication = decode_scoped_channel_publication(operation).unwrap();
            (publication.kind == ChannelPublicationKind::ATTACHMENT)
                .then_some((operation.unsigned.operation_id, publication.commitment))
        })
        .expect("the owner's chain holds the attachment origin");
    (room_id, channel_id, chain, origin, commitment)
}

/// SW-24: a history page whose run holds an attachment origin lands. The
/// origin's commitment names its blob, which no device stores as a channel
/// object, so the page carries none for it; validating the page wanted one
/// all the same, answered `Pending` and parked the page for good, holding
/// back the whole chain. Here the page lands, completing the channel's
/// cursor, the member holds the origin and everything after its grant, and
/// the message shows. Nor does the origin join the objectless list, which
/// would have objects-only pulls ask for it forever.
#[tokio::test]
async fn a_history_page_holding_an_attachment_origin_lands_without_its_object() {
    let owner = TestAccount::create("sw24-lands-owner").await;
    let member = TestAccount::create("sw24-lands-member").await;
    let (room_id, channel_id, chain, origin, _) =
        space_with_an_attachment_after_the_grant(&owner, &member).await;
    let lane = lane_scope(&owner, room_id, channel_id, owner.account_id());
    let lane_id = derive_room_scope_id(&lane).unwrap();
    let (queue, _requests) = sync::WriterQueue::new_for_test();
    let mut reader = sync::HistoryReadProbe::new(&member.app, room_id, owner.account_id());
    let (_, page) = requested_page(&owner, &member, room_id, channel_id, &mut reader);
    assert!(page.next.is_none());
    assert!(
        page.operations
            .as_slice()
            .iter()
            .any(|operation| operation.unsigned.operation_id == origin),
        "the page's run holds the origin"
    );
    assert!(reader.receive(&member.app, room_id, &queue, page).unwrap());
    assert_eq!(
        member
            .app
            .store()
            .room_scoped_backfill_cursor(room_id, channel_id)
            .unwrap(),
        Some(hub_store::RoomScopedBackfillCursor {
            before: None,
            done: false,
            full: false,
            within: None,
            phase: hub_store::RoomScopedBackfillPhase::Tails,
        }),
        "the walk page lands"
    );
    assert!(holds(&member, lane_id, origin));
    for operation in &chain {
        if operation.unsigned.id_body.created_at_ms > 9 * DAY_MS + DAY_MS / 2 {
            assert!(holds(&member, lane_id, operation.unsigned.operation_id));
        }
    }
    assert!(has_message_text(
        &member,
        room_id,
        channel_id,
        "with a file"
    ));
    let objectless: Vec<RoomOperationId> = objects::objectless_from(
        member.app.store(),
        room_id,
        channel_topic(room_id, channel_id),
        0,
        1_024,
    )
    .unwrap()
    .into_iter()
    .map(|listed| listed.tip.operation_id)
    .collect();
    assert!(
        !objectless.contains(&origin),
        "the origin joins no objectless list"
    );
}

/// SW-24: a history page may not carry an object for an attachment origin,
/// whose commitment names a blob, never a channel object: such a page is
/// refused whole, and the exact page lands after it.
#[tokio::test]
async fn a_history_page_carrying_an_object_for_an_attachment_origin_is_refused() {
    use hub_core::room_scoped_session::{RoomScopedObjectBatch, RoomScopedObjectPush};
    let owner = TestAccount::create("sw24-forged-owner").await;
    let member = TestAccount::create("sw24-forged-member").await;
    let (room_id, channel_id, _, origin, commitment) =
        space_with_an_attachment_after_the_grant(&owner, &member).await;
    let lane = lane_scope(&owner, room_id, channel_id, owner.account_id());
    let lane_id = derive_room_scope_id(&lane).unwrap();
    let (queue, _requests) = sync::WriterQueue::new_for_test();
    let mut reader = sync::HistoryReadProbe::new(&member.app, room_id, owner.account_id());
    let (_, page) = requested_page(&owner, &member, room_id, channel_id, &mut reader);
    let mut forged = page.clone();
    let mut carried = page.objects.as_slice().to_vec();
    let ciphertext_bytes = usize::try_from(commitment.binding.ciphertext_bytes).unwrap();
    carried.push(RoomScopedObjectPush {
        commitment,
        ciphertext: hub_core::bounded::BoundedBytes::new(vec![7; ciphertext_bytes]).unwrap(),
    });
    forged.objects = RoomScopedObjectBatch::new(carried).unwrap();
    assert!(
        reader
            .receive(&member.app, room_id, &queue, forged)
            .is_err(),
        "a page carrying an object for the origin is refused"
    );
    assert!(
        !holds(&member, lane_id, origin),
        "the forged page lands nothing"
    );
    assert_eq!(
        member
            .app
            .store()
            .room_scoped_backfill_cursor(room_id, channel_id)
            .unwrap(),
        None,
        "the forged page moves no cursor"
    );
    assert!(reader.receive(&member.app, room_id, &queue, page).unwrap());
    assert!(holds(&member, lane_id, origin));
}

/// Forged seeds and pages: a claim off its run's first operation, a run no
/// claim seeds, a seed carrying no anchor, a broken link and a cursor naming
/// anything but the page's last position are each refused whole -- no
/// operation, floor or cursor lands -- and the exact page lands after them.
#[tokio::test(start_paused = true)]
async fn forged_history_seeds_and_pages_are_refused_whole() {
    use hub_core::room_scoped_session::{RoomScopedHistoryFloor, RoomScopedOpsList};
    let owner = TestAccount::create("rh6b-forged-owner").await;
    let member = TestAccount::create("rh6b-forged-member").await;
    let (room_id, channel_id) = space_written_over_days(&owner, &[&member]);
    member
        .app
        .scoped_rooms()
        .set_device_history_window(
            room_id,
            hub_store::RoomScopedHistoryChoice::Last7Days,
            10 * DAY_MS,
        )
        .unwrap();
    let (chain, seed) = owner_chain_and_seed(&owner, room_id, channel_id, 3 * DAY_MS);
    let lane_id = derive_room_scope_id(&seed.unsigned.id_body.scope).unwrap();
    let (queue, _requests) = sync::WriterQueue::new_for_test();
    let mut reader = sync::HistoryReadProbe::new(&member.app, room_id, owner.account_id());
    let (_, page) = requested_page(&owner, &member, room_id, channel_id, &mut reader);
    let operations = page.operations.as_slice().to_vec();
    assert!(operations.len() >= 4);
    assert!(
        !index::carries_anchor(&operations[1]),
        "a message follows its run's anchor"
    );
    let with = |operations: Vec<SignedRoomScopedOperation>,
                floors: Vec<RoomScopedHistoryFloor>,
                next: Option<(u64, RoomOperationId)>| {
        let mut forged = page.clone();
        forged.operations = RoomScopedOpsList::new(operations).unwrap();
        forged.floors = hub_core::bounded::BoundedVec::new(floors).unwrap();
        forged.next = next;
        forged
    };
    let claim = page.floors.as_slice()[0];
    let unanchored = RoomScopedHistoryFloor {
        chain: claim.chain,
        seq: operations[1].unsigned.id_body.author_seq,
        operation_id: operations[1].unsigned.operation_id,
    };
    let mut broken = operations.clone();
    broken.remove(2);
    let forgeries = [
        (
            "a claim off its run's first position",
            with(
                operations.clone(),
                vec![RoomScopedHistoryFloor {
                    seq: claim.seq + 1,
                    ..claim
                }],
                None,
            ),
        ),
        (
            "a run no claim seeds",
            with(operations.clone(), Vec::new(), None),
        ),
        (
            "a seed carrying no anchor",
            with(operations[1..].to_vec(), vec![unanchored], None),
        ),
        ("a broken link", with(broken, vec![claim], None)),
        (
            "a cursor off the page's last position",
            with(
                operations.clone(),
                vec![claim],
                Some((
                    operations[0].unsigned.id_body.author_seq,
                    operations[0].unsigned.operation_id,
                )),
            ),
        ),
    ];
    for (label, forged) in forgeries {
        assert!(
            reader
                .receive(&member.app, room_id, &queue, forged)
                .is_err(),
            "{label} is refused"
        );
        for operation in &chain {
            assert!(
                !holds(&member, lane_id, operation.unsigned.operation_id),
                "{label} lands nothing"
            );
        }
        let body = &seed.unsigned.id_body;
        assert_eq!(
            member
                .app
                .store()
                .room_scoped_lane_floor(
                    lane_id,
                    body.author_device_id,
                    body.author_device_generation
                )
                .unwrap(),
            None,
            "{label} makes no floor"
        );
        assert_eq!(
            member
                .app
                .store()
                .room_scoped_backfill_cursor(room_id, channel_id)
                .unwrap(),
            None,
            "{label} moves no cursor"
        );
    }
    assert!(reader.receive(&member.app, room_id, &queue, page).unwrap());
    assert!(has_message_text(&member, room_id, channel_id, "day nine"));
}

/// Item 6: a chain page must carry the chain it was asked for. Another
/// chain's genuine seeded run is refused whole: no operation, floor or cursor
/// of either chain lands.
#[tokio::test(start_paused = true)]
async fn a_chain_page_carrying_another_chains_seeded_run_is_refused_whole() {
    let owner = TestAccount::create("item6-owner").await;
    let author = TestAccount::create("item6-author").await;
    let reader = TestAccount::create("item6-reader").await;
    let room_id = owner
        .app
        .scoped_rooms()
        .create_space(&owner.device, "Space", 1_000)
        .expect("create space")
        .room_id;
    register_all(&[&owner, &author, &reader], room_id);
    let channel_id = owner
        .app
        .scoped_rooms()
        .create_channel(&owner.device, room_id, "general", 1_010)
        .expect("create channel");
    owner
        .app
        .scoped_rooms()
        .ensure_writer_lane(&owner.device, room_id, channel_id, 1_020)
        .expect("open owner's writer lane");
    let owner_lane = lane_scope(&owner, room_id, channel_id, owner.account_id());
    let owner_lane_id = derive_room_scope_id(&owner_lane).unwrap();
    let author_membership = invite_and_join(&owner, &author, room_id, 1_100);
    owner
        .app
        .scoped_rooms()
        .grant_channel_access(
            &owner.device,
            room_id,
            channel_id,
            RoomChannelAccessGrantee::Member {
                account_id: author.account_id(),
                membership_operation_id: author_membership,
            },
            RoomChannelAccessMode::READ_WRITE,
            1_140,
        )
        .expect("grant author channel access");
    import_scope(
        &owner,
        &author,
        room_id,
        authoring::channel_scope(room_id, channel_id),
    );
    import_scope(&owner, &author, room_id, owner_lane);
    author
        .app
        .scoped_rooms()
        .ensure_writer_lane(&author.device, room_id, channel_id, 2 * DAY_MS + 1_000)
        .expect("open the author's writer lane");
    for (at_ms, text) in [
        (2 * DAY_MS + 5_000, "other day two"),
        (9 * DAY_MS + 5_000, "other day nine"),
    ] {
        author
            .app
            .scoped_rooms()
            .send_text(&author.device, room_id, channel_id, text, at_ms)
            .expect("the author writes");
    }
    let author_lane = lane_scope(&owner, room_id, channel_id, author.account_id());
    let author_lane_id = derive_room_scope_id(&author_lane).unwrap();
    import_scope(&author, &owner, room_id, author_lane);
    let reader_membership = invite_and_join(&owner, &reader, room_id, 9 * DAY_MS + DAY_MS / 2);
    owner
        .app
        .scoped_rooms()
        .grant_channel_access(
            &owner.device,
            room_id,
            channel_id,
            RoomChannelAccessGrantee::Member {
                account_id: reader.account_id(),
                membership_operation_id: reader_membership,
            },
            RoomChannelAccessMode::READ_WRITE,
            9 * DAY_MS + DAY_MS / 2 + 40,
        )
        .expect("grant reader channel access");
    import_scope(
        &owner,
        &reader,
        room_id,
        authoring::channel_scope(room_id, channel_id),
    );
    reader
        .app
        .scoped_rooms()
        .set_device_history_window(
            room_id,
            hub_store::RoomScopedHistoryChoice::Last7Days,
            10 * DAY_MS,
        )
        .unwrap();
    let since = 3 * DAY_MS;
    let author_chain = {
        let mut chain = authoring::fetch_scope_operations(owner.app.store(), author_lane).unwrap();
        chain.sort_by_key(|operation| operation.unsigned.id_body.author_seq);
        chain
    };
    let owner_chain = {
        let mut chain = authoring::fetch_scope_operations(owner.app.store(), owner_lane).unwrap();
        chain.sort_by_key(|operation| operation.unsigned.id_body.author_seq);
        chain
    };
    // The author's chain has an anchor at or below the window's start, so its
    // genuine chain page carries a seeded run.
    let author_page = served_page(
        &owner,
        &reader,
        room_id,
        RoomScopedHistoryPull {
            topic: channel_topic(room_id, channel_id),
            since_ms: since,
            before: None,
            max_ops: 32,
            ext: RoomScopedHistoryExt {
                request_nonce: Some([9; 16]),
                order: Some(1),
                chain: Some((
                    author_lane_id,
                    author.device.device_id(),
                    author.device.generation(),
                )),
                ..Default::default()
            },
        },
    );
    assert!(
        !author_page.operations.is_empty(),
        "the author's page is seeded"
    );
    assert_eq!(author_page.floors.len(), 1);

    // Ask the reader for the owner's chain, then hand it the author's page.
    let book = reader.app.scoped_room_runtime.history_backfill();
    assert!(
        book.target_chain(
            room_id,
            channel_id,
            owner_lane_id,
            owner.device.device_id(),
            owner.device.generation(),
            owner.account_id(),
            tokio::time::Instant::now(),
        )
        .unwrap()
    );
    let (queue, mut requests) = sync::WriterQueue::new_for_test();
    let mut reader_probe = sync::HistoryReadProbe::new(&reader.app, room_id, owner.account_id());
    reader_probe
        .select(&reader.app, room_id, channel_id, &queue)
        .unwrap();
    let owner_pull =
        next_history_pull(&mut reader_probe, &reader, room_id, &queue, &mut requests).await;
    assert_eq!(
        owner_pull.ext.chain,
        Some((
            owner_lane_id,
            owner.device.device_id(),
            owner.device.generation()
        )),
        "the request is the owner's chain"
    );
    let store = reader.app.store();
    let cursor_before = store
        .room_scoped_backfill_cursor(room_id, channel_id)
        .unwrap();
    let mut forged = author_page;
    forged.ext.request_nonce = owner_pull.ext.request_nonce;
    match reader_probe.receive(&reader.app, room_id, &queue, forged) {
        Err(sync::ScopedSyncError::Protocol(refused)) => assert_eq!(
            refused, "history chain page carries another chain's run",
            "the page is refused for carrying another chain"
        ),
        other => panic!("the cross-chain page is refused, not {other:?}"),
    }
    for operation in &author_chain {
        assert!(
            !holds(&reader, author_lane_id, operation.unsigned.operation_id),
            "the author's operation did not land"
        );
    }
    for operation in &owner_chain {
        assert!(
            !holds(&reader, owner_lane_id, operation.unsigned.operation_id),
            "the owner's operation did not land"
        );
    }
    assert_eq!(
        store
            .room_scoped_backfill_cursor(room_id, channel_id)
            .unwrap(),
        cursor_before,
        "the forged page moves no cursor"
    );
    assert_eq!(
        store
            .room_scoped_lane_floor(
                author_lane_id,
                author.device.device_id(),
                author.device.generation()
            )
            .unwrap(),
        None,
        "the forged page makes no floor"
    );
}

/// Two windowed joiners converge whatever order a live operation and their
/// backfill arrive in: one admits its page, then the owner's live message;
/// the other holds the live message first, waiting for the seed its chain
/// rests on -- never repaired from the chain's start -- and admits it with
/// its page. Both hold the same operations from the same floor, and both
/// judge every message as the owner, who holds the whole chain, does.
#[tokio::test(start_paused = true)]
async fn windowed_joiners_converge_across_arrival_orders_and_judge_as_a_full_holder() {
    let owner = TestAccount::create("rh6b-converge-owner").await;
    let early = TestAccount::create("rh6b-converge-early").await;
    let late = TestAccount::create("rh6b-converge-late").await;
    let (room_id, channel_id) = space_written_over_days(&owner, &[&early, &late]);
    let mut readers = Vec::new();
    for member in [&early, &late] {
        member
            .app
            .scoped_rooms()
            .set_device_history_window(
                room_id,
                hub_store::RoomScopedHistoryChoice::Last7Days,
                10 * DAY_MS,
            )
            .unwrap();
        start_at_tails(member, room_id, channel_id);
        let (queue, requests) = sync::WriterQueue::new_for_test();
        let mut reader = sync::HistoryReadProbe::new(&member.app, room_id, owner.account_id());
        let (_, page) = requested_page(&owner, member, room_id, channel_id, &mut reader);
        readers.push((reader, (queue, requests), page));
    }
    let (_, seed) = owner_chain_and_seed(&owner, room_id, channel_id, 3 * DAY_MS);
    let lane = lane_scope(&owner, room_id, channel_id, owner.account_id());
    let lane_id = derive_room_scope_id(&lane).unwrap();
    let body = seed.unsigned.id_body.clone();
    let tip = readers[0]
        .2
        .operations
        .as_slice()
        .last()
        .unwrap()
        .unsigned
        .id_body
        .author_seq;
    owner
        .app
        .scoped_rooms()
        .send_text(
            &owner.device,
            room_id,
            channel_id,
            "live",
            10 * DAY_MS + 5000,
        )
        .unwrap();
    let live: Vec<SignedRoomScopedOperation> =
        authoring::fetch_scope_operations(owner.app.store(), lane)
            .unwrap()
            .into_iter()
            .filter(|operation| operation.unsigned.id_body.author_seq > tip)
            .collect();
    assert!(!live.is_empty());
    let live_objects: Vec<RoomScopedAdmissionObject> = live
        .iter()
        .filter_map(|operation| object_of(&owner, operation))
        .collect();
    let (mut late_reader, (late_queue, _late_requests), late_page) = readers.pop().unwrap();
    let (mut early_reader, (early_queue, _early_requests), early_page) = readers.pop().unwrap();

    // Page first, then the live message.
    assert!(
        early_reader
            .receive(&early.app, room_id, &early_queue, early_page)
            .unwrap()
    );
    let report = early
        .app
        .scoped_rooms()
        .import_operations(room_id, live.clone(), live_objects.clone())
        .unwrap();
    assert_eq!(report.admitted.len(), live.len());

    // The live message first: its chain is held nothing of while the
    // channel backfills, so it waits for its seed.
    let book = late.app.scoped_room_runtime.history_backfill();
    assert!(
        book.holds_cold(
            &late.app,
            room_id,
            &lane,
            body.author_device_id,
            body.author_device_generation
        )
        .unwrap()
    );
    let report = late
        .app
        .scoped_rooms()
        .import_operations(room_id, live.clone(), live_objects)
        .unwrap();
    assert!(report.admitted.is_empty(), "the live message waits");
    assert!(
        late_reader
            .receive(&late.app, room_id, &late_queue, late_page)
            .unwrap()
    );
    assert!(
        !book
            .holds_cold(
                &late.app,
                room_id,
                &lane,
                body.author_device_id,
                body.author_device_generation
            )
            .unwrap()
    );

    let held = |member: &TestAccount| -> BTreeSet<RoomOperationId> {
        authoring::fetch_scope_operations(member.app.store(), lane)
            .unwrap()
            .into_iter()
            .map(|operation| operation.unsigned.operation_id)
            .collect()
    };
    assert_eq!(held(&early), held(&late));
    for operation in &live {
        assert!(holds(&late, lane_id, operation.unsigned.operation_id));
    }
    for member in [&early, &late] {
        assert_eq!(
            member
                .app
                .store()
                .room_scoped_lane_floor(
                    lane_id,
                    body.author_device_id,
                    body.author_device_generation
                )
                .unwrap(),
            hub_store::RoomScopedLaneFloor::at(&seed)
        );
    }
    let owner_view = message_texts(&owner, room_id, channel_id);
    assert!(owner_view.iter().any(|text| text == "live"));
    assert_eq!(message_texts(&early, room_id, channel_id), owner_view);
    assert_eq!(message_texts(&late, room_id, channel_id), owner_view);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 1)]
async fn p8_history_admission_waits_without_holding_the_only_async_worker() {
    let owner = TestAccount::create("p8-history-owner").await;
    let member = TestAccount::create("p8-history-reader").await;
    let (room, channel) = space_written_over_days(&owner, &[&member]);
    member
        .app
        .scoped_rooms()
        .set_device_history_window(
            room,
            hub_store::RoomScopedHistoryChoice::Last7Days,
            10 * DAY_MS,
        )
        .unwrap();
    let mut reader = sync::HistoryReadProbe::new(&member.app, room, owner.account_id());
    let (_, page) = requested_page(&owner, &member, room, channel, &mut reader);
    let (queue, _requests) = sync::WriterQueue::new_for_test();
    let room_owner = member.app.scoped_rooms().room_owner(room).unwrap();
    let (held_tx, held_rx) = tokio::sync::oneshot::channel();
    let (release_tx, release_rx) = std::sync::mpsc::channel();
    let blocker = std::thread::spawn(move || {
        let _guard = room_owner.lock().unwrap();
        held_tx.send(()).unwrap();
        // A timeout keeps a regression from hanging the test process.
        release_rx
            .recv_timeout(std::time::Duration::from_secs(5))
            .unwrap();
    });
    held_rx.await.unwrap();
    let app = Arc::clone(&member.app);
    let admission = tokio::spawn(async move { reader.receive(&app, room, &queue, page) });
    tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    assert!(!admission.is_finished());
    release_tx.send(()).unwrap();
    assert!(admission.await.unwrap().unwrap());
    blocker.join().unwrap();
    assert!(
        member
            .app
            .store()
            .room_scoped_backfill_cursor(room, channel)
            .unwrap()
            .is_some_and(|cursor| { cursor.phase == hub_store::RoomScopedBackfillPhase::Tails })
    );
}

/// Reconciles `account`'s permission index for `room` until `channel` reads
/// fresh, as a role change leaves it dirty for a while.
fn settle_permissions(account: &TestAccount, room: RoomId, channel: RoomChannelId) {
    for _ in 0..64 {
        if index::require_scope_permission_fresh(account.app.store(), room, channel).is_ok() {
            return;
        }
        index::ensure_index_ready(&account.app, room).unwrap();
    }
    index::require_scope_permission_fresh(account.app.store(), room, channel).unwrap();
}

/// `owner` gives `member` a role holding `MANAGE_SPACE`, which lets it
/// mirror the Space, at `at_ms`; `member` and every one of `others` take the
/// Space's governance, and every permission index settles. Then `member`
/// mirrors the Space.
fn mirror_space(
    owner: &TestAccount,
    member: &TestAccount,
    others: &[&TestAccount],
    room_id: RoomId,
    channel_id: RoomChannelId,
    at_ms: u64,
) {
    let rooms = owner.app.scoped_rooms();
    let role = rooms
        .define_role(
            &owner.device,
            room_id,
            "Mirrors",
            RoomPermissions::MANAGE_SPACE,
            Default::default(),
            at_ms,
        )
        .expect("define the mirrors' role");
    rooms
        .assign_role(
            &owner.device,
            room_id,
            role,
            member.account_id(),
            at_ms + 10,
        )
        .expect("assign it to the mirror");
    settle_permissions(owner, room_id, channel_id);
    for account in std::iter::once(member).chain(others.iter().copied()) {
        import_scope(owner, account, room_id, authoring::space_scope(room_id));
        settle_permissions(account, room_id, channel_id);
    }
    member
        .app
        .scoped_rooms()
        .set_mirrored_spaces(BTreeSet::from([room_id]));
    assert!(member.app.scoped_rooms().is_mirrored(room_id));
}

/// `member` chooses the last 7 days on day 10 and lands the owner's page for
/// that window: it holds the owner's chain from its seed, day two's anchor,
/// above a floor there. Returns the owner's chain by position.
async fn seven_day_holder(
    owner: &TestAccount,
    member: &TestAccount,
    room_id: RoomId,
    channel_id: RoomChannelId,
) -> Vec<SignedRoomScopedOperation> {
    member
        .app
        .scoped_rooms()
        .set_device_history_window(
            room_id,
            hub_store::RoomScopedHistoryChoice::Last7Days,
            10 * DAY_MS,
        )
        .unwrap();
    let (chain, seed) = owner_chain_and_seed(owner, room_id, channel_id, 3 * DAY_MS);
    assert!(seed.unsigned.id_body.author_seq > 1);
    let pages = drive_windowed_pass(owner, member, room_id, channel_id).await;
    assert!(
        pages
            .iter()
            .all(|driven| driven.pull.since_ms == 3 * DAY_MS)
    );
    assert!(pages.iter().any(|driven| driven.pull.ext.order == Some(2)));
    let body = &seed.unsigned.id_body;
    let lane = derive_room_scope_id(&body.scope).unwrap();
    assert_eq!(
        member
            .app
            .store()
            .room_scoped_lane_floor(lane, body.author_device_id, body.author_device_generation)
            .unwrap(),
        hub_store::RoomScopedLaneFloor::at(&seed)
    );
    chain
}

/// Asserts `account` holds every operation of `chain`, one writer chain by
/// position, from its first operation: no floor is left.
fn holds_whole_chain(account: &TestAccount, chain: &[SignedRoomScopedOperation]) {
    let body = &chain[0].unsigned.id_body;
    assert_eq!(body.author_seq, 1);
    let lane = derive_room_scope_id(&body.scope).unwrap();
    for operation in chain {
        assert!(
            holds(account, lane, operation.unsigned.operation_id),
            "position {} is held",
            operation.unsigned.id_body.author_seq
        );
    }
    assert_eq!(
        account
            .app
            .store()
            .room_scoped_lane_floor(lane, body.author_device_id, body.author_device_generation)
            .unwrap(),
        None
    );
}

/// The Space mirror backfills to each chain's start: a device that chose the
/// last 7 days holds the owner's chain from day two's anchor. Once it
/// mirrors the Space, its next request for the channel asks from the
/// chain's start at once, the window's completed cursor counting as none,
/// and the page lands below the floor down to the chain's first operation:
/// the floor goes, the mirror's cursor completes, and the channel reads as
/// on the owner's device.
#[tokio::test(start_paused = true)]
async fn a_seven_day_device_turning_the_mirror_on_holds_every_chain_from_its_first_operation() {
    let owner = TestAccount::create("mirror-full-owner").await;
    let member = TestAccount::create("mirror-full-member").await;
    let (room_id, channel_id) = space_written_over_days(&owner, &[&member]);
    let chain = seven_day_holder(&owner, &member, room_id, channel_id).await;
    mirror_space(
        &owner,
        &member,
        &[],
        room_id,
        channel_id,
        9 * DAY_MS + DAY_MS * 5 / 6,
    );
    // The window's page left its byte debt on the Space.
    tokio::time::advance(Duration::from_secs(10)).await;
    let pages = drive_windowed_pass(&owner, &member, room_id, channel_id).await;
    assert!(!pages.is_empty(), "the mirror's pass runs");
    assert_eq!(
        pages[0].pull.since_ms, 0,
        "a mirror asks from each chain's start"
    );
    assert_eq!(pages[0].pull.before, None);
    holds_whole_chain(&member, &chain);
    assert_eq!(
        member
            .app
            .store()
            .room_scoped_backfill_cursor(room_id, channel_id)
            .unwrap(),
        Some(hub_store::RoomScopedBackfillCursor {
            before: None,
            done: true,
            full: true,
            within: None,
            phase: hub_store::RoomScopedBackfillPhase::Tails,
        })
    );
    assert_eq!(
        message_texts(&member, room_id, channel_id),
        message_texts(&owner, room_id, channel_id)
    );
}

/// The Space of [`space_written_over_days`] with `member`, who mirrors it,
/// and whose owner then writes forty messages on day 9.9, more than one
/// history page holds; the member chooses the last 7 days on day 10, holding
/// nothing of the owner's chain yet. Returns the Space, its channel and the
/// owner's chain by position.
fn mirrored_space_with_a_long_chain(
    owner: &TestAccount,
    member: &TestAccount,
) -> (RoomId, RoomChannelId, Vec<SignedRoomScopedOperation>) {
    let (room_id, channel_id) = space_written_over_days(owner, &[member]);
    mirror_space(
        owner,
        member,
        &[],
        room_id,
        channel_id,
        9 * DAY_MS + DAY_MS * 5 / 6,
    );
    for index in 0..40 {
        owner
            .app
            .scoped_rooms()
            .send_text(
                &owner.device,
                room_id,
                channel_id,
                &format!("long {index}"),
                9 * DAY_MS + DAY_MS * 9 / 10 + index,
            )
            .unwrap();
    }
    member
        .app
        .scoped_rooms()
        .set_device_history_window(
            room_id,
            hub_store::RoomScopedHistoryChoice::Last7Days,
            10 * DAY_MS,
        )
        .unwrap();
    let lane = lane_scope(owner, room_id, channel_id, owner.account_id());
    let mut chain = authoring::fetch_scope_operations(owner.app.store(), lane).unwrap();
    chain.sort_by_key(|operation| operation.unsigned.id_body.author_seq);
    (room_id, channel_id, chain)
}

/// Turning the mirror off stops its pass: the first page of a chain longer
/// than one page lands, then the mirror goes off, and the channel asked
/// about again asks for nothing, its mirror cursor counting as done. What
/// the page brought is kept, and nothing past it arrives.
#[tokio::test(start_paused = true)]
async fn turning_the_mirror_off_stops_further_pages_and_keeps_the_held_ones() {
    let owner = TestAccount::create("mirror-off-owner").await;
    let member = TestAccount::create("mirror-off-member").await;
    let (room_id, channel_id, chain) = mirrored_space_with_a_long_chain(&owner, &member);
    let mut reader = sync::HistoryReadProbe::new(&member.app, room_id, owner.account_id());
    let (pull, page) = requested_page(&owner, &member, room_id, channel_id, &mut reader);
    assert_eq!(pull.since_ms, 0);
    let held: Vec<RoomOperationId> = page
        .operations
        .as_slice()
        .iter()
        .map(|operation| operation.unsigned.operation_id)
        .collect();
    let next = page.next.expect("the chain takes more than one page");
    let (queue, mut requests) = sync::WriterQueue::new_for_test();
    assert!(reader.receive(&member.app, room_id, &queue, page).unwrap());
    let cursor = Some(hub_store::RoomScopedBackfillCursor {
        before: Some(next),
        done: false,
        full: true,
        within: None,
        phase: hub_store::RoomScopedBackfillPhase::Walk,
    });
    assert_eq!(
        member
            .app
            .store()
            .room_scoped_backfill_cursor(room_id, channel_id)
            .unwrap(),
        cursor
    );
    member
        .app
        .scoped_rooms()
        .set_mirrored_spaces(BTreeSet::new());
    tokio::time::advance(Duration::from_secs(10)).await;
    reader
        .select(&member.app, room_id, channel_id, &queue)
        .unwrap();
    reader.drive(&member.app, room_id, &queue).unwrap();
    assert!(requests.try_recv().is_err(), "no further page is asked for");
    assert_eq!(
        member
            .app
            .scoped_room_runtime
            .history_backfill()
            .lane_source(&member.app, room_id, channel_topic(room_id, channel_id))
            .unwrap(),
        super::history_backfill::LaneSource::Ranged { outstanding: false }
    );
    assert_eq!(
        member
            .app
            .store()
            .room_scoped_backfill_cursor(room_id, channel_id)
            .unwrap(),
        cursor
    );
    let lane = derive_room_scope_id(&chain[0].unsigned.id_body.scope).unwrap();
    for operation_id in &held {
        assert!(holds(&member, lane, *operation_id), "what landed is kept");
    }
    assert!(
        held.len() < chain.len(),
        "the first page is not the whole chain"
    );
    assert!(
        !holds(&member, lane, chain[0].unsigned.operation_id),
        "nothing past the first page"
    );
}

/// A mirror's pass resumes from its durable cursor: after its first page
/// lands, the session ends and every selection is forgotten, as a restart
/// forgets them; a fresh session asks on from the cursor, never from the
/// chain's start again, and the second page completes the chain.
#[tokio::test(start_paused = true)]
async fn a_mirror_pass_resumes_from_its_durable_cursor_after_a_restart() {
    let owner = TestAccount::create("mirror-resume-owner").await;
    let member = TestAccount::create("mirror-resume-member").await;
    let (room_id, channel_id, chain) = mirrored_space_with_a_long_chain(&owner, &member);
    let mut reader = sync::HistoryReadProbe::new(&member.app, room_id, owner.account_id());
    let (_, page) = requested_page(&owner, &member, room_id, channel_id, &mut reader);
    let first: BTreeSet<RoomOperationId> = page
        .operations
        .as_slice()
        .iter()
        .map(|operation| operation.unsigned.operation_id)
        .collect();
    let next = page.next.expect("the chain takes more than one page");
    let (queue, _requests) = sync::WriterQueue::new_for_test();
    assert!(reader.receive(&member.app, room_id, &queue, page).unwrap());
    drop(reader);
    member
        .app
        .scoped_room_runtime
        .history_backfill()
        .cancel(room_id);
    tokio::time::advance(Duration::from_secs(10)).await;
    let pages = drive_windowed_pass(&owner, &member, room_id, channel_id).await;
    assert!(!pages.is_empty(), "the pass resumes");
    assert_eq!(
        pages[0].pull.before,
        Some(next),
        "the pass goes on from its cursor, never from the chain's start"
    );
    assert!(
        pages[0]
            .page
            .operations
            .as_slice()
            .iter()
            .all(|operation| !first.contains(&operation.unsigned.operation_id)),
        "nothing of the first page comes again"
    );
    holds_whole_chain(&member, &chain);
    assert_eq!(
        member
            .app
            .store()
            .room_scoped_backfill_cursor(room_id, channel_id)
            .unwrap(),
        Some(hub_store::RoomScopedBackfillCursor {
            before: None,
            done: true,
            full: true,
            within: None,
            phase: hub_store::RoomScopedBackfillPhase::Tails,
        })
    );
    assert_eq!(
        message_texts(&member, room_id, channel_id),
        message_texts(&owner, room_id, channel_id)
    );
}

/// A mirror feeds others' backfill: a device that joined with the last 7
/// days and then mirrored the Space holds the owner's chain whole, and a
/// third device choosing the last 30 days backfills from the mirror alone,
/// the owner never asked. The mirror serves the chain from its first
/// operation, below its own former window's floor.
#[tokio::test(start_paused = true)]
async fn a_third_device_backfills_from_the_mirror_alone() {
    let owner = TestAccount::create("mirror-serve-owner").await;
    let mirror = TestAccount::create("mirror-serve-mirror").await;
    let third = TestAccount::create("mirror-serve-third").await;
    let (room_id, channel_id) = space_written_over_days(&owner, &[&mirror, &third]);
    let chain = seven_day_holder(&owner, &mirror, room_id, channel_id).await;
    mirror_space(
        &owner,
        &mirror,
        &[&third],
        room_id,
        channel_id,
        9 * DAY_MS + DAY_MS * 5 / 6,
    );
    tokio::time::advance(Duration::from_secs(10)).await;
    let mut reader = sync::HistoryReadProbe::new(&mirror.app, room_id, owner.account_id());
    let (_, page) = requested_page(&owner, &mirror, room_id, channel_id, &mut reader);
    let (queue, _requests) = sync::WriterQueue::new_for_test();
    assert!(reader.receive(&mirror.app, room_id, &queue, page).unwrap());
    holds_whole_chain(&mirror, &chain);

    third
        .app
        .scoped_rooms()
        .set_device_history_window(
            room_id,
            hub_store::RoomScopedHistoryChoice::Last30Days,
            10 * DAY_MS,
        )
        .unwrap();
    let mut third_reader = sync::HistoryReadProbe::new(&third.app, room_id, mirror.account_id());
    let (pull, page) = requested_page(&mirror, &third, room_id, channel_id, &mut third_reader);
    assert_eq!(pull.since_ms, 0, "thirty days before day 10");
    assert!(page.next.is_none());
    assert_eq!(
        page.floors.as_slice()[0].seq,
        1,
        "the mirror serves from the chain's start, below its former floor"
    );
    let (queue, _requests) = sync::WriterQueue::new_for_test();
    assert!(
        third_reader
            .receive(&third.app, room_id, &queue, page)
            .unwrap()
    );
    holds_whole_chain(&third, &chain);
    assert_eq!(
        message_texts(&third, room_id, channel_id),
        message_texts(&owner, room_id, channel_id)
    );
}

/// Slice D: the Space of [`space_written_over_days`] whose owner first wrote
/// [`LONG_GAP`] messages on the day its lane opened, with `member` holding
/// the owner's chain from day two's anchor under the last 7 days: more than
/// three history pages below its floor. `others` join beside `member`.
/// Returns the Space, its channel, the owner's chain by position and its
/// lane.
async fn seven_day_holder_above_a_long_gap(
    owner: &TestAccount,
    member: &TestAccount,
    others: &[&TestAccount],
) -> (
    RoomId,
    RoomChannelId,
    Vec<SignedRoomScopedOperation>,
    RoomScopeId,
) {
    let mut members = vec![member];
    members.extend(others.iter().copied());
    let (room_id, channel_id) =
        space_written_over_days_with(owner, &members, &[(1100, LONG_GAP)], &OVER_DAYS, true);
    let chain = seven_day_holder(owner, member, room_id, channel_id).await;
    let lane = derive_room_scope_id(&chain[0].unsigned.id_body.scope).unwrap();
    let floor = lane_floor(member, &chain).expect("held from day two's anchor");
    assert!(floor.seq > 100, "the floor lies {} positions up", floor.seq);
    (room_id, channel_id, chain, lane)
}

const LONG_GAP: u64 = 110;

fn lane_floor(
    account: &TestAccount,
    chain: &[SignedRoomScopedOperation],
) -> Option<hub_store::RoomScopedLaneFloor> {
    let body = &chain[0].unsigned.id_body;
    account
        .app
        .store()
        .room_scoped_lane_floor(
            derive_room_scope_id(&body.scope).unwrap(),
            body.author_device_id,
            body.author_device_generation,
        )
        .unwrap()
}

fn lower_segment(
    account: &TestAccount,
    chain: &[SignedRoomScopedOperation],
) -> Option<hub_store::RoomScopedLowerSegment> {
    let body = &chain[0].unsigned.id_body;
    account
        .app
        .store()
        .room_scoped_lane_lower_segment(
            derive_room_scope_id(&body.scope).unwrap(),
            body.author_device_id,
            body.author_device_generation,
        )
        .unwrap()
}

fn lane_heads(account: &TestAccount, lane: RoomScopeId) -> Vec<RoomOperationId> {
    account
        .app
        .store()
        .room_scoped_heads(lane, authoring::genesis_generation_id(lane).unwrap())
        .unwrap()
}

/// `operation` signed again by `owner`'s device, its author, `later_ms`
/// later: a second operation at its position, resting on the same one.
fn resigned(
    owner: &TestAccount,
    operation: &SignedRoomScopedOperation,
    later_ms: u64,
) -> SignedRoomScopedOperation {
    let mut body = operation.unsigned.id_body.clone();
    body.created_at_ms += later_ms;
    owner
        .device
        .sign_room_scoped_operation(RoomScopedOperationUnsigned {
            version: WireVersion::new(),
            operation_id: derive_room_scoped_operation_id(&body).unwrap(),
            id_body: body,
        })
        .unwrap()
}

/// Every message `account` shows of `channel_id`, newest first, page after
/// page.
fn all_message_texts(
    account: &TestAccount,
    room_id: RoomId,
    channel_id: RoomChannelId,
) -> Vec<String> {
    let mut texts = Vec::new();
    let mut before = None;
    loop {
        let page = account
            .app
            .scoped_rooms()
            .messages(
                &account.device,
                room_id,
                channel_id,
                ScopedMessagePageRequest { before, limit: 50 },
            )
            .expect("read the channel");
        texts.extend(page.messages.iter().map(|message| match &message.content {
            ScopedMessageContent::Available {
                text: Some(text), ..
            } => text.clone(),
            other => format!("{other:?}"),
        }));
        match page.next_cursor {
            Some(cursor) => before = Some(cursor),
            None => return texts,
        }
    }
}

/// `server`'s fresh page for `pull`, asked by `member`.
fn served_page(
    server: &TestAccount,
    member: &TestAccount,
    room_id: RoomId,
    pull: hub_core::room_scoped_session::RoomScopedHistoryPull,
) -> hub_core::room_scoped_session::RoomScopedHistoryPage {
    let (reply, mut pages) = sync::WriterQueue::new_for_test();
    sync::HistoryServeProbe::new()
        .request(&server.app, room_id, member.account_id(), &reply, pull)
        .unwrap();
    let RoomScopedFrameKind::HistoryPage(page) =
        reply.written_for_test(pages.try_recv().unwrap()).kind
    else {
        panic!("a page");
    };
    page
}

/// The next request `member`'s history session writes to `queue`, waiting
/// in virtual time for as long as the session says it is due -- a page's
/// byte debt, a lap's back-off -- and `server`'s page for it; `None` once
/// the session asks for nothing more.
async fn next_page(
    server: &TestAccount,
    member: &TestAccount,
    room_id: RoomId,
    reader: &mut sync::HistoryReadProbe,
    queue: &sync::WriterQueue,
    requests: &mut tokio::sync::mpsc::UnboundedReceiver<sync::QueuedFrame>,
) -> Option<(
    hub_core::room_scoped_session::RoomScopedHistoryPull,
    hub_core::room_scoped_session::RoomScopedHistoryPage,
)> {
    for _ in 0..64 {
        let mut asked = None;
        while let Ok(frame) = requests.try_recv() {
            if let RoomScopedFrameKind::HistoryPull(pull) = queue.written_for_test(frame).kind {
                asked = Some(pull);
            }
        }
        if let Some(pull) = asked {
            let page = served_page(server, member, room_id, pull.clone());
            return Some((pull, page));
        }
        let due = reader.due(&member.app, room_id)?;
        let wait = due.saturating_duration_since(tokio::time::Instant::now());
        tokio::time::advance(wait.max(Duration::from_millis(1))).await;
        reader.drive(&member.app, room_id, queue).unwrap();
    }
    None
}

/// Lands every page `server` serves `member`'s session until it asks for
/// nothing more; how many.
async fn land_every_page(
    server: &TestAccount,
    member: &TestAccount,
    room_id: RoomId,
    reader: &mut sync::HistoryReadProbe,
    queue: &sync::WriterQueue,
    requests: &mut tokio::sync::mpsc::UnboundedReceiver<sync::QueuedFrame>,
) -> usize {
    let mut pages = 0;
    while let Some((_, page)) = next_page(server, member, room_id, reader, queue, requests).await {
        pages += 1;
        assert!(reader.receive(&member.app, room_id, queue, page).unwrap());
    }
    pages
}

/// Slice D: a device that chose the last 7 days holds the owner's chain from
/// day two's anchor, more than a hundred positions up. Once it mirrors the
/// Space, its pass to the start fills the gap below the floor upward, page
/// after page, as the chain's lower segment, the cursor always at the
/// segment's top, while the lane's heads, its tip and the channel's newest
/// messages stay as they were; the last page reaches the floor's own link,
/// the segment and the floor merge, and the chain is held whole from its
/// first operation, the channel reading as on the owner's device.
#[tokio::test(start_paused = true)]
async fn a_seven_day_device_mirroring_fills_a_long_gap_below_its_floor_page_by_page() {
    let owner = TestAccount::create("lower-mirror-owner").await;
    let member = TestAccount::create("lower-mirror-member").await;
    let (room_id, channel_id, chain, lane) =
        seven_day_holder_above_a_long_gap(&owner, &member, &[]).await;
    mirror_space(
        &owner,
        &member,
        &[],
        room_id,
        channel_id,
        9 * DAY_MS + DAY_MS * 5 / 6,
    );
    let heads = lane_heads(&member, lane);
    let tip = lane_tip(&member, lane);
    let newest = message_texts(&member, room_id, channel_id);
    assert!(newest.iter().any(|text| text == "day two"));
    assert!(!newest.iter().any(|text| text.starts_with("early")));
    let mut reader = sync::HistoryReadProbe::new(&member.app, room_id, owner.account_id());
    let (queue, mut requests) = sync::WriterQueue::new_for_test();
    reader
        .select(&member.app, room_id, channel_id, &queue)
        .unwrap();
    let mut pages = 0;
    while let Some((pull, page)) =
        next_page(&owner, &member, room_id, &mut reader, &queue, &mut requests).await
    {
        assert_eq!(pull.since_ms, 0, "a mirror asks from each chain's start");
        pages += 1;
        assert!(reader.receive(&member.app, room_id, &queue, page).unwrap());
        assert_eq!(lane_heads(&member, lane), heads, "the heads never move");
        assert_eq!(lane_tip(&member, lane), tip, "nor does the chain's tip");
        assert_eq!(
            message_texts(&member, room_id, channel_id)[..newest.len()],
            newest[..],
            "the newest messages stay the newest"
        );
        if let Some(lower) = lower_segment(&member, &chain) {
            assert_eq!(lower.from, None, "held upward from position 1");
            assert!(lane_floor(&member, &chain).is_some());
            assert_eq!(
                member
                    .app
                    .store()
                    .room_scoped_backfill_cursor(room_id, channel_id)
                    .unwrap()
                    .and_then(|cursor| cursor.within.or(cursor.before)),
                Some((lower.top_seq, lower.top)),
                "the pass goes on from the segment's top"
            );
        }
    }
    assert!(pages >= 4, "a gap of {LONG_GAP} fills in {pages} pages");
    holds_whole_chain(&member, &chain);
    assert_eq!(lower_segment(&member, &chain), None);
    assert_eq!(
        member
            .app
            .store()
            .room_scoped_backfill_cursor(room_id, channel_id)
            .unwrap(),
        Some(hub_store::RoomScopedBackfillCursor {
            before: None,
            done: true,
            full: true,
            within: None,
            phase: hub_store::RoomScopedBackfillPhase::Tails,
        })
    );
    assert_eq!(lane_heads(&member, lane), heads);
    let texts = all_message_texts(&member, room_id, channel_id);
    assert!(texts.iter().any(|text| text == "early 0"));
    assert_eq!(texts, all_message_texts(&owner, room_id, channel_id));
}

/// Slice D: the same device widening its window to all, mirroring nothing,
/// holds the chain whole too. Ordinary sync never asks below a floor, so the
/// window change restarts the channel's cursor as a pass to the start, which
/// fills the gap by the same pages while the channel's lanes stay ordinary
/// sync's -- whole-history pulls and repair above the floors go on -- and a
/// finished pass leaves no cursor behind.
#[tokio::test(start_paused = true)]
async fn a_seven_day_device_widening_to_all_without_a_mirror_ends_whole() {
    let owner = TestAccount::create("lower-all-owner").await;
    let member = TestAccount::create("lower-all-member").await;
    let (room_id, channel_id, chain, lane) =
        seven_day_holder_above_a_long_gap(&owner, &member, &[]).await;
    assert!(!member.app.scoped_rooms().is_mirrored(room_id));
    member
        .app
        .scoped_rooms()
        .set_device_history_window(
            room_id,
            hub_store::RoomScopedHistoryChoice::All,
            10 * DAY_MS + 1000,
        )
        .unwrap();
    assert_eq!(
        member
            .app
            .store()
            .room_scoped_backfill_cursor(room_id, channel_id)
            .unwrap(),
        Some(hub_store::RoomScopedBackfillCursor {
            before: None,
            done: false,
            full: true,
            within: None,
            phase: hub_store::RoomScopedBackfillPhase::Walk,
        }),
        "the window's done cursor became an unstarted pass to the start"
    );
    let topic = channel_topic(room_id, channel_id);
    let book = member.app.scoped_room_runtime.history_backfill();
    let mut reader = sync::HistoryReadProbe::new(&member.app, room_id, owner.account_id());
    assert_eq!(
        book.lane_source(&member.app, room_id, topic).unwrap(),
        super::history_backfill::LaneSource::Ordinary,
        "ordinary sync keeps the lanes"
    );
    assert!(!book.idle(room_id), "while the pass is selected");
    let lane_body = chain[0].unsigned.id_body.scope;
    assert!(
        !book
            .holds_cold(
                &member.app,
                room_id,
                &lane_body,
                chain[0].unsigned.id_body.author_device_id,
                chain[0].unsigned.id_body.author_device_generation,
            )
            .unwrap(),
        "nor does it hold back repair"
    );
    let (queue, mut requests) = sync::WriterQueue::new_for_test();
    let pages = land_every_page(&owner, &member, room_id, &mut reader, &queue, &mut requests).await;
    assert!(pages >= 4);
    holds_whole_chain(&member, &chain);
    assert!(holds(&member, lane, chain[0].unsigned.operation_id));
    assert_eq!(
        member
            .app
            .store()
            .room_scoped_backfill_cursor(room_id, channel_id)
            .unwrap(),
        None,
        "a finished pass under all leaves no cursor"
    );
    assert!(
        !member
            .app
            .store()
            .room_scoped_backfill_cursors_held(room_id)
            .unwrap()
    );
    assert_eq!(
        book.lane_source(&member.app, room_id, topic).unwrap(),
        super::history_backfill::LaneSource::Ordinary
    );
    assert_eq!(
        all_message_texts(&member, room_id, channel_id),
        all_message_texts(&owner, room_id, channel_id)
    );
}

/// Slice D (review finding 2): a window change keeps the mark a window's
/// pass left on its channel. The same device widens to the last 30 days,
/// then to all before the 30-day page lands; the channel still passes to
/// its start and the chain ends whole.
#[tokio::test(start_paused = true)]
async fn widening_to_thirty_days_then_all_before_a_page_lands_ends_whole() {
    let owner = TestAccount::create("lower-30-all-owner").await;
    let member = TestAccount::create("lower-30-all-member").await;
    let (room_id, channel_id, chain, _) =
        seven_day_holder_above_a_long_gap(&owner, &member, &[]).await;
    let rooms = member.app.scoped_rooms();
    rooms
        .set_device_history_window(
            room_id,
            hub_store::RoomScopedHistoryChoice::Last30Days,
            10 * DAY_MS + 1000,
        )
        .unwrap();
    assert_eq!(
        member
            .app
            .store()
            .room_scoped_backfill_cursor(room_id, channel_id)
            .unwrap(),
        Some(hub_store::RoomScopedBackfillCursor {
            before: None,
            done: false,
            full: false,
            within: None,
            phase: hub_store::RoomScopedBackfillPhase::Walk,
        }),
        "the 30-day window's pass starts over"
    );
    rooms
        .set_device_history_window(
            room_id,
            hub_store::RoomScopedHistoryChoice::All,
            10 * DAY_MS + 2000,
        )
        .unwrap();
    let mut reader = sync::HistoryReadProbe::new(&member.app, room_id, owner.account_id());
    let (queue, mut requests) = sync::WriterQueue::new_for_test();
    reader
        .select(&member.app, room_id, channel_id, &queue)
        .unwrap();
    land_every_page(&owner, &member, room_id, &mut reader, &queue, &mut requests).await;
    holds_whole_chain(&member, &chain);
}

/// Slice D: a lower fill resumes from its durable segment top. Two pages
/// land, then the session ends and every selection is forgotten, as a
/// restart forgets them; a fresh session asks on from the segment's top,
/// never from the chain's start again, and no operation already held comes
/// again before the chain is whole.

#[tokio::test(start_paused = true)]
async fn a_lower_fill_resumes_from_its_durable_segment_top_after_a_restart() {
    let owner = TestAccount::create("lower-resume-owner").await;
    let member = TestAccount::create("lower-resume-member").await;
    let (room_id, channel_id, chain, lane) =
        seven_day_holder_above_a_long_gap(&owner, &member, &[]).await;
    mirror_space(
        &owner,
        &member,
        &[],
        room_id,
        channel_id,
        9 * DAY_MS + DAY_MS * 5 / 6,
    );
    start_at_tails(&member, room_id, channel_id);
    let mut reader = sync::HistoryReadProbe::new(&member.app, room_id, owner.account_id());
    let (queue, mut requests) = sync::WriterQueue::new_for_test();
    reader
        .select(&member.app, room_id, channel_id, &queue)
        .unwrap();
    let mut pages = 0;
    while lower_segment(&member, &chain).is_none_or(|lower| lower.top_seq < 64) {
        let (_, page) = next_page(&owner, &member, room_id, &mut reader, &queue, &mut requests)
            .await
            .expect("a page of the gap");
        assert!(reader.receive(&member.app, room_id, &queue, page).unwrap());
        pages += 1;
        assert!(pages <= 16, "the gap fills in bounded pages");
    }
    let lower = lower_segment(&member, &chain).expect("the gap is still open");
    assert!(lower.top_seq >= 64);
    let floor_seq = lane_floor(&member, &chain).unwrap().seq;
    let held: BTreeSet<RoomOperationId> = chain
        .iter()
        .map(|operation| operation.unsigned.operation_id)
        .filter(|operation_id| holds(&member, lane, *operation_id))
        .collect();
    drop(reader);
    member
        .app
        .scoped_room_runtime
        .history_backfill()
        .cancel(room_id);
    let mut reader = sync::HistoryReadProbe::new(&member.app, room_id, owner.account_id());
    let (queue, mut requests) = sync::WriterQueue::new_for_test();
    reader
        .select(&member.app, room_id, channel_id, &queue)
        .unwrap();
    let mut first = true;
    while let Some((pull, page)) =
        next_page(&owner, &member, room_id, &mut reader, &queue, &mut requests).await
    {
        if first {
            assert_eq!(
                pull.ext.within,
                Some((lower.top_seq, lower.top)),
                "the pass goes on from the durable segment top"
            );
            first = false;
        }
        for operation in page.operations.as_slice() {
            let body = &operation.unsigned.id_body;
            assert!(
                body.author_seq >= floor_seq || !held.contains(&operation.unsigned.operation_id),
                "position {} below the floor comes again",
                body.author_seq
            );
        }
        assert!(reader.receive(&member.app, room_id, &queue, page).unwrap());
    }
    assert!(!first, "the fresh session asked");
    holds_whole_chain(&member, &chain);
}

/// Slice D: forged or unlinkable lower runs land nothing and never end the
/// session. With the gap below the floor filled up to some top, the honest
/// next page is forged: a position left out and a run starting off the
/// cursor are protocol errors, which no local state causes; a run reaching
/// the floor's position with another operation than the floor's previous
/// one -- what a peer holding a fork may serve -- cannot link, so it lands
/// nothing and the cursor drops `within` and goes on below the anchor; and
/// in a fresh session a run whose operation fails admission's judgement
/// holds the page back. The segment and the floor stay as they were
/// throughout.

#[tokio::test(start_paused = true)]
async fn forged_or_unlinked_lower_runs_are_refused_and_land_nothing() {
    use hub_core::room_scoped_session::RoomScopedOpsList;
    let owner = TestAccount::create("lower-forged-owner").await;
    let member = TestAccount::create("lower-forged-member").await;
    let (room_id, channel_id, chain, lane) =
        seven_day_holder_above_a_long_gap(&owner, &member, &[]).await;
    mirror_space(
        &owner,
        &member,
        &[],
        room_id,
        channel_id,
        9 * DAY_MS + DAY_MS * 5 / 6,
    );
    start_at_tails(&member, room_id, channel_id);
    let mut reader = sync::HistoryReadProbe::new(&member.app, room_id, owner.account_id());
    let (queue, mut requests) = sync::WriterQueue::new_for_test();
    reader
        .select(&member.app, room_id, channel_id, &queue)
        .unwrap();
    let floor = lane_floor(&member, &chain).unwrap();
    let (_, mut page) = next_page(&owner, &member, room_id, &mut reader, &queue, &mut requests)
        .await
        .unwrap();
    // Land pages until the next one reaches the floor.
    loop {
        let reaches = page
            .operations
            .as_slice()
            .iter()
            .any(|operation| operation.unsigned.operation_id == floor.previous);
        if reaches {
            break;
        }
        assert!(reader.receive(&member.app, room_id, &queue, page).unwrap());
        page = next_page(&owner, &member, room_id, &mut reader, &queue, &mut requests)
            .await
            .unwrap()
            .1;
    }
    let lower = lower_segment(&member, &chain).expect("the gap is still open");
    let cursor = member
        .app
        .store()
        .room_scoped_backfill_cursor(room_id, channel_id)
        .unwrap();
    assert_eq!(
        cursor.and_then(|cursor| cursor.within.or(cursor.before)),
        Some((lower.top_seq, lower.top))
    );
    let operations = page.operations.as_slice().to_vec();
    assert_eq!(
        operations[0].unsigned.id_body.author_seq,
        lower.top_seq + 1,
        "the page goes on from the segment's top"
    );
    let with = |operations: Vec<SignedRoomScopedOperation>| {
        let mut forged = page.clone();
        // A within continuation goes on below the same anchor and names the
        // last position it served, as an honest responder does.
        forged.ext.within = operations.last().map(|operation| {
            (
                operation.unsigned.id_body.author_seq,
                operation.unsigned.operation_id,
            )
        });
        forged.operations = RoomScopedOpsList::new(operations).unwrap();
        forged
    };
    // As an honest peer serves `operations`: with the objects their
    // publications name, and no other.
    let served = |operations: Vec<SignedRoomScopedOperation>| {
        let named: BTreeSet<_> = operations
            .iter()
            .filter_map(|operation| decode_scoped_channel_publication(operation).ok())
            .filter_map(|publication| {
                derive_channel_object_commitment_digest(&publication.commitment).ok()
            })
            .collect();
        let mut forged = with(operations);
        let objects = forged
            .objects
            .as_slice()
            .iter()
            .filter(|object| {
                derive_channel_object_commitment_digest(&object.commitment)
                    .is_ok_and(|digest| named.contains(&digest))
            })
            .cloned()
            .collect();
        forged.objects =
            hub_core::room_scoped_session::RoomScopedObjectBatch::new(objects).unwrap();
        forged
    };
    let mut gap = operations.clone();
    gap.remove(3);
    let unchanged = |label: &str| {
        assert_eq!(
            lower_segment(&member, &chain),
            Some(lower),
            "{label}: the segment stays"
        );
        assert_eq!(
            lane_floor(&member, &chain),
            Some(floor),
            "{label}: the floor stays"
        );
        assert_eq!(
            member
                .app
                .store()
                .room_scoped_backfill_cursor(room_id, channel_id)
                .unwrap(),
            cursor,
            "{label}: the cursor stays"
        );
        for operation in &operations {
            if operation.unsigned.id_body.author_seq < floor.seq {
                assert!(
                    !holds(&member, lane, operation.unsigned.operation_id),
                    "{label}: position {} lands",
                    operation.unsigned.id_body.author_seq
                );
            }
        }
    };
    let forgeries = [
        (
            "a position left out",
            with(gap),
            "history run breaks its chain's link",
        ),
        (
            "a run off the cursor",
            with(operations[1..].to_vec()),
            "history run neither seeded nor continued",
        ),
    ];
    for (label, forged, reason) in forgeries {
        match reader.receive(&member.app, room_id, &queue, forged) {
            Err(sync::ScopedSyncError::Protocol(refused)) => {
                assert_eq!(refused, reason, "{label} is refused for its own reason");
            }
            other => panic!("{label} is refused, not {other:?}"),
        }
        unchanged(label);
    }
    // The floor's previous position, signed again by its author with
    // another time: a second operation there, linking to the same one below.
    let at_previous = operations
        .iter()
        .position(|operation| operation.unsigned.operation_id == floor.previous)
        .unwrap();
    let mut crossing = operations[..at_previous].to_vec();
    crossing.push(resigned(&owner, &operations[at_previous], 1));
    // The page stops before the last position it served and still carries
    // its object: a protocol error of the page's own, whatever its runs.
    match reader.receive(
        &member.app,
        room_id,
        &queue,
        with(operations[..at_previous].to_vec()),
    ) {
        Err(sync::ScopedSyncError::Protocol(refused)) => assert_eq!(
            refused,
            "history object lacks exact current entitled publication"
        ),
        other => panic!("objects off the page's operations are refused, not {other:?}"),
    }
    unchanged("a run carrying objects it does not name");
    // As a peer holding the fork serves it, the fork's own object with it.
    assert!(
        reader
            .receive(&member.app, room_id, &queue, served(crossing))
            .unwrap(),
        "a run off the floor's link is no protocol error"
    );
    assert_eq!(
        lower_segment(&member, &chain),
        Some(lower),
        "a run reaching the floor off its link leaves the segment"
    );
    assert_eq!(
        lane_floor(&member, &chain),
        Some(floor),
        "a run reaching the floor off its link leaves the floor"
    );
    let resumed = member
        .app
        .store()
        .room_scoped_backfill_cursor(room_id, channel_id)
        .unwrap();
    assert_eq!(
        resumed.and_then(|cursor| cursor.within),
        None,
        "the unadmitted partial run leaves no within"
    );
    assert_eq!(
        resumed.and_then(|cursor| cursor.before),
        cursor.and_then(|cursor| cursor.before),
        "the pass goes on below the same anchor"
    );
    assert!(
        reader.due(&member.app, room_id).is_some(),
        "the session goes on below the anchor"
    );
    drop(reader);
    // A fresh session: a signature that does not verify makes admission's
    // judgement refuse the operation, and what rests on it waits, so the
    // page lands nothing.
    let mut reader = sync::HistoryReadProbe::new(&member.app, room_id, owner.account_id());
    let (queue, mut requests) = sync::WriterQueue::new_for_test();
    reader
        .select(&member.app, room_id, channel_id, &queue)
        .unwrap();
    let page = loop {
        let (_, page) = next_page(&owner, &member, room_id, &mut reader, &queue, &mut requests)
            .await
            .unwrap();
        if page.operations.len() >= 3 {
            break page;
        }
        assert!(reader.receive(&member.app, room_id, &queue, page).unwrap());
    };
    let mut judged = page.clone();
    let mut signed = page.operations.as_slice().to_vec();
    signed[2].device_signature = hub_core::wire::Ed25519Signature::from_bytes([9; 64]);
    judged.operations = RoomScopedOpsList::new(signed).unwrap();
    let before = member
        .app
        .store()
        .room_scoped_backfill_cursor(room_id, channel_id)
        .unwrap();
    let _ = reader.receive(&member.app, room_id, &queue, judged);
    assert_eq!(
        member
            .app
            .store()
            .room_scoped_backfill_cursor(room_id, channel_id)
            .unwrap(),
        before,
        "an operation failing judgement leaves the cursor"
    );
    assert_eq!(
        lower_segment(&member, &chain),
        Some(lower),
        "an operation failing judgement leaves the segment"
    );
    assert_eq!(
        lane_floor(&member, &chain),
        Some(floor),
        "an operation failing judgement leaves the floor"
    );
}

/// Slice D (review finding 1a, 1b): a fork of the next position, pushed to
/// the device below its floor, waits: only a matched page's validated runs
/// fill a lower segment, so the fork neither lands nor moves the segment,
/// and each later page, which judges the pending buffer again, leaves it
/// waiting. The pages go on, the session alive, and the chain ends whole on
/// the honest branch.

#[tokio::test(start_paused = true)]
async fn a_fork_pushed_below_a_floor_waits_and_the_segment_follows_the_pages() {
    let owner = TestAccount::create("lower-push-owner").await;
    let member = TestAccount::create("lower-push-member").await;
    let (room_id, channel_id, chain, lane) =
        seven_day_holder_above_a_long_gap(&owner, &member, &[]).await;
    mirror_space(
        &owner,
        &member,
        &[],
        room_id,
        channel_id,
        9 * DAY_MS + DAY_MS * 5 / 6,
    );
    start_at_tails(&member, room_id, channel_id);
    let mut reader = sync::HistoryReadProbe::new(&member.app, room_id, owner.account_id());
    let (queue, mut requests) = sync::WriterQueue::new_for_test();
    reader
        .select(&member.app, room_id, channel_id, &queue)
        .unwrap();
    let lower = loop {
        let (_, page) = next_page(&owner, &member, room_id, &mut reader, &queue, &mut requests)
            .await
            .unwrap();
        assert!(reader.receive(&member.app, room_id, &queue, page).unwrap());
        if let Some(lower) = lower_segment(&member, &chain) {
            break lower;
        }
    };
    let honest = chain
        .iter()
        .find(|operation| operation.unsigned.id_body.author_seq == lower.top_seq + 1)
        .unwrap();
    let fork = resigned(&owner, honest, 1);
    let fork_id = fork.unsigned.operation_id;
    let report = member
        .app
        .scoped_rooms()
        .import_operations(
            room_id,
            vec![fork],
            object_of(&owner, honest).into_iter().collect(),
        )
        .unwrap();
    assert!(!report.admitted.contains(&fork_id), "the fork waits");
    assert!(!holds(&member, lane, fork_id));
    assert_eq!(lower_segment(&member, &chain), Some(lower));
    let honest_ids: BTreeSet<RoomOperationId> = chain
        .iter()
        .map(|operation| operation.unsigned.operation_id)
        .collect();
    while let Some((_, page)) =
        next_page(&owner, &member, room_id, &mut reader, &queue, &mut requests).await
    {
        assert!(reader.receive(&member.app, room_id, &queue, page).unwrap());
        if let Some(lower) = lower_segment(&member, &chain) {
            assert!(
                honest_ids.contains(&lower.top),
                "the segment follows the honest pages"
            );
            assert!(!holds(&member, lane, fork_id), "the fork still waits");
        }
    }
    holds_whole_chain(&member, &chain);
}

/// Slice D (review finding 1c): a peer holding two forks of a position
/// below the floor serves the lowest-id one, and the chain ends there on
/// its walk; the device's segment then tops that fork, and its pass
/// finishes with the floor left, so the chain pull goes downward from the
/// floor. Another peer holding only the honest branch serves it: the
/// segment switches to that branch at the fork's position, and the chain
/// ends whole -- the session never ended. Here the fork lies pages above the
/// chain's start.
#[tokio::test(start_paused = true)]
async fn a_segment_on_a_fork_switches_to_another_peers_branch_and_ends_whole() {
    fork_below_a_floor("far-first", false, true).await;
}

/// The same with the fork so near the chain's start that everything up to it
/// fits the page that serves the newest segments: the responder joins no two
/// segments the fork keeps apart.
#[tokio::test(start_paused = true)]
async fn a_segment_on_a_fork_near_the_chains_start_switches_to_another_peers_branch() {
    fork_below_a_floor("near-first", true, true).await;
}

/// The other id order: a fork ordered after the honest operation is never on
/// the walk, and the peer holding both serves the chain whole by itself.
#[tokio::test(start_paused = true)]
async fn a_fork_ordered_after_the_honest_branch_leaves_the_chain_whole_from_its_holder() {
    fork_below_a_floor("far-last", false, false).await;
}

/// That order, with the fork near the chain's start.
#[tokio::test(start_paused = true)]
async fn a_fork_near_the_start_ordered_after_the_honest_branch_leaves_the_chain_whole() {
    fork_below_a_floor("near-last", true, false).await;
}

/// A second operation at the position of one of `candidates`, which there
/// are several of, by `owner`'s device, ordered before the honest one by id
/// when `fork_first`, else after it: the honest one and the fork. Taking the
/// candidate with the most ids on the wanted side leaves the order to no
/// chance.
fn ordered_fork<'a>(
    owner: &TestAccount,
    candidates: impl Iterator<Item = &'a SignedRoomScopedOperation>,
    fork_first: bool,
) -> (&'a SignedRoomScopedOperation, SignedRoomScopedOperation) {
    let mut candidates: Vec<_> = candidates.collect();
    assert!(candidates.len() >= 5, "several positions to fork");
    candidates.sort_by_key(|operation| operation.unsigned.operation_id);
    let honest = if fork_first {
        candidates[candidates.len() - 1]
    } else {
        candidates[0]
    };
    let fork = (1..=512)
        .map(|later| resigned(owner, honest, later))
        .find(|fork| (fork.unsigned.operation_id < honest.unsigned.operation_id) == fork_first)
        .expect("a fork on the wanted side of the honest operation");
    (honest, fork)
}

/// `owner` comes to hold `fork` beside `honest`, whose object it names too.
fn hold_fork(
    owner: &TestAccount,
    room_id: RoomId,
    honest: &SignedRoomScopedOperation,
    fork: &SignedRoomScopedOperation,
) {
    let report = owner
        .app
        .scoped_rooms()
        .import_operations(
            room_id,
            vec![fork.clone()],
            object_of(owner, honest).into_iter().collect(),
        )
        .unwrap();
    assert!(
        report.admitted.contains(&fork.unsigned.operation_id),
        "{report:?}"
    );
}

/// The owner holds a fork of one message of the long gap below the member's
/// floor, `near` the chain's start or pages above it, ordered before the
/// honest message by id when `fork_first`; a third device holds the honest
/// branch alone. The member mirrors the Space and ends with the whole chain.
async fn fork_below_a_floor(label: &str, near: bool, fork_first: bool) {
    const PAGE: usize = hub_core::limits::ROOM_SCOPED_SESSION_OPS_PUSH_OPERATIONS;
    let owner = TestAccount::create(&format!("lower-fork-{label}-owner")).await;
    let member = TestAccount::create(&format!("lower-fork-{label}-member")).await;
    let third = TestAccount::create(&format!("lower-fork-{label}-third")).await;
    let (room_id, channel_id, chain, lane) =
        seven_day_holder_above_a_long_gap(&owner, &member, &[&third]).await;
    import_scope(
        &owner,
        &third,
        room_id,
        lane_scope(&owner, room_id, channel_id, owner.account_id()),
    );
    let floor = lane_floor(&member, &chain).expect("held from day two's anchor");
    let positions = if near { 3..=14 } else { 40..=90 };
    let (honest, fork) = ordered_fork(
        &owner,
        chain.iter().filter(|operation| {
            let body = &operation.unsigned.id_body;
            positions.contains(&body.author_seq)
                && body.operation_kind == RoomOperationKind::MESSAGE
        }),
        fork_first,
    );
    let fork_seq = honest.unsigned.id_body.author_seq;
    assert!(fork_seq + 1 < floor.seq, "the fork lies below the floor");
    // What the newest page carries from the floor up, and the chain up to
    // the fork.
    let above = chain
        .iter()
        .filter(|operation| operation.unsigned.id_body.author_seq >= floor.seq)
        .count();
    assert_eq!(
        above + usize::try_from(fork_seq).unwrap() <= PAGE,
        near,
        "whether both fit one page is what the position decides"
    );
    let fork_id = fork.unsigned.operation_id;
    hold_fork(&owner, room_id, honest, &fork);
    mirror_space(
        &owner,
        &member,
        &[&third],
        room_id,
        channel_id,
        9 * DAY_MS + DAY_MS * 5 / 6,
    );
    start_at_tails(&member, room_id, channel_id);
    let mut reader = sync::HistoryReadProbe::new(&member.app, room_id, owner.account_id());
    let (queue, mut requests) = sync::WriterQueue::new_for_test();
    reader
        .select(&member.app, room_id, channel_id, &queue)
        .unwrap();
    if !fork_first {
        land_every_page(&owner, &member, room_id, &mut reader, &queue, &mut requests).await;
        holds_whole_chain(&member, &chain);
        assert!(!holds(&member, lane, fork_id), "the fork is on no walk");
        return;
    }
    while lower_segment(&member, &chain).is_none_or(|lower| lower.top != fork_id) {
        let (_, page) = next_page(&owner, &member, room_id, &mut reader, &queue, &mut requests)
            .await
            .expect("the owner serves its lowest fork");
        assert!(reader.receive(&member.app, room_id, &queue, page).unwrap());
    }
    assert!(lane_floor(&member, &chain).is_some(), "the floor is left");
    drop(reader);
    let mut reader = sync::HistoryReadProbe::new(&member.app, room_id, third.account_id());
    let (queue, mut requests) = sync::WriterQueue::new_for_test();
    land_every_page(&third, &member, room_id, &mut reader, &queue, &mut requests).await;
    holds_whole_chain(&member, &chain);
    assert!(holds(&member, lane, fork_id), "the fork stays as evidence");
}

/// A fork right below an anchor ends its segment at the very position the
/// anchor follows, yet not on the anchor's link: the responder serves the two
/// segments apart, and a new member's pass lands every page, holding all
/// that was written above the fork.
#[tokio::test(start_paused = true)]
async fn a_fork_right_below_an_anchor_ends_no_newcomers_session() {
    fork_below_an_anchor("first", true).await;
}

/// The other id order: the honest operation links to the anchor, and the
/// pass holds the chain whole.
#[tokio::test(start_paused = true)]
async fn a_fork_below_an_anchor_ordered_after_the_honest_one_leaves_the_chain_whole() {
    fork_below_an_anchor("last", false).await;
}

async fn fork_below_an_anchor(label: &str, fork_first: bool) {
    const DAYS: [(u64, &str); 8] = [
        (1, "day one"),
        (2, "day two"),
        (3, "day three"),
        (4, "day four"),
        (5, "day five"),
        (6, "day six"),
        (7, "day seven"),
        (8, "day eight"),
    ];
    let owner = TestAccount::create(&format!("anchor-fork-{label}-owner")).await;
    let member = TestAccount::create(&format!("anchor-fork-{label}-member")).await;
    let (room_id, channel_id) = space_written_over_days_after(&owner, &[&member], &[], &DAYS);
    let (lane, chain) = owner_chain(&owner, room_id, channel_id);
    let lane = derive_room_scope_id(&lane).unwrap();
    assert!(
        chain.len() <= hub_core::limits::ROOM_SCOPED_SESSION_OPS_PUSH_OPERATIONS,
        "every segment fits one page"
    );
    let (honest, fork) = ordered_fork(
        &owner,
        chain.windows(2).filter_map(|pair| {
            (pair[0].unsigned.id_body.operation_kind == RoomOperationKind::MESSAGE
                && index::carries_anchor(&pair[1]))
            .then_some(&pair[0])
        }),
        fork_first,
    );
    hold_fork(&owner, room_id, honest, &fork);
    windowed_newcomer(&owner, &member, room_id, channel_id, 10 * DAY_MS);
    let mut reader = sync::HistoryReadProbe::new(&member.app, room_id, owner.account_id());
    let (queue, mut requests) = sync::WriterQueue::new_for_test();
    reader
        .select(&member.app, room_id, channel_id, &queue)
        .unwrap();
    let pages = land_every_page(&owner, &member, room_id, &mut reader, &queue, &mut requests).await;
    assert!(pages > 0);
    if !fork_first {
        holds_whole_chain(&member, &chain);
        assert!(!holds(&member, lane, fork.unsigned.operation_id));
        return;
    }
    let fork_seq = honest.unsigned.id_body.author_seq;
    for operation in &chain {
        let body = &operation.unsigned.id_body;
        if body.author_seq > fork_seq {
            assert!(
                holds(&member, lane, operation.unsigned.operation_id),
                "position {} above the fork is held",
                body.author_seq
            );
        }
    }
}

#[tokio::test(start_paused = true)]
async fn a_peer_ending_chains_above_the_window_leaves_the_pass_to_another_peer() {
    let owner = TestAccount::create("window-floor-owner").await;
    let member = TestAccount::create("window-floor-member").await;
    let partial = TestAccount::create("window-floor-partial").await;
    let (room_id, channel_id) = space_written_over_days_after(
        &owner,
        &[&member, &partial],
        &[(1100, LONG_GAP)],
        &OVER_DAYS,
    );
    let chain = seven_day_holder(&owner, &partial, room_id, channel_id).await;
    let partial_floor = lane_floor(&partial, &chain).expect("held from day two's anchor");
    member
        .app
        .scoped_rooms()
        .set_device_history_window(
            room_id,
            hub_store::RoomScopedHistoryChoice::Last30Days,
            10 * DAY_MS,
        )
        .unwrap();
    let mut reader = sync::HistoryReadProbe::new(&member.app, room_id, partial.account_id());
    let (queue, mut requests) = sync::WriterQueue::new_for_test();
    reader
        .select(&member.app, room_id, channel_id, &queue)
        .unwrap();
    let mut pages = 0;
    while let Some((pull, page)) = next_page(
        &partial,
        &member,
        room_id,
        &mut reader,
        &queue,
        &mut requests,
    )
    .await
    {
        assert_eq!(pull.since_ms, 0, "thirty days before day 10");
        assert!(page.next.is_none(), "one page per chain");
        pages += 1;
        assert!(reader.receive(&member.app, room_id, &queue, page).unwrap());
    }
    assert_eq!(pages, 2, "the peer serves the walk and the tails once each");
    assert_eq!(
        lane_floor(&member, &chain),
        Some(partial_floor),
        "held from above the window"
    );
    drop(reader);

    let mut reader = sync::HistoryReadProbe::new(&member.app, room_id, owner.account_id());
    let (queue, mut requests) = sync::WriterQueue::new_for_test();
    reader
        .select(&member.app, room_id, channel_id, &queue)
        .unwrap();
    let _pages =
        land_every_page(&owner, &member, room_id, &mut reader, &queue, &mut requests).await;
    holds_whole_chain(&member, &chain);
    assert_eq!(
        member
            .app
            .store()
            .room_scoped_backfill_cursor(room_id, channel_id)
            .unwrap(),
        Some(hub_store::RoomScopedBackfillCursor {
            before: None,
            done: true,
            full: false,
            within: None,
            phase: hub_store::RoomScopedBackfillPhase::Tails,
        })
    );
}

/// M7: a peer that never answers a `HistoryPull` keeps the request only a few
/// tries: its session then serves this Space no ranged history, and another
/// peer's session takes the request over and completes the backfill.
#[tokio::test(start_paused = true)]
async fn a_peer_that_never_answers_history_hands_the_request_to_another() {
    let owner = TestAccount::create("m7-silent-owner").await;
    let member = TestAccount::create("m7-silent-member").await;
    let silent = TestAccount::create("m7-silent-peer").await;
    let (room_id, channel_id) =
        space_written_over_days_after(&owner, &[&member, &silent], &[(1100, 20)], &OVER_DAYS);
    member
        .app
        .scoped_rooms()
        .set_device_history_window(
            room_id,
            hub_store::RoomScopedHistoryChoice::Last7Days,
            10 * DAY_MS,
        )
        .unwrap();
    // Both peers are connected; the silent one is asked first.
    let mut reader = sync::HistoryReadProbe::new(&member.app, room_id, owner.account_id());
    let mut mute = sync::HistoryReadProbe::new(&member.app, room_id, silent.account_id());
    let (mute_queue, mut mute_requests) = sync::WriterQueue::new_for_test();
    mute.select(&member.app, room_id, channel_id, &mute_queue)
        .unwrap();
    let mut asked = 0;
    for _ in 0..64 {
        while let Ok(frame) = mute_requests.try_recv() {
            if matches!(
                mute_queue.written_for_test(frame).kind,
                RoomScopedFrameKind::HistoryPull(_)
            ) {
                asked += 1;
            }
        }
        let Some(due) = mute.due(&member.app, room_id) else {
            break;
        };
        let wait = due.saturating_duration_since(tokio::time::Instant::now());
        tokio::time::advance(wait.max(Duration::from_secs(1))).await;
        mute.drive(&member.app, room_id, &mute_queue).unwrap();
    }
    assert!(
        (1..=4).contains(&asked),
        "the silent peer was asked {asked} times"
    );
    assert!(
        mute.due(&member.app, room_id).is_none(),
        "it is asked no more"
    );

    let (queue, mut requests) = sync::WriterQueue::new_for_test();
    let pages = land_every_page(&owner, &member, room_id, &mut reader, &queue, &mut requests).await;
    assert!(pages >= 1, "the owner's session served {pages} pages");
    assert_eq!(
        member
            .app
            .store()
            .room_scoped_backfill_cursor(room_id, channel_id)
            .unwrap()
            .map(|cursor| cursor.done),
        Some(true)
    );
}

/// M8: a continuation the serving peer does not hold -- a position another
/// peer named, a fork no honest peer has -- is no protocol failure: the page
/// is served from the window's start, every run seeded, so the requester's
/// pass goes on with any honest peer.
#[tokio::test(start_paused = true)]
async fn an_unknown_history_continuation_is_served_from_the_start() {
    let owner = TestAccount::create("m8-unknown-owner").await;
    let member = TestAccount::create("m8-unknown-member").await;
    let (room_id, channel_id) =
        space_written_over_days_after(&owner, &[&member], &[(1100, 20)], &OVER_DAYS);
    member
        .app
        .scoped_rooms()
        .set_device_history_window(
            room_id,
            hub_store::RoomScopedHistoryChoice::Last7Days,
            10 * DAY_MS,
        )
        .unwrap();
    let mut reader = sync::HistoryReadProbe::new(&member.app, room_id, owner.account_id());
    let (mut pull, _) = requested_page(&owner, &member, room_id, channel_id, &mut reader);
    pull.ext.order = Some(2);
    pull.ext.within = None;
    pull.before = None;
    let fresh = served_page(&owner, &member, room_id, pull.clone());
    pull.before = Some((7, RoomOperationId::from_bytes([0xEE; 32])));
    let page = served_page(&owner, &member, room_id, pull);
    assert!(!page.floors.as_slice().is_empty(), "the runs are seeded");
    assert_eq!(
        page.operations, fresh.operations,
        "served as from the start"
    );
}

/// L1: a moderator's deletions keep their effect when its lane is later
/// found forked below them: the fork never brings a deleted message back.
#[tokio::test]
async fn a_moderator_forking_below_its_deletions_never_undeletes() {
    let owner = TestAccount::create("l1-moderator").await;
    let observer = TestAccount::create("l1-observer").await;
    let (room_id, channel_id) = join_space_with_members(&owner, &[&observer], 1_000);
    import_scope(&owner, &observer, room_id, authoring::space_scope(room_id));
    import_scope(
        &owner,
        &observer,
        room_id,
        authoring::channel_scope(room_id, channel_id),
    );
    let rooms = owner.app.scoped_rooms();
    rooms
        .send_text(&owner.device, room_id, channel_id, "before", 5_000)
        .unwrap();
    let doomed = rooms
        .send_text(&owner.device, room_id, channel_id, "doomed", 5_100)
        .unwrap()
        .operation_id;
    rooms
        .delete_message(&owner.device, room_id, channel_id, doomed, 5_200)
        .unwrap();
    let owner_lane = lane_scope(&owner, room_id, channel_id, owner.account_id());
    import_scope(&owner, &observer, room_id, owner_lane);
    assert!(
        !message_texts(&observer, room_id, channel_id).contains(&"doomed".to_owned()),
        "deleted"
    );
    assert!(message_texts(&observer, room_id, channel_id).contains(&"before".to_owned()));

    // The moderator's device signs another operation at the position of
    // its message before the deletion: its lane is forked below it.
    let mut chain = authoring::fetch_scope_operations(owner.app.store(), owner_lane).unwrap();
    chain.sort_by_key(|operation| operation.unsigned.id_body.author_seq);
    let before = chain
        .iter()
        .find(|operation| {
            operation.unsigned.id_body.operation_kind == RoomOperationKind::MESSAGE
                && operation.unsigned.id_body.created_at_ms == 5_000
        })
        .expect("the message before the deletion");
    let fork = resigned(&owner, before, 7);
    let fork_id = fork.unsigned.operation_id;
    observer
        .app
        .scoped_rooms()
        .import_operations(
            room_id,
            vec![fork],
            object_of(&owner, before).into_iter().collect(),
        )
        .unwrap();
    assert!(holds(
        &observer,
        derive_room_scope_id(&owner_lane).unwrap(),
        fork_id
    ));
    assert!(
        !message_texts(&observer, room_id, channel_id).contains(&"doomed".to_owned()),
        "a fork below the deletion must not bring the message back"
    );
}

/// M9: the seed found by halving the chain's positions is, for every window
/// start, the highest anchor made at or before it -- what a walk over every
/// anchor found -- and never one made after it.
#[tokio::test(start_paused = true)]
async fn the_halving_seed_search_matches_the_highest_anchor_within_the_window() {
    let owner = TestAccount::create("m9-seed-owner").await;
    let member = TestAccount::create("m9-seed-member").await;
    let days: Vec<(u64, String)> = (1..=9).map(|day| (day, format!("day {day}"))).collect();
    let day_texts: Vec<(u64, &str)> = days
        .iter()
        .map(|(day, text)| (*day, text.as_str()))
        .collect();
    let (room_id, channel_id) =
        space_written_over_days_after(&owner, &[&member], &[(1100, 5)], &day_texts);
    member
        .app
        .scoped_rooms()
        .set_device_history_window(
            room_id,
            hub_store::RoomScopedHistoryChoice::Last7Days,
            10 * DAY_MS,
        )
        .unwrap();
    let mut reader = sync::HistoryReadProbe::new(&member.app, room_id, owner.account_id());
    let (template, _) = requested_page(&owner, &member, room_id, channel_id, &mut reader);
    for since_ms in (2..=9).flat_map(|day| [day * DAY_MS, day * DAY_MS + DAY_MS / 2]) {
        let (_, seed) = owner_chain_and_seed(&owner, room_id, channel_id, since_ms);
        let mut pull = template.clone();
        pull.since_ms = since_ms;
        pull.before = None;
        pull.ext.order = Some(2);
        pull.ext.within = None;
        let page = served_page(&owner, &member, room_id, pull);
        let floor = page
            .floors
            .as_slice()
            .iter()
            .find(|floor| {
                page.operations.as_slice().iter().any(|operation| {
                    operation.unsigned.operation_id == floor.operation_id
                        && operation.unsigned.id_body.author_account_id == owner.account_id()
                })
            })
            .expect("the owner's chain is seeded");
        assert_eq!(
            floor.operation_id, seed.unsigned.operation_id,
            "the seed for a window from {since_ms}"
        );
        assert!(seed.unsigned.id_body.created_at_ms <= since_ms);
    }
}

/// L9: a peer holding nothing of a channel answers a windowed joiner's pass
/// with an empty page and no continuation. The pass does not count as
/// complete: another peer's session, connecting later, gets a round and the
/// joiner ends holding the channel's chain.
#[tokio::test(start_paused = true)]
async fn a_pass_that_leaves_no_chain_held_is_asked_of_another_peer() {
    let owner = TestAccount::create("l9-empty-owner").await;
    let member = TestAccount::create("l9-empty-member").await;
    let empty = TestAccount::create("l9-empty-peer").await;
    let (room_id, channel_id) =
        space_written_over_days_after(&owner, &[&member, &empty], &[(1100, 10)], &OVER_DAYS);
    member
        .app
        .scoped_rooms()
        .set_device_history_window(
            room_id,
            hub_store::RoomScopedHistoryChoice::Last7Days,
            10 * DAY_MS,
        )
        .unwrap();
    let mut reader = sync::HistoryReadProbe::new(&member.app, room_id, empty.account_id());
    let (queue, mut requests) = sync::WriterQueue::new_for_test();
    reader
        .select(&member.app, room_id, channel_id, &queue)
        .unwrap();
    let pages = land_every_page(&empty, &member, room_id, &mut reader, &queue, &mut requests).await;
    assert_eq!(pages, 2, "the empty peer serves the walk and the tails");
    let lane = lane_scope(&owner, room_id, channel_id, owner.account_id());
    assert!(
        authoring::fetch_scope_operations(member.app.store(), lane)
            .unwrap()
            .is_empty(),
        "nothing held yet"
    );
    drop(reader);

    let mut reader = sync::HistoryReadProbe::new(&member.app, room_id, owner.account_id());
    let (queue, mut requests) = sync::WriterQueue::new_for_test();
    let pages = land_every_page(&owner, &member, room_id, &mut reader, &queue, &mut requests).await;
    assert!(pages >= 1, "the owner's round served {pages} pages");
    assert!(
        !authoring::fetch_scope_operations(member.app.store(), lane)
            .unwrap()
            .is_empty(),
        "the owner's chain is held"
    );
}

/// L3: a `WantOps` naming an id no governance record has, beside one it has,
/// answers the known one alone.
#[tokio::test]
async fn want_ops_with_an_unknown_id_answers_the_known_ones() {
    let owner = TestAccount::create("l3-want-owner").await;
    let member = TestAccount::create("l3-want-member").await;
    let (room_id, _channel_id) = join_space_with_members(&owner, &[&member], 1_000);
    let space = authoring::space_scope(room_id);
    let mut chain = authoring::fetch_scope_operations(owner.app.store(), space).unwrap();
    chain.sort_by_key(|operation| operation.unsigned.id_body.created_at_ms);
    let known = chain.last().unwrap().unsigned.operation_id;
    let unknown = RoomOperationId::from_bytes([0xD3; 32]);
    let (queue, mut frames) = sync::WriterQueue::new_for_test();
    sync::serve_want_ops_for_test(
        &owner.app,
        room_id,
        member.account_id(),
        &queue,
        &[],
        &[unknown, known],
    )
    .await
    .unwrap();
    let mut sent = Vec::new();
    while let Ok(frame) = frames.try_recv() {
        if let RoomScopedFrameKind::OpsPush { ops, .. } = queue.written_for_test(frame).kind {
            sent.extend(
                ops.as_slice()
                    .iter()
                    .map(|operation| operation.unsigned.operation_id),
            );
        }
    }
    assert!(sent.contains(&known), "{sent:?}");
    assert!(!sent.contains(&unknown));
}

#[tokio::test(start_paused = true)]
async fn filling_below_a_floor_counts_no_unread_message_or_mention() {
    let owner = TestAccount::create("lower-unread-owner").await;
    let member = TestAccount::create("lower-unread-member").await;
    let (room_id, channel_id, chain, _) =
        seven_day_holder_above_a_long_gap(&owner, &member, &[]).await;
    let rooms = member.app.scoped_rooms();
    let newest = rooms
        .messages(
            &member.device,
            room_id,
            channel_id,
            ScopedMessagePageRequest {
                before: None,
                limit: 1,
            },
        )
        .unwrap()
        .messages[0]
        .create_operation_id;
    rooms
        .mark_channel_read(room_id, channel_id, newest)
        .unwrap();
    assert_eq!(unread_count(&member, room_id, channel_id), 0);
    mirror_space(
        &owner,
        &member,
        &[],
        room_id,
        channel_id,
        9 * DAY_MS + DAY_MS * 5 / 6,
    );
    let mut reader = sync::HistoryReadProbe::new(&member.app, room_id, owner.account_id());
    let (queue, mut requests) = sync::WriterQueue::new_for_test();
    reader
        .select(&member.app, room_id, channel_id, &queue)
        .unwrap();
    land_every_page(&owner, &member, room_id, &mut reader, &queue, &mut requests).await;
    holds_whole_chain(&member, &chain);
    for _ in 0..64 {
        rooms.run_decrypt_chunk(&member.device, room_id).unwrap();
    }
    assert_eq!(unread_count(&member, room_id, channel_id), 0);
    let history = governance::state(&member.app, room_id)
        .unwrap()
        .channel_history(member.account_id(), channel_id)
        .unwrap();
    assert_eq!(
        rooms
            .unread_mentions(room_id, channel_id, member.account_id(), history)
            .unwrap()
            .0,
        0
    );
}

/// The operations of every `OpsPush` the writer took so far.
fn pushed(
    frames: &mut tokio::sync::mpsc::UnboundedReceiver<sync::QueuedFrame>,
) -> BTreeSet<RoomOperationId> {
    let mut sent = BTreeSet::new();
    while let Ok(queued) = frames.try_recv() {
        if let RoomScopedFrameKind::OpsPush { ops, .. } = queued.frame.kind {
            sent.extend(
                ops.as_slice()
                    .iter()
                    .map(|operation| operation.unsigned.operation_id),
            );
        }
    }
    sent
}

/// R6-I-04: a `WantOps` answer's walk of a governance scope keeps what it
/// reached only while the answer is owed. The writer refusing the answer, its
/// walk stays and the next answer sends the same page; the writer taking the
/// last page, the walk goes, and a later ask walks afresh.
#[tokio::test]
async fn a_want_walk_goes_with_its_last_taken_page_and_stays_while_refused() {
    let owner = TestAccount::create("r6-i-04-walk-owner").await;
    let member = TestAccount::create("r6-i-04-walk-member").await;
    let (room_id, _) = join_space_with_members(&owner, &[&member], 1_000);
    let space = authoring::space_scope(room_id);
    let asked: Vec<RoomOperationId> = authoring::fetch_scope_operations(owner.app.store(), space)
        .expect("read the Space's governance")
        .iter()
        .map(|operation| operation.unsigned.operation_id)
        .collect();
    assert!(asked.len() > 1);
    let expected: BTreeSet<RoomOperationId> = asked.iter().copied().collect();
    let topic = hub_core::room_scoped_session::derive_room_scoped_gossip_topic(&space)
        .expect("derive the Space's topic")
        .expect("the Space's governance has a topic");
    let (queue, mut frames) = sync::WriterQueue::new_for_test();
    let mut session = sync::WantSessionForTest::default();
    let peer = member.account_id();

    queue.withhold_topics(&[topic]);
    session
        .serve(&owner.app, room_id, peer, &queue, &asked)
        .await
        .expect("answer while refused");
    assert!(pushed(&mut frames).is_empty(), "the writer took nothing");
    assert_eq!(session.walks(), 1, "a refused page keeps its walk");

    queue.release_topics(&[topic]);
    session
        .serve(&owner.app, room_id, peer, &queue, &asked)
        .await
        .expect("answer again");
    assert_eq!(pushed(&mut frames), expected, "the refused page goes again");
    assert_eq!(session.walks(), 0, "the walk goes with its last taken page");

    session
        .serve(&owner.app, room_id, peer, &queue, &asked)
        .await
        .expect("answer a third ask");
    assert_eq!(
        pushed(&mut frames),
        expected,
        "asked again, nothing was kept, and it walks afresh"
    );
    assert_eq!(session.walks(), 0);
}

/// The next history pull `reader` asks for, waiting out its byte debt and
/// index work; panics when it asks for none.
async fn next_history_pull(
    reader: &mut sync::HistoryReadProbe,
    member: &TestAccount,
    room_id: RoomId,
    queue: &sync::WriterQueue,
    requests: &mut tokio::sync::mpsc::UnboundedReceiver<sync::QueuedFrame>,
) -> hub_core::room_scoped_session::RoomScopedHistoryPull {
    for _ in 0..64 {
        while let Ok(frame) = requests.try_recv() {
            if let RoomScopedFrameKind::HistoryPull(pull) = queue.written_for_test(frame).kind {
                return pull;
            }
        }
        let due = reader
            .due(&member.app, room_id)
            .unwrap_or(tokio::time::Instant::now());
        let wait = due.saturating_duration_since(tokio::time::Instant::now());
        tokio::time::advance(wait.max(Duration::from_millis(1))).await;
        reader.drive(&member.app, room_id, queue).unwrap();
    }
    panic!("no history pull was asked for");
}

/// A Space whose owner writes `per_day` messages on each of `days` days, with
/// daily anchors and A1's, and whose `members` join on the last day with the
/// Space's governance and the channel's scope: the fixture T1, T2 and T4 use.
fn history_over_days(
    owner: &TestAccount,
    members: &[&TestAccount],
    days: u64,
    per_day: u64,
) -> (RoomId, RoomChannelId) {
    let room_id = owner
        .app
        .scoped_rooms()
        .create_space(&owner.device, "History", 1_000)
        .expect("create space")
        .room_id;
    let mut everyone: Vec<&TestAccount> = vec![owner];
    everyone.extend(members.iter().copied());
    register_all(&everyone, room_id);
    let channel_id = owner
        .app
        .scoped_rooms()
        .create_channel(&owner.device, room_id, "general", 1_010)
        .expect("create channel");
    owner
        .app
        .scoped_rooms()
        .ensure_writer_lane(&owner.device, room_id, channel_id, 1_020)
        .expect("open the owner's writer lane");
    for day in 0..days {
        for index in 0..per_day {
            owner
                .app
                .scoped_rooms()
                .send_text(
                    &owner.device,
                    room_id,
                    channel_id,
                    &format!("day {day} message {index}"),
                    day * DAY_MS + 1_000 + index,
                )
                .expect("the owner writes");
        }
    }
    let joined_ms = days * DAY_MS + 2_000;
    for (index, member) in members.iter().enumerate() {
        let at = joined_ms + index as u64 * 100;
        let accept = invite_and_join(owner, member, room_id, at);
        owner
            .app
            .scoped_rooms()
            .grant_channel_access(
                &owner.device,
                room_id,
                channel_id,
                RoomChannelAccessGrantee::Member {
                    account_id: member.account_id(),
                    membership_operation_id: accept,
                },
                RoomChannelAccessMode::READ_WRITE,
                at + 40,
            )
            .expect("grant the channel");
        import_scope(owner, member, room_id, authoring::space_scope(room_id));
        import_scope(
            owner,
            member,
            room_id,
            authoring::channel_scope(room_id, channel_id),
        );
    }
    (room_id, channel_id)
}

/// The canonical bytes of one history page as it travels.
fn history_page_bytes(page: &hub_core::room_scoped_session::RoomScopedHistoryPage) -> usize {
    hub_core::codec::encode_canonical_body(&hub_core::room_scoped_session::RoomScopedFrame {
        version: WireVersion::new(),
        kind: RoomScopedFrameKind::HistoryPage(page.clone()),
    })
    .expect("encode a history page")
    .len()
}

/// T1 (S4): after a 60-day history, a joiner choosing the last 7 days sees the
/// newest message of the open channel within its first two pages -- the
/// issuer seal target and the first newest-first walk page -- under 256 KiB,
/// while the other 59 days are still missing. The time to first message is
/// measured in pages, bytes and the pass's own page count.
#[tokio::test(start_paused = true)]
async fn joiner_shows_the_newest_message_after_two_pages() {
    let owner = TestAccount::create("t1-owner").await;
    let member = TestAccount::create("t1-member").await;
    let (room_id, channel_id) = history_over_days(&owner, &[&member], 60, 30);
    member
        .app
        .scoped_rooms()
        .set_device_history_window(
            room_id,
            hub_store::RoomScopedHistoryChoice::Last7Days,
            60 * DAY_MS,
        )
        .unwrap();
    let book = member.app.scoped_room_runtime.history_backfill();
    book.show(room_id, Some(channel_id)).unwrap();
    book.join_ran(
        &member.app,
        room_id,
        owner.account_id(),
        owner.device.device_id(),
        owner.device.generation(),
        tokio::time::Instant::now(),
    );
    let (queue, mut requests) = sync::WriterQueue::new_for_test();
    let mut reader = sync::HistoryReadProbe::new(&member.app, room_id, owner.account_id());
    reader
        .select(&member.app, room_id, channel_id, &queue)
        .unwrap();
    let start = tokio::time::Instant::now();
    let mut pages = 0u32;
    let mut bytes = 0usize;
    let mut shown = has_message_text(&member, room_id, channel_id, "day 59 message 29");
    while !shown && pages < 2 {
        let Some(request) = requests.try_recv().ok() else {
            break;
        };
        let RoomScopedFrameKind::HistoryPull(pull) = queue.written_for_test(request).kind else {
            panic!("a bound request");
        };
        let page = served_page(&owner, &member, room_id, pull);
        bytes += history_page_bytes(&page);
        assert!(reader.receive(&member.app, room_id, &queue, page).unwrap());
        pages += 1;
        shown = has_message_text(&member, room_id, channel_id, "day 59 message 29");
        if !shown {
            tokio::time::advance(Duration::from_secs(1)).await;
            reader.drive(&member.app, room_id, &queue).unwrap();
        }
    }
    println!(
        "AFTER T1 pages={pages} bytes={bytes} test_ms={}",
        start.elapsed().as_millis()
    );
    assert!(shown, "the newest message shows within two pages");
    assert!(pages <= 2, "it took {pages} pages");
    assert!(bytes < 256 * 1024, "it took {bytes} bytes");
    assert!(
        !has_message_text(&member, room_id, channel_id, "day 0 message 0"),
        "59 days are still missing"
    );
}

/// S8: everything chosen at a join runs the newest-first pass from the
/// epoch, so the newest message of a 60-day channel shows within two pages
/// while ordinary sync would serve the whole channel oldest first; the pass
/// still ends with the channel reading as on its full-history device.
#[tokio::test(start_paused = true)]
async fn an_all_join_shows_the_newest_message_first_and_ends_with_the_full_history() {
    let owner = TestAccount::create("s8-owner").await;
    let member = TestAccount::create("s8-member").await;
    let (room_id, channel_id) = history_over_days(&owner, &[&member], 60, 30);
    member
        .app
        .scoped_rooms()
        .set_device_history_window(
            room_id,
            hub_store::RoomScopedHistoryChoice::AllNewestFirst,
            60 * DAY_MS,
        )
        .unwrap();
    assert!(
        member
            .app
            .store()
            .room_scoped_history_window(room_id)
            .unwrap()
            .windowed(),
        "the join's everything counts as windowed"
    );
    let book = member.app.scoped_room_runtime.history_backfill();
    book.show(room_id, Some(channel_id)).unwrap();
    book.join_ran(
        &member.app,
        room_id,
        owner.account_id(),
        owner.device.device_id(),
        owner.device.generation(),
        tokio::time::Instant::now(),
    );
    let (queue, mut requests) = sync::WriterQueue::new_for_test();
    let mut reader = sync::HistoryReadProbe::new(&member.app, room_id, owner.account_id());
    reader
        .select(&member.app, room_id, channel_id, &queue)
        .unwrap();
    let mut pages = 0u32;
    let mut first_shown = None;
    let mut first_bytes = 0usize;
    for _ in 0..400 {
        let Ok(request) = requests.try_recv() else {
            break;
        };
        let RoomScopedFrameKind::HistoryPull(pull) = queue.written_for_test(request).kind else {
            panic!("a bound request");
        };
        let page = served_page(&owner, &member, room_id, pull);
        let bytes = history_page_bytes(&page);
        assert!(reader.receive(&member.app, room_id, &queue, page).unwrap());
        pages += 1;
        if first_shown.is_none()
            && has_message_text(&member, room_id, channel_id, "day 59 message 29")
        {
            first_shown = Some(pages);
            first_bytes = bytes;
        }
        let done = member
            .app
            .store()
            .room_scoped_backfill_cursor(room_id, channel_id)
            .unwrap()
            .is_some_and(|cursor| cursor.done);
        if done {
            break;
        }
        tokio::time::advance(Duration::from_secs(1)).await;
        reader.drive(&member.app, room_id, &queue).unwrap();
    }
    let first_shown = first_shown.expect("the newest message shows");
    println!("AFTER S8 first_page={first_shown} first_bytes={first_bytes} pages={pages}");
    assert!(
        first_shown <= 2,
        "the newest message took {first_shown} pages"
    );
    let held = all_message_texts(&member, room_id, channel_id);
    assert!(
        held.iter().any(|text| text == "day 0 message 0"),
        "the pass ends with the oldest message"
    );
    assert_eq!(
        held,
        all_message_texts(&owner, room_id, channel_id),
        "the channel reads as on its full-history device"
    );
}

/// T2 (S4): the walk arrives newest first: each page's lowest seed time is
/// strictly below the one before, and after each page every message of the
/// channel anchored after that cursor is held.
#[tokio::test(start_paused = true)]
async fn history_pages_arrive_newest_first() {
    let owner = TestAccount::create("t2-owner").await;
    let member = TestAccount::create("t2-member").await;
    let (room_id, channel_id) = history_over_days(&owner, &[&member], 20, 30);
    member
        .app
        .scoped_rooms()
        .set_device_history_window(
            room_id,
            hub_store::RoomScopedHistoryChoice::Last7Days,
            20 * DAY_MS,
        )
        .unwrap();
    let lane =
        derive_room_scope_id(&lane_scope(&owner, room_id, channel_id, owner.account_id())).unwrap();
    let chain = authoring::fetch_scope_operations(
        owner.app.store(),
        lane_scope(&owner, room_id, channel_id, owner.account_id()),
    )
    .unwrap();
    let start = tokio::time::Instant::now();
    let pages = drive_windowed_pass(&owner, &member, room_id, channel_id).await;
    let walk_bytes: usize = pages
        .iter()
        .filter(|driven| driven.pull.ext.order == Some(1))
        .map(|driven| history_page_bytes(&driven.page))
        .sum();
    let mut previous: Option<u64> = None;
    let mut walked = 0;
    for driven in pages
        .iter()
        .filter(|driven| driven.pull.ext.order == Some(1))
    {
        let mut lowest = None;
        for floor in driven.page.floors.as_slice() {
            let operation = driven
                .page
                .operations
                .as_slice()
                .iter()
                .find(|operation| operation.unsigned.operation_id == floor.operation_id)
                .expect("a seed is in its page");
            let created = operation.unsigned.id_body.created_at_ms;
            lowest = Some(lowest.map_or(created, |low: u64| low.min(created)));
        }
        let Some(lowest) = lowest else {
            continue;
        };
        if let Some(previous) = previous {
            assert!(
                lowest < previous,
                "page seeds fall: {lowest} after {previous}"
            );
        }
        previous = Some(lowest);
        walked += 1;
        for operation in &chain {
            if operation.unsigned.id_body.created_at_ms > lowest {
                assert!(
                    holds(&member, lane, operation.unsigned.operation_id),
                    "position {} anchored after the cursor is held",
                    operation.unsigned.id_body.author_seq
                );
            }
        }
    }
    println!(
        "AFTER T2 walk_pages={walked} walk_bytes={walk_bytes} all_pages={} test_ms={}",
        pages.len(),
        start.elapsed().as_millis()
    );
    assert!(walked >= 2, "the walk went {walked} pages");
}

/// M7: a seal target refused because its author already has one is not
/// marked as attempted; once that target is gone the next selection queues
/// it, so a multi-channel join does not lose G7 for the second channel.
#[tokio::test(start_paused = true)]
async fn a_refused_seal_target_is_retried_by_the_next_selection() {
    let owner = TestAccount::create("m7-seal-owner").await;
    let member = TestAccount::create("m7-seal-member").await;
    let rooms = owner.app.scoped_rooms();
    let room_id = rooms
        .create_space(&owner.device, "Space", 1_000)
        .expect("create space")
        .room_id;
    register_all(&[&owner, &member], room_id);
    let first = rooms
        .create_channel(&owner.device, room_id, "first", 1_010)
        .expect("create the first channel");
    let second = rooms
        .create_channel(&owner.device, room_id, "second", 1_020)
        .expect("create the second channel");
    for channel in [first, second] {
        rooms
            .ensure_writer_lane(&owner.device, room_id, channel, 1_030)
            .expect("open the owner's writer lane");
    }
    let membership = invite_and_join(&owner, &member, room_id, 1_100);
    for (index, channel) in [first, second].into_iter().enumerate() {
        rooms
            .grant_channel_access(
                &owner.device,
                room_id,
                channel,
                RoomChannelAccessGrantee::Member {
                    account_id: member.account_id(),
                    membership_operation_id: membership,
                },
                RoomChannelAccessMode::READ_WRITE,
                1_140 + index as u64 * 10,
            )
            .expect("grant the member the channel");
        import_scope(
            &owner,
            &member,
            room_id,
            authoring::channel_scope(room_id, channel),
        );
    }
    member
        .app
        .scoped_rooms()
        .set_device_history_window(
            room_id,
            hub_store::RoomScopedHistoryChoice::Last7Days,
            1_500,
        )
        .unwrap();
    let book = member.app.scoped_room_runtime.history_backfill();
    book.show(room_id, Some(first)).unwrap();
    book.join_ran(
        &member.app,
        room_id,
        owner.account_id(),
        owner.device.device_id(),
        owner.device.generation(),
        tokio::time::Instant::now(),
    );
    assert!(
        book.target_channels_for_test(room_id).contains(&first),
        "the first channel's seal target is queued"
    );
    book.lane_source(&member.app, room_id, channel_topic(room_id, second))
        .unwrap();
    assert!(
        !book.target_channels_for_test(room_id).contains(&second),
        "the second target is refused while the owner already has one"
    );
    book.drop_queued_targets_for_test(room_id);
    book.show(room_id, Some(second)).unwrap();
    book.join_ran(
        &member.app,
        room_id,
        owner.account_id(),
        owner.device.device_id(),
        owner.device.generation(),
        tokio::time::Instant::now(),
    );
    assert!(
        book.target_channels_for_test(room_id).contains(&second),
        "a later join hint retries the refused channel"
    );
}

/// M4: whether a session's peer reads a channel belongs to that session,
/// not to the queued hole repair. A windowed joiner of a private channel few
/// members read keeps its hole job while non-reader sessions are asked, and
/// a reader's session then sends it.
#[tokio::test(start_paused = true)]
async fn a_hole_repair_waits_out_sessions_that_cannot_read_its_channel() {
    let owner = TestAccount::create("m4-hole-owner").await;
    let member = TestAccount::create("m4-hole-member").await;
    let outsider = TestAccount::create("m4-hole-outsider").await;
    let rooms = owner.app.scoped_rooms();
    let room_id = rooms
        .create_space(&owner.device, "Space", 1_000)
        .expect("create space")
        .room_id;
    register_all(&[&owner, &member, &outsider], room_id);
    let acceptance = invite_and_join(&owner, &member, room_id, 1_100);
    invite_and_join(&owner, &outsider, room_id, 1_200);
    let secret = rooms
        .create_channel_with_access(&owner.device, room_id, "staff", &[], 1_500)
        .expect("create a private channel");
    rooms
        .ensure_writer_lane(&owner.device, room_id, secret, 1_510)
        .expect("open the owner's lane");
    rooms
        .grant_channel_access(
            &owner.device,
            room_id,
            secret,
            RoomChannelAccessGrantee::Member {
                account_id: member.account_id(),
                membership_operation_id: acceptance,
            },
            RoomChannelAccessMode::READ_WRITE,
            1_600,
        )
        .expect("grant the member the channel");
    import_scope(&owner, &member, room_id, authoring::space_scope(room_id));
    import_scope(
        &owner,
        &member,
        room_id,
        authoring::channel_scope(room_id, secret),
    );
    member
        .app
        .scoped_rooms()
        .set_device_history_window(
            room_id,
            hub_store::RoomScopedHistoryChoice::Last7Days,
            1_700,
        )
        .unwrap();
    let book = member.app.scoped_room_runtime.history_backfill();
    let lane = derive_room_scope_id(&lane_scope(&member, room_id, secret, owner.account_id()))
        .expect("the owner's lane id");
    let now = tokio::time::Instant::now();
    book.queue_hole_for_test(
        room_id,
        secret,
        index::HistoryChainRef {
            lane_scope: lane,
            device_id: owner.device.device_id(),
            device_generation: owner.device.generation(),
        },
        owner.account_id(),
        now,
    )
    .expect("queue the hole repair");
    let outsider_session = book.register(room_id, outsider.account_id(), now);
    let owner_session = book.register(room_id, owner.account_id(), now);

    let (outsider_queue, mut outsider_frames) = sync::WriterQueue::new_for_test();
    for _ in 0..3 {
        assert!(
            !book
                .request(&member.app, room_id, outsider_session, &outsider_queue, now)
                .expect("ask the outsider's session"),
            "a peer that cannot read the channel is not asked"
        );
    }
    assert!(
        outsider_frames.try_recv().is_err(),
        "nothing went to the outsider"
    );
    assert_eq!(
        book.hole_channels_for_test(room_id),
        vec![secret],
        "the hole repair outlives the non-reader's sessions"
    );

    let (owner_queue, mut owner_frames) = sync::WriterQueue::new_for_test();
    assert!(
        book.request(&member.app, room_id, owner_session, &owner_queue, now)
            .expect("ask the owner's session"),
        "a reader's session sends the hole repair"
    );
    match owner_frames
        .try_recv()
        .expect("a frame to the owner")
        .frame
        .kind
    {
        RoomScopedFrameKind::HistoryPull(pull) => {
            assert_eq!(pull.topic, channel_topic(room_id, secret));
            assert!(pull.ext.chain.is_some(), "the pull names the hole's chain");
        }
        other => panic!("a history pull, got {other:?}"),
    }
    assert!(book.hole_channels_for_test(room_id).is_empty());
}

/// T3 (S5): a joiner asks for the issuer's own chain first, so the key seal
/// lands before the issuer's chain backfills, and the open channel decrypts
/// at once.
#[tokio::test(start_paused = true)]
async fn joiner_opens_the_channel_key_before_the_issuers_chain_backfills() {
    let owner = TestAccount::create("t3-owner").await;
    let member = TestAccount::create("t3-member").await;
    let (room_id, channel_id) = join_space_with_members(&owner, &[&member], 1_000);
    import_scope(
        &owner,
        &member,
        room_id,
        authoring::channel_scope(room_id, channel_id),
    );
    for index in 0..3 {
        owner
            .app
            .scoped_rooms()
            .send_text(
                &owner.device,
                room_id,
                channel_id,
                &format!("sealed {index}"),
                3_000 + index,
            )
            .unwrap();
    }
    let lane_body = lane_scope(&owner, room_id, channel_id, owner.account_id());
    let lane = derive_room_scope_id(&lane_body).unwrap();
    let book = member.app.scoped_room_runtime.history_backfill();
    book.show(room_id, Some(channel_id)).unwrap();
    book.join_ran(
        &member.app,
        room_id,
        owner.account_id(),
        owner.device.device_id(),
        owner.device.generation(),
        tokio::time::Instant::now(),
    );
    let (queue, mut requests) = sync::WriterQueue::new_for_test();
    let mut reader = sync::HistoryReadProbe::new(&member.app, room_id, owner.account_id());
    reader
        .select(&member.app, room_id, channel_id, &queue)
        .unwrap();
    let pull = next_history_pull(&mut reader, &member, room_id, &queue, &mut requests).await;
    assert_eq!(
        pull.ext.chain,
        Some((lane, owner.device.device_id(), owner.device.generation())),
        "the first request is the issuer's own chain"
    );
    let page = served_page(&owner, &member, room_id, pull);
    assert!(
        page.operations.as_slice().iter().any(|operation| {
            derive_room_scope_id(&operation.unsigned.id_body.scope).ok() == Some(lane)
        }),
        "the seal travels with the issuer's segment"
    );
    let last = page
        .operations
        .as_slice()
        .last()
        .unwrap()
        .unsigned
        .operation_id;
    let bytes = history_page_bytes(&page);
    assert!(reader.receive(&member.app, room_id, &queue, page).unwrap());
    println!("AFTER T3 pages=1 bytes={bytes}");
    assert!(holds(&member, lane, last));
    assert_eq!(
        message_texts(&member, room_id, channel_id),
        vec![
            "sealed 2".to_owned(),
            "sealed 1".to_owned(),
            "sealed 0".to_owned()
        ]
    );
}

/// T4 (S5): a live message of a cold author arrives after one targeted chain
/// page: the target serves that chain's tail segment, floor and tip, and the
/// message links.
#[tokio::test(start_paused = true)]
async fn a_live_message_of_a_cold_author_shows_after_one_targeted_page() {
    let owner = TestAccount::create("t4-owner").await;
    let member = TestAccount::create("t4-member").await;
    let (room_id, channel_id) = join_space_with_members(&owner, &[&member], 1_000);
    import_scope(
        &owner,
        &member,
        room_id,
        authoring::channel_scope(room_id, channel_id),
    );
    let lane_body = lane_scope(&owner, room_id, channel_id, owner.account_id());
    let lane = derive_room_scope_id(&lane_body).unwrap();
    for index in 0..3 {
        owner
            .app
            .scoped_rooms()
            .send_text(
                &owner.device,
                room_id,
                channel_id,
                &format!("cold {index}"),
                3_000 + index,
            )
            .unwrap();
    }
    let book = member.app.scoped_room_runtime.history_backfill();
    assert!(
        book.target_chain(
            room_id,
            channel_id,
            lane,
            owner.device.device_id(),
            owner.device.generation(),
            owner.account_id(),
            tokio::time::Instant::now(),
        )
        .unwrap(),
        "a target is queued"
    );
    let (queue, mut requests) = sync::WriterQueue::new_for_test();
    let mut reader = sync::HistoryReadProbe::new(&member.app, room_id, owner.account_id());
    reader
        .select(&member.app, room_id, channel_id, &queue)
        .unwrap();
    let pull = next_history_pull(&mut reader, &member, room_id, &queue, &mut requests).await;
    assert_eq!(
        pull.ext.chain,
        Some((lane, owner.device.device_id(), owner.device.generation()))
    );
    let page = served_page(&owner, &member, room_id, pull);
    let bytes = history_page_bytes(&page);
    assert!(reader.receive(&member.app, room_id, &queue, page).unwrap());
    assert!(holds(&member, lane, lane_tip(&owner, lane).unwrap().1));
    println!("AFTER T4 pages=1 bytes={bytes}");
    assert_eq!(
        message_texts(&member, room_id, channel_id),
        vec![
            "cold 2".to_owned(),
            "cold 1".to_owned(),
            "cold 0".to_owned()
        ]
    );
}

/// T7 (W2): a segment longer than a page goes on inside itself. The first
/// walk page that reaches it is partial and carries `within` unasked, which
/// the receiver accepts; after a session change the durable cursor still
/// names the position inside the segment, and the next page goes on from it
/// until the segment and the pass end.
#[tokio::test(start_paused = true)]
async fn a_segment_longer_than_a_page_goes_on_within_it() {
    let owner = TestAccount::create("t7-owner").await;
    let member = TestAccount::create("t7-member").await;
    let (room_id, channel_id) =
        space_written_over_days_with(&owner, &[&member], &[(1100, LONG_GAP)], &OVER_DAYS, true);
    let lane = lane_scope(&owner, room_id, channel_id, owner.account_id());
    let mut chain = authoring::fetch_scope_operations(owner.app.store(), lane).unwrap();
    chain.sort_by_key(|operation| operation.unsigned.id_body.author_seq);
    let (queue, mut requests) = sync::WriterQueue::new_for_test();
    let mut reader = sync::HistoryReadProbe::new(&member.app, room_id, owner.account_id());
    reader
        .select(&member.app, room_id, channel_id, &queue)
        .unwrap();
    let mut split = None;
    for _ in 0..32 {
        let (pull, page) = next_page(&owner, &member, room_id, &mut reader, &queue, &mut requests)
            .await
            .expect("a page before the long segment ends");
        if pull.ext.within.is_none() && page.ext.within.is_some() {
            assert_eq!(
                page.operations.len(),
                hub_core::limits::ROOM_SCOPED_SESSION_OPS_PUSH_OPERATIONS,
                "a whole page of the segment"
            );
            assert_eq!(
                page.next,
                page.floors.as_slice().first().map(|floor| {
                    let seed = page
                        .operations
                        .as_slice()
                        .iter()
                        .find(|operation| operation.unsigned.operation_id == floor.operation_id)
                        .expect("the seed is in the page");
                    (seed.unsigned.id_body.created_at_ms, floor.operation_id)
                }),
                "the partial page names its run's seed below"
            );
            split = page.ext.within;
            assert!(reader.receive(&member.app, room_id, &queue, page).unwrap());
            break;
        }
        assert!(reader.receive(&member.app, room_id, &queue, page).unwrap());
    }
    let split = split.expect("the long segment was served partially");
    drop(reader);
    member
        .app
        .scoped_room_runtime
        .history_backfill()
        .cancel(room_id);
    let mut reader = sync::HistoryReadProbe::new(&member.app, room_id, owner.account_id());
    let (queue, mut requests) = sync::WriterQueue::new_for_test();
    reader
        .select(&member.app, room_id, channel_id, &queue)
        .unwrap();
    let (pull, page) = next_page(&owner, &member, room_id, &mut reader, &queue, &mut requests)
        .await
        .expect("the pass resumes inside the segment");
    assert_eq!(
        pull.ext.within,
        Some(split),
        "the durable cursor still names the position inside the segment"
    );
    assert_eq!(
        page.operations
            .as_slice()
            .first()
            .unwrap()
            .unsigned
            .id_body
            .author_seq,
        split.0 + 1,
        "the next page goes on from the position after within"
    );
    assert!(reader.receive(&member.app, room_id, &queue, page).unwrap());
    land_every_page(&owner, &member, room_id, &mut reader, &queue, &mut requests).await;
    holds_whole_chain(&member, &chain);
}

/// Item 1: a seven-day member's chain pulls stop at the window. The tail and
/// the one segment crossing the window's start are served; a segment below
/// the window, asked by `before` or `within`, is empty, so the member cannot
/// walk a chain to its start.
#[tokio::test(start_paused = true)]
async fn chain_and_within_pulls_below_the_window_serve_nothing_older() {
    let owner = TestAccount::create("t-window-pull-owner").await;
    let member = TestAccount::create("t-window-pull-member").await;
    let (room_id, channel_id) = space_written_over_days(&owner, &[&member]);
    let chain = seven_day_holder(&owner, &member, room_id, channel_id).await;
    let floor = lane_floor(&member, &chain).expect("held from the window's seed");
    let lane = derive_room_scope_id(&chain[0].unsigned.id_body.scope).unwrap();
    let since = 3 * DAY_MS;
    let pull = |before, within| RoomScopedHistoryPull {
        topic: channel_topic(room_id, channel_id),
        since_ms: since,
        before,
        max_ops: hub_core::limits::ROOM_SCOPED_SESSION_OPS_PUSH_OPERATIONS as u16,
        ext: RoomScopedHistoryExt {
            request_nonce: Some([1; 16]),
            order: Some(1),
            within,
            chain: Some((lane, owner.device.device_id(), owner.device.generation())),
            ..Default::default()
        },
    };
    let tail = served_page(&owner, &member, room_id, pull(None, None));
    assert!(
        !tail.operations.is_empty(),
        "the tail segment is always served"
    );
    let below = served_page(
        &owner,
        &member,
        room_id,
        pull(Some((floor.seq, floor.operation_id)), None),
    );
    assert!(
        below.operations.is_empty() && below.next.is_none(),
        "the segment below the window is not served"
    );
    let below_position = (
        chain[0].unsigned.id_body.author_seq,
        chain[0].unsigned.operation_id,
    );
    let within = served_page(
        &owner,
        &member,
        room_id,
        pull(Some((floor.seq, floor.operation_id)), Some(below_position)),
    );
    assert!(
        within.operations.is_empty() && within.next.is_none(),
        "a within below the window is not served"
    );
    let crossing = chain
        .iter()
        .find(|operation| {
            index::carries_anchor(operation)
                && operation.unsigned.id_body.created_at_ms > since
                && operation.unsigned.id_body.created_at_ms < 6 * DAY_MS
        })
        .expect("an anchor inside the window");
    let crossing_page = served_page(
        &owner,
        &member,
        room_id,
        pull(
            Some((
                crossing.unsigned.id_body.author_seq,
                crossing.unsigned.operation_id,
            )),
            None,
        ),
    );
    assert!(
        !crossing_page.operations.is_empty(),
        "the segment crossing the window's start is served"
    );
}

/// T8 (S4): anchors dated out of order -- a future one and then a backdated
/// one -- make the pass end with a floor left; the hole repair fills below
/// it, the chain ends whole, and nothing loops.
#[tokio::test(start_paused = true)]
async fn anchors_dated_out_of_order_leave_a_hole_the_chain_pull_fills() {
    let owner = TestAccount::create("t8-owner").await;
    let partial = TestAccount::create("t8-partial").await;
    let member = TestAccount::create("t8-member").await;
    let (room_id, channel_id) = space_written_over_days_with(
        &owner,
        &[&partial, &member],
        &[(1100, LONG_GAP)],
        &OVER_DAYS,
        true,
    );
    // Out of order on purpose: a future anchor, then a backdated one.
    author_anchor_without_wait(&owner, room_id, channel_id, 20 * DAY_MS);
    author_anchor_without_wait(&owner, room_id, channel_id, 4 * DAY_MS);
    let chain = seven_day_holder(&owner, &partial, room_id, channel_id).await;

    // The partial peer's twenty-four-hour floor leaves the window's start
    // unheld: its pass ends, and the hole repair takes over.
    let pages = drive_windowed_pass(&partial, &member, room_id, channel_id).await;
    assert!(!pages.is_empty(), "the partial peer served its pass");
    assert!(
        lane_floor(&member, &chain).is_some(),
        "the partial peer's floor leaves a hole"
    );

    let mut reader = sync::HistoryReadProbe::new(&member.app, room_id, owner.account_id());
    let (queue, mut requests) = sync::WriterQueue::new_for_test();
    reader
        .select(&member.app, room_id, channel_id, &queue)
        .unwrap();
    let repaired =
        land_every_page(&owner, &member, room_id, &mut reader, &queue, &mut requests).await;
    assert!(repaired > 0, "the hole repair served the chain");
    holds_whole_chain(&member, &chain);
    assert!(
        member
            .app
            .store()
            .room_scoped_backfill_cursor(room_id, channel_id)
            .unwrap()
            .is_some_and(|cursor| cursor.done),
        "the pass ends"
    );
}

/// `member` chooses the 30 days that reach past the Space's start, holding
/// the Space's and `channel_id`'s governance and no writer chain.
fn windowed_newcomer(
    owner: &TestAccount,
    member: &TestAccount,
    room_id: RoomId,
    channel_id: RoomChannelId,
    now_ms: u64,
) {
    import_scope(owner, member, room_id, authoring::space_scope(room_id));
    import_scope(
        owner,
        member,
        room_id,
        authoring::channel_scope(room_id, channel_id),
    );
    member
        .app
        .scoped_rooms()
        .set_device_history_window(
            room_id,
            hub_store::RoomScopedHistoryChoice::Last30Days,
            now_ms,
        )
        .unwrap();
}

/// Hands `member` some of `owner`'s operations as live pushes would, the
/// start of their chain missing: each waits in the pending buffer.
fn buffer_without_chain_start(
    owner: &TestAccount,
    member: &TestAccount,
    room_id: RoomId,
    operations: &[SignedRoomScopedOperation],
) {
    let objects = operations
        .iter()
        .filter_map(|operation| object_of(owner, operation))
        .collect();
    let report = member
        .app
        .scoped_rooms()
        .import_operations(room_id, operations.to_vec(), objects)
        .unwrap();
    assert!(report.admitted.is_empty(), "nothing links yet: {report:?}");
    assert!(report.rejected.is_empty(), "nothing is refused: {report:?}");
    assert_eq!(report.pending.len(), operations.len());
}

/// A walk's page that ends at an anchor lands while the pending buffer holds
/// the operation right below it ([`page_lands_above_a_buffered_operation`]).
#[tokio::test(start_paused = true)]
async fn a_walk_page_lands_while_the_operation_right_below_its_seed_is_buffered() {
    page_lands_above_a_buffered_operation("walk", false).await;
}

/// The same for one chain's tail, pulled alone for a live message: a tail
/// always starts at the chain's last anchor.
#[tokio::test(start_paused = true)]
async fn a_targeted_page_lands_while_the_operation_right_below_its_seed_is_buffered() {
    page_lands_above_a_buffered_operation("target", true).await;
}

/// A page that seeds a chain at an anchor lands while the pending buffer
/// holds the operation right below that anchor: the chain is held from
/// exactly the seed, the buffered operation waits, and the next page brings
/// it with the chain's start. `target` asks for the chain's tail alone.
async fn page_lands_above_a_buffered_operation(label: &str, target: bool) {
    let owner = TestAccount::create(&format!("below-seed-{label}-owner")).await;
    let member = TestAccount::create(&format!("below-seed-{label}-member")).await;
    let (room_id, channel_id) = join_space_with_members(&owner, &[&member], 1_000);
    let send = |text: &str, at_ms: u64| {
        owner
            .app
            .scoped_rooms()
            .send_text(&owner.device, room_id, channel_id, text, at_ms)
            .unwrap();
    };
    send("before the anchor", 3_000);
    author_anchor_without_wait(&owner, room_id, channel_id, 3_100);
    send("after the anchor", 3_200);
    send("newest", 3_201);
    windowed_newcomer(&owner, &member, room_id, channel_id, 3_300);
    let (lane, chain) = owner_chain(&owner, room_id, channel_id);
    let lane = derive_room_scope_id(&lane).unwrap();
    let anchor = chain
        .iter()
        .rposition(index::carries_anchor)
        .expect("the lane anchors");
    let below = &chain[anchor - 1];
    assert!(anchor >= 2, "the chain's start lies below the message");
    assert_eq!(
        below.unsigned.id_body.operation_kind,
        RoomOperationKind::MESSAGE
    );
    buffer_without_chain_start(&owner, &member, room_id, std::slice::from_ref(below));

    if target {
        assert!(
            member
                .app
                .scoped_room_runtime
                .history_backfill()
                .target_chain(
                    room_id,
                    channel_id,
                    lane,
                    owner.device.device_id(),
                    owner.device.generation(),
                    owner.account_id(),
                    tokio::time::Instant::now(),
                )
                .unwrap(),
            "a target is queued"
        );
    }
    let (queue, mut requests) = sync::WriterQueue::new_for_test();
    let mut reader = sync::HistoryReadProbe::new(&member.app, room_id, owner.account_id());
    reader
        .select(&member.app, room_id, channel_id, &queue)
        .unwrap();
    let mut pull = next_history_pull(&mut reader, &member, room_id, &queue, &mut requests).await;
    assert_eq!(pull.ext.chain.is_some(), target);
    if !target {
        // A busy channel fills the page with other chains; here its size
        // ends it at the anchor.
        pull.max_ops = u16::try_from(chain.len() - anchor).unwrap();
    }
    let page = served_page(&owner, &member, room_id, pull);
    assert_eq!(page.floors.len(), 1);
    assert_eq!(
        page.floors.as_slice()[0].operation_id,
        chain[anchor].unsigned.operation_id,
        "the page seeds the chain at its last anchor"
    );
    assert!(reader.receive(&member.app, room_id, &queue, page).unwrap());
    for operation in &chain[anchor..] {
        assert!(
            holds(&member, lane, operation.unsigned.operation_id),
            "the page lands"
        );
    }
    assert_eq!(
        lane_floor(&member, &chain),
        hub_store::RoomScopedLaneFloor::at(&chain[anchor]),
        "the chain is held from the page's seed"
    );
    assert!(!holds(&member, lane, below.unsigned.operation_id));
    assert!(
        member
            .app
            .scoped_room_runtime
            .pending_ids(room_id)
            .contains(&below.unsigned.operation_id),
        "the operation below the seed still waits"
    );

    land_every_page(&owner, &member, room_id, &mut reader, &queue, &mut requests).await;
    holds_whole_chain(&member, &chain);
    assert!(
        member
            .app
            .scoped_room_runtime
            .pending_ids(room_id)
            .is_empty()
    );
    assert_eq!(
        message_texts(&member, room_id, channel_id),
        message_texts(&owner, room_id, channel_id)
    );
}

/// Over real sessions: a newcomer that lost the first operation of a busy
/// writer's chain, and holds everything after it in its pending buffer,
/// shows the whole chain from the first session's pages, well before a page
/// that cannot land gives its session up (two minutes). Once it holds the
/// chain, a quiet minute asks for no history, no operation and no pull.
#[tokio::test(start_paused = true)]
async fn a_newcomer_that_lost_a_chains_start_shows_the_chain_from_its_first_pages() {
    const MESSAGES: u64 = 60;
    let owner = TestAccount::create("lost-start-owner").await;
    let member = TestAccount::create("lost-start-member").await;
    let (room_id, channel_id) = join_space_with_members(&owner, &[&member], 1_000);
    for index in 0..MESSAGES {
        owner
            .app
            .scoped_rooms()
            .send_text(
                &owner.device,
                room_id,
                channel_id,
                &format!("busy {index}"),
                3_000 + index,
            )
            .unwrap();
    }
    windowed_newcomer(&owner, &member, room_id, channel_id, 4_000);
    let (lane, chain) = owner_chain(&owner, room_id, channel_id);
    let lane = derive_room_scope_id(&lane).unwrap();
    assert!(
        chain.len() > hub_core::limits::ROOM_SCOPED_SESSION_OPS_PUSH_OPERATIONS,
        "the chain takes more than one page"
    );
    buffer_without_chain_start(&owner, &member, room_id, &chain[1..]);

    let network = MemoryNetwork::new();
    let (member_session, owner_session) =
        session_with_owner(&network, &member, &owner, room_id, (1, 2)).await;
    let whole = || {
        chain
            .iter()
            .all(|operation| holds(&member, lane, operation.unsigned.operation_id))
    };
    let landed = tokio::time::timeout(
        Duration::from_secs(90),
        until(whole, &[&member_session, &owner_session]),
    )
    .await;
    assert_eq!(landed, Ok(true), "the chain lands from the first pages");
    holds_whole_chain(&member, &chain);

    let book = member.app.scoped_room_runtime.history_backfill();
    assert!(
        until(|| book.idle(room_id), &[&member_session, &owner_session]).await,
        "the pass ends"
    );
    // Whatever catching up set off settles before anything is counted.
    tokio::time::sleep(Duration::from_secs(60)).await;
    let _ = sync::take_written_frames();
    tokio::time::sleep(Duration::from_secs(60)).await;
    let quiet = sync::take_written_frames();
    assert_eq!(
        (quiet.pulls, quiet.wants, quiet.heads),
        (0, 0, 0),
        "two devices holding the same ask for nothing: {quiet:?}"
    );
    assert!(book.idle(room_id), "a quiet minute asks for no history");
    assert!(
        member
            .app
            .scoped_room_runtime
            .pending_ids(room_id)
            .is_empty()
    );
    member_session.stop().await.expect("the member stops");
    owner_session.stop().await.expect("the owner stops");
}

/// A joiner's own acceptance names every record before it, so it is stored
/// last, after the key seals addressed to it and often while the room's
/// permission work still waits: planning it never fails on that wait.
#[tokio::test(start_paused = true)]
async fn an_acceptance_releases_its_seals_while_permission_work_waits() {
    let owner = TestAccount::create("seal-wait-owner").await;
    let member = TestAccount::create("seal-wait-member").await;
    let (room_id, channel_id) = join_space_with_members(&owner, &[&member], 1_000);
    owner
        .app
        .scoped_rooms()
        .send_text(&owner.device, room_id, channel_id, "sealed", 3_000)
        .unwrap();
    for scope in [
        authoring::space_scope(room_id),
        authoring::channel_scope(room_id, channel_id),
        lane_scope(&owner, room_id, channel_id, owner.account_id()),
    ] {
        import_scope(&owner, &member, room_id, scope);
    }
    assert!(has_message_text(&member, room_id, channel_id, "sealed"));
    let incarnation = membership(&member, room_id, member.account_id());
    let store = member.app.store();
    assert!(
        !store
            .room_scoped_index_range(
                hub_store::RoomScopedIndexTable::SealRecipients,
                &hub_store::seal_recipients_key(incarnation, RoomOperationId::from_bytes([0; 32])),
                &hub_store::seal_recipients_key(
                    incarnation,
                    RoomOperationId::from_bytes([0xff; 32])
                ),
                1,
            )
            .unwrap()
            .is_empty(),
        "a seal names the member's incarnation"
    );
    let acceptance = authoring::fetch_scope_operations(store, authoring::space_scope(room_id))
        .unwrap()
        .into_iter()
        .find(|operation| operation.unsigned.operation_id == incarnation)
        .expect("the member holds its acceptance");
    index::force_space_wide_permission_walk(&member.app, room_id).unwrap();
    assert!(
        index::require_scope_permission_fresh(store, room_id, channel_id).is_err(),
        "the channel's permission work waits"
    );
    index::IndexBatch::new(&member.app, room_id)
        .plan_governance(&BTreeSet::new(), &[acceptance], &BTreeSet::new())
        .expect("the acceptance is planned while the work waits");
}

/// SYNC-ROBUST: an admission that fails on this device's own unfinished work
/// ends no session: the session goes on, and the message it carried comes
/// with the next anti-entropy round. Afterwards the session is as quiet as
/// any other.
#[tokio::test(start_paused = true)]
async fn an_admission_waiting_on_local_work_ends_no_session() {
    let owner = TestAccount::create("local-wait-owner").await;
    let member = TestAccount::create("local-wait-member").await;
    let (room_id, channel_id) = join_space_with_members(&owner, &[&member], 1_000);
    for scope in [
        authoring::space_scope(room_id),
        authoring::channel_scope(room_id, channel_id),
        lane_scope(&owner, room_id, channel_id, owner.account_id()),
    ] {
        import_scope(&owner, &member, room_id, scope);
    }
    let network = MemoryNetwork::new();
    let (member_session, owner_session) =
        session_with_owner(&network, &member, &owner, room_id, (3, 4)).await;
    let sessions = [&member_session, &owner_session];
    let send = |text: &str, at_ms: u64| {
        owner
            .app
            .scoped_rooms()
            .send_text(&owner.device, room_id, channel_id, text, at_ms)
            .unwrap();
    };
    send("before", 3_000);
    assert!(
        until(
            || has_message_text(&member, room_id, channel_id, "before"),
            &sessions
        )
        .await
    );
    let queues = member.app.scoped_room_runtime.admission_queues();
    queues.wait_next(1);
    send("while it waits", 3_100);
    assert!(
        until(
            || has_message_text(&member, room_id, channel_id, "while it waits"),
            &sessions
        )
        .await,
        "the message comes over the same session"
    );
    assert_eq!(queues.waits_left(), 0, "one admission did wait");
    tokio::time::sleep(Duration::from_secs(60)).await;
    let _ = sync::take_written_frames();
    tokio::time::sleep(Duration::from_secs(60)).await;
    let quiet = sync::take_written_frames();
    assert_eq!(
        (quiet.pulls, quiet.wants, quiet.heads),
        (0, 0, 0),
        "nothing is asked for once it landed: {quiet:?}"
    );
    member_session.stop().await.expect("the member stops");
    owner_session.stop().await.expect("the owner stops");
}

/// A windowed newcomer with a session of the owner's and one of another
/// member's, its channel selected: the Space, the channel, and the sessions.
async fn newcomer_with_two_sessions(
    label: &str,
) -> ([TestAccount; 3], RoomId, RoomChannelId, [u64; 2]) {
    let owner = TestAccount::create(&format!("{label}-owner")).await;
    let other = TestAccount::create(&format!("{label}-other")).await;
    let member = TestAccount::create(&format!("{label}-member")).await;
    let (room_id, channel_id) = join_space_with_members(&owner, &[&member, &other], 1_000);
    windowed_newcomer(&owner, &member, room_id, channel_id, 3_000);
    let book = member.app.scoped_room_runtime.history_backfill();
    let now = tokio::time::Instant::now();
    let sessions = [
        book.register(room_id, owner.account_id(), now),
        book.register(room_id, other.account_id(), now),
    ];
    assert!(book.select(room_id, channel_id, 0).unwrap());
    ([owner, other, member], room_id, channel_id, sessions)
}

/// Queues a target for a lane of `author`'s nobody opened, named by `salt`.
fn target_unopened_lane(
    member: &TestAccount,
    room_id: RoomId,
    channel_id: RoomChannelId,
    author: AccountId,
    salt: u8,
) {
    assert!(
        member
            .app
            .scoped_room_runtime
            .history_backfill()
            .target_chain(
                room_id,
                channel_id,
                RoomScopeId::from_bytes([salt; 32]),
                hub_core::ids::DeviceId::from_bytes([salt; 32]),
                1,
                author,
                tokio::time::Instant::now(),
            )
            .unwrap(),
        "a target is queued"
    );
}

/// The history pull session `id` of `member` sends now, if it sends one.
fn asked_by(member: &TestAccount, room_id: RoomId, id: u64) -> Option<RoomScopedHistoryPull> {
    let (queue, mut frames) = sync::WriterQueue::new_for_test();
    let asked = member
        .app
        .scoped_room_runtime
        .history_backfill()
        .request(
            &member.app,
            room_id,
            id,
            &queue,
            tokio::time::Instant::now(),
        )
        .unwrap();
    let frame = frames.try_recv().ok().map(|queued| queued.frame.kind);
    match frame {
        Some(RoomScopedFrameKind::HistoryPull(pull)) => {
            assert!(asked);
            Some(pull)
        }
        None => {
            assert!(!asked);
            None
        }
        Some(other) => panic!("a history pull, got {other:?}"),
    }
}

/// An `Unsupported` answer to one chain's pull is about that chain: it is
/// asked of no other peer, and the peer that refused it still serves the
/// channel's pages. A peer that refuses a channel's page too, having served
/// none, serves no ranged history and is given up, the other taking over.
#[tokio::test(start_paused = true)]
async fn a_refused_chain_costs_its_peer_nothing_and_no_other_peer_is_asked() {
    let ([owner, _other, member], room_id, channel_id, [first, second]) =
        newcomer_with_two_sessions("refused-chain").await;
    let book = member.app.scoped_room_runtime.history_backfill();
    target_unopened_lane(&member, room_id, channel_id, owner.account_id(), 0x71);
    let chain = asked_by(&member, room_id, first).expect("the target goes first");
    assert!(chain.ext.chain.is_some());
    assert!(
        asked_by(&member, room_id, second).is_none(),
        "one request a Space"
    );

    book.unsupported(room_id, first);
    assert!(
        book.target_channels_for_test(room_id).is_empty(),
        "the refused chain is asked of nobody else"
    );
    // Before it served a page, the peer is asked for a channel's page, not
    // for another chain.
    target_unopened_lane(&member, room_id, channel_id, owner.account_id(), 0x72);
    let page = asked_by(&member, room_id, first).expect("the same session is asked on");
    assert!(page.ext.chain.is_none(), "for the channel's own page");

    book.unsupported(room_id, first);
    assert!(
        asked_by(&member, room_id, first).is_none(),
        "a peer that serves no page is given up"
    );
    assert!(
        asked_by(&member, room_id, second).is_some(),
        "the other session takes over"
    );
}

/// A chain's pull that stays stuck keeps no channel's pass from running: once
/// its session is given up, the channel's own pages go before every other
/// chain, and the chains go on when the pass is through.
#[tokio::test(start_paused = true)]
async fn a_stuck_chain_lets_the_channels_pass_go_first() {
    let ([owner, other, member], room_id, channel_id, [first, second]) =
        newcomer_with_two_sessions("stuck-chain").await;
    let book = member.app.scoped_room_runtime.history_backfill();
    target_unopened_lane(&member, room_id, channel_id, owner.account_id(), 0x73);
    target_unopened_lane(&member, room_id, channel_id, other.account_id(), 0x74);
    let stuck = asked_by(&member, room_id, first).expect("the first target");
    assert!(stuck.ext.chain.is_some());

    // What a page that never lands comes to (`Book::park`).
    book.unsupported_channel(
        room_id,
        first,
        channel_id,
        channel_topic(room_id, channel_id),
    );
    let pass = asked_by(&member, room_id, second).expect("the pass gets its turn");
    assert!(
        pass.ext.chain.is_none(),
        "the channel's page goes before the second chain"
    );
    book.settled(
        room_id,
        second,
        pass.ext.request_nonce.expect("a bound request"),
        true,
        &[],
    );
    let chain = asked_by(&member, room_id, second).expect("the chains go on");
    assert!(chain.ext.chain.is_some());
}

/// A chain pull names a lane its asker derived from governance, which its
/// author may never have opened: the answer is an empty page, as for a chain
/// the responder holds nothing of, never `Unsupported`.
#[tokio::test(start_paused = true)]
async fn a_pull_of_a_lane_nobody_opened_is_answered_empty() {
    let owner = TestAccount::create("unopened-lane-owner").await;
    let member = TestAccount::create("unopened-lane-member").await;
    let (room_id, channel_id) = join_space_with_members(&owner, &[&member], 1_000);
    let lane = derive_room_scope_id(&lane_scope(
        &owner,
        room_id,
        channel_id,
        member.account_id(),
    ))
    .unwrap();
    let pull = RoomScopedHistoryPull {
        topic: channel_topic(room_id, channel_id),
        since_ms: 0,
        before: None,
        max_ops: 32,
        ext: RoomScopedHistoryExt {
            request_nonce: Some([6; 16]),
            order: Some(1),
            chain: Some((lane, member.device.device_id(), member.device.generation())),
            ..Default::default()
        },
    };
    let (queue, mut frames) = sync::WriterQueue::new_for_test();
    sync::HistoryServeProbe::new()
        .answer(&owner.app, room_id, member.account_id(), &queue, pull)
        .unwrap();
    let RoomScopedFrameKind::HistoryPage(page) =
        queue.written_for_test(frames.try_recv().unwrap()).kind
    else {
        panic!("a page");
    };
    assert!(page.operations.as_slice().is_empty());
    assert!(page.next.is_none() && page.ext.within.is_none());
}

/// The issuer's chain is asked for the key seal it carries: a device that
/// opened the channel's key already does not ask for it.
#[tokio::test(start_paused = true)]
async fn a_device_holding_the_channel_key_asks_for_no_seal() {
    let owner = TestAccount::create("held-key-owner").await;
    let member = TestAccount::create("held-key-member").await;
    let (room_id, channel_id) = join_space_with_members(&owner, &[&member], 1_000);
    owner
        .app
        .scoped_rooms()
        .send_text(&owner.device, room_id, channel_id, "opened", 3_000)
        .unwrap();
    windowed_newcomer(&owner, &member, room_id, channel_id, 3_100);
    import_scope(
        &owner,
        &member,
        room_id,
        lane_scope(&owner, room_id, channel_id, owner.account_id()),
    );
    assert!(has_message_text(&member, room_id, channel_id, "opened"));
    let book = member.app.scoped_room_runtime.history_backfill();
    book.show(room_id, Some(channel_id)).unwrap();
    book.join_ran(
        &member.app,
        room_id,
        owner.account_id(),
        owner.device.device_id(),
        owner.device.generation(),
        tokio::time::Instant::now(),
    );
    assert!(book.target_channels_for_test(room_id).is_empty());
}

/// Item 2: an order this build does not serve is answered `Unsupported`,
/// never mistaken for the tails order.
#[tokio::test(start_paused = true)]
async fn an_unknown_history_order_is_unsupported() {
    let owner = TestAccount::create("t-order-owner").await;
    let member = TestAccount::create("t-order-member").await;
    let (room_id, channel_id) = join_space_with_members(&owner, &[&member], 1_000);
    let pull = RoomScopedHistoryPull {
        topic: channel_topic(room_id, channel_id),
        since_ms: 0,
        before: None,
        max_ops: 32,
        ext: RoomScopedHistoryExt {
            request_nonce: Some([5; 16]),
            order: Some(3),
            ..Default::default()
        },
    };
    let (queue, mut frames) = sync::WriterQueue::new_for_test();
    sync::HistoryServeProbe::new()
        .answer(&owner.app, room_id, member.account_id(), &queue, pull)
        .unwrap();
    let frame = queue.written_for_test(frames.try_recv().unwrap());
    assert!(matches!(
        frame.kind,
        RoomScopedFrameKind::Unsupported { kind: 54 }
    ));
}

/// T6 (S4): a channel of forty authors needs more than one tails page, and
/// the pass ends with every chain held from at or below the window's start:
/// every operation anchored after `since` is held, every floor is older than
/// the window, and the channel reads as on a full-history device.
#[tokio::test(start_paused = true)]
async fn a_window_pass_ends_with_every_chain_held_from_at_or_below_its_start() {
    const AUTHORS: usize = 40;
    let owner = TestAccount::create("t6-owner").await;
    let reader = TestAccount::create("t6-reader").await;
    let mut authors = Vec::with_capacity(AUTHORS - 1);
    for index in 0..AUTHORS - 1 {
        authors.push(TestAccount::create(&format!("t6-author-{index}")).await);
    }
    let refs: Vec<&TestAccount> = authors.iter().chain([&reader]).collect();
    let (room_id, channel_id) = join_space_with_members(&owner, &refs, 1_000);
    let everyone: Vec<&TestAccount> = std::iter::once(&owner).chain(authors.iter()).collect();
    let owner_lane = lane_scope(&owner, room_id, channel_id, owner.account_id());
    for (index, author) in everyone.iter().enumerate() {
        import_scope(
            &owner,
            author,
            room_id,
            authoring::channel_scope(room_id, channel_id),
        );
        if author.account_id() != owner.account_id() {
            // The channel key seal rides in the owner's lane.
            import_scope(&owner, author, room_id, owner_lane);
        }
        author
            .app
            .scoped_rooms()
            .ensure_writer_lane(&author.device, room_id, channel_id, 1_100 + index as u64)
            .expect("open the author's lane");
        for day in [2, 4] {
            author
                .app
                .scoped_rooms()
                .send_text(
                    &author.device,
                    room_id,
                    channel_id,
                    &format!("author {index} day {day}"),
                    day * DAY_MS + 1_000 + index as u64,
                )
                .expect("the author writes");
        }
    }
    for author in &authors {
        import_scope(
            author,
            &owner,
            room_id,
            lane_scope(author, room_id, channel_id, author.account_id()),
        );
    }
    let joined_ms = 10 * DAY_MS;
    import_scope(
        &owner,
        &reader,
        room_id,
        authoring::channel_scope(room_id, channel_id),
    );
    import_scope(&owner, &reader, room_id, owner_lane);
    reader
        .app
        .scoped_rooms()
        .set_device_history_window(
            room_id,
            hub_store::RoomScopedHistoryChoice::Last7Days,
            joined_ms,
        )
        .unwrap();
    let since = joined_ms - 7 * DAY_MS;
    let pages = drive_windowed_pass(&owner, &reader, room_id, channel_id).await;
    let tails = pages
        .iter()
        .filter(|driven| driven.pull.ext.order == Some(2))
        .count();
    assert!(tails >= 2, "forty chains need {tails} tails pages");
    for (index, author) in everyone.iter().enumerate() {
        let lane_body = lane_scope(author, room_id, channel_id, author.account_id());
        let lane = derive_room_scope_id(&lane_body).unwrap();
        let mut chain = authoring::fetch_scope_operations(author.app.store(), lane_body).unwrap();
        chain.sort_by_key(|operation| operation.unsigned.id_body.author_seq);
        if let Some(floor) = lane_floor(&reader, &chain) {
            let created = chain
                .iter()
                .find(|operation| operation.unsigned.operation_id == floor.operation_id)
                .expect("the floor is in its chain")
                .unsigned
                .id_body
                .created_at_ms;
            assert!(
                created <= since,
                "author {index}'s floor lies inside the window"
            );
        }
        for operation in &chain {
            if operation.unsigned.id_body.created_at_ms >= since {
                assert!(
                    holds(&reader, lane, operation.unsigned.operation_id),
                    "author {index} position {} is held",
                    operation.unsigned.id_body.author_seq
                );
            }
        }
    }
    assert_eq!(
        all_message_texts(&reader, room_id, channel_id),
        all_message_texts(&owner, room_id, channel_id),
        "the channel reads as on its full-history device"
    );
}

/// T10 (G4): an invite join stores the 30-day default when the device has no
/// window yet, and a choice written before the join (the link dialog's) wins.
/// Groups join through the same request path.
#[tokio::test(start_paused = true)]
async fn invite_and_group_joins_store_the_default_window() {
    let owner = TestAccount::create("t10-owner").await;
    let member = TestAccount::create("t10-member").await;
    let chosen = TestAccount::create("t10-chosen").await;
    let room_id = owner
        .app
        .scoped_rooms()
        .create_space(&owner.device, "Space", 1_000)
        .unwrap()
        .room_id;
    register_all(&[&owner, &member, &chosen], room_id);
    chosen
        .app
        .store()
        .put_room_scoped_history_window(
            room_id,
            hub_store::RoomScopedHistoryWindow::at(
                hub_store::RoomScopedHistoryChoice::AllNewestFirst,
                900,
            ),
        )
        .unwrap();
    invite_and_join(&owner, &member, room_id, 1_100);
    invite_and_join(&owner, &chosen, room_id, 1_200);
    let member_window = member
        .app
        .store()
        .room_scoped_history_window_row(room_id)
        .unwrap()
        .expect("an invite join stores a window");
    assert_eq!(
        member_window.choice,
        hub_store::RoomScopedHistoryChoice::Last30Days
    );
    assert_eq!(
        member_window.since_ms,
        1_120_u64.saturating_sub(30 * 86_400_000)
    );
    assert!(member_window.windowed());
    assert_eq!(
        chosen
            .app
            .store()
            .room_scoped_history_window_row(room_id)
            .unwrap()
            .unwrap()
            .choice,
        hub_store::RoomScopedHistoryChoice::AllNewestFirst,
        "a choice written before the join wins"
    );
}

/// T9 (G2): the open channel is asked for first, and changing the screen
/// changes the next request.
#[tokio::test(start_paused = true)]
async fn the_open_channel_is_served_first_and_follows_the_screen() {
    let owner = TestAccount::create("t9-owner").await;
    let member = TestAccount::create("t9-member").await;
    let (room_id, first) = join_space_with_members(&owner, &[&member], 1_000);
    import_scope(
        &owner,
        &member,
        room_id,
        authoring::channel_scope(room_id, first),
    );
    let second = owner
        .app
        .scoped_rooms()
        .create_channel(&owner.device, room_id, "second", 1_500)
        .unwrap();
    owner
        .app
        .scoped_rooms()
        .grant_channel_access(
            &owner.device,
            room_id,
            second,
            RoomChannelAccessGrantee::Member {
                account_id: member.account_id(),
                membership_operation_id: membership(&owner, room_id, member.account_id()),
            },
            RoomChannelAccessMode::READ_WRITE,
            1_600,
        )
        .unwrap();
    import_scope(
        &owner,
        &member,
        room_id,
        authoring::channel_scope(room_id, second),
    );
    member
        .app
        .scoped_rooms()
        .set_device_history_window(
            room_id,
            hub_store::RoomScopedHistoryChoice::Last30Days,
            2_000,
        )
        .unwrap();
    let book = member.app.scoped_room_runtime.history_backfill();
    book.show(room_id, Some(second)).unwrap();
    assert!(book.select(room_id, first, 2).unwrap());
    assert!(book.select(room_id, second, 2).unwrap());
    book.show(room_id, Some(first)).unwrap();
    let (queue, mut requests) = sync::WriterQueue::new_for_test();
    let mut reader = sync::HistoryReadProbe::new(&member.app, room_id, owner.account_id());
    reader.drive(&member.app, room_id, &queue).unwrap();
    let pull = next_history_pull(&mut reader, &member, room_id, &queue, &mut requests).await;
    assert_eq!(
        pull.topic,
        channel_topic(room_id, first),
        "the open channel is asked for first"
    );
}

/// S9 (A1): a writer anchors again at least every 24 operations, so the
/// segment from its last anchor to its tip fits one history page.
#[tokio::test(start_paused = true)]
async fn an_author_anchors_every_twenty_four_operations() {
    let owner = TestAccount::create("a1-owner").await;
    let (room_id, channel_id) = join_space_with_members(&owner, &[], 1_000);
    for index in 0..80 {
        owner
            .app
            .scoped_rooms()
            .send_text(
                &owner.device,
                room_id,
                channel_id,
                &format!("burst {index}"),
                3_000 + index,
            )
            .unwrap();
    }
    let lane_body = lane_scope(&owner, room_id, channel_id, owner.account_id());
    let mut chain = authoring::fetch_scope_operations(owner.app.store(), lane_body).unwrap();
    chain.sort_by_key(|operation| operation.unsigned.id_body.author_seq);
    let anchors: Vec<u64> = chain
        .iter()
        .filter(|operation| index::carries_anchor(operation))
        .map(|operation| operation.unsigned.id_body.author_seq)
        .collect();
    assert!(
        anchors.len() >= 4,
        "the lane anchors as it writes: {anchors:?}"
    );
    let mut last = 0;
    for anchor in anchors {
        assert!(
            anchor - last <= 25,
            "anchor {anchor} lies more than 24 operations after {last}"
        );
        last = anchor;
    }
    let tip = chain.last().unwrap().unsigned.id_body.author_seq;
    assert!(
        tip - last <= 24,
        "the tip lies {tip} above its last anchor {last}"
    );
}

/// One full topic pull of `topic` a hostile member can send: every tips page the protocol
/// allows, each of the most tips a page holds, none of them held here.
fn full_tip_pull(topic: RoomScopeId, salt: u8) -> Vec<RoomScopedTopicPull> {
    use hub_core::{ids::DeviceId, room_scoped_session::RoomScopedTopicPullTip};
    let pages = sync::SCOPED_SYNC_MAX_PULL_TIP_PAGES;
    let per_page = hub_core::limits::ROOM_SCOPED_SESSION_TOPIC_PULL_TIPS;
    (0..pages)
        .map(|page| {
            let tips = (0..per_page)
                .map(|index| {
                    let mut chain = [salt; 32];
                    chain[..2].copy_from_slice(&page.to_be_bytes());
                    chain[2..4].copy_from_slice(&u16::try_from(index).unwrap().to_be_bytes());
                    RoomScopedTopicPullTip {
                        chain: RoomScopeId::from_bytes(chain),
                        device_id: DeviceId::from_bytes([7; 32]),
                        device_generation: 1,
                        seq: 9,
                        operation_id: RoomOperationId::from_bytes([9; 32]),
                    }
                })
                .collect();
            RoomScopedTopicPull {
                topic,
                part: RoomScopedTopicPullPart::ALL,
                tips: RoomScopedTopicPullTips::new(tips).expect("a full tips page"),
                tips_page: page,
                last_tips_page: page + 1 == pages,
                window: 16,
                continuation: false,
                objects_from: None,
                objects_until: None,
            }
        })
        .collect()
}

/// External review (perf #2): serving topic pulls reads the store for as long as the
/// requester's tips make it, so a session serves them off the async workers, in a bounded
/// lane. On a two-worker runtime, four sessions each serving full pulls leave a heartbeat on
/// time; served on the workers, two at once would stall it for a whole serve.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn serving_full_topic_pulls_never_stalls_the_async_workers() {
    let owner = TestAccount::create("perf-pull-owner").await;
    let member = TestAccount::create("perf-pull-member").await;
    let rooms = owner.app.scoped_rooms();
    let room_id = rooms
        .create_space(&owner.device, "Space", 1_000)
        .expect("create space")
        .room_id;
    register_all(&[&owner, &member], room_id);
    invite_and_join(&owner, &member, room_id, 1_100);
    let channel = rooms
        .create_channel(&owner.device, room_id, "general", 1_500)
        .expect("create a channel");
    let topic = channel_topic(room_id, channel);
    let member_id = member.account_id();

    let stop = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let worst_lag = Arc::new(AtomicU64::new(0));
    let heartbeat = tokio::spawn({
        let stop = Arc::clone(&stop);
        let worst_lag = Arc::clone(&worst_lag);
        async move {
            let tick = Duration::from_millis(2);
            while !stop.load(Ordering::Acquire) {
                let before = std::time::Instant::now();
                tokio::time::sleep(tick).await;
                let lag = before.elapsed().saturating_sub(tick);
                worst_lag.fetch_max(u64::try_from(lag.as_millis()).unwrap(), Ordering::AcqRel);
            }
        }
    });
    let started = std::time::Instant::now();
    // More sessions than workers: served on the workers, two pulls at once would hold both.
    let sessions: Vec<_> = (0..4_u8)
        .map(|session| {
            let app = Arc::clone(&owner.app);
            tokio::spawn(async move {
                let (queue, _frames) = sync::WriterQueue::new_for_test();
                for round in 0..2_u8 {
                    sync::serve_topic_pulls_as_session_for_test(
                        &app,
                        room_id,
                        member_id,
                        &queue,
                        full_tip_pull(topic, 1 + session * 2 + round),
                    )
                    .await
                    .expect("serve the pull");
                }
            })
        })
        .collect();
    for session in sessions {
        session.await.unwrap();
    }
    let served_in = started.elapsed();
    stop.store(true, Ordering::Release);
    heartbeat.await.unwrap();
    let lag = worst_lag.load(Ordering::Acquire);
    println!("served eight full pulls in {served_in:?}; worst heartbeat lag {lag} ms");
    assert!(
        served_in >= Duration::from_millis(100),
        "the pulls were too cheap to measure a stall: {served_in:?}"
    );
    // Served on the workers, each pull would hold one for its whole serve, so the heartbeat
    // would wait about a quarter of the run at least; scheduler noise stays far below that.
    assert!(
        u128::from(lag) * 4 < served_in.as_millis(),
        "the async workers stalled {lag} ms of a {served_in:?} serve"
    );
}

/// Bot swarm 2026-12-06 (a link joiner missing whole writer lanes): a
/// channel's ranged pass whose page can never land -- here it rests on a
/// member's acceptance this device never receives -- goes from session to
/// session, each parking the page and giving it up in turn. With more
/// sessions than fit in one mark's lifetime, no moment found every session
/// given up, so the channel never fell back to ordinary sync, and every
/// chain it held nothing of waited for a seed that never came: whole lanes
/// missing for good, the joiner never taking what its peers kept offering.
/// A pass that made no progress for as long as a mark lasts now falls back,
/// however many sessions the Space has, and its cold chains are repaired
/// like any other gap.
#[tokio::test(start_paused = true)]
async fn a_pass_stalled_on_a_page_that_never_lands_falls_back_with_many_sessions() {
    let owner = TestAccount::create("stall-owner").await;
    let joiner = TestAccount::create("stall-joiner").await;
    let writer = TestAccount::create("stall-writer").await;
    let rooms = owner.app.scoped_rooms();
    let room_id = rooms
        .create_space(&owner.device, "Space", 1_000)
        .unwrap()
        .room_id;
    register_all(&[&owner, &joiner, &writer], room_id);
    let channel_id = rooms
        .create_channel(&owner.device, room_id, "general", 1_010)
        .unwrap();
    rooms
        .ensure_writer_lane(&owner.device, room_id, channel_id, 1_020)
        .unwrap();
    rooms
        .send_text(&owner.device, room_id, channel_id, "before", 1_100)
        .unwrap();
    for (member, at) in [(&joiner, 2_000), (&writer, 3_000)] {
        let accept = invite_and_join(&owner, member, room_id, at);
        rooms
            .grant_channel_access(
                &owner.device,
                room_id,
                channel_id,
                RoomChannelAccessGrantee::Member {
                    account_id: member.account_id(),
                    membership_operation_id: accept,
                },
                RoomChannelAccessMode::READ_WRITE,
                at + 40,
            )
            .unwrap();
    }
    let channel = authoring::channel_scope(room_id, channel_id);
    import_scope(&owner, &writer, room_id, authoring::space_scope(room_id));
    import_scope(&owner, &writer, room_id, channel);
    let owner_lane = lane_scope(&owner, room_id, channel_id, owner.account_id());
    import_scope(&owner, &writer, room_id, owner_lane);
    for index in 0..3 {
        writer
            .app
            .scoped_rooms()
            .send_text(
                &writer.device,
                room_id,
                channel_id,
                &format!("w{index}"),
                4_000 + index,
            )
            .unwrap();
    }
    let lane = lane_scope(&owner, room_id, channel_id, writer.account_id());
    import_scope(&writer, &owner, room_id, lane);
    let writer_chain = authoring::fetch_scope_operations(writer.app.store(), lane).unwrap();
    let body = writer_chain[0].unsigned.id_body.clone();
    // The joiner holds the Space up to its own join: the writer's acceptance,
    // and so every page carrying the writer's chain, never lands here.
    import_scope(&owner, &joiner, room_id, channel);
    joiner
        .app
        .scoped_rooms()
        .set_device_history_window(
            room_id,
            hub_store::RoomScopedHistoryChoice::Last30Days,
            5_000,
        )
        .unwrap();

    let mut sessions: Vec<_> = (0..5)
        .map(|_| {
            let (queue, requests) = sync::WriterQueue::new_for_test();
            let reader = sync::HistoryReadProbe::new(&joiner.app, room_id, owner.account_id());
            (reader, queue, requests)
        })
        .collect();
    {
        let (reader, queue, _) = &mut sessions[0];
        reader
            .select(&joiner.app, room_id, channel_id, queue)
            .unwrap();
    }
    let book = joiner.app.scoped_room_runtime.history_backfill();
    let topic = channel_topic(room_id, channel_id);
    let mut served = 0;
    for _ in 0..240 {
        for (reader, queue, requests) in &mut sessions {
            while let Ok(frame) = requests.try_recv() {
                if let RoomScopedFrameKind::HistoryPull(pull) = queue.written_for_test(frame).kind {
                    let page = served_page(&owner, &joiner, room_id, pull);
                    served += 1;
                    reader.receive(&joiner.app, room_id, queue, page).unwrap();
                }
            }
        }
        tokio::time::advance(Duration::from_secs(5)).await;
        for (reader, queue, _) in &mut sessions {
            reader.drive(&joiner.app, room_id, queue).unwrap();
        }
    }
    assert!(
        served >= 3,
        "the page went round the sessions: {served} served"
    );
    assert!(
        !authoring::fetch_scope_operations(joiner.app.store(), lane)
            .unwrap()
            .iter()
            .any(|operation| operation.unsigned.id_body.author_account_id == writer.account_id()),
        "the writer's chain never landed by a page"
    );
    let acceptance = membership(&owner, room_id, writer.account_id());
    assert!(
        sessions.iter().any(|(reader, _, _)| reader
            .wanted_references()
            .iter()
            .any(|(scope, id)| *id == acceptance && *scope == authoring::space_scope(room_id))),
        "the parked page asked for the acceptance it waits on"
    );
    assert_eq!(
        book.lane_source(&joiner.app, room_id, topic).unwrap(),
        super::history_backfill::LaneSource::Ordinary,
        "a pass stalled past a mark's lifetime falls back to ordinary sync"
    );
    assert!(
        !book
            .holds_cold(
                &joiner.app,
                room_id,
                &lane,
                body.author_device_id,
                body.author_device_generation
            )
            .unwrap(),
        "the cold chain's gap is repaired, not left waiting for a seed"
    );
}

/// Bot swarm (`life_join_history`, a link joiner missing whole writer
/// lanes): a history page whose writer's authority this device lacks parks,
/// and a page is never buffered, so the authority relay that asks for a
/// pending operation's author never asked for it: the page waited until its
/// pass fell back to ordinary sync. A parked page now asks its session's
/// peer for what it waits on, and lands as soon as that arrives.
#[tokio::test(start_paused = true)]
async fn a_history_page_waiting_on_an_authority_asks_for_it_and_lands_when_it_arrives() {
    let owner = TestAccount::create("authority-page-owner").await;
    let joiner = TestAccount::create("authority-page-joiner").await;
    let writer = TestAccount::create("authority-page-writer").await;
    let (room_id, channel_id) = join_space_with_members(&owner, &[&joiner, &writer], 1_000);
    let space = authoring::space_scope(room_id);
    let channel = authoring::channel_scope(room_id, channel_id);
    let owner_lane = lane_scope(&owner, room_id, channel_id, owner.account_id());
    for scope in [space, channel, owner_lane] {
        import_scope(&owner, &writer, room_id, scope);
    }
    for index in 0..3 {
        writer
            .app
            .scoped_rooms()
            .send_text(
                &writer.device,
                room_id,
                channel_id,
                &format!("w{index}"),
                4_000 + index,
            )
            .unwrap();
    }
    let lane = lane_scope(&owner, room_id, channel_id, writer.account_id());
    import_scope(&writer, &owner, room_id, lane);
    // The joiner holds the whole Space and channel governance, the writer's
    // membership included, but not the writer's authority.
    import_scope(&owner, &joiner, room_id, space);
    import_scope(&owner, &joiner, room_id, channel);
    joiner
        .app
        .scoped_rooms()
        .set_device_history_window(
            room_id,
            hub_store::RoomScopedHistoryChoice::Last30Days,
            5_000,
        )
        .unwrap();
    joiner
        .app
        .scoped_room_runtime
        .forget_authority_for_test(room_id, writer.account_id());
    let writer_landed = || {
        authoring::fetch_scope_operations(joiner.app.store(), lane)
            .unwrap()
            .iter()
            .any(|operation| operation.unsigned.id_body.author_account_id == writer.account_id())
    };

    let mut reader = sync::HistoryReadProbe::new(&joiner.app, room_id, owner.account_id());
    let (queue, mut requests) = sync::WriterQueue::new_for_test();
    reader
        .select(&joiner.app, room_id, channel_id, &queue)
        .unwrap();
    let mut served = 0;
    let mut asked = false;
    // Well short of a parked page's give-up and of the stalled pass's
    // fallback to ordinary sync.
    for _ in 0..20 {
        while let Ok(frame) = requests.try_recv() {
            match queue.written_for_test(frame).kind {
                RoomScopedFrameKind::HistoryPull(pull) => {
                    let page = served_page(&owner, &joiner, room_id, pull);
                    served += 1;
                    reader.receive(&joiner.app, room_id, &queue, page).unwrap();
                }
                RoomScopedFrameKind::AuthorityRequest { account_id, .. } => {
                    assert_eq!(account_id, writer.account_id());
                    assert!(!writer_landed(), "the page waited for the authority");
                    asked = true;
                    // The peer's answer, as the relay registers it.
                    joiner.app.scoped_rooms().register_account_authority(
                        writer
                            .app
                            .scoped_rooms()
                            .local_account_authority(room_id)
                            .unwrap(),
                    );
                }
                _ => {}
            }
        }
        if writer_landed() {
            break;
        }
        tokio::time::advance(Duration::from_secs(1)).await;
        reader.drive(&joiner.app, room_id, &queue).unwrap();
    }
    assert!(served >= 1, "a page was served");
    assert!(asked, "the parked page asked for its writer's authority");
    assert!(
        writer_landed(),
        "the page landed once the authority arrived, before any fallback"
    );
    assert!(
        all_message_texts(&joiner, room_id, channel_id)
            .iter()
            .any(|text| text == "w0")
    );
}
