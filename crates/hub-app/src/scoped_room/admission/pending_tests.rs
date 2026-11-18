//! PB-A (Phase B item 2): the pending buffer's wake-up index -- what an
//! admission in woken mode judges again of the buffer, what it leaves for a
//! sweep, and how the buffer applies what a partial admission decided. The
//! helpers here serve `super::queue_tests` too.

use std::{collections::BTreeSet, sync::Arc};

use hub_core::{
    channel_object::ChannelObjectCommitment,
    channel_publication::decode_scoped_channel_publication,
    ids::{AccountId, RoomChannelId, RoomId, RoomOperationId},
    room_scope::RoomScopeIdBody,
    room_scoped_operation::SignedRoomScopedOperation,
    room_scoped_support::RoomScopedSupportOperation,
    wire::WireVersion,
};
use hub_crypto::{DeviceKeyBundle, VaultPassword};
use hub_store::{LocalIdentity, RoomScopedAdmissionObject};

use super::{AdmissionSubmission, AdmitMode, ScopedArrival};
use crate::{
    HubApp, InitialVaultProtector, UnlockedLocalDevice,
    scoped_room::{authoring, governance, registry},
};

/// One locally created account with its own `HubApp` and data directory.
pub(super) struct TestAccount {
    pub(super) app: Arc<HubApp>,
    identity: LocalIdentity,
    unlocked: UnlockedLocalDevice,
    _dir: tempfile::TempDir,
}

impl TestAccount {
    pub(super) fn create(password: &str) -> Self {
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
        Self {
            app,
            identity,
            unlocked,
            _dir: dir,
        }
    }

    pub(super) fn device(&self) -> &DeviceKeyBundle {
        self.unlocked.signing_device()
    }

    pub(super) fn account_id(&self) -> AccountId {
        self.identity.account_id()
    }
}

/// `owner`'s writer lane in `channel_id`.
pub(super) fn lane_scope(
    owner: &TestAccount,
    room_id: RoomId,
    channel_id: RoomChannelId,
) -> RoomScopeIdBody {
    let lane = governance::state(&owner.app, room_id)
        .expect("read the Space's governance")
        .channel_lane_basis(channel_id, owner.account_id())
        .expect("the owner holds access to the channel");
    authoring::writer_scope(room_id, channel_id, owner.account_id(), lane)
}

/// `owner`'s Space with a channel of each of `names`, whose writer lane the
/// owner opened, all of which `importer` admits; returns the Space and its
/// channels. Consumes `1_000 .. 1_010 + 10 * names.len()`.
pub(super) fn space_with_channels(
    owner: &TestAccount,
    importer: &TestAccount,
    names: &[&str],
) -> (RoomId, Vec<RoomChannelId>) {
    let rooms = owner.app.scoped_rooms();
    let room_id = rooms
        .create_space(owner.device(), "Space", 1_000)
        .expect("create the Space")
        .room_id;
    let mut channels = Vec::new();
    let mut now_ms = 1_010;
    for name in names.iter().copied() {
        let channel_id = rooms
            .create_channel(owner.device(), room_id, name, now_ms)
            .expect("create a channel");
        rooms
            .ensure_writer_lane(owner.device(), room_id, channel_id, now_ms + 1)
            .expect("open the owner's writer lane");
        channels.push(channel_id);
        now_ms += 10;
    }
    importer.app.scoped_rooms().register_account_authority(
        rooms
            .local_account_authority(room_id)
            .expect("the owner's authority"),
    );
    let mut scopes = vec![authoring::space_scope(room_id)];
    for channel_id in &channels {
        scopes.push(authoring::channel_scope(room_id, *channel_id));
        scopes.push(lane_scope(owner, room_id, *channel_id));
    }
    let mut history = Vec::new();
    for scope in scopes {
        history.extend(
            authoring::fetch_scope_operations(owner.app.store(), scope).expect("read a scope"),
        );
    }
    let report = importer
        .app
        .scoped_rooms()
        .admit_batch(room_id, history, Vec::new())
        .expect("admit the Space's history");
    assert!(
        report.pending.is_empty() && report.rejected.is_empty(),
        "{report:?}"
    );
    (room_id, channels)
}

/// Sends a message as `owner` in `channel_id`, returning its operation.
pub(super) fn send(
    owner: &TestAccount,
    room_id: RoomId,
    channel_id: RoomChannelId,
    now_ms: u64,
) -> SignedRoomScopedOperation {
    let sent = owner
        .app
        .scoped_rooms()
        .send_text(owner.device(), room_id, channel_id, "later", now_ms)
        .expect("send a message");
    authoring::find_scope_operation(
        owner.app.store(),
        lane_scope(owner, room_id, channel_id),
        sent.operation_id,
    )
    .expect("read the writer lane")
    .expect("the sent message is stored")
}

/// Renames `owner`'s Space to `name`, returning the rename's operation.
pub(super) fn rename(
    owner: &TestAccount,
    room_id: RoomId,
    name: &str,
    now_ms: u64,
) -> SignedRoomScopedOperation {
    let operation_id = owner
        .app
        .scoped_rooms()
        .rename_space(owner.device(), room_id, name, now_ms)
        .expect("rename the Space");
    authoring::find_scope_operation(
        owner.app.store(),
        authoring::space_scope(room_id),
        operation_id,
    )
    .expect("read the Space scope")
    .expect("the rename is stored")
}

/// `operations` as a caller with no session hands them to admission.
pub(super) fn pulled(operations: Vec<SignedRoomScopedOperation>) -> AdmissionSubmission {
    AdmissionSubmission {
        operations,
        objects: Vec::new(),
        arrival: ScopedArrival::Pulled { origin: None },
    }
}

pub(super) fn id(operation: &SignedRoomScopedOperation) -> RoomOperationId {
    operation.unsigned.operation_id
}

/// A pending entry of `owner`'s new Space whose signature verified, to copy
/// under other operation ids ([`entry`]).
fn verified_entry(owner: &TestAccount) -> (RoomId, registry::PendingScopedOperation) {
    let rooms = owner.app.scoped_rooms();
    let room_id = rooms
        .create_space(owner.device(), "Space", 1_000)
        .expect("create the Space")
        .room_id;
    let operation =
        authoring::fetch_scope_operations(owner.app.store(), authoring::space_scope(room_id))
            .expect("read the Space scope")
            .into_iter()
            .next()
            .expect("the Space's genesis");
    let authority = rooms
        .local_account_authority(room_id)
        .expect("the owner's authority");
    let record = RoomScopedSupportOperation {
        version: WireVersion::new(),
        scope: operation.unsigned.id_body.scope,
        operation_id: operation.unsigned.operation_id,
    };
    let token = hub_room::verify_scoped_support_signature(&record, &operation, &authority)
        .expect("the genesis verifies")
        .into_owned_token();
    let entry = registry::PendingScopedOperation {
        since: tokio::time::Instant::now(),
        operation,
        token: Some(token),
        objects: Vec::new(),
        stale: None,
        origin: None,
        waits_on: Vec::new(),
    };
    (room_id, entry)
}

/// The operation id numbered `n`, made up.
fn synthetic(n: usize) -> RoomOperationId {
    let mut bytes = [0xA5; 32];
    bytes[..8].copy_from_slice(&(n as u64).to_be_bytes());
    RoomOperationId::from_bytes(bytes)
}

/// `template` as the entry of the made-up operation `n`, waiting on the
/// made-up operations `waits_on`.
fn entry(
    template: &registry::PendingScopedOperation,
    n: usize,
    waits_on: &[usize],
) -> registry::PendingScopedOperation {
    let mut entry = template.clone();
    entry.operation.unsigned.operation_id = synthetic(n);
    entry.waits_on = waits_on.iter().copied().map(synthetic).collect();
    entry
}

fn ids(entries: &[registry::PendingScopedOperation]) -> Vec<RoomOperationId> {
    entries
        .iter()
        .map(|entry| entry.operation.unsigned.operation_id)
        .collect()
}

/// PB-A (Phase B item 2): a group in woken mode judges what it is handed and
/// what waits on it -- here the message after it -- and leaves the rest of
/// the pending buffer unjudged and unreported, yet held.
#[tokio::test(start_paused = true)]
async fn a_woken_group_judges_only_what_its_operations_wake() {
    let owner = TestAccount::create("pb-a-woken-owner");
    let importer = TestAccount::create("pb-a-woken-importer");
    let (room_id, channels) = space_with_channels(&owner, &importer, &["first", "second"]);
    let first = send(&owner, room_id, channels[0], 2_000);
    let first_next = send(&owner, room_id, channels[0], 2_010);
    send(&owner, room_id, channels[1], 2_020);
    let second_next = send(&owner, room_id, channels[1], 2_030);
    let rooms = importer.app.scoped_rooms();
    let report = rooms
        .admit_batch(
            room_id,
            vec![first_next.clone(), second_next.clone()],
            Vec::new(),
        )
        .unwrap();
    assert_eq!(report.pending.len(), 2, "{report:?}");

    let group = rooms
        .admit_group(room_id, vec![pulled(vec![first.clone()])], AdmitMode::Woken)
        .unwrap();
    let admitted: BTreeSet<RoomOperationId> = group.report.admitted.iter().copied().collect();
    assert_eq!(admitted, BTreeSet::from([id(&first), id(&first_next)]));
    assert!(group.report.pending.is_empty(), "{:?}", group.report);
    assert!(group.report.rejected.is_empty(), "{:?}", group.report);
    assert_eq!(group.pending_ids, BTreeSet::from([id(&second_next)]));
    assert_eq!(
        ids(&importer.app.scoped_room_runtime.peek_pending(room_id)),
        vec![id(&second_next)]
    );
}

/// PB-A (Phase B item 2): an admission in full mode judges and reports the
/// whole pending buffer, as every admission did before.
#[test]
fn a_full_admission_judges_and_reports_the_whole_buffer() {
    let owner = TestAccount::create("pb-a-full-owner");
    let importer = TestAccount::create("pb-a-full-importer");
    let (room_id, channels) = space_with_channels(&owner, &importer, &["first", "second"]);
    let first = send(&owner, room_id, channels[0], 2_000);
    let first_next = send(&owner, room_id, channels[0], 2_010);
    send(&owner, room_id, channels[1], 2_020);
    let second_next = send(&owner, room_id, channels[1], 2_030);
    let rooms = importer.app.scoped_rooms();
    rooms
        .admit_batch(
            room_id,
            vec![first_next.clone(), second_next.clone()],
            Vec::new(),
        )
        .unwrap();

    let report = rooms
        .admit_batch(room_id, vec![first.clone()], Vec::new())
        .unwrap();
    let admitted: BTreeSet<RoomOperationId> = report.admitted.iter().copied().collect();
    assert_eq!(admitted, BTreeSet::from([id(&first), id(&first_next)]));
    let pending: Vec<RoomOperationId> = report
        .pending
        .iter()
        .map(|pending| pending.operation_id)
        .collect();
    assert_eq!(pending, vec![id(&second_next)], "{report:?}");
}

/// PB-A (Phase B item 2, review M2): a wait no operation id names -- here
/// one whose index entry is gone, as for an operation missing more than the
/// index keeps -- is judged by no group it does not name; yet in a room with
/// no further traffic it is released within
/// [`registry::PENDING_SWEEP_INTERVAL`]: the group that judged the buffer in
/// part armed the room's trailing sweep.
#[tokio::test(start_paused = true)]
async fn a_quiet_room_releases_what_no_operation_names_within_the_sweep_interval() {
    let owner = TestAccount::create("pb-a-quiet-owner");
    let importer = TestAccount::create("pb-a-quiet-importer");
    let (room_id, channels) = space_with_channels(&owner, &importer, &["general"]);
    let message = send(&owner, room_id, channels[0], 2_000);
    let next = send(&owner, room_id, channels[0], 2_010);
    let rooms = importer.app.scoped_rooms();
    let runtime = &importer.app.scoped_room_runtime;
    let report = rooms
        .admit_batch(room_id, vec![next.clone()], Vec::new())
        .unwrap();
    assert_eq!(report.pending.len(), 1, "{report:?}");
    runtime.forget_pending_waits(room_id);
    let mut live = runtime.subscribe_live(room_id);
    let start = tokio::time::Instant::now();

    let group = rooms
        .admit_group(
            room_id,
            vec![pulled(vec![message.clone()])],
            AdmitMode::Woken,
        )
        .unwrap();
    assert_eq!(group.report.admitted, vec![id(&message)]);
    assert!(group.report.pending.is_empty(), "{:?}", group.report);
    assert_eq!(group.pending_ids, BTreeSet::from([id(&next)]));

    // Nothing else arrives: the room's trailing sweep releases it.
    loop {
        let admission = live.recv().await.expect("a live admission");
        let released = admission
            .operations
            .iter()
            .any(|operation| id(&operation.operation) == id(&next));
        if released {
            break;
        }
    }
    assert!(tokio::time::Instant::now() - start <= registry::PENDING_SWEEP_INTERVAL);
    let lane = lane_scope(&owner, room_id, channels[0]);
    let stored = authoring::find_scope_operation(importer.app.store(), lane, id(&next)).unwrap();
    assert!(stored.is_some());
}

/// PB-A (review M1): a buffered chain wakes whole once what it waits on
/// arrives -- not one link a pass -- so its admission's content step runs a
/// bounded number of passes, however long the chain.
#[tokio::test(start_paused = true)]
async fn a_buffered_chain_wakes_whole_in_a_bounded_number_of_passes() {
    const LINKS: u64 = 100;
    let owner = TestAccount::create("pb-a-chain-owner");
    let importer = TestAccount::create("pb-a-chain-importer");
    let (room_id, channels) = space_with_channels(&owner, &importer, &["general"]);
    for index in 0..=LINKS {
        send(&owner, room_id, channels[0], 2_000 + index);
    }
    // The lane whole: A1's anchors between the messages are links of the
    // chain too, and the buffered chain crosses them as it normally does.
    let lane = lane_scope(&owner, room_id, channels[0]);
    let mut chain = authoring::fetch_scope_operations(owner.app.store(), lane).unwrap();
    chain.sort_by_key(|operation| operation.unsigned.id_body.author_seq);
    // `space_with_channels` imported the lane's opening anchor; the buffered
    // chain starts at its first message and carries the anchors written with
    // it.
    let held: BTreeSet<_> = authoring::fetch_scope_operations(importer.app.store(), lane)
        .unwrap()
        .iter()
        .map(|operation| operation.unsigned.operation_id)
        .collect();
    chain.retain(|operation| !held.contains(&operation.unsigned.operation_id));
    let rooms = importer.app.scoped_rooms();
    let report = rooms
        .admit_batch(room_id, chain[1..].to_vec(), Vec::new())
        .unwrap();
    assert_eq!(report.pending.len(), chain.len() - 1, "{report:?}");

    let group = rooms
        .admit_group(
            room_id,
            vec![pulled(vec![chain[0].clone()])],
            AdmitMode::Woken,
        )
        .unwrap();
    assert_eq!(
        group.report.admitted.len(),
        chain.len(),
        "{:?}",
        group.report
    );
    assert!(group.pending_ids.is_empty());
    let passes = importer.app.scoped_room_runtime.content_passes();
    assert!(passes <= 2, "the chain took {passes} passes");
}

/// PB-A (Phase B item 2): governance a group stores may release content no
/// operation id says it waits on -- a grant, a membership, an epoch -- so a
/// group whose governance moved judges every buffered content operation
/// with its own.
#[tokio::test(start_paused = true)]
async fn a_governance_move_wakes_every_buffered_content_operation() {
    let owner = TestAccount::create("pb-a-moved-owner");
    let importer = TestAccount::create("pb-a-moved-importer");
    let (room_id, channels) = space_with_channels(&owner, &importer, &["general"]);
    let message = send(&owner, room_id, channels[0], 2_000);
    let next = send(&owner, room_id, channels[0], 2_010);
    let renamed = rename(&owner, room_id, "Renamed", 2_020);
    let rooms = importer.app.scoped_rooms();
    let report = rooms
        .admit_batch(room_id, vec![next.clone()], Vec::new())
        .unwrap();
    assert_eq!(report.pending.len(), 1, "{report:?}");
    importer
        .app
        .scoped_room_runtime
        .forget_pending_waits(room_id);
    let group = rooms
        .admit_group(
            room_id,
            vec![pulled(vec![message.clone()])],
            AdmitMode::Woken,
        )
        .unwrap();
    assert_eq!(group.pending_ids, BTreeSet::from([id(&next)]));

    let group = rooms
        .admit_group(
            room_id,
            vec![pulled(vec![renamed.clone()])],
            AdmitMode::Woken,
        )
        .unwrap();
    let admitted: BTreeSet<RoomOperationId> = group.report.admitted.iter().copied().collect();
    assert_eq!(
        admitted,
        BTreeSet::from([id(&renamed), id(&next)]),
        "{:?}",
        group.report
    );
    assert!(group.pending_ids.is_empty());
}

/// PB-A (Phase B item 2): an admission that judged part of the buffer
/// replaces the entries it judged in place, adds what newly waits at the
/// end and removes what no longer waits, and the wake-up index follows.
#[test]
fn a_partial_admission_changes_only_what_it_judged_and_the_index_follows() {
    let owner = TestAccount::create("pb-a-apply-owner");
    let (room_id, template) = verified_entry(&owner);
    let runtime = registry::ScopedRoomRuntime::default();
    let buffered = vec![
        entry(&template, 0, &[]),
        entry(&template, 1, &[10]),
        entry(&template, 2, &[]),
    ];
    assert!(runtime.set_pending(room_id, buffered).is_empty());
    let woken = runtime.pending_woken_by(room_id, [synthetic(10)].iter());
    assert_eq!(ids(&woken), vec![synthetic(1)]);

    // 0 was admitted, 1 now waits on 11, and 3 newly waits.
    let touched = BTreeSet::from([synthetic(0), synthetic(1), synthetic(3)]);
    let updated = vec![entry(&template, 3, &[]), entry(&template, 1, &[11])];
    let applied = runtime.apply_pending(room_id, &touched, updated, &BTreeSet::new());
    assert!(applied.dependency_dropped.is_empty() && applied.trimmed.is_empty());
    assert!(applied.overflowed.is_empty());
    let expected = vec![synthetic(1), synthetic(2), synthetic(3)];
    assert_eq!(ids(&runtime.peek_pending(room_id)), expected);
    let expected_ids: BTreeSet<RoomOperationId> = expected.iter().copied().collect();
    assert_eq!(applied.ids, expected_ids);
    assert!(
        runtime
            .pending_woken_by(room_id, [synthetic(10)].iter())
            .is_empty()
    );
    let woken = runtime.pending_woken_by(room_id, [synthetic(11)].iter());
    assert_eq!(ids(&woken), vec![synthetic(1)]);
}

/// PB-A (Phase B item 2): what waits on an operation an admission dropped
/// leaves the buffer with it, and so does what waits on that in turn, each
/// as dropped with what it waited on.
#[test]
fn a_dropped_operation_takes_what_waits_on_it_along() {
    let owner = TestAccount::create("pb-a-cascade-owner");
    let (room_id, template) = verified_entry(&owner);
    let runtime = registry::ScopedRoomRuntime::default();
    let buffered = vec![
        entry(&template, 0, &[100]),
        entry(&template, 1, &[0]),
        entry(&template, 2, &[1]),
        entry(&template, 3, &[]),
    ];
    assert!(runtime.set_pending(room_id, buffered).is_empty());

    let dropped = BTreeSet::from([synthetic(100)]);
    let applied = runtime.apply_pending(room_id, &dropped, Vec::new(), &dropped);
    assert_eq!(
        applied.dependency_dropped,
        vec![
            (synthetic(0), synthetic(100)),
            (synthetic(1), synthetic(0)),
            (synthetic(2), synthetic(1)),
        ]
    );
    assert_eq!(applied.ids, BTreeSet::from([synthetic(3)]));
    assert!(applied.overflowed.is_empty());
    assert_eq!(runtime.pending_drops(room_id), 3);
}

/// PB-A (Phase B item 2): past its bound the buffer drops its oldest entries
/// with what waits on them, and hands back those whose signature verified,
/// for repair, as a whole-buffer admission trims it.
#[test]
fn the_buffer_trims_its_oldest_past_its_bound_with_what_waits_on_them() {
    let owner = TestAccount::create("pb-a-trim-owner");
    let (room_id, template) = verified_entry(&owner);
    let runtime = registry::ScopedRoomRuntime::default();
    let bound = registry::MAX_PENDING_IMPORT_OPERATIONS;
    let full: Vec<registry::PendingScopedOperation> = (0..bound)
        .map(|n| {
            let waits_on: &[usize] = if n == 1 { &[0] } else { &[] };
            entry(&template, n, waits_on)
        })
        .collect();
    assert!(runtime.set_pending(room_id, full).is_empty());

    let newest = BTreeSet::from([synthetic(bound)]);
    let updated = vec![entry(&template, bound, &[])];
    let applied = runtime.apply_pending(room_id, &newest, updated, &BTreeSet::new());
    assert_eq!(applied.trimmed, vec![synthetic(0)]);
    assert_eq!(
        applied.dependency_dropped,
        vec![(synthetic(1), synthetic(0))]
    );
    let overflowed: Vec<RoomOperationId> = applied
        .overflowed
        .iter()
        .map(|(operation, _)| operation.unsigned.operation_id)
        .collect();
    assert_eq!(overflowed, vec![synthetic(0), synthetic(1)]);
    assert_eq!(applied.ids.len(), bound - 1);
    assert!(applied.ids.contains(&synthetic(bound)));
    assert!(!applied.ids.contains(&synthetic(1)));
}

/// The commitment of a message `owner` sends in a new channel of `room_id`,
/// to bear made-up ciphertext.
fn message_commitment(owner: &TestAccount, room_id: RoomId) -> ChannelObjectCommitment {
    let rooms = owner.app.scoped_rooms();
    let channel_id = rooms
        .create_channel(owner.device(), room_id, "general", 1_100)
        .expect("create a channel");
    rooms
        .ensure_writer_lane(owner.device(), room_id, channel_id, 1_110)
        .expect("open the owner's writer lane");
    let message = send(owner, room_id, channel_id, 1_120);
    decode_scoped_channel_publication(&message)
        .expect("a message's publication decodes")
        .commitment
}

/// PB-A (review m10): past its object bound the buffer drops its oldest
/// entries, whole, and hands back those whose signature verified, for
/// repair, as an admission of the whole buffer evicts them. Each entry
/// carries a quarter of the bound, so four fit and a fifth evicts one,
/// whatever the channel object limit is.
#[test]
fn the_buffer_evicts_its_oldest_past_its_object_bound() {
    const QUARTER: usize = registry::MAX_PENDING_IMPORT_OBJECT_BYTES / 4;
    let owner = TestAccount::create("pb-a-evict-owner");
    let (room_id, template) = verified_entry(&owner);
    let commitment = message_commitment(&owner, room_id);
    let bearing = |n: usize| {
        let mut bearing_entry = entry(&template, n, &[]);
        bearing_entry.objects = vec![RoomScopedAdmissionObject {
            commitment: commitment.clone(),
            ciphertext: vec![0; QUARTER],
        }];
        bearing_entry
    };
    let runtime = registry::ScopedRoomRuntime::default();
    let buffered: Vec<registry::PendingScopedOperation> = (0..3).map(&bearing).collect();
    assert!(runtime.set_pending(room_id, buffered).is_empty());

    let touched = BTreeSet::from([synthetic(3), synthetic(4)]);
    let updated = vec![bearing(3), bearing(4)];
    let applied = runtime.apply_pending(room_id, &touched, updated, &BTreeSet::new());
    let evicted: Vec<RoomOperationId> = applied
        .overflowed
        .iter()
        .map(|(operation, _)| operation.unsigned.operation_id)
        .collect();
    assert_eq!(evicted, vec![synthetic(0)]);
    let held: BTreeSet<RoomOperationId> = (1..5).map(synthetic).collect();
    assert_eq!(applied.ids, held);
    assert_eq!(runtime.pending_drops(room_id), 1);
}
