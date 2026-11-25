//! In-process tests of the content index writer (ADR 0055 plan slice S46d,
//! `super::index`): the S46 design's tests 6, 8, 9, 11 and 13. Accounts
//! exchange operations with [`super::ScopedRoomUseCases::import_operations`]
//! and `admit_batch`, so every admission step is explicit; no session or
//! runtime runs, so every test authors against small constants. The index a
//! device holds is compared with a rebuild of it from the operations it
//! stores alone (`index::rebuild`). `TestAccount` and the fixtures are
//! trimmed copies of `content_fold_tests.rs`' own, per `history_tests.rs`'
//! doc comment about copying rather than sharing helpers across sibling test
//! modules.

use super::index::PermissionTarget;
use std::{collections::BTreeSet, sync::Arc};

use hub_core::{
    bounded::{BoundedBytes, BoundedVec},
    channel_object::derive_channel_object_commitment_digest,
    channel_publication::decode_scoped_channel_publication,
    codec::encode_canonical_body,
    ids::{
        AccountId, ChannelKeyEpochId, DeviceId, RoomChannelId, RoomId, RoomMessageId,
        RoomOperationId,
    },
    room_operation::RoomOperationKind,
    room_scope::{RoomScopeIdBody, RoomScopedWriterLaneIdBody},
    room_scoped_operation::{
        RoomScopedOperationIdBody, RoomScopedOperationUnsigned, SignedRoomScopedOperation,
        derive_room_scoped_operation_id,
    },
    room_scoped_writer::{
        RoomScopedSegmentIdBody, RoomScopedWriterActionKind, RoomScopedWriterOpenedAction,
        RoomScopedWriterOpenedExtensions,
    },
    wire::WireVersion,
};
use hub_crypto::{ChannelEpochKey, DeviceKeyBundle, OsEntropy, VaultPassword};
use hub_room::{GovernanceView, ScopedChannelHistory, ScopedRejectReason};
use hub_store::{LocalIdentity, RoomScopedAdmissionObject, RoomScopedIndexTable};

use crate::{HubApp, InitialVaultProtector, UnlockedLocalDevice};

use super::{
    ScopedAdmissionReport,
    admission::ScopedAdmissionRejectReason,
    authoring, derived, epoch_rotation, governance,
    index::{self, ContentStanding},
    projection::ScopedMessagePageRequest,
    reaction_states,
};

const THUMBS_UP: &str = "\u{1f44d}";

#[path = "equivocation_peer_tests.rs"]
mod equivocation_peer_tests;
#[path = "moderation_log_tests.rs"]
mod moderation_log_tests;
#[path = "targeted_invites_tests.rs"]
mod targeted_invites_tests;

/// One locally created account plus its data directory, closed over its own
/// `HubApp`.
struct TestAccount {
    _dir: tempfile::TempDir,
    app: Arc<HubApp>,
    identity: LocalIdentity,
    unlocked: UnlockedLocalDevice,
}

impl TestAccount {
    fn create(password: &str) -> Self {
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
        // These tests send in bursts to exercise the index; the pacing rules
        // have tests of their own (`moderation_scale_tests`).
        app.scoped_room_runtime.index_knobs().pace_freely();
        Self {
            _dir: dir,
            app,
            identity,
            unlocked,
        }
    }

    fn device(&self) -> &DeviceKeyBundle {
        self.unlocked.signing_device()
    }

    fn account_id(&self) -> AccountId {
        self.identity.account_id()
    }
}

/// The channel object `operation`'s publication names, as `holder` holds
/// it: none for an operation that is no `MESSAGE`.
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

/// Imports `operations` of `from` into `to`, with their channel objects,
/// requires nothing to be rejected and returns the report.
fn import(
    from: &TestAccount,
    to: &TestAccount,
    room_id: RoomId,
    operations: Vec<SignedRoomScopedOperation>,
) -> ScopedAdmissionReport {
    let objects = operations
        .iter()
        .filter_map(|operation| object_of(from, operation))
        .collect();
    let report = to
        .app
        .scoped_rooms()
        .import_operations(room_id, operations, objects)
        .expect("import the operations");
    assert!(report.rejected.is_empty(), "import rejected: {report:?}");
    report
}

/// Imports `from`'s whole `scope` into `to` (see [`import`]).
fn import_scope(
    from: &TestAccount,
    to: &TestAccount,
    room_id: RoomId,
    scope: RoomScopeIdBody,
) -> ScopedAdmissionReport {
    let operations = authoring::fetch_scope_operations(from.app.store(), scope)
        .expect("read the source scope's operations");
    import(from, to, room_id, operations)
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

/// `member` joins `room_id` through an invite by `owner`. Consumes `at_ms
/// ..= at_ms + 20`.
fn join(owner: &TestAccount, member: &TestAccount, room_id: RoomId, at_ms: u64) {
    let owner_rooms = owner.app.scoped_rooms();
    let member_rooms = member.app.scoped_rooms();
    let ticket = owner_rooms
        .invite(owner.device(), room_id, member.account_id(), at_ms)
        .expect("invite the member");
    import_scope(owner, member, room_id, authoring::space_scope(room_id));
    let request = member_rooms
        .request_join(member.device(), &ticket, at_ms + 10)
        .expect("build join request");
    let acceptance = member_rooms
        .accept_join(member.device(), &ticket, request, at_ms + 20)
        .expect("the member accepts the invite");
    let acceptance_id = acceptance.unsigned.operation_id;
    let report = owner_rooms
        .import_operations(room_id, vec![acceptance], Vec::new())
        .expect("the owner imports the acceptance");
    assert!(report.admitted.contains(&acceptance_id), "{report:?}");
    import_scope(owner, member, room_id, authoring::space_scope(room_id));
}

/// A Space `owner` created with `member` in it and one open channel, whose
/// key reached both -- `member` holds the owner's lane, which carries it
/// (ADR 0055 plan slice S46a); `observers` hold the authorities of both and
/// nothing of the Space. Consumes `1_000 ..= 1_040`.
fn room_with_member(
    owner: &TestAccount,
    member: &TestAccount,
    observers: &[&TestAccount],
) -> (RoomId, RoomChannelId) {
    let room_id = owner
        .app
        .scoped_rooms()
        .create_space(owner.device(), "Space", 1_000)
        .expect("create space")
        .room_id;
    let mut everyone = vec![owner, member];
    everyone.extend_from_slice(observers);
    register_all(&everyone, room_id);
    join(owner, member, room_id, 1_010);
    let channel_id = owner
        .app
        .scoped_rooms()
        .create_channel(owner.device(), room_id, "general", 1_040)
        .expect("create channel");
    import_governance(owner, member, room_id, channel_id);
    import_lanes_of(owner, member, room_id, channel_id, owner.account_id());
    (room_id, channel_id)
}

/// Has `to` hold `from`'s Space scope and `channel_id`'s authority scope.
fn import_governance(
    from: &TestAccount,
    to: &TestAccount,
    room_id: RoomId,
    channel_id: RoomChannelId,
) {
    import_scope(from, to, room_id, authoring::space_scope(room_id));
    import_scope(
        from,
        to,
        room_id,
        authoring::channel_scope(room_id, channel_id),
    );
    let has_cuts = [
        authoring::space_scope(room_id),
        authoring::channel_scope(room_id, channel_id),
    ]
    .into_iter()
    .flat_map(|scope| authoring::fetch_scope_operations(from.app.store(), scope).unwrap())
    .any(|operation| {
        hub_core::room_scoped_governance::decode_governance_record(&operation)
            .is_ok_and(|record| record.action.ext.automatic_cut.is_some())
    });
    if has_cuts {
        super::test_support::finish_deferred_index(&from.app, room_id);
        super::automatic_cuts::copy_for_tests(&from.app, &to.app, room_id, true);
    }
}

/// Every operation `holder` holds in the writer lanes of `channel_id` that
/// `author` writes.
fn lane_operations_of(
    holder: &TestAccount,
    room_id: RoomId,
    channel_id: RoomChannelId,
    author: AccountId,
) -> Vec<SignedRoomScopedOperation> {
    let mut operations = Vec::new();
    for lane in authoring::channel_writer_scopes(&holder.app, room_id, channel_id)
        .expect("list the channel's writer lanes")
    {
        if lane.subject_account_id == Some(author) {
            operations.extend(
                authoring::fetch_scope_operations(holder.app.store(), lane)
                    .expect("read the lane's operations"),
            );
        }
    }
    operations
}

/// Imports into `to` every operation of `author`'s lanes of `channel_id`
/// `from` holds.
fn import_lanes_of(
    from: &TestAccount,
    to: &TestAccount,
    room_id: RoomId,
    channel_id: RoomChannelId,
    author: AccountId,
) -> ScopedAdmissionReport {
    import(
        from,
        to,
        room_id,
        lane_operations_of(from, room_id, channel_id, author),
    )
}

/// A Space `owner` created with `members` in it, and `channels` open
/// channels whose governance every member holds.
fn space_with_members(
    owner: &TestAccount,
    members: &[&TestAccount],
    channels: usize,
    at_ms: u64,
) -> (RoomId, Vec<RoomChannelId>) {
    let room_id = owner
        .app
        .scoped_rooms()
        .create_space(owner.device(), "Space", at_ms)
        .expect("create space")
        .room_id;
    let mut everyone: Vec<&TestAccount> = vec![owner];
    everyone.extend(members.iter().copied());
    register_all(&everyone, room_id);
    for (index, member) in members.iter().enumerate() {
        join(owner, member, room_id, at_ms + 100 + 100 * index as u64);
    }
    for member in members {
        import_scope(owner, member, room_id, authoring::space_scope(room_id));
    }
    let mut channel_ids = Vec::with_capacity(channels);
    for index in 0..channels {
        let channel_id = owner
            .app
            .scoped_rooms()
            .create_channel(
                owner.device(),
                room_id,
                &format!("c{index}"),
                at_ms + 2_000 + 10 * index as u64,
            )
            .expect("create channel");
        for member in members {
            import_governance(owner, member, room_id, channel_id);
            import_lanes_of(owner, member, room_id, channel_id, owner.account_id());
        }
        channel_ids.push(channel_id);
    }
    (room_id, channel_ids)
}

/// Reconciles every permission chunk under the room owner.
fn settle_permissions(holder: &TestAccount, room_id: RoomId) {
    let owner = holder.app.scoped_rooms().room_owner(room_id).unwrap();
    let _guard = owner.lock().unwrap();
    for _ in 0..10_000 {
        let chunk = index::reconcile_permission_chunk(&holder.app, room_id).unwrap();
        if !chunk.pending {
            return;
        }
    }
    panic!("permission work did not settle");
}

/// Reconciles every permission chunk of a store whose account need not be
/// unlocked, under the room owner.
fn settle_app(app: &Arc<HubApp>, room_id: RoomId) {
    let owner = app.scoped_rooms().room_owner(room_id).unwrap();
    let _guard = owner.lock().unwrap();
    for _ in 0..10_000 {
        let chunk = index::reconcile_permission_chunk(app, room_id).unwrap();
        if !chunk.pending {
            return;
        }
    }
    panic!("permission work did not settle");
}

/// The rows the old Space-wide walk and the subject path must agree on.
fn permission_rows(
    store: &hub_store::Store,
) -> std::collections::BTreeMap<(RoomScopedIndexTable, Vec<u8>), Vec<u8>> {
    let tables = [
        RoomScopedIndexTable::Content,
        RoomScopedIndexTable::Chains,
        RoomScopedIndexTable::Fingerprints,
        RoomScopedIndexTable::LossSnapshots,
        RoomScopedIndexTable::Timeline,
        RoomScopedIndexTable::ReactionStates,
        RoomScopedIndexTable::ReactionReactors,
        RoomScopedIndexTable::ReactionChips,
        RoomScopedIndexTable::UnreadCounters,
    ];
    let mut rows = std::collections::BTreeMap::new();
    for table in tables {
        for (key, value) in store
            .room_scoped_index_range(table, &[], &[u8::MAX; 256], usize::MAX)
            .expect("read the index table")
        {
            rows.insert((table, key), value);
        }
    }
    rows
}

fn copy_tree(from: &std::path::Path, to: &std::path::Path) {
    std::fs::create_dir_all(to).unwrap();
    for entry in std::fs::read_dir(from).unwrap() {
        let entry = entry.unwrap();
        let target = to.join(entry.file_name());
        if entry.file_type().unwrap().is_dir() {
            copy_tree(&entry.path(), &target);
        } else {
            std::fs::copy(entry.path(), target).unwrap();
        }
    }
}

/// A closed copy of `account`'s store, opened again with no device.
fn copied_store(account: TestAccount) -> (tempfile::TempDir, Arc<HubApp>) {
    let TestAccount { _dir, app, .. } = account;
    drop(app);
    let directory = tempfile::tempdir().unwrap();
    copy_tree(_dir.path(), directory.path());
    let app = Arc::new(HubApp::open(Some(directory.path())).unwrap());
    (directory, app)
}

/// One message of one channel, as a test names it.
#[derive(Clone, Copy)]
struct Message {
    room_id: RoomId,
    channel_id: RoomChannelId,
    message_id: RoomMessageId,
    create_operation_id: RoomOperationId,
}

/// Sends `text` in `channel_id` as `author`, opening its writer lane first.
fn send(
    author: &TestAccount,
    room_id: RoomId,
    channel_id: RoomChannelId,
    text: &str,
    now_ms: u64,
) -> Message {
    let scoped = author.app.scoped_rooms();
    scoped
        .ensure_writer_lane(author.device(), room_id, channel_id, now_ms)
        .expect("open the author's writer lane");
    let sent = scoped
        .send_text(author.device(), room_id, channel_id, text, now_ms)
        .expect("send a message");
    Message {
        room_id,
        channel_id,
        message_id: sent.message_id,
        create_operation_id: sent.operation_id,
    }
}

/// The membership incarnation `account_id` holds in `holder`'s Space state.
fn membership(holder: &TestAccount, room_id: RoomId, account_id: AccountId) -> RoomOperationId {
    governance::state(&holder.app, room_id)
        .expect("read the Space's governance")
        .membership(account_id)
        .expect("the account is a member")
}

/// Asserts that `holder`'s content index for `room_id` has no fallout
/// queued and equals a rebuild of it from what `holder` stores alone
/// (design section 8.1, I7).
fn assert_index_rebuilds(holder: &TestAccount, room_id: RoomId, context: &str) {
    assert_app_index_rebuilds(&holder.app, room_id, context);
}

/// [`assert_index_rebuilds`] for a store opened without a [`TestAccount`],
/// such as a copied store.
fn assert_app_index_rebuilds(app: &Arc<HubApp>, room_id: RoomId, context: &str) {
    let store = app.store();
    assert!(
        index::fallout_empty(store, room_id).expect("read the fallout queue"),
        "{context}: fallout still queued"
    );
    let rows = index::index_rows(store).expect("read the index");
    let rebuilt = index::rebuild(app, room_id).expect("rebuild the index");
    assert!(!rows.is_empty(), "{context}: the index holds rows");
    if rows != rebuilt {
        use std::collections::BTreeMap;
        let by_table = |m: &std::collections::BTreeMap<
            (hub_store::RoomScopedIndexTable, Vec<u8>),
            Vec<u8>,
        >| {
            let mut out: BTreeMap<String, usize> = BTreeMap::new();
            for (table, _) in m.keys() {
                *out.entry(format!("{table:?}")).or_default() += 1;
            }
            out
        };
        let mut diffs: BTreeMap<String, (usize, usize, usize)> = BTreeMap::new();
        for (key, value) in &rows {
            let entry = diffs.entry(format!("{:?}", key.0)).or_default();
            match rebuilt.get(key) {
                Some(other) if other == value => {}
                Some(_) => entry.1 += 1,
                None => entry.0 += 1,
            }
        }
        for key in rebuilt.keys() {
            if !rows.contains_key(key) {
                diffs.entry(format!("{:?}", key.0)).or_default().2 += 1;
            }
        }
        eprintln!("COUNTS left={:?}", by_table(&rows));
        eprintln!("COUNTS right={:?}", by_table(&rebuilt));
        eprintln!("DIFFS {diffs:?}");
    }
    assert_eq!(rows, rebuilt, "{context}: index differs from its rebuild");
}

/// `operation_id`'s standing as `holder`'s content row holds it.
fn standing(holder: &TestAccount, operation_id: RoomOperationId) -> ContentStanding {
    index::stored_standing(holder.app.store(), operation_id)
        .expect("read the content row")
        .expect("the operation is stored")
}

/// Design test 6 (ADR 0055 plan slice S46d): a third device that receives a
/// channel's lanes in the wrong order -- a member's reaction, reply, edit
/// and a reaction to a message it has not received yet before the owner's
/// messages and the moderator's tombstone -- and then a kick mid-stream,
/// with the member's message written after it, holds at every step an index
/// equal to a rebuild of it from what it stores, and so does the owner.
#[test]
fn index_incremental_equals_rebuild() {
    let owner = TestAccount::create("s46d-rebuild-owner");
    let member = TestAccount::create("s46d-rebuild-member");
    let third = TestAccount::create("s46d-rebuild-third");
    let (room_id, channel_id) = room_with_member(&owner, &member, &[&third]);
    let rooms = |account: &TestAccount| account.app.scoped_rooms();
    let first = send(&owner, room_id, channel_id, "first", 1_100);
    let second = send(&owner, room_id, channel_id, "second", 1_110);
    import_lanes_of(&owner, &member, room_id, channel_id, owner.account_id());

    for message in [first, second] {
        rooms(&member)
            .set_reaction(
                member.device(),
                message.room_id,
                message.channel_id,
                message.message_id,
                THUMBS_UP,
                true,
                1_200,
            )
            .expect("react");
    }
    let reply = send(&member, room_id, channel_id, "reply", 1_210);
    rooms(&member)
        .edit_text(
            member.device(),
            room_id,
            channel_id,
            reply.create_operation_id,
            "reply, edited",
            &[],
            1_220,
        )
        .expect("edit the reply");
    import_lanes_of(&member, &owner, room_id, channel_id, member.account_id());
    let doomed = send(&member, room_id, channel_id, "doomed", 1_230);
    import_lanes_of(&member, &owner, room_id, channel_id, member.account_id());
    rooms(&owner)
        .delete_message(
            owner.device(),
            room_id,
            channel_id,
            doomed.create_operation_id,
            1_300,
        )
        .expect("the owner deletes the member's message");
    send(&owner, room_id, channel_id, "third", 1_310);
    assert_index_rebuilds(&owner, room_id, "owner");

    import_governance(&owner, &third, room_id, channel_id);
    import_lanes_of(&member, &third, room_id, channel_id, member.account_id());
    assert_index_rebuilds(&third, room_id, "the member's lane first");
    import_lanes_of(&owner, &third, room_id, channel_id, owner.account_id());
    assert_index_rebuilds(&third, room_id, "then the owner's");
    assert_eq!(
        standing(&third, doomed.create_operation_id),
        ContentStanding::Effective
    );

    rooms(&owner)
        .kick_member(owner.device(), room_id, member.account_id(), 2_000)
        .expect("the owner kicks the member");
    assert_index_rebuilds(&owner, room_id, "the owner after the kick");
    let late = send(&member, room_id, channel_id, "after the kick", 2_100);
    import_governance(&owner, &third, room_id, channel_id);
    assert_index_rebuilds(&third, room_id, "the kick");
    import_lanes_of(&member, &third, room_id, channel_id, member.account_id());
    assert_index_rebuilds(&third, room_id, "the member's message after the kick");
    assert_eq!(
        standing(&third, late.create_operation_id),
        ContentStanding::NoEffect(ScopedRejectReason::AfterDenialCutoff)
    );
    assert_eq!(
        standing(&third, reply.create_operation_id),
        ContentStanding::Effective
    );
}

/// Design test 7 (design section 8.3, item 7): two stores fed the same
/// content and governance in different orders and batch splits -- a member
/// kicked mid-stream (the owner having held only its first message, so the
/// kick's channel record keeps that one and denies its second), an edited
/// message, a deleted one, a reaction, and (store B's own path) the same
/// member's whole chain held once the kick's Space record lands while its
/// channel record has not, released once that arrives too -- read equal
/// pages, badges, search results and marks.
#[test]
fn shown_state_converges() {
    let owner = TestAccount::create("s46e2-converge-owner");
    let member = TestAccount::create("s46e2-converge-member");
    let store_a = TestAccount::create("s46e2-converge-a");
    let store_b = TestAccount::create("s46e2-converge-b");
    let room_id = owner
        .app
        .scoped_rooms()
        .create_space(owner.device(), "Space", 1_000)
        .expect("create space")
        .room_id;
    register_all(&[&owner, &member, &store_a, &store_b], room_id);
    join(&owner, &member, room_id, 1_010);
    join(&owner, &store_a, room_id, 1_040);
    join(&owner, &store_b, room_id, 1_070);
    let channel_id = owner
        .app
        .scoped_rooms()
        .create_channel(owner.device(), room_id, "general", 1_100)
        .expect("create channel");
    // The member only has the Space scope from its own `join`, which
    // predates the channel; without the channel's own scope too (the exact
    // delivery `room_with_member` itself makes) it holds no access and
    // cannot open its writer lane below. The channel's key rides the
    // owner's lane (ADR 0055 plan slice S46a).
    import_governance(&owner, &member, room_id, channel_id);
    import_lanes_of(&owner, &member, room_id, channel_id, owner.account_id());

    // The member's first message the owner holds before kicking (kept by
    // the kick's cutoff) and a second it never holds until after (denied).
    let kept_member_message = send(&member, room_id, channel_id, "member says hi", 1_200);
    import_lanes_of(&member, &owner, room_id, channel_id, member.account_id());
    send(&member, room_id, channel_id, "gone", 1_210);

    // The owner's own messages: one later edited, one later deleted, the
    // first also reacted to.
    let edited = send(&owner, room_id, channel_id, "kept-edit", 1_300);
    let deleted = send(&owner, room_id, channel_id, "kept-delete", 1_310);
    owner
        .app
        .scoped_rooms()
        .set_reaction(
            owner.device(),
            room_id,
            channel_id,
            edited.message_id,
            THUMBS_UP,
            true,
            1_320,
        )
        .expect("react");
    owner
        .app
        .scoped_rooms()
        .edit_text(
            owner.device(),
            room_id,
            channel_id,
            edited.create_operation_id,
            "kept-edit, revised",
            &[],
            1_330,
        )
        .expect("edit");
    owner
        .app
        .scoped_rooms()
        .delete_message(
            owner.device(),
            room_id,
            channel_id,
            deleted.create_operation_id,
            1_340,
        )
        .expect("delete");

    // Store B's own order starts here, before the kick even exists: the
    // channel's pre-kick scope, then content split across several small
    // imports (so the member's messages land while this store still thinks
    // the member is a channel member in good standing).
    import_scope(
        &owner,
        &store_b,
        room_id,
        authoring::channel_scope(room_id, channel_id),
    );
    // Each lane's own `OPENED` is its first stored operation, ahead of any
    // content -- one more than the content alone, on both lanes. The owner's
    // lane also holds the `KEYS_SEALED_V2` that sealed the channel's first key
    // to every member (ADR 0055 plan slice S46a: `create_channel` opened it
    // for that).
    let member_ops = lane_operations_of(&member, room_id, channel_id, member.account_id());
    assert_eq!(
        member_ops.len(),
        3,
        "the lane's own OPENED plus the member's two messages"
    );
    let owner_ops = lane_operations_of(&owner, room_id, channel_id, owner.account_id());
    assert_eq!(
        owner_ops.len(),
        6,
        "the lane's OPENED and KEYS_SEALED_V2 plus two creates, an edit, a tombstone"
    );
    import(&member, &store_b, room_id, member_ops[..2].to_vec());
    import(&owner, &store_b, room_id, owner_ops[..3].to_vec());
    import(&member, &store_b, room_id, member_ops[2..].to_vec());
    import(&owner, &store_b, room_id, owner_ops[3..].to_vec());

    // The governance change mid-stream: the owner kicks the member. Its
    // channel record keeps what the owner already held (the first message)
    // and denies the rest.
    owner
        .app
        .scoped_rooms()
        .kick_member(owner.device(), room_id, member.account_id(), 2_000)
        .expect("kick the member");
    super::test_support::finish_deferred_index(&owner.app, room_id);

    // Store A: governance fully caught up first -- the kick's Space and
    // channel records arrive together -- then each writer lane whole. The
    // member's chain is never held: its content is denied or kept outright
    // the first time it is judged.
    import_governance(&owner, &store_a, room_id, channel_id);
    import_lanes_of(&member, &store_a, room_id, channel_id, member.account_id());
    import_lanes_of(&owner, &store_a, room_id, channel_id, owner.account_id());

    // Store B's own order finishes here: the kick's Space record alone --
    // holding the member's whole chain, since store B's channel scope is
    // still the pre-kick one, exactly as
    // `a_hold_writes_no_rows_and_a_snapshot_ignores_what_arrived_during_it`
    // proves -- and only then its channel record, releasing the hold onto
    // the same kept/denied split store A saw directly. Design section 8.1's
    // guarantee is that none of this changes what finally shows.
    import_scope(&owner, &store_b, room_id, authoring::space_scope(room_id));
    import_scope(
        &owner,
        &store_b,
        room_id,
        authoring::channel_scope(room_id, channel_id),
    );

    // #51: the reaction is a state of its own, out of the lanes.
    move_states(&owner, &store_b, room_id, channel_id);
    move_states(&owner, &store_a, room_id, channel_id);
    for store in [&store_a, &store_b] {
        super::automatic_cuts::copy_for_tests(&owner.app, &store.app, room_id, true);
        // Offers made while permission work stands are intentionally dropped.
        // A real session's reaction digest reoffers these same signed states
        // once the target's history can be checked; copy that retry here.
        move_states(&owner, store, room_id, channel_id);
        for _ in 0..128 {
            if store
                .app
                .scoped_rooms()
                .run_decrypt_chunk(store.device(), room_id)
                .unwrap()
                .emptied
            {
                break;
            }
        }
        assert_index_rebuilds(store, room_id, "a converged store");
    }

    let page = |store: &TestAccount| {
        let mut page = store
            .app
            .scoped_rooms()
            .messages(
                store.device(),
                room_id,
                channel_id,
                ScopedMessagePageRequest {
                    before: None,
                    limit: 50,
                },
            )
            .expect("read the page");
        // When each store first held a message is its own (#37), not shown state.
        for message in &mut page.messages {
            message.received_at_ms = None;
        }
        page
    };
    let page_a = page(&store_a);
    let page_b = page(&store_b);
    assert_eq!(page_a.messages, page_b.messages);
    let reactions = &page_a
        .messages
        .iter()
        .find(|message| message.create_operation_id == edited.create_operation_id)
        .unwrap()
        .reactions;
    assert_eq!(reactions.len(), 1, "the unrevoked reactor still counts");
    assert_eq!(reactions[0].emoji, THUMBS_UP);
    assert_eq!(reactions[0].count, 1);
    assert_eq!(
        page_a
            .messages
            .iter()
            .map(|message| message.create_operation_id)
            .collect::<Vec<_>>(),
        vec![
            deleted.create_operation_id,
            edited.create_operation_id,
            kept_member_message.create_operation_id,
        ],
        "the member's second message never shows; newest first: {:?}",
        page_a.messages
    );

    let badge = |store: &TestAccount| -> u32 {
        store
            .app
            .scoped_rooms()
            .channels(room_id)
            .expect("list channels")
            .into_iter()
            .find(|summary| summary.channel_id == channel_id)
            .expect("channel listed")
            .unread_count
    };
    assert_eq!(badge(&store_a), badge(&store_b));
    assert_eq!(badge(&store_a), 3, "every shown message, no marker yet");

    let search = |store: &TestAccount| {
        let mut search = store
            .app
            .scoped_rooms()
            .search_messages(store.device(), room_id, channel_id, "kept", None, 10)
            .expect("search");
        for message in &mut search.results {
            message.received_at_ms = None;
        }
        search
    };
    let search_a = search(&store_a);
    let search_b = search(&store_b);
    assert_eq!(search_a.results, search_b.results);
    assert_eq!(
        search_a
            .results
            .iter()
            .map(|message| message.create_operation_id)
            .collect::<Vec<_>>(),
        vec![edited.create_operation_id],
        "the deleted message never matches: {:?}",
        search_a.results
    );

    store_a
        .app
        .scoped_rooms()
        .mark_channel_read(room_id, channel_id, deleted.create_operation_id)
        .expect("store a marks read");
    store_b
        .app
        .scoped_rooms()
        .mark_channel_read(room_id, channel_id, deleted.create_operation_id)
        .expect("store b marks read");
    assert_eq!(badge(&store_a), badge(&store_b));
    assert_eq!(
        badge(&store_a),
        0,
        "the newest shown message covers every one"
    );
}

/// A member with a lane of `kept` messages the owner holds, then `unseen`
/// more only `third` holds, and the owner's kick of it, whose channel
/// record keeps what the owner held. Returns the room, the channel, the
/// kick and the member's messages the owner did not hold.
struct KickedMember {
    room_id: RoomId,
    channel_id: RoomChannelId,
    kick: RoomOperationId,
    unseen: Vec<RoomOperationId>,
}

fn kicked_member(
    owner: &TestAccount,
    member: &TestAccount,
    third: &TestAccount,
    kept: u64,
    unseen: u64,
) -> KickedMember {
    let (room_id, channel_id) = room_with_member(owner, member, &[third]);
    for index in 0..kept {
        send(member, room_id, channel_id, "seen", 1_100 + index);
    }
    import_lanes_of(member, owner, room_id, channel_id, member.account_id());
    let mut later = Vec::new();
    for index in 0..unseen {
        let message = send(member, room_id, channel_id, "unseen", 1_200 + index);
        later.push(message.create_operation_id);
    }
    import_governance(owner, third, room_id, channel_id);
    import_lanes_of(member, third, room_id, channel_id, member.account_id());
    let kick = owner
        .app
        .scoped_rooms()
        .kick_member(owner.device(), room_id, member.account_id(), 2_000)
        .expect("the owner kicks the member");
    super::test_support::finish_deferred_index(&owner.app, room_id);
    KickedMember {
        room_id,
        channel_id,
        kick,
        unseen: later,
    }
}

/// Design test 8, cost (ADR 0055 plan slice S46d, design section 5.8): a
/// kick whose channel record cuts content a device stored re-judges it in
/// bounded transactions -- the admission's own at most its first chunk of
/// fallout, every drain transaction at most its budget and the cursor or
/// task row beside it -- touching only the cut suffix, and leaves an index
/// equal to its rebuild.
#[test]
fn a_kick_re_judges_the_cut_suffix_in_bounded_transactions() {
    let owner = TestAccount::create("s46d-cost-owner");
    let member = TestAccount::create("s46d-cost-member");
    let third = TestAccount::create("s46d-cost-third");
    let kicked = kicked_member(&owner, &member, &third, 2, 8);
    let knobs = third.app.scoped_room_runtime.index_knobs();
    let drain_budget = 12;
    knobs.lower_budgets(6, drain_budget);
    let _ = knobs.take_drains();

    import_governance(&owner, &third, kicked.room_id, kicked.channel_id);
    let (largest, _drains) = knobs.take_drains();
    assert!(
        largest <= drain_budget + 1,
        "a drain wrote {largest} rows over its budget of {drain_budget}"
    );
    for operation_id in &kicked.unseen {
        assert_eq!(
            standing(&third, *operation_id),
            ContentStanding::NoEffect(ScopedRejectReason::AfterDenialCutoff)
        );
    }
    assert_index_rebuilds(&third, kicked.room_id, "after the chunked fallout");
}

/// Design test 9, crash consistency (ADR 0055 plan slice S46d, design
/// section 5.8): a device that stopped after the kick's admission, before
/// any drain -- as a crash would stop it -- holds a queue of fallout and an
/// index that differs from its rebuild, yet every row a reader overlays
/// stands as the rebuild's does; the next admission finishes the queue,
/// after which the index equals its rebuild.
#[test]
fn a_drain_a_crash_interrupted_is_finished_by_the_next_admission() {
    let owner = TestAccount::create("s46d-crash-owner");
    let member = TestAccount::create("s46d-crash-member");
    let third = TestAccount::create("s46d-crash-third");
    let kicked = kicked_member(&owner, &member, &third, 2, 6);
    let knobs = third.app.scoped_room_runtime.index_knobs();
    knobs.lower_budgets(6, 12);
    knobs.stop_drains_after(Some(0));

    import_scope(
        &owner,
        &third,
        kicked.room_id,
        authoring::space_scope(kicked.room_id),
    );
    import_scope(
        &owner,
        &third,
        kicked.room_id,
        authoring::channel_scope(kicked.room_id, kicked.channel_id),
    );
    super::automatic_cuts::copy_for_tests(&owner.app, &third.app, kicked.room_id, false);
    let store = third.app.store();
    assert!(!index::fallout_empty(store, kicked.room_id).expect("read the queue"));
    let rows = index::index_rows(store).expect("read the index");
    let rebuilt = index::rebuild(&third.app, kicked.room_id).expect("rebuild the index");
    assert_ne!(rows, rebuilt, "the queue still owes rows");
    let mut rejudged = 0;
    for ((table, key), value) in &rebuilt {
        if *table != hub_store::RoomScopedIndexTable::Content {
            continue;
        }
        let operation_id =
            RoomOperationId::from_bytes(key.as_slice().try_into().expect("a content key"));
        let current = index::current_standing(&third.app, kicked.room_id, operation_id);
        let expected = index::content_standing(value).expect("decode the rebuilt row");
        assert!(
            matches!(current, Err(super::ScopedRoomError::Pending { .. })),
            "unfinished permission work must not expose an old verdict: {current:?}"
        );
        if index::stored_standing(store, operation_id).expect("read the row") != Some(expected) {
            rejudged += 1;
        }
    }
    assert!(rejudged > 0, "some rows wait for the queue");

    knobs.stop_drains_after(None);
    third
        .app
        .scoped_rooms()
        .admit_batch(kicked.room_id, Vec::new(), Vec::new())
        .expect("the next admission");
    super::test_support::finish_deferred_index(&third.app, kicked.room_id);
    assert_index_rebuilds(&third, kicked.room_id, "after the next admission");
}

/// Design test 11, the review's B1 and B2 (ADR 0055 plan slice S46d): a
/// device that learns of a kick before the channel's record of it stores
/// the member's content with its reach standing and holds it in the chain's
/// profile only -- no content row is rewritten for the hold -- and its
/// snapshot of the loss keeps the chains as it held them then, so a message
/// stored during the hold never raises what a record of the loss states.
/// When the record arrives, only the suffix above its cutoff loses effect,
/// the hold clears, and the index equals its rebuild at every step.
#[test]
fn a_hold_writes_no_rows_and_a_snapshot_ignores_what_arrived_during_it() {
    let owner = TestAccount::create("s46d-b1-owner");
    let member = TestAccount::create("s46d-b1-member");
    let third = TestAccount::create("s46d-b1-third");
    let kicked = kicked_member(&owner, &member, &third, 2, 3);
    let room_id = kicked.room_id;
    let channel_id = kicked.channel_id;
    let incarnation = membership(&third, room_id, member.account_id());
    let held_rows = |account: &TestAccount| {
        index::index_rows(account.app.store())
            .expect("read the index")
            .keys()
            .filter(|(table, _)| *table == hub_store::RoomScopedIndexTable::HeldChains)
            .count()
    };
    let content_before: Vec<ContentStanding> = kicked
        .unseen
        .iter()
        .map(|operation_id| standing(&third, *operation_id))
        .collect();

    // The Space's denial alone: the channel's record has not arrived.
    import_scope(&owner, &third, room_id, authoring::space_scope(room_id));
    assert_eq!(held_rows(&third), 1, "the member's chain is held");
    let content_during: Vec<ContentStanding> = kicked
        .unseen
        .iter()
        .map(|operation_id| standing(&third, *operation_id))
        .collect();
    assert_eq!(content_during, content_before, "a hold rewrites no row");
    assert_index_rebuilds(&third, room_id, "during the hold");
    let root = governance::state(&owner.app, room_id)
        .unwrap()
        .automatic_cut_root(kicked.kick)
        .unwrap();
    let chain = hub_core::room_cut::CutChain {
        scope: authoring::writer_scope(room_id, channel_id, member.account_id(), incarnation),
        account: member.account_id(),
        device: member.device().device_id(),
        generation: member.device().generation(),
    };
    let snapshot = owner
        .app
        .store()
        .room_cut_proof(root, chain)
        .unwrap()
        .unwrap();
    assert_eq!(snapshot.tip.unwrap().seq, 3);

    // B2: a message stored during the hold is held too, and the snapshot
    // does not move.
    let during = send(&member, room_id, channel_id, "during the hold", 2_100);
    let pending = import_lanes_of(&member, &third, room_id, channel_id, member.account_id());
    assert!(
        pending
            .pending
            .iter()
            .any(|item| item.operation_id == during.create_operation_id)
    );
    assert_eq!(
        index::stored_standing(third.app.store(), during.create_operation_id).unwrap(),
        None,
        "an unknown cutoff never earns new ciphertext custody"
    );
    assert_eq!(
        owner.app.store().room_cut_proof(root, chain).unwrap(),
        Some(snapshot)
    );

    // B1: the opening releases the hold; only the suffix above its tip
    // loses effect.
    import_scope(
        &owner,
        &third,
        room_id,
        authoring::channel_scope(room_id, channel_id),
    );
    super::automatic_cuts::copy_for_tests(&owner.app, &third.app, room_id, true);
    assert_eq!(held_rows(&third), 0, "the hold cleared");
    for operation_id in kicked.unseen.iter().chain([&during.create_operation_id]) {
        assert_eq!(
            standing(&third, *operation_id),
            ContentStanding::NoEffect(ScopedRejectReason::AfterDenialCutoff)
        );
    }
    assert_index_rebuilds(&third, room_id, "after the record");
}

/// The member's second `OPENED` of its lane under `membership` in
/// `channel_id` at position 1, beside its genuine one, under the anchor it
/// holds now: a fork of its chain, as a device restored from an old backup
/// writes.
fn forked_opened(
    member: &TestAccount,
    room_id: RoomId,
    channel_id: RoomChannelId,
    membership: RoomOperationId,
) -> SignedRoomScopedOperation {
    let device = member.device();
    let writer = authoring::writer_scope(room_id, channel_id, member.account_id(), membership);
    let segment = RoomScopedSegmentIdBody {
        version: WireVersion::new(),
        writer_lane: RoomScopedWriterLaneIdBody {
            version: WireVersion::new(),
            scope: writer,
            device_id: device.device_id(),
            device_generation: device.generation(),
        },
        segment_sequence: 1,
        predecessor_segment_ids: BoundedVec::new(Vec::new()).expect("no predecessor"),
        branch_nonce: [77; 32],
    };
    let state = governance::state(&member.app, room_id).expect("the member's governance");
    let anchor = authoring::current_anchor(member.app.store(), &state, room_id, Some(channel_id))
        .expect("the member's anchor");
    let action = RoomScopedWriterOpenedAction {
        version: WireVersion::new(),
        kind: RoomScopedWriterActionKind::OPENED,
        next_segment: segment,
        ext: RoomScopedWriterOpenedExtensions {
            anchor: Some(anchor),
            ..Default::default()
        },
    };
    let manifest_id = member
        .app
        .scoped_rooms()
        .local_account_authority(room_id)
        .expect("the member's authority")
        .current_manifest()
        .manifest_id;
    let id_body = RoomScopedOperationIdBody {
        ext: Default::default(),
        version: WireVersion::new(),
        scope: writer,
        author_account_id: member.account_id(),
        author_device_id: device.device_id(),
        author_device_generation: device.generation(),
        author_manifest_id: manifest_id,
        author_seq: 1,
        previous_operation_id: None,
        causal_parents: BoundedVec::new(Vec::new()).expect("no parent"),
        authority: authoring::writer_authority(room_id, channel_id, membership)
            .expect("the lane's authority"),
        created_at_ms: 1_150,
        operation_kind: RoomOperationKind::WRITER_LANE_CONTROL,
        operation_body: BoundedBytes::new(encode_canonical_body(&action).expect("encode"))
            .expect("bound the body"),
    };
    let operation_id = derive_room_scoped_operation_id(&id_body).expect("derive the id");
    device
        .sign_room_scoped_operation(RoomScopedOperationUnsigned {
            version: WireVersion::new(),
            operation_id,
            id_body,
        })
        .expect("sign the fork")
}

/// Design test 11, the review's B3 (ADR 0055 plan slice S46d, design section
/// 5.7): a lane chain with two operations at one position is forked there,
/// and from the fork on nothing keeps effect until a statement names a tip,
/// whose predecessor path alone keeps it; the operation off that path stays
/// without effect.
#[test]
fn a_forked_lane_keeps_only_the_path_of_a_statements_tip() {
    let owner = TestAccount::create("s46d-b3-owner");
    let member = TestAccount::create("s46d-b3-member");
    let third = TestAccount::create("s46d-b3-third");
    let (room_id, channel_id) = room_with_member(&owner, &member, &[&third]);
    let message = send(&member, room_id, channel_id, "on the path", 1_200);
    import_lanes_of(&member, &owner, room_id, channel_id, member.account_id());
    let genuine = lane_operations_of(&member, room_id, channel_id, member.account_id());
    let opened = genuine
        .iter()
        .find(|operation| {
            operation.unsigned.id_body.operation_kind == RoomOperationKind::WRITER_LANE_CONTROL
        })
        .expect("the member's OPENED")
        .unsigned
        .operation_id;
    let incarnation = membership(&member, room_id, member.account_id());
    let fork = forked_opened(&member, room_id, channel_id, incarnation);
    let fork_id = fork.unsigned.operation_id;

    import_governance(&owner, &third, room_id, channel_id);
    let mut lane = genuine.clone();
    lane.push(fork);
    let report = import(&member, &third, room_id, lane);
    assert!(report.admitted.contains(&fork_id), "{report:?}");
    let equivocation = ContentStanding::NoEffect(ScopedRejectReason::Equivocation);
    for operation_id in [opened, fork_id, message.create_operation_id] {
        assert_eq!(standing(&third, operation_id), equivocation);
    }
    assert_index_rebuilds(&third, room_id, "forked");

    owner
        .app
        .scoped_rooms()
        .kick_member(owner.device(), room_id, member.account_id(), 2_000)
        .expect("the owner kicks the member");
    import_governance(&owner, &third, room_id, channel_id);
    assert_eq!(standing(&third, opened), ContentStanding::Effective);
    assert_eq!(
        standing(&third, message.create_operation_id),
        ContentStanding::Effective
    );
    assert_eq!(
        standing(&third, fork_id),
        ContentStanding::NoEffect(ScopedRejectReason::AfterDenialCutoff)
    );
    assert_index_rebuilds(&third, room_id, "the statement's tip");
}

/// Design test 13, M6 for lanes (ADR 0055 plan slice S46d, design section
/// 3.2, decision 94): a kicked member's device that keeps writing fills no
/// reader's disk: past its chain's store floor -- the kick's cutoff -- a
/// reader stores at most the store bound more, without effect, refuses the
/// rest, and refuses them again at once when they are offered again.
#[test]
fn a_kicked_members_lane_is_refused_above_its_store_bound() {
    let owner = TestAccount::create("s46d-m6-owner");
    let member = TestAccount::create("s46d-m6-member");
    let (room_id, channel_id) = room_with_member(&owner, &member, &[]);
    send(&member, room_id, channel_id, "before the kick", 1_100);
    import_lanes_of(&member, &owner, room_id, channel_id, member.account_id());
    owner
        .app
        .scoped_rooms()
        .kick_member(owner.device(), room_id, member.account_id(), 2_000)
        .expect("the owner kicks the member");
    let bound = 3;
    owner
        .app
        .scoped_room_runtime
        .index_knobs()
        .lower_store_bound(bound);

    let mut later = Vec::new();
    for index in 0..6 {
        let message = send(&member, room_id, channel_id, "spam", 2_100 + index);
        later.push(message.create_operation_id);
    }
    let operations = lane_operations_of(&member, room_id, channel_id, member.account_id());
    let report = owner
        .app
        .scoped_rooms()
        .admit_batch(room_id, operations.clone(), Vec::new())
        .expect("admit the member's lane");
    let (stored, refused) = later.split_at(bound);
    for operation_id in stored {
        assert!(report.admitted.contains(operation_id), "{report:?}");
        assert_eq!(
            standing(&owner, *operation_id),
            ContentStanding::NoEffect(ScopedRejectReason::AfterDenialCutoff)
        );
    }
    let refusals: BTreeSet<RoomOperationId> = report
        .rejected
        .iter()
        .filter(|rejection| rejection.reason == ScopedAdmissionRejectReason::RefusedAboveCut)
        .map(|rejection| rejection.operation_id)
        .collect();
    assert_eq!(
        refusals,
        refused.iter().copied().collect::<BTreeSet<_>>(),
        "{report:?}"
    );
    assert!(report.pending.is_empty(), "{report:?}");
    for operation_id in refused {
        assert_eq!(
            index::stored_standing(owner.app.store(), *operation_id).expect("read the row"),
            None
        );
    }

    let again = owner
        .app
        .scoped_rooms()
        .admit_batch(room_id, operations, Vec::new())
        .expect("admit the member's lane again");
    let refused_again: BTreeSet<RoomOperationId> = again
        .rejected
        .iter()
        .filter(|rejection| rejection.reason == ScopedAdmissionRejectReason::RefusedAboveCut)
        .map(|rejection| rejection.operation_id)
        .collect();
    assert_eq!(refused_again, refusals, "{again:?}");
}

/// The member's writer-lane `OPENED` at `seq`, after `previous`, in its lane
/// under `membership` in `channel_id`; `nonce` tells it from any other at
/// that position. A chain of them is a branch a device forges beside its
/// genuine chain.
fn forged_opened_at(
    member: &TestAccount,
    room_id: RoomId,
    channel_id: RoomChannelId,
    membership: RoomOperationId,
    seq: u64,
    previous: Option<RoomOperationId>,
    nonce: u8,
) -> SignedRoomScopedOperation {
    forged_opened_by(
        member,
        member.device(),
        room_id,
        channel_id,
        membership,
        seq,
        previous,
        [nonce; 32],
        Vec::new(),
    )
}

#[allow(clippy::too_many_arguments)]
fn forged_opened_by(
    member: &TestAccount,
    device: &DeviceKeyBundle,
    room_id: RoomId,
    channel_id: RoomChannelId,
    membership: RoomOperationId,
    seq: u64,
    previous: Option<RoomOperationId>,
    nonce: [u8; 32],
    causal_parents: Vec<RoomOperationId>,
) -> SignedRoomScopedOperation {
    let writer = authoring::writer_scope(room_id, channel_id, member.account_id(), membership);
    let segment = RoomScopedSegmentIdBody {
        version: WireVersion::new(),
        writer_lane: RoomScopedWriterLaneIdBody {
            version: WireVersion::new(),
            scope: writer,
            device_id: device.device_id(),
            device_generation: device.generation(),
        },
        segment_sequence: 1,
        predecessor_segment_ids: BoundedVec::new(Vec::new()).expect("no predecessor"),
        branch_nonce: nonce,
    };
    let action = RoomScopedWriterOpenedAction {
        version: WireVersion::new(),
        kind: RoomScopedWriterActionKind::OPENED,
        next_segment: segment,
        ext: Default::default(),
    };
    let manifest_id = member
        .app
        .scoped_rooms()
        .local_account_authority(room_id)
        .expect("the member's authority")
        .current_manifest()
        .manifest_id;
    let id_body = RoomScopedOperationIdBody {
        ext: Default::default(),
        version: WireVersion::new(),
        scope: writer,
        author_account_id: member.account_id(),
        author_device_id: device.device_id(),
        author_device_generation: device.generation(),
        author_manifest_id: manifest_id,
        author_seq: seq,
        previous_operation_id: previous,
        causal_parents: BoundedVec::new(causal_parents).expect("bounded causal parents"),
        authority: authoring::writer_authority(room_id, channel_id, membership)
            .expect("the lane's authority"),
        created_at_ms: 1_150 + seq,
        operation_kind: RoomOperationKind::WRITER_LANE_CONTROL,
        operation_body: BoundedBytes::new(encode_canonical_body(&action).expect("encode"))
            .expect("bound the body"),
    };
    let operation_id = derive_room_scoped_operation_id(&id_body).expect("derive the id");
    device
        .sign_room_scoped_operation(RoomScopedOperationUnsigned {
            version: WireVersion::new(),
            operation_id,
            id_body,
        })
        .expect("sign the forged operation")
}

/// L4: an account's lanes of a channel are read alone, never among every
/// member's: the owner's read names the owner's lane only.
#[test]
fn an_accounts_channel_lanes_are_read_alone() {
    let owner = TestAccount::create("l4-owner");
    let member = TestAccount::create("l4-member");
    let (room_id, channel_id) = room_with_member(&owner, &member, &[]);
    member
        .app
        .scoped_rooms()
        .ensure_writer_lane(member.device(), room_id, channel_id, 1100)
        .unwrap();
    owner
        .app
        .scoped_rooms()
        .ensure_writer_lane(owner.device(), room_id, channel_id, 1110)
        .unwrap();
    import_lanes_of(&member, &owner, room_id, channel_id, member.account_id());
    let store = owner.app.store();
    let all = index::channel_lanes(store, room_id, channel_id).unwrap();
    assert!(all.len() >= 2, "{all:?}");
    let own = index::account_channel_lanes(store, room_id, channel_id, owner.account_id()).unwrap();
    let expected: BTreeSet<RoomOperationId> = all
        .iter()
        .filter(|(account, _)| *account == owner.account_id())
        .map(|(_, membership)| *membership)
        .collect();
    assert_eq!(own, expected);
    assert_eq!(own.len(), 1);
}

/// M2: a chain forked at two positions, a long way apart, ends with the same
/// fork floor -- the lower fork -- and so the same verdicts on every device,
/// whichever fork arrived first: a fork that lowers the floor is never
/// refused for the retained-row budget.
#[test]
fn the_fork_floor_is_the_same_in_both_arrival_orders() {
    const LENGTH: u64 = 262;
    let owner = TestAccount::create("m2-owner");
    let member = TestAccount::create("m2-member");
    let observer = TestAccount::create("m2-observer");
    let (room_id, channel_id) = room_with_member(&owner, &member, &[&observer]);
    import_governance(&owner, &observer, room_id, channel_id);
    member
        .app
        .scoped_rooms()
        .ensure_writer_lane(member.device(), room_id, channel_id, 1100)
        .unwrap();
    import_lanes_of(&member, &owner, room_id, channel_id, member.account_id());
    import_lanes_of(&member, &observer, room_id, channel_id, member.account_id());
    let incarnation = membership(&member, room_id, member.account_id());
    let scope = authoring::writer_scope(room_id, channel_id, member.account_id(), incarnation);
    let first = authoring::fetch_scope_operations(member.app.store(), scope)
        .unwrap()
        .into_iter()
        .find(|operation| {
            operation.unsigned.id_body.author_device_id == member.device().device_id()
                && operation.unsigned.id_body.author_seq == 1
        })
        .unwrap()
        .unsigned
        .operation_id;
    let mut chain = vec![first];
    let mut operations = Vec::new();
    for seq in 2..=LENGTH {
        let mut nonce = [0x61; 32];
        nonce[..8].copy_from_slice(&seq.to_le_bytes());
        let operation = forged_opened_by(
            &member,
            member.device(),
            room_id,
            channel_id,
            incarnation,
            seq,
            chain.last().copied(),
            nonce,
            Vec::new(),
        );
        chain.push(operation.unsigned.operation_id);
        operations.push(operation);
    }
    let fork_at = |seq: u64, byte: u8| {
        forged_opened_by(
            &member,
            member.device(),
            room_id,
            channel_id,
            incarnation,
            seq,
            Some(chain[usize::try_from(seq).unwrap() - 2]),
            [byte; 32],
            Vec::new(),
        )
    };
    let (high, low) = (fork_at(LENGTH - 2, 0x62), fork_at(5, 0x63));
    let probe = chain[20];
    let mut standings = Vec::new();
    for (device, order) in [(&owner, [&high, &low]), (&observer, [&low, &high])] {
        let report = device
            .app
            .scoped_rooms()
            .admit_batch(room_id, operations.clone(), Vec::new())
            .unwrap();
        assert!(report.rejected.is_empty(), "{report:?}");
        for fork in order {
            device
                .app
                .scoped_rooms()
                .admit_batch(room_id, vec![fork.clone()], Vec::new())
                .expect("a fork never fails the admission");
        }
        assert!(
            authoring::find_scope_operation(device.app.store(), scope, low.unsigned.operation_id)
                .unwrap()
                .is_some(),
            "the fork lowering the floor is kept"
        );
        standings.push(standing(device, probe));
    }
    assert_eq!(
        standings[0], standings[1],
        "the same verdict above the floor"
    );
}

/// M3: a causal parent other than an operation's previous one never blocks
/// it, on any device: a device holding the lane whole and one holding it from
/// a floor admit the same operation naming a parent that does not exist.
#[test]
fn full_and_floored_devices_admit_alike_past_a_missing_cross_chain_parent() {
    use hub_core::room_scope::derive_room_scope_id;
    let owner = TestAccount::create("m3-owner");
    let member = TestAccount::create("m3-member");
    let floored = TestAccount::create("m3-floored");
    let (room_id, channel_id) = room_with_member(&owner, &member, &[&floored]);
    import_governance(&owner, &floored, room_id, channel_id);
    member
        .app
        .scoped_rooms()
        .ensure_writer_lane(member.device(), room_id, channel_id, 1100)
        .unwrap();
    import_lanes_of(&member, &owner, room_id, channel_id, member.account_id());
    import_lanes_of(&member, &floored, room_id, channel_id, member.account_id());
    let incarnation = membership(&member, room_id, member.account_id());
    let scope = authoring::writer_scope(room_id, channel_id, member.account_id(), incarnation);
    let scope_id = derive_room_scope_id(&scope).unwrap();
    // The second device holds another chain of the lane from a floor.
    floored
        .app
        .store()
        .set_room_scoped_lane_floor(
            scope_id,
            DeviceId::from_bytes([0x55; 32]),
            1,
            Some(hub_store::RoomScopedLaneFloor {
                seq: 5,
                operation_id: RoomOperationId::from_bytes([0x56; 32]),
                previous: RoomOperationId::from_bytes([0x57; 32]),
            }),
        )
        .unwrap();
    let operation = forged_opened_by(
        &member,
        member.device(),
        room_id,
        channel_id,
        incarnation,
        1,
        None,
        [0x58; 32],
        vec![RoomOperationId::from_bytes([0x59; 32])],
    );
    let operation_id = operation.unsigned.operation_id;
    for device in [&owner, &floored] {
        let report = device
            .app
            .scoped_rooms()
            .admit_batch(room_id, vec![operation.clone()], Vec::new())
            .unwrap();
        assert!(report.admitted.contains(&operation_id), "{report:?}");
    }
}

/// H2: forks of an account's lane, each adding a head to the lane scope every
/// device chain of the account shares, are refused one by one past the lane's
/// head bound -- alone or in one batch, from any of its devices -- and never
/// fail a commit, so the scope stays within what the store takes.
#[test]
fn forks_past_the_lane_head_bound_are_refused_alone_and_never_fail_a_commit() {
    use hub_core::room_scope::derive_room_scope_id;
    const BOUND: usize = 4;
    let owner = TestAccount::create("h2-owner");
    let member = TestAccount::create("h2-member");
    let (room_id, channel_id) = room_with_member(&owner, &member, &[]);
    member
        .app
        .scoped_rooms()
        .ensure_writer_lane(member.device(), room_id, channel_id, 1100)
        .unwrap();
    import_lanes_of(&member, &owner, room_id, channel_id, member.account_id());
    let incarnation = membership(&member, room_id, member.account_id());
    let scope = authoring::writer_scope(room_id, channel_id, member.account_id(), incarnation);
    let scope_id = derive_room_scope_id(&scope).unwrap();
    let generation = authoring::genesis_generation_id(scope_id).unwrap();
    owner
        .app
        .scoped_room_runtime
        .index_knobs()
        .lower_lane_fork_heads(BOUND);
    let heads = |account: &TestAccount| {
        account
            .app
            .store()
            .room_scoped_heads(scope_id, generation)
            .unwrap()
            .len()
    };
    let fork = |index: u8| {
        forged_opened_by(
            &member,
            member.device(),
            room_id,
            channel_id,
            incarnation,
            1,
            None,
            [index; 32],
            Vec::new(),
        )
    };
    // One at a time: forks add heads up to the bound, then are refused.
    let mut admitted = 0;
    let mut refused = 0;
    for index in 0..6u8 {
        let operation = fork(100 + index);
        let operation_id = operation.unsigned.operation_id;
        let report = owner
            .app
            .scoped_rooms()
            .admit_batch(room_id, vec![operation], Vec::new())
            .expect("a fork never fails the admission");
        if report.admitted.contains(&operation_id) {
            admitted += 1;
        } else {
            refused += 1;
            assert!(
                report
                    .rejected
                    .iter()
                    .any(|rejection| rejection.operation_id == operation_id
                        && rejection.reason == ScopedAdmissionRejectReason::HostileChainCapacity),
                "{report:?}"
            );
        }
    }
    assert!(
        admitted > 0 && refused > 0,
        "{admitted} admitted, {refused} refused"
    );
    assert!(heads(&owner) <= BOUND, "{} heads", heads(&owner));
    // Many forks in one batch: the batch commits, the bound holds.
    let batch: Vec<_> = (0..20u8).map(|index| fork(150 + index)).collect();
    let report = owner
        .app
        .scoped_rooms()
        .admit_batch(room_id, batch, Vec::new())
        .expect("a batch of forks never fails the admission");
    assert!(report.admitted.is_empty(), "{report:?}");
    assert!(heads(&owner) <= BOUND, "{} heads", heads(&owner));
}

/// S2: a fork that lowers the chain's floor is admitted even when the lane is
/// at its head bound, so M2's floor stays deterministic; a fork that does not
/// lower it is still refused there.
#[test]
fn a_floor_lowering_fork_is_admitted_at_the_lane_head_bound() {
    use hub_core::room_scope::derive_room_scope_id;
    const BOUND: usize = 2;
    const LENGTH: u64 = 10;
    let owner = TestAccount::create("s2-owner");
    let member = TestAccount::create("s2-member");
    let (room_id, channel_id) = room_with_member(&owner, &member, &[]);
    member
        .app
        .scoped_rooms()
        .ensure_writer_lane(member.device(), room_id, channel_id, 1100)
        .unwrap();
    import_lanes_of(&member, &owner, room_id, channel_id, member.account_id());
    let incarnation = membership(&member, room_id, member.account_id());
    let scope = authoring::writer_scope(room_id, channel_id, member.account_id(), incarnation);
    let scope_id = derive_room_scope_id(&scope).unwrap();
    owner
        .app
        .scoped_room_runtime
        .index_knobs()
        .lower_lane_fork_heads(BOUND);
    let first = authoring::fetch_scope_operations(member.app.store(), scope)
        .unwrap()
        .into_iter()
        .find(|operation| {
            operation.unsigned.id_body.author_device_id == member.device().device_id()
                && operation.unsigned.id_body.author_seq == 1
        })
        .unwrap()
        .unsigned
        .operation_id;
    let mut chain = vec![first];
    let mut operations = Vec::new();
    for seq in 2..=LENGTH {
        let mut nonce = [0x21; 32];
        nonce[..8].copy_from_slice(&seq.to_le_bytes());
        let operation = forged_opened_by(
            &member,
            member.device(),
            room_id,
            channel_id,
            incarnation,
            seq,
            chain.last().copied(),
            nonce,
            Vec::new(),
        );
        chain.push(operation.unsigned.operation_id);
        operations.push(operation);
    }
    let fork_at = |seq: u64, byte: u8| {
        forged_opened_by(
            &member,
            member.device(),
            room_id,
            channel_id,
            incarnation,
            seq,
            Some(chain[usize::try_from(seq).unwrap() - 2]),
            [byte; 32],
            Vec::new(),
        )
    };
    let report = owner
        .app
        .scoped_rooms()
        .admit_batch(room_id, operations, Vec::new())
        .unwrap();
    assert!(report.rejected.is_empty(), "{report:?}");
    let heads = |account: &TestAccount| {
        account
            .app
            .store()
            .room_scoped_heads(
                scope_id,
                authoring::genesis_generation_id(scope_id).unwrap(),
            )
            .unwrap()
            .len()
    };
    let high = fork_at(LENGTH - 1, 0x31);
    let normal = fork_at(LENGTH, 0x32);
    let low = fork_at(3, 0x33);
    owner
        .app
        .scoped_rooms()
        .admit_batch(room_id, vec![high], Vec::new())
        .unwrap();
    assert_eq!(heads(&owner), BOUND, "the first fork reaches the bound");
    let report = owner
        .app
        .scoped_rooms()
        .admit_batch(room_id, vec![normal], Vec::new())
        .unwrap();
    assert!(
        report.rejected.iter().any(|rejection| {
            rejection.reason == ScopedAdmissionRejectReason::HostileChainCapacity
        }),
        "a fork that does not lower the floor is still refused at the bound: {report:?}"
    );
    let low_id = low.unsigned.operation_id;
    let report = owner
        .app
        .scoped_rooms()
        .admit_batch(room_id, vec![low], Vec::new())
        .unwrap();
    assert!(
        report.admitted.contains(&low_id),
        "the floor-lowering fork is admitted at the bound: {report:?}"
    );
    assert!(
        authoring::find_scope_operation(owner.app.store(), scope, low_id)
            .unwrap()
            .is_some(),
        "the floor-lowering fork is stored"
    );
}

/// S3: an unforked lane leaves sync on the store's own heads.
#[test]
fn an_unforked_lane_scope_has_no_sync_heads_of_its_own() {
    let owner = TestAccount::create("s3-sync-unforked-owner");
    let member = TestAccount::create("s3-sync-unforked-member");
    let (room_id, channel_id) = room_with_member(&owner, &member, &[]);
    member
        .app
        .scoped_rooms()
        .ensure_writer_lane(member.device(), room_id, channel_id, 1100)
        .unwrap();
    import_lanes_of(&member, &owner, room_id, channel_id, member.account_id());
    let incarnation = membership(&member, room_id, member.account_id());
    let scope = authoring::writer_scope(room_id, channel_id, member.account_id(), incarnation);
    let scope_id = hub_core::room_scope::derive_room_scope_id(&scope).unwrap();
    assert!(
        index::lane_sync_heads(owner.app.store(), scope_id)
            .unwrap()
            .is_none()
    );
}

/// S3: a forked chain lists the two ids at its floor and digests one synthetic
/// id that is none of them.
#[test]
fn a_forked_chain_lists_its_fork_proof_and_digests_its_floor() {
    use hub_core::room_scope::derive_room_scope_id;
    let owner = TestAccount::create("s3-sync-forked-owner");
    let member = TestAccount::create("s3-sync-forked-member");
    let (room_id, channel_id) = room_with_member(&owner, &member, &[]);
    member
        .app
        .scoped_rooms()
        .ensure_writer_lane(member.device(), room_id, channel_id, 1100)
        .unwrap();
    import_lanes_of(&member, &owner, room_id, channel_id, member.account_id());
    let incarnation = membership(&member, room_id, member.account_id());
    let scope = authoring::writer_scope(room_id, channel_id, member.account_id(), incarnation);
    let scope_id = derive_room_scope_id(&scope).unwrap();
    let first = authoring::fetch_scope_operations(member.app.store(), scope)
        .unwrap()
        .into_iter()
        .find(|operation| {
            operation.unsigned.id_body.author_device_id == member.device().device_id()
                && operation.unsigned.id_body.author_seq == 1
        })
        .unwrap()
        .unsigned
        .operation_id;
    let mut chain = vec![first];
    let mut operations = Vec::new();
    for seq in 2_u64..=6 {
        let mut nonce = [0x41; 32];
        nonce[..8].copy_from_slice(&seq.to_le_bytes());
        let operation = forged_opened_by(
            &member,
            member.device(),
            room_id,
            channel_id,
            incarnation,
            seq,
            chain.last().copied(),
            nonce,
            Vec::new(),
        );
        chain.push(operation.unsigned.operation_id);
        operations.push(operation);
    }
    let fork = forged_opened_by(
        &member,
        member.device(),
        room_id,
        channel_id,
        incarnation,
        5,
        Some(chain[3]),
        [0x42; 32],
        Vec::new(),
    );
    let fork_id = fork.unsigned.operation_id;
    let stored_at_floor = chain[4];
    owner
        .app
        .scoped_rooms()
        .admit_batch(room_id, operations, Vec::new())
        .unwrap();
    owner
        .app
        .scoped_rooms()
        .admit_batch(room_id, vec![fork], Vec::new())
        .unwrap();
    let heads = index::lane_sync_heads(owner.app.store(), scope_id)
        .unwrap()
        .expect("the chain is forked");
    let mut proof = vec![stored_at_floor, fork_id];
    proof.sort_unstable();
    assert_eq!(heads.listed, proof);
    assert_eq!(heads.digest.len(), 1);
    assert!(!heads.digest.contains(&stored_at_floor));
    assert!(!heads.digest.contains(&fork_id));
}

/// S3: two peers holding different forks above the same floor digest alike.
#[test]
fn the_digest_of_a_forked_chain_ignores_which_forks_are_held() {
    use hub_core::room_scope::derive_room_scope_id;
    let owner = TestAccount::create("s3-sync-order-owner");
    let member = TestAccount::create("s3-sync-order-member");
    let observer = TestAccount::create("s3-sync-order-observer");
    let (room_id, channel_id) = room_with_member(&owner, &member, &[&observer]);
    import_governance(&owner, &observer, room_id, channel_id);
    member
        .app
        .scoped_rooms()
        .ensure_writer_lane(member.device(), room_id, channel_id, 1100)
        .unwrap();
    import_lanes_of(&member, &owner, room_id, channel_id, member.account_id());
    import_lanes_of(&member, &observer, room_id, channel_id, member.account_id());
    let incarnation = membership(&member, room_id, member.account_id());
    let scope = authoring::writer_scope(room_id, channel_id, member.account_id(), incarnation);
    let scope_id = derive_room_scope_id(&scope).unwrap();
    let first = authoring::fetch_scope_operations(member.app.store(), scope)
        .unwrap()
        .into_iter()
        .find(|operation| {
            operation.unsigned.id_body.author_device_id == member.device().device_id()
                && operation.unsigned.id_body.author_seq == 1
        })
        .unwrap()
        .unsigned
        .operation_id;
    let mut chain = vec![first];
    let mut operations = Vec::new();
    for seq in 2_u64..=10 {
        let mut nonce = [0x51; 32];
        nonce[..8].copy_from_slice(&seq.to_le_bytes());
        let operation = forged_opened_by(
            &member,
            member.device(),
            room_id,
            channel_id,
            incarnation,
            seq,
            chain.last().copied(),
            nonce,
            Vec::new(),
        );
        chain.push(operation.unsigned.operation_id);
        operations.push(operation);
    }
    let fork = |seq: u64, byte: u8| {
        forged_opened_by(
            &member,
            member.device(),
            room_id,
            channel_id,
            incarnation,
            seq,
            Some(chain[usize::try_from(seq).unwrap() - 2]),
            [byte; 32],
            Vec::new(),
        )
    };
    let low = fork(3, 0x52);
    let high_a = fork(9, 0x53);
    let high_b = fork(8, 0x54);
    for account in [&owner, &observer] {
        account
            .app
            .scoped_rooms()
            .admit_batch(room_id, operations.clone(), Vec::new())
            .unwrap();
        account
            .app
            .scoped_rooms()
            .admit_batch(room_id, vec![low.clone()], Vec::new())
            .unwrap();
    }
    owner
        .app
        .scoped_rooms()
        .admit_batch(room_id, vec![high_a], Vec::new())
        .unwrap();
    observer
        .app
        .scoped_rooms()
        .admit_batch(room_id, vec![high_b], Vec::new())
        .unwrap();
    let owner_heads = index::lane_sync_heads(owner.app.store(), scope_id)
        .unwrap()
        .expect("the chain is forked");
    let observer_heads = index::lane_sync_heads(observer.app.store(), scope_id)
        .unwrap()
        .expect("the chain is forked");
    assert_eq!(owner_heads.digest, observer_heads.digest);
}

#[test]
fn two_signed_devices_cannot_retire_heads_to_reset_retained_fork_capacity() {
    use hub_core::{
        governance::GovernanceRefs, ids::IrohEndpointId, room_scope::derive_room_scope_id,
    };
    use hub_crypto::VaultRecordKind;
    let owner = TestAccount::create("n03-owner");
    let member = TestAccount::create("n03-member");
    let (room_id, channel_id) = room_with_member(&owner, &member, &[]);
    member
        .app
        .scoped_rooms()
        .ensure_writer_lane(member.device(), room_id, channel_id, 1100)
        .unwrap();
    import_lanes_of(&member, &owner, room_id, channel_id, member.account_id());
    let account = member
        .app
        .scoped_rooms()
        .local_account_authority(room_id)
        .unwrap();
    let parents = account.governance().reduction().governance_heads.clone();
    let root = member
        .app
        .store()
        .vault()
        .unlock_root_password(
            hub_store::VaultKey::new(member.account_id(), VaultRecordKind::Root),
            &VaultPassword::new("n03-member"),
            1,
        )
        .unwrap();
    let second = DeviceKeyBundle::generate(1, &mut OsEntropy).unwrap();
    let authorization = root
        .root()
        .authorize_device(
            &second,
            IrohEndpointId::from_bytes([72; 32]),
            GovernanceRefs::new(parents.clone()).unwrap(),
            1,
        )
        .unwrap();
    member
        .app
        .store()
        .governance()
        .append(&authorization, &parents)
        .unwrap();
    owner.app.scoped_rooms().register_account_authority(
        member
            .app
            .scoped_rooms()
            .local_account_authority(room_id)
            .unwrap(),
    );
    let incarnation = membership(&member, room_id, member.account_id());
    let scope = authoring::writer_scope(room_id, channel_id, member.account_id(), incarnation);
    let scope_id = derive_room_scope_id(&scope).unwrap();
    let generation = authoring::genesis_generation_id(scope_id).unwrap();
    let knobs = owner.app.scoped_room_runtime.index_knobs();
    knobs.reset_fork_scan_work();
    let mut last_b = None;
    let mut accepted_a = 0;
    let mut rejected_a = 0;
    let mut last_accepted = None;
    for index in 0..300u32 {
        let mut nonce = [81; 32];
        nonce[..4].copy_from_slice(&index.to_le_bytes());
        let a = forged_opened_by(
            &member,
            member.device(),
            room_id,
            channel_id,
            incarnation,
            1,
            None,
            nonce,
            last_b.into_iter().collect(),
        );
        let a_id = a.unsigned.operation_id;
        let report = owner
            .app
            .scoped_rooms()
            .admit_batch(room_id, vec![a], Vec::new())
            .unwrap();
        if report.admitted.contains(&a_id) {
            accepted_a += 1;
            last_accepted = Some(a_id);
        } else {
            rejected_a += 1;
            assert!(
                report.rejected.iter().any(|r| r.operation_id == a_id
                    && r.reason == ScopedAdmissionRejectReason::HostileChainCapacity),
                "{report:?}"
            );
            assert!(
                authoring::find_scope_operation(owner.app.store(), scope, a_id)
                    .unwrap()
                    .is_none()
            );
        }
        let mut b_nonce = [82; 32];
        b_nonce[..4].copy_from_slice(&index.to_le_bytes());
        let b = forged_opened_by(
            &member,
            &second,
            room_id,
            channel_id,
            incarnation,
            u64::from(index) + 1,
            last_b,
            b_nonce,
            last_accepted.into_iter().collect(),
        );
        let b_id = b.unsigned.operation_id;
        let report = owner
            .app
            .scoped_rooms()
            .admit_batch(room_id, vec![b], Vec::new())
            .unwrap();
        assert!(
            report.admitted.contains(&b_id),
            "normal unforked second-device progress must remain admitted: {report:?}"
        );
        last_b = Some(b_id);
        assert!(
            owner
                .app
                .store()
                .room_scoped_heads(scope_id, generation)
                .unwrap()
                .len()
                <= 2,
            "cross-device causal support retires the flood's old heads"
        );
    }
    assert_eq!(
        accepted_a, 255,
        "the original opening plus retained alternatives fill256"
    );
    assert_eq!(rejected_a, 45);
    let operations = authoring::fetch_scope_operations(owner.app.store(), scope).unwrap();
    assert_eq!(
        operations
            .iter()
            .filter(|op| op.unsigned.id_body.author_device_id == member.device().device_id())
            .count(),
        256
    );
    assert_eq!(
        operations
            .iter()
            .filter(|op| op.unsigned.id_body.author_device_id == second.device_id())
            .count(),
        300
    );
    let (scan_rows, max_scan) = knobs.fork_scan_work();
    assert!(
        scan_rows > 0 && max_scan >= 256,
        "the actual bounded lookup reaches the retained capacity"
    );
    assert!(
        max_scan <= 257,
        "actual fork-position probe work is bounded including one overflow sentinel: {max_scan}"
    );
    // First equivocation after a legitimately long unforked history preserves
    // both signed proofs, and fails closed instead of truncating the old path.
    let genuine_b = operations
        .iter()
        .find(|op| {
            op.unsigned.id_body.author_device_id == second.device_id()
                && op.unsigned.id_body.author_seq == 1
        })
        .unwrap()
        .unsigned
        .operation_id;
    let opposing = forged_opened_by(
        &member,
        &second,
        room_id,
        channel_id,
        incarnation,
        1,
        None,
        [93; 32],
        last_accepted.into_iter().collect(),
    );
    let opposing_id = opposing.unsigned.operation_id;
    let report = owner
        .app
        .scoped_rooms()
        .admit_batch(room_id, vec![opposing], Vec::new())
        .unwrap();
    assert!(
        report.admitted.contains(&opposing_id),
        "first opposing signature is retained as quarantine evidence: {report:?}"
    );
    for id in [genuine_b, opposing_id] {
        assert!(
            authoring::find_scope_operation(owner.app.store(), scope, id)
                .unwrap()
                .is_some()
        );
        assert_eq!(
            standing(&owner, id),
            ContentStanding::NoEffect(ScopedRejectReason::Equivocation)
        );
    }
    let extra = forged_opened_by(
        &member,
        &second,
        room_id,
        channel_id,
        incarnation,
        301,
        last_b,
        [94; 32],
        vec![opposing_id],
    );
    let extra_id = extra.unsigned.operation_id;
    let report = owner
        .app
        .scoped_rooms()
        .admit_batch(room_id, vec![extra], Vec::new())
        .unwrap();
    assert!(report.rejected.iter().any(|r| r.operation_id == extra_id
        && r.reason == ScopedAdmissionRejectReason::HostileChainCapacity));
    assert!(
        authoring::find_scope_operation(owner.app.store(), scope, extra_id)
            .unwrap()
            .is_none()
    );
    assert!(
        knobs.fork_scan_work().1 <= 257,
        "legacy quarantine work also uses one bounded overflow probe"
    );
}

/// The S46d review's major 1 (ADR 0055 plan slice S46g, design section
/// 3.2): a statement's cutoff keeps a position above a forked chain's store
/// bound only on its tip's predecessor path. A kicked member's device forges
/// a branch from its lane's first position. The reader stores the branch up
/// to the store bound above the fork, without effect; stores the genuine
/// chain past the bound, pulled in order while the statement's tip is not
/// stored yet; and then refuses the forged operation at a position the
/// genuine path holds, although the cutoff covers it.
#[test]
fn a_cutoff_keeps_a_forked_chain_only_on_its_tips_path() {
    let owner = TestAccount::create("s46g-m1-owner");
    let member = TestAccount::create("s46g-m1-member");
    let third = TestAccount::create("s46g-m1-third");
    let (room_id, channel_id) = room_with_member(&owner, &member, &[&third]);
    for index in 0..7 {
        send(&member, room_id, channel_id, "genuine", 1_100 + index);
    }
    import_lanes_of(&member, &owner, room_id, channel_id, member.account_id());
    owner
        .app
        .scoped_rooms()
        .kick_member(owner.device(), room_id, member.account_id(), 2_000)
        .expect("the owner kicks the member");
    super::test_support::finish_deferred_index(&owner.app, room_id);
    let mut genuine = lane_operations_of(&member, room_id, channel_id, member.account_id());
    genuine.sort_by_key(|operation| operation.unsigned.id_body.author_seq);
    assert_eq!(genuine.len(), 8, "the lane's opening and seven messages");
    third
        .app
        .scoped_room_runtime
        .index_knobs()
        .lower_store_bound(2);
    import_governance(&owner, &third, room_id, channel_id);
    import(&member, &third, room_id, genuine[..3].to_vec());
    // The lane is now known, so its referenced opening is requested through
    // the same bounded repair the session runs after that admission.
    super::automatic_cuts::copy_for_tests(&owner.app, &third.app, room_id, true);

    let incarnation = membership(&member, room_id, member.account_id());
    let mut forged = Vec::new();
    let mut previous = None;
    for (seq, nonce) in (1..=4).zip(90_u8..) {
        let operation = forged_opened_at(
            &member,
            room_id,
            channel_id,
            incarnation,
            seq,
            previous,
            nonce,
        );
        previous = Some(operation.unsigned.operation_id);
        forged.push(operation);
    }
    import(&member, &third, room_id, forged[..3].to_vec());
    for operation in &forged[..3] {
        assert_eq!(
            standing(&third, operation.unsigned.operation_id),
            ContentStanding::EpochUnknown,
            "an unresolved tip holds content instead of cutting it"
        );
    }

    import(&member, &third, room_id, genuine[3..].to_vec());
    for operation in &genuine {
        assert_eq!(
            standing(&third, operation.unsigned.operation_id),
            ContentStanding::Effective
        );
    }

    let off_path = forged[3].unsigned.operation_id;
    let report = third
        .app
        .scoped_rooms()
        .admit_batch(room_id, vec![forged[3].clone()], Vec::new())
        .expect("admit the forged operation");
    assert!(
        report.rejected.iter().any(|rejection| {
            rejection.operation_id == off_path
                && rejection.reason == ScopedAdmissionRejectReason::RefusedAboveCut
        }),
        "{report:?}"
    );
    assert_eq!(
        index::stored_standing(third.app.store(), off_path).expect("read the row"),
        None
    );
    assert_index_rebuilds(&third, room_id, "after the refusal");
}

/// Review round 1, M2: a room whose meta row names any version but
/// [`index::INDEX_VERSION`] -- simulating one from before this slice, or
/// before some future version bump -- is rebuilt whole the next time a read
/// asks for it ([`index::ensure_index_ready`]), and that rebuild reproduces
/// exactly the core content rows the room's own live, incremental index
/// already held.
///
/// A replay must not manufacture historical late arrivals. C10 additionally
/// preserves already-held local late-unread evidence: operation timestamps cannot
/// reconstruct when that foreign record arrived relative to this device's marker.
/// Core index rows, one genuine late row and repeat Ready reads stay stable.
#[test]
fn a_stale_meta_row_is_rebuilt_to_match_the_live_index() {
    let owner = TestAccount::create("s46e-m2-owner");
    let foreign = TestAccount::create("c10-foreign-stale-meta");
    let (room_id, channel_id) = room_with_member(&owner, &foreign, &[]);
    let owner_rooms = owner.app.scoped_rooms();
    let mut newest = None;
    for index in 0..20_u64 {
        let sent = send(
            &foreign,
            room_id,
            channel_id,
            &format!("message {index}"),
            2_000 + index * 10,
        );
        newest = Some(sent.create_operation_id);
    }
    import_lanes_of(&foreign, &owner, room_id, channel_id, foreign.account_id());
    owner_rooms
        .mark_channel_read(room_id, channel_id, newest.expect("twenty messages sent"))
        .expect("mark the channel read");
    send(&foreign, room_id, channel_id, "a late arrival", 2_005);
    import_lanes_of(&foreign, &owner, room_id, channel_id, foreign.account_id());

    let unread_count = || -> u32 {
        owner_rooms
            .channels(room_id)
            .expect("list channels")
            .into_iter()
            .find(|summary| summary.channel_id == channel_id)
            .expect("channel listed")
            .unread_count
    };
    assert_eq!(unread_count(), 1, "one late arrival, before any rebuild");

    let store = owner.app.store();
    let before = index::index_rows(store).expect("read the live index");
    assert!(!before.is_empty(), "the live index holds rows");

    index::force_stale_for_test(store, room_id).expect("force the meta row stale");
    finish_index_upgrade(&owner.app, room_id);

    let after = index::index_rows(store).expect("read the rebuilt index");
    assert_eq!(
        before, after,
        "a rebuild must reproduce the live index's core content rows exactly"
    );
    assert_eq!(
        unread_count(),
        1,
        "the rebuild preserves the genuine late foreign arrival without manufacturing more"
    );

    // Idempotent: already `Ready` at the current version, a second call
    // costs one point read and changes nothing further.
    index::ensure_index_ready(&owner.app, room_id).expect("a second call is a no-op");
    assert_eq!(index::index_rows(store).expect("read again"), after);
}

/// M6: an index built before the derived `AnchorTimes` table (previous meta
/// version, no anchor-time rows) is not ready; its rebuild writes a row for
/// every recorded anchor, so newest-first history is served rather than an
/// exhausted walk.
#[test]
fn an_index_from_before_anchor_times_rebuilds_and_writes_them() {
    let owner = TestAccount::create("m6-anchor-times-owner");
    let rooms = owner.app.scoped_rooms();
    let room_id = rooms
        .create_space(owner.device(), "Space", 1_000)
        .expect("create space")
        .room_id;
    let channel_id = rooms
        .create_channel(owner.device(), room_id, "general", 1_010)
        .expect("create a channel");
    rooms
        .ensure_writer_lane(owner.device(), room_id, channel_id, 1_020)
        .expect("open the writer lane");
    for index in 0..30_u64 {
        rooms
            .send_text(
                owner.device(),
                room_id,
                channel_id,
                &format!("message {index}"),
                2_000 + index,
            )
            .expect("the owner writes");
    }
    let store = owner.app.store();
    let anchors = index::anchor_times_rows_for_test(store).expect("read anchor times");
    assert!(anchors > 0, "the live index records its anchors");
    index::simulate_pre_anchor_times_index_for_test(store, room_id)
        .expect("simulate the previous build's index");
    assert_eq!(
        index::anchor_times_rows_for_test(store).expect("read anchor times"),
        0
    );
    assert!(
        !index::index_ready(store, room_id),
        "an index from before AnchorTimes is not ready"
    );
    finish_index_upgrade(&owner.app, room_id);
    assert!(index::index_ready(store, room_id));
    assert_eq!(
        index::anchor_times_rows_for_test(store).expect("read anchor times"),
        anchors,
        "the rebuild writes one row per recorded anchor"
    );
}

/// ADR 0055 plan slice S46g (design section 6.1, the S46efg review's
/// untested paths): content its chain's hold keeps back is not forwarded by
/// gossip ([`index::gossip_forwards`]) -- it travels by anti-entropy alone
/// -- until the hold clears; content with effect before the hold, and
/// without effect after it, is forwarded.
#[test]
fn held_content_stays_off_gossip_until_its_hold_clears() {
    let owner = TestAccount::create("s46g-held-owner");
    let member = TestAccount::create("s46g-held-member");
    let third = TestAccount::create("s46g-held-third");
    let kicked = kicked_member(&owner, &member, &third, 2, 3);
    let room_id = kicked.room_id;
    let forwarded = || -> Vec<bool> {
        kicked
            .unseen
            .iter()
            .map(|operation_id| {
                index::gossip_forwards(&third.app, room_id, *operation_id).expect("read the index")
            })
            .collect()
    };
    assert_eq!(forwarded(), vec![true; 3], "with effect, before the kick");

    import_scope(&owner, &third, room_id, authoring::space_scope(room_id));
    assert_eq!(
        forwarded(),
        vec![false; 3],
        "held while the record is missing"
    );

    import_scope(
        &owner,
        &third,
        room_id,
        authoring::channel_scope(room_id, kicked.channel_id),
    );
    super::automatic_cuts::copy_for_tests(&owner.app, &third.app, room_id, true);
    assert_eq!(forwarded(), vec![true; 3], "without effect once it arrived");
}

/// PERF1's cost guard: the rows a plain text message's admission hands its
/// commit, on a chain the device holds already -- the operation, its
/// object, and the content index's chain position, content, chain state,
/// message, timeline, message-id and epoch rows -- and, since P2.1, the
/// channel's unread counter, and since P-MODERATION-SCALE the author's own
/// timeline row the rate limit and slow mode read. Since S5 a device that
/// opened the channel's key already looks for a mention of the local
/// account in the admission itself, so no decrypt queue row has a worker
/// transaction look later. The store adds its heads, chain tip, revision and
/// admission-log rows. Local rows preserve the admission-time word-filter rule and
/// text policy, so this stays a fixed budget independent of channel history.
const PLAIN_MESSAGE_ROWS: usize = 15;

/// PERF1, P2.1 and S5: admitting another account's plain text message into
/// a device that opened the channel's key writes at most
/// [`PLAIN_MESSAGE_ROWS`] rows, none of them an objectless, late-unread,
/// governance or decrypt queue row: the admission checks the message for a
/// mention itself, publishes its channel once, and leaves the worker
/// nothing.
#[test]
fn a_plain_message_admission_writes_few_rows_and_checks_its_mention_itself() {
    let owner = TestAccount::create("perf1-cost-owner");
    let member = TestAccount::create("perf1-cost-member");
    let (room_id, channel_id) = room_with_member(&owner, &member, &[]);
    send(&owner, room_id, channel_id, "first", 1_100);
    import_lanes_of(&owner, &member, room_id, channel_id, owner.account_id());
    // The first message's mention check, done: it opens the key, which
    // this process keeps.
    member
        .app
        .scoped_rooms()
        .run_decrypt_chunk(member.device(), room_id)
        .expect("run a worker transaction");
    let second = send(&owner, room_id, channel_id, "second", 1_110);
    let operation = lane_operations_of(&owner, room_id, channel_id, owner.account_id())
        .into_iter()
        .find(|operation| operation.unsigned.operation_id == second.create_operation_id)
        .expect("the second message");

    let knobs = member.app.scoped_room_runtime.index_knobs();
    let _ = knobs.take_admission_rows();
    let _ = knobs.take_published_channels();
    let report = import(&owner, &member, room_id, vec![operation]);
    assert_eq!(report.admitted, vec![second.create_operation_id]);
    let rows = knobs
        .take_admission_rows()
        .expect("the admission committed");
    assert_eq!((rows.operations, rows.objects), (1, 1), "{rows:?}");
    assert_eq!(
        knobs.take_published_channels(),
        vec![BTreeSet::from([channel_id])],
        "the derived channel is published once"
    );
    assert_eq!(
        rows.index.get(&RoomScopedIndexTable::UnreadCounters),
        Some(&1),
        "{rows:?}"
    );
    for table in [
        RoomScopedIndexTable::DecryptQueue,
        RoomScopedIndexTable::Mentions,
        RoomScopedIndexTable::Objectless,
        RoomScopedIndexTable::LateUnread,
        RoomScopedIndexTable::Fallout,
        RoomScopedIndexTable::GovRecords,
        RoomScopedIndexTable::GovPositions,
        RoomScopedIndexTable::GovSubjects,
        RoomScopedIndexTable::GovDependents,
        RoomScopedIndexTable::GovFrontiers,
        RoomScopedIndexTable::GovChains,
        RoomScopedIndexTable::GovCheckpoints,
    ] {
        assert!(!rows.index.contains_key(&table), "{table:?}: {rows:?}");
    }
    assert!(rows.total() <= PLAIN_MESSAGE_ROWS, "{rows:?}");

    assert!(
        derived::queue_rows(member.app.store(), room_id)
            .expect("read the decrypt queue")
            .is_empty()
    );
    let _ = knobs.take_derives();
    let chunk = member
        .app
        .scoped_rooms()
        .run_decrypt_chunk(member.device(), room_id)
        .expect("run a worker transaction");
    assert!(chunk.emptied, "{chunk:?}");
    assert_eq!(knobs.take_derives(), (0, 0), "the worker has nothing left");
    assert!(knobs.take_published_channels().is_empty());
}

// ---------------------------------------------------------------------------
// ADR 0055 plan slice S46a: sealed keys in writer lanes.
// ---------------------------------------------------------------------------

/// `author`'s `KEYS_SEALED_V2` of `grants` in its lane of `channel_id`, as
/// its own store's next operation there, admitted into that store: the
/// seal.
fn commit_seal(
    author: &TestAccount,
    room_id: RoomId,
    channel_id: RoomChannelId,
    grants: Vec<authoring::SealedEpochKey>,
    now_ms: u64,
) -> SignedRoomScopedOperation {
    let rooms = author.app.scoped_rooms();
    let authority = rooms
        .local_account_authority(room_id)
        .expect("the author's authority");
    let state = governance::state(&author.app, room_id).expect("read the author's governance");
    let sealed = authoring::author_keys_sealed_operations(
        &author.app,
        author.device(),
        &authority,
        &state,
        channel_id,
        &[],
        grants,
        now_ms,
    )
    .expect("seal the grants");
    import(author, author, room_id, sealed.clone());
    sealed.last().cloned().expect("a seal")
}

/// ADR 0055 plan slice S46a: a seal's admission costs two rows per grant it
/// carries -- its key-grant row and its seal-recipient row -- beside what
/// any content operation costs, however much the room holds.
#[test]
fn a_seal_costs_its_admission_two_rows_per_grant() {
    let owner = TestAccount::create("s46a-cost-owner");
    let member = TestAccount::create("s46a-cost-member");
    let third = TestAccount::create("s46a-cost-third");
    let (room_id, channel_id) = room_with_member(&owner, &member, &[&third]);
    let rooms = owner.app.scoped_rooms();
    let epoch_id = governance::state(&owner.app, room_id)
        .expect("read the owner's governance")
        .channel_key_epoch(channel_id)
        .expect("the channel has an epoch")
        .epoch_id;
    let author = rooms
        .local_account_authority(room_id)
        .expect("the owner's authority");
    let key = ChannelEpochKey::generate(&mut OsEntropy).expect("a key");
    let seal_to = |recipient: &TestAccount, incarnation: RoomOperationId| {
        let recipient = recipient
            .app
            .scoped_rooms()
            .local_account_authority(room_id)
            .expect("the recipient's authority");
        epoch_rotation::seal_epoch_to_account(
            owner.device(),
            &author,
            epoch_id,
            &key,
            &recipient,
            incarnation,
        )
        .expect("seal a grant")
    };
    let member_incarnation = membership(&owner, room_id, member.account_id());
    let owner_incarnation = membership(&owner, room_id, owner.account_id());

    let knobs = member.app.scoped_room_runtime.index_knobs();
    let one = commit_seal(
        &owner,
        room_id,
        channel_id,
        seal_to(&member, member_incarnation),
        1_100,
    );
    let _ = knobs.take_admission_rows();
    import(&owner, &member, room_id, vec![one]);
    let one = knobs
        .take_admission_rows()
        .expect("the first seal committed");

    let mut grants = seal_to(&member, member_incarnation);
    grants.extend(seal_to(&third, owner_incarnation));
    let two = commit_seal(&owner, room_id, channel_id, grants, 1_110);
    import(&owner, &member, room_id, vec![two]);
    let two = knobs
        .take_admission_rows()
        .expect("the second seal committed");

    // Kick cost 1b: one holder row per seal, and per-key rows only for keys
    // to this device's own account; the second seal's key to `third` adds
    // none.
    for rows in [&one, &two] {
        assert_eq!(rows.index.get(&RoomScopedIndexTable::SealHolders), Some(&1));
        assert_eq!(rows.index.get(&RoomScopedIndexTable::KeyGrants), Some(&1));
        assert_eq!(
            rows.index.get(&RoomScopedIndexTable::SealRecipients),
            Some(&1)
        );
    }
    assert_eq!(two.total(), one.total(), "{one:?} {two:?}");
    assert_index_rebuilds(&member, room_id, "after both seals");
}

/// ADR 0055 plan slice S46a: two stores fed the same seals -- the owner's
/// and a member's, in their own lanes -- and governance in different orders
/// count the same grants and hold the same key-grant rows, each equal to a
/// rebuild of it.
#[test]
fn two_stores_count_the_same_grants_whatever_order_their_seals_arrive_in() {
    let owner = TestAccount::create("s46a-order-owner");
    let member = TestAccount::create("s46a-order-member");
    let store_a = TestAccount::create("s46a-order-a");
    let store_b = TestAccount::create("s46a-order-b");
    let (room_id, channel_id) = room_with_member(&owner, &member, &[&store_a, &store_b]);
    send(&owner, room_id, channel_id, "from the owner", 1_100);
    send(&member, room_id, channel_id, "from the member", 1_110);
    let member_rooms = member.app.scoped_rooms();
    let epoch_id = governance::state(&member.app, room_id)
        .expect("read the member's governance")
        .channel_key_epoch(channel_id)
        .expect("the channel has an epoch")
        .epoch_id;
    let key = member_rooms
        .resolve_channel_epoch_key(room_id, channel_id, member.device(), epoch_id)
        .expect("resolve the member's key")
        .expect("the member holds the key");
    let member_authority = member_rooms
        .local_account_authority(room_id)
        .expect("the member's authority");
    let owner_authority = owner
        .app
        .scoped_rooms()
        .local_account_authority(room_id)
        .expect("the owner's authority");
    let grants = epoch_rotation::seal_epoch_to_account(
        member.device(),
        &member_authority,
        epoch_id,
        &key,
        &owner_authority,
        membership(&member, room_id, owner.account_id()),
    )
    .expect("seal the owner the key");
    commit_seal(&member, room_id, channel_id, grants, 1_120);

    import_governance(&owner, &store_a, room_id, channel_id);
    import_lanes_of(&owner, &store_a, room_id, channel_id, owner.account_id());
    import_lanes_of(&member, &store_a, room_id, channel_id, member.account_id());

    import_lanes_of(&member, &store_b, room_id, channel_id, member.account_id());
    import_lanes_of(&owner, &store_b, room_id, channel_id, owner.account_id());
    import_governance(&owner, &store_b, room_id, channel_id);
    // A last offer retries whatever waited on the governance.
    import_lanes_of(&member, &store_b, room_id, channel_id, member.account_id());

    let counted = |store: &TestAccount| {
        let state = governance::state(&store.app, room_id).expect("read the store's governance");
        index::counted_key_grants(store.app.store(), &state, epoch_id, None)
            .expect("read the sealed keys")
    };
    let (a, b) = (counted(&store_a), counted(&store_b));
    assert_eq!(a, b);
    let targets: BTreeSet<AccountId> = a.iter().map(|grant| grant.target_account_id).collect();
    assert_eq!(
        targets,
        BTreeSet::from([owner.account_id(), member.account_id()])
    );
    assert!(
        a.iter()
            .any(|grant| grant.grant.grantor_account_id() == member.account_id()),
        "the member's seal counts"
    );
    let sealed_rows = |store: &TestAccount| {
        index::index_rows(store.app.store())
            .expect("read the index")
            .into_iter()
            .filter(|((table, _), _)| {
                matches!(
                    table,
                    RoomScopedIndexTable::KeyGrants | RoomScopedIndexTable::SealRecipients
                )
            })
            .collect::<Vec<_>>()
    };
    assert_eq!(sealed_rows(&store_a), sealed_rows(&store_b));
    assert_index_rebuilds(&store_a, room_id, "governance first");
    assert_index_rebuilds(&store_b, room_id, "lanes first");
}

/// ADR 0055 plan slice S46a: a seal its author made after its removal lies
/// past the removal's cutoff of its lane: it is stored without effect, and
/// its grants count for nobody.
#[test]
fn a_seal_by_a_removed_member_counts_for_nobody() {
    let owner = TestAccount::create("s46a-removed-owner");
    let member = TestAccount::create("s46a-removed-member");
    let third = TestAccount::create("s46a-removed-third");
    let kicked = kicked_member(&owner, &member, &third, 1, 0);
    let (room_id, channel_id) = (kicked.room_id, kicked.channel_id);
    let member_rooms = member.app.scoped_rooms();
    let epoch_id = governance::state(&member.app, room_id)
        .expect("read the member's governance")
        .channel_key_epoch(channel_id)
        .expect("the channel has an epoch")
        .epoch_id;
    let key = member_rooms
        .resolve_channel_epoch_key(room_id, channel_id, member.device(), epoch_id)
        .expect("resolve the member's key")
        .expect("the member holds the key");
    let member_authority = member_rooms
        .local_account_authority(room_id)
        .expect("the member's authority");
    let owner_authority = owner
        .app
        .scoped_rooms()
        .local_account_authority(room_id)
        .expect("the owner's authority");
    let grants = epoch_rotation::seal_epoch_to_account(
        member.device(),
        &member_authority,
        epoch_id,
        &key,
        &owner_authority,
        membership(&member, room_id, owner.account_id()),
    )
    .expect("seal the owner the key");
    // The member has not heard of its kick: it seals on.
    let seal = commit_seal(&member, room_id, channel_id, grants, 2_100);
    import_lanes_of(&member, &owner, room_id, channel_id, member.account_id());

    assert_eq!(
        standing(&owner, seal.unsigned.operation_id),
        ContentStanding::NoEffect(ScopedRejectReason::AfterDenialCutoff)
    );
    let state = governance::state(&owner.app, room_id).expect("read the owner's governance");
    let counted = index::counted_key_grants(owner.app.store(), &state, epoch_id, None)
        .expect("read the owner's sealed keys");
    assert!(
        counted
            .iter()
            .all(|grant| grant.grant.grantor_account_id() != member.account_id()),
        "{counted:?}"
    );
    assert_index_rebuilds(&owner, room_id, "after the removed member's seal");
}

// ---------------------------------------------------------------------------
// P-SPACE-SCALE R-SPACE-1 A: key holders from the key-grant rows.
// ---------------------------------------------------------------------------

/// One holder of an epoch key: the account, device and device generation a
/// grant that counts is sealed to.
type KeyHolder = (AccountId, DeviceId, u32);

/// Rotates `channel_id`'s key epoch as `holder`, a `manage_channels` holder:
/// the new key is sealed to every member with access.
fn rotate(holder: &TestAccount, room_id: RoomId, channel_id: RoomChannelId, now_ms: u64) {
    let state = governance::state(&holder.app, room_id).expect("read the holder's governance");
    holder
        .app
        .scoped_rooms()
        .rotate_channel_epoch(holder.device(), &state, channel_id, now_ms)
        .expect("rotate the channel's epoch");
}

/// `member` seals `channel_id`'s current epoch, as its own governance holds
/// it, to `owner` in its own lane: the seal.
fn member_seals_to_owner(
    owner: &TestAccount,
    member: &TestAccount,
    room_id: RoomId,
    channel_id: RoomChannelId,
    now_ms: u64,
) -> SignedRoomScopedOperation {
    let member_rooms = member.app.scoped_rooms();
    let epoch_id = governance::state(&member.app, room_id)
        .expect("read the member's governance")
        .channel_key_epoch(channel_id)
        .expect("the channel has an epoch")
        .epoch_id;
    let key = member_rooms
        .resolve_channel_epoch_key(room_id, channel_id, member.device(), epoch_id)
        .expect("resolve the member's key")
        .expect("the member holds the key");
    let member_authority = member_rooms
        .local_account_authority(room_id)
        .expect("the member's authority");
    let owner_authority = owner
        .app
        .scoped_rooms()
        .local_account_authority(room_id)
        .expect("the owner's authority");
    let grants = epoch_rotation::seal_epoch_to_account(
        member.device(),
        &member_authority,
        epoch_id,
        &key,
        &owner_authority,
        membership(member, room_id, owner.account_id()),
    )
    .expect("seal the owner the key");
    commit_seal(member, room_id, channel_id, grants, now_ms)
}

/// A Space `owner` created with `member` in it, whose one channel went
/// through several epochs with seals in both lanes before `owner` kicked
/// `member`: the initial epoch, three rotations sealed to both, a seal of
/// the member's to the owner, the kick's rotation, and a seal of the
/// member's after its kick, which the owner stores without effect. In the
/// owner's store the member holds every epoch but the kick's rotation; in
/// the member's, which never heard of the kick, every seal has effect.
/// The kick sits past the ten-minute in-batch rotation window so it rotates
/// at once (keys lane, `denial::IN_BATCH_ROTATION_WINDOW_MS`). `third` holds
/// nothing of the Space. Consumes `1_000 ..= 602_100`.
fn epochs_with_a_kicked_member(
    owner: &TestAccount,
    member: &TestAccount,
    third: &TestAccount,
) -> (RoomId, RoomChannelId) {
    let (room_id, channel_id) = room_with_member(owner, member, &[third]);
    send(member, room_id, channel_id, "before the rotations", 1_100);
    for step in 0..3 {
        rotate(owner, room_id, channel_id, 1_200 + step * 10);
    }
    import_governance(owner, member, room_id, channel_id);
    import_lanes_of(owner, member, room_id, channel_id, owner.account_id());
    member_seals_to_owner(owner, member, room_id, channel_id, 1_300);
    import_lanes_of(member, owner, room_id, channel_id, member.account_id());
    owner
        .app
        .scoped_rooms()
        .kick_member(owner.device(), room_id, member.account_id(), 602_000)
        .expect("the owner kicks the member");
    // The member has not heard of its kick: it seals on.
    member_seals_to_owner(owner, member, room_id, channel_id, 602_100);
    import_lanes_of(member, owner, room_id, channel_id, member.account_id());
    (room_id, channel_id)
}

/// Every epoch of `channel_id` in `holder`'s governance with its key holders
/// read both ways: from the key-grant rows alone
/// ([`index::counted_key_holders`]) and from the grants the seals carry
/// ([`index::counted_key_grants`]), the path the holder checks left.
fn holders_both_ways(
    holder: &TestAccount,
    room_id: RoomId,
    channel_id: RoomChannelId,
) -> Vec<(ChannelKeyEpochId, Vec<KeyHolder>, Vec<KeyHolder>)> {
    let store = holder.app.store();
    let state = governance::state(&holder.app, room_id).expect("read the holder's governance");
    state
        .channel_key_epochs(channel_id)
        .map(|epoch| {
            let from_rows = index::counted_key_holders(store, &state, epoch.epoch_id)
                .expect("read the key holders");
            // Review finding 2: a key counts toward its holders only from a
            // `manage_channels` holder, or from its own account.
            let from_seals = index::counted_key_grants(store, &state, epoch.epoch_id, None)
                .expect("read the sealed keys")
                .into_iter()
                .filter(|counted| {
                    let grantor = counted.grant.grantor_account_id();
                    grantor == counted.target_account_id
                        || state.permission_of(grantor).is_some_and(|held| {
                            held.contains(
                                hub_core::room_permissions::RoomPermissions::MANAGE_CHANNELS,
                            )
                        })
                })
                .map(|counted| {
                    (
                        counted.target_account_id,
                        counted.target_device_id,
                        counted.target_device_generation,
                    )
                })
                .collect();
            (epoch.epoch_id, from_rows, from_seals)
        })
        .collect()
}

/// P-SPACE-SCALE R-SPACE-1 A: the key holders read from the key-grant rows
/// alone equal, grant for grant and in order, the ones the seals carry --
/// on a store where a kick's rotation left the member out of the current
/// epoch and a seal without effect, and on one that never heard of the kick
/// -- so every device decides each refresh, reseal and sweep as before.
#[test]
fn counted_key_holders_counts_as_counted_key_grants() {
    let owner = TestAccount::create("ss1-equal-owner");
    let member = TestAccount::create("ss1-equal-member");
    let third = TestAccount::create("ss1-equal-third");
    let (room_id, channel_id) = epochs_with_a_kicked_member(&owner, &member, &third);

    for (holder, kicked, epochs) in [(&owner, true, 5), (&member, false, 4)] {
        let current = governance::state(&holder.app, room_id)
            .expect("read the holder's governance")
            .channel_key_epoch(channel_id)
            .expect("the channel has an epoch")
            .epoch_id;
        let both = holders_both_ways(holder, room_id, channel_id);
        assert_eq!(both.len(), epochs, "{both:?}");
        for (epoch_id, from_rows, from_seals) in &both {
            assert!(!from_rows.is_empty(), "epoch {epoch_id:?} has holders");
            assert_eq!(from_rows, from_seals, "epoch {epoch_id:?}");
            // The member keeps the epochs it held before its kick; the
            // kick's rotation, the owner's current epoch, never reached it.
            let member_holds = from_rows
                .iter()
                .any(|(account_id, _, _)| *account_id == member.account_id());
            assert_eq!(
                member_holds,
                !kicked || *epoch_id != current,
                "epoch {epoch_id:?}"
            );
        }
        // Review finding 2: the member's seal of the owner's device before
        // the kick does not count -- the member holds no `manage_channels`
        // -- so the owner's device counts once, by its own seal.
        assert!(
            both.iter().all(|(_, from_rows, _)| {
                from_rows.len() == from_rows.iter().collect::<BTreeSet<_>>().len()
            }),
            "{both:?}"
        );
    }
}

/// P-SPACE-SCALE R-SPACE-1 A: the key holders read no operation. A store
/// holding the owner's key-grant rows and none of the seals they index
/// lists the same holders as the owner's, while reading the grants
/// themselves there fails.
#[test]
fn counted_key_holders_reads_no_operation() {
    let owner = TestAccount::create("ss1-rows-owner");
    let member = TestAccount::create("ss1-rows-member");
    let third = TestAccount::create("ss1-rows-third");
    let (room_id, channel_id) = epochs_with_a_kicked_member(&owner, &member, &third);
    let state = governance::state(&owner.app, room_id).expect("read the owner's governance");

    let mut delta = hub_store::RoomScopedIndexDelta::default();
    for ((table, key), value) in index::index_rows(owner.app.store()).expect("read the index") {
        if table == RoomScopedIndexTable::SealHolders {
            delta.put(table, &key, &value);
        }
    }
    let bare = third.app.store();
    bare.commit_room_scoped_index(&delta)
        .expect("copy the holder rows");

    for epoch in state.channel_key_epochs(channel_id) {
        let from_owner = index::counted_key_holders(owner.app.store(), &state, epoch.epoch_id)
            .expect("read the owner's key holders");
        let from_bare = index::counted_key_holders(bare, &state, epoch.epoch_id)
            .expect("read the key holders without the seals");
        assert!(!from_owner.is_empty());
        assert_eq!(from_bare, from_owner);
        assert!(
            index::counted_key_grants(bare, &state, epoch.epoch_id, None).is_err(),
            "the store holds no seal to read a grant from"
        );
    }
}

/// P-SPACE-SCALE R-SPACE-1 A, cost: an admin's send checks who holds the
/// current epoch and every retained one (`epoch_rotation`'s refresh and
/// history reseal) from the key-grant rows, so it reads and decodes the
/// same number of seals -- none beyond opening its own key -- however many
/// epochs and grants the channel holds. Reading the holders through the
/// seals instead, as before, costs one seal read per counting grant of
/// every epoch, on every send.
#[test]
fn an_admin_send_reads_no_more_seals_as_epochs_and_grants_grow() {
    let owner = TestAccount::create("ss1-cost-owner");
    let member = TestAccount::create("ss1-cost-member");
    let (room_id, channel_id) = room_with_member(&owner, &member, &[]);
    let seals_read_by_a_send = |at_ms: u64| {
        index::take_keys_sealed_reads();
        send(&owner, room_id, channel_id, "from an admin", at_ms);
        index::take_keys_sealed_reads()
    };

    rotate(&owner, room_id, channel_id, 1_100);
    let few = seals_read_by_a_send(1_150);
    for step in 0..8 {
        rotate(&owner, room_id, channel_id, 1_200 + step * 10);
    }
    let many = seals_read_by_a_send(1_300);
    assert_eq!(few, many, "a send's seal reads grew with the epochs");
    assert!(few <= 1, "a send read {few} seals");

    // The decode path the holder checks left: one seal read per counting
    // grant, 10 epochs of 2 devices each.
    let state = governance::state(&owner.app, room_id).expect("read the owner's governance");
    index::take_keys_sealed_reads();
    let mut grants = 0;
    for epoch in state.channel_key_epochs(channel_id) {
        grants += index::counted_key_grants(owner.app.store(), &state, epoch.epoch_id, None)
            .expect("read the sealed keys")
            .len();
    }
    assert!(grants >= 20, "{grants} grants");
    // Kick cost 1b: the holder rows read each seal once, whatever its keys.
    let reads = index::take_keys_sealed_reads();
    assert!(reads > 0 && reads <= u64::try_from(grants).expect("a grant count fits"));
}

/// `member`'s operation of `kind` with `body` at `seq` of its lane of
/// `channel_id` under `membership`, after `previous`, signed by its device.
fn forged_lane_operation(
    member: &TestAccount,
    (room_id, channel_id, membership): (RoomId, RoomChannelId, RoomOperationId),
    (seq, previous): (u64, Option<RoomOperationId>),
    kind: RoomOperationKind,
    body: Vec<u8>,
) -> SignedRoomScopedOperation {
    let device = member.device();
    let writer = authoring::writer_scope(room_id, channel_id, member.account_id(), membership);
    let manifest_id = member
        .app
        .scoped_rooms()
        .local_account_authority(room_id)
        .expect("the member's authority")
        .current_manifest()
        .manifest_id;
    let id_body = RoomScopedOperationIdBody {
        ext: Default::default(),
        version: WireVersion::new(),
        scope: writer,
        author_account_id: member.account_id(),
        author_device_id: device.device_id(),
        author_device_generation: device.generation(),
        author_manifest_id: manifest_id,
        author_seq: seq,
        previous_operation_id: previous,
        causal_parents: BoundedVec::new(Vec::new()).expect("no parent"),
        authority: authoring::writer_authority(room_id, channel_id, membership)
            .expect("the lane's authority"),
        created_at_ms: 1_150 + seq,
        operation_kind: kind,
        operation_body: BoundedBytes::new(body).expect("bound the body"),
    };
    let operation_id = derive_room_scoped_operation_id(&id_body).expect("derive the id");
    device
        .sign_room_scoped_operation(RoomScopedOperationUnsigned {
            version: WireVersion::new(),
            operation_id,
            id_body,
        })
        .expect("sign the forged operation")
}

/// P-FORWARD-COMPAT slice 4: a member's lane operations of a writer action
/// and an operation kind this build does not know, signed by a newer build,
/// are stored without effect, so the operations after them in the lane keep
/// their chain whole; the index still equals its rebuild.
#[test]
fn unknown_lane_operations_are_stored_so_the_lane_stays_whole() {
    let owner = TestAccount::create("fc4-lane-owner");
    let member = TestAccount::create("fc4-lane-member");
    let (room_id, channel_id) = room_with_member(&owner, &member, &[]);
    send(&member, room_id, channel_id, "before", 1_200);
    import_lanes_of(&member, &owner, room_id, channel_id, member.account_id());
    let tip = lane_operations_of(&member, room_id, channel_id, member.account_id())
        .into_iter()
        .max_by_key(|operation| operation.unsigned.id_body.author_seq)
        .expect("the member's lane");
    let incarnation = membership(&member, room_id, member.account_id());
    let lane = (room_id, channel_id, incarnation);
    let seq = tip.unsigned.id_body.author_seq;

    // An OPENED action's body under a writer action kind of 99.
    let opened = forged_opened_at(&member, room_id, channel_id, incarnation, 1, None, 7);
    let mut unknown_action = opened.unsigned.id_body.operation_body.as_slice().to_vec();
    // The version's one varint byte, then the kind's.
    unknown_action[1] = 99;
    let unknown_writer = forged_lane_operation(
        &member,
        lane,
        (seq + 1, Some(tip.unsigned.operation_id)),
        RoomOperationKind::WRITER_LANE_CONTROL,
        unknown_action,
    );
    let unknown_kind: RoomOperationKind = postcard::from_bytes(&[41]).expect("an operation kind");
    assert!(!unknown_kind.is_known());
    let unknown_operation = forged_lane_operation(
        &member,
        lane,
        (seq + 2, Some(unknown_writer.unsigned.operation_id)),
        unknown_kind,
        vec![1, 2, 3],
    );
    let ids = [
        unknown_writer.unsigned.operation_id,
        unknown_operation.unsigned.operation_id,
    ];
    let report = import(
        &member,
        &owner,
        room_id,
        vec![unknown_writer, unknown_operation],
    );
    for operation_id in ids {
        assert!(report.admitted.contains(&operation_id), "{report:?}");
        assert!(
            index::stored_standing(owner.app.store(), operation_id)
                .expect("read the content row")
                .is_some()
        );
    }
    assert_index_rebuilds(&owner, room_id, "unknown lane operations");
}

// ---------------------------------------------------------------------------
// P2.1 (ADR 0057 D10): unread counters and mentions as rows.
// ---------------------------------------------------------------------------

/// `holder`'s history of `channel_id`, as its badge counts within.
fn history_of(
    holder: &TestAccount,
    room_id: RoomId,
    channel_id: RoomChannelId,
) -> ScopedChannelHistory {
    governance::state(&holder.app, room_id)
        .expect("read the Space's state")
        .channel_history(holder.account_id(), channel_id)
        .expect("the holder reads the channel")
}

/// P2.1: an admission writes the channel's unread counter, which the badge
/// reads; a read marker moved past it has the badge count from the
/// timeline, and the next admission counts on from the new marker.
#[test]
fn an_unread_badge_reads_its_counter_row_and_recounts_past_a_new_marker() {
    let owner = TestAccount::create("p21-counter-owner");
    let member = TestAccount::create("p21-counter-member");
    let (room_id, channel_id) = room_with_member(&owner, &member, &[]);
    let member_id = member.account_id();
    let sent: Vec<Message> = (0..3_u64)
        .map(|index| send(&owner, room_id, channel_id, "hello", 1_100 + index))
        .collect();
    import_lanes_of(&owner, &member, room_id, channel_id, owner.account_id());
    let history = history_of(&member, room_id, channel_id);
    let badge = || {
        member
            .app
            .scoped_rooms()
            .unread_badge(room_id, channel_id, member_id, history)
            .expect("read the badge")
    };
    assert_eq!(badge(), 3);
    let topic = index::channel_topic(room_id, channel_id).expect("the channel's topic");
    let counter = member
        .app
        .store()
        .room_scoped_index_get(
            RoomScopedIndexTable::UnreadCounters,
            &hub_store::unread_counters_key(topic, member_id),
        )
        .expect("read the counter");
    assert!(
        counter.is_some(),
        "the admission wrote the channel's counter"
    );

    member
        .app
        .store()
        .advance_room_scoped_read_marker(
            member_id,
            room_id,
            channel_id,
            hub_store::RoomScopedReadMarkerPosition::new(1_101, sent[1].create_operation_id),
        )
        .expect("move the read marker");
    assert_eq!(badge(), 1, "counted from the timeline past the new marker");

    send(&owner, room_id, channel_id, "again", 1_200);
    import_lanes_of(&owner, &member, room_id, channel_id, owner.account_id());
    assert_eq!(badge(), 2);
}

/// P2.1: this device finds once that another account's reply to the local
/// account's message mentions it; the unread mention count reads that row.
/// The member opened the channel's key sending its question, so since S5
/// the reply's admission looks itself, and no worker transaction is left to
/// wait for. A message naming nobody adds none.
#[test]
fn a_reply_to_the_local_account_is_one_unread_mention_found_once() {
    let owner = TestAccount::create("p21-mention-owner");
    let member = TestAccount::create("p21-mention-member");
    let (room_id, channel_id) = room_with_member(&owner, &member, &[]);
    let member_id = member.account_id();
    let question = send(&member, room_id, channel_id, "a question", 1_100);
    import_lanes_of(&member, &owner, room_id, channel_id, member_id);
    let rooms = owner.app.scoped_rooms();
    rooms
        .ensure_writer_lane(owner.device(), room_id, channel_id, 1_105)
        .expect("open the owner's writer lane");
    rooms
        .send_reply(
            owner.device(),
            room_id,
            channel_id,
            "an answer",
            question.create_operation_id,
            1_110,
        )
        .expect("answer the question");
    import_lanes_of(&owner, &member, room_id, channel_id, owner.account_id());
    let history = history_of(&member, room_id, channel_id);
    let mentions = || {
        member
            .app
            .scoped_rooms()
            .unread_mentions(room_id, channel_id, member_id, history)
            .expect("count the mentions")
    };
    assert_eq!(mentions(), (1, false), "the admission looked itself");
    member
        .app
        .scoped_rooms()
        .run_decrypt_chunk(member.device(), room_id)
        .expect("run a worker transaction");
    assert_eq!(mentions(), (1, false));

    send(&owner, room_id, channel_id, "no names here", 1_120);
    import_lanes_of(&owner, &member, room_id, channel_id, owner.account_id());
    member
        .app
        .scoped_rooms()
        .run_decrypt_chunk(member.device(), room_id)
        .expect("run a worker transaction");
    assert_eq!(mentions(), (1, false));
}

/// S5 review: the decrypt fold derives only where the worker would -- in a
/// room with no permission work left. A reply in one channel naming a
/// message of another channel whose permission change is not reconciled
/// yet would read that channel's rows; its admission still commits, and
/// the reply waits for the worker.
#[test]
fn a_reply_naming_a_channel_with_permission_work_is_left_to_the_worker() {
    use super::ScopedRoomError;
    use hub_core::{
        room_permission_controls::RoomPermissionOverrideTarget, room_permissions::RoomPermissions,
    };
    let owner = TestAccount::create("s5-permission-owner");
    let member = TestAccount::create("s5-permission-member");
    let (room_id, dirty_channel) = room_with_member(&owner, &member, &[]);
    let channel_id = owner
        .app
        .scoped_rooms()
        .create_channel(owner.device(), room_id, "second", 1_050)
        .expect("create the second channel");
    import_governance(&owner, &member, room_id, channel_id);
    import_lanes_of(&owner, &member, room_id, channel_id, owner.account_id());
    // The member never holds the target, so its reply may name it.
    let target = send(&owner, room_id, dirty_channel, "elsewhere", 1_100);
    owner
        .app
        .scoped_rooms()
        .set_channel_permission_override(
            owner.device(),
            room_id,
            dirty_channel,
            RoomPermissionOverrideTarget::Everyone,
            RoomPermissions::NONE,
            RoomPermissions::ADD_REACTIONS,
            1_200,
        )
        .expect("change the target channel's permissions");
    assert!(
        matches!(
            index::listed_message(&owner.app, room_id, dirty_channel, target.message_id),
            Err(ScopedRoomError::Pending { .. })
        ),
        "the target's channel has permission work left"
    );
    let rooms = member.app.scoped_rooms();
    rooms
        .ensure_writer_lane(member.device(), room_id, channel_id, 1_300)
        .expect("open the member's writer lane");
    let reply = rooms
        .send_reply(
            member.device(),
            room_id,
            channel_id,
            "a reply naming another channel",
            target.create_operation_id,
            1_310,
        )
        .expect("reply");

    let report = import_lanes_of(&member, &owner, room_id, channel_id, member.account_id());
    assert!(report.admitted.contains(&reply.operation_id), "{report:?}");
    let queued: Vec<RoomOperationId> = derived::queue_rows(owner.app.store(), room_id)
        .expect("read the decrypt queue")
        .into_iter()
        .map(|(_, _, operation_id)| operation_id)
        .collect();
    assert!(queued.contains(&reply.operation_id), "{queued:?}");
}

/// #51: hands `to` every reaction state `from` holds of `channel_id`.
fn move_states(from: &TestAccount, to: &TestAccount, room_id: RoomId, channel_id: RoomChannelId) {
    let topic = index::channel_topic(room_id, channel_id).expect("the channel's topic");
    let records = reaction_states::channel_records(from.app.store(), topic)
        .expect("read the source's states");
    to.app
        .scoped_rooms()
        .receive_reaction_states(room_id, records)
        .expect("take the states");
}

/// The chips `holder` counts on `message`, once its decrypt worker drained.
fn chip_counts(holder: &TestAccount, message: Message) -> Vec<(String, u32)> {
    let rooms = holder.app.scoped_rooms();
    while !rooms
        .run_decrypt_chunk(holder.device(), message.room_id)
        .expect("run a worker transaction")
        .emptied
    {}
    let topic = index::channel_topic(message.room_id, message.channel_id).expect("the topic");
    reaction_states::chips(
        holder.app.store(),
        topic,
        message.create_operation_id,
        holder.account_id(),
        20,
    )
    .expect("read the chips")
    .into_iter()
    .map(|chip| (chip.emoji, chip.count))
    .collect()
}

/// Actual signed authoring, imported writer lanes, persisted jobs and DTO
/// reads. This checks the bounded lazy path rather than a helper mirror.
/// Since #51 a reaction is judged against current governance: once
/// `add_reactions` is revoked, the member's state stops counting, and a
/// later one is not taken.
#[test]
fn permission_override_defers_index_work_blocks_stale_reads_and_stops_counting_revoked_reactions() {
    use super::ScopedRoomError;
    use hub_core::{
        room_permission_controls::RoomPermissionOverrideTarget, room_permissions::RoomPermissions,
    };
    let owner = TestAccount::create("7f-lazy-owner");
    let member = TestAccount::create("7f-lazy-member");
    let (room_id, channel_id) = room_with_member(&owner, &member, &[]);
    let first = send(&owner, room_id, channel_id, "reaction target", 1_100);
    import_lanes_of(&owner, &member, room_id, channel_id, owner.account_id());
    let kept = member
        .app
        .scoped_rooms()
        .set_reaction(
            member.device(),
            room_id,
            channel_id,
            first.message_id,
            THUMBS_UP,
            true,
            1_200,
        )
        .unwrap();
    move_states(&member, &owner, room_id, channel_id);
    assert_eq!(chip_counts(&owner, first), vec![(THUMBS_UP.to_owned(), 1)]);
    let clean_channel = owner
        .app
        .scoped_rooms()
        .create_channel(owner.device(), room_id, "unaffected", 1_250)
        .unwrap();
    let clean_message = send(&owner, room_id, clean_channel, "clean scope", 1_260);
    let before = index::index_rows(owner.app.store()).unwrap();
    let knobs = owner.app.scoped_room_runtime.index_knobs();
    knobs.take_permission_pairs();
    owner
        .app
        .scoped_rooms()
        .set_channel_permission_override(
            owner.device(),
            room_id,
            channel_id,
            RoomPermissionOverrideTarget::Everyone,
            RoomPermissions::NONE,
            RoomPermissions::ADD_REACTIONS,
            1_300,
        )
        .unwrap();
    assert_eq!(
        knobs.take_permission_pairs(),
        0,
        "admission enumerates no fingerprint pairs"
    );
    let after = index::index_rows(owner.app.store()).unwrap();
    let fingerprints =
        |rows: &std::collections::BTreeMap<(RoomScopedIndexTable, Vec<u8>), Vec<u8>>| {
            rows.iter()
                .filter(|((table, _), _)| *table == RoomScopedIndexTable::Fingerprints)
                .map(|(key, value)| (key.clone(), value.clone()))
                .collect::<std::collections::BTreeMap<_, _>>()
        };
    assert_eq!(
        fingerprints(&before),
        fingerprints(&after),
        "no eager per-member fingerprint writes"
    );
    assert!(
        matches!(
            index::listed_message(&owner.app, room_id, channel_id, first.message_id),
            Err(ScopedRoomError::Pending { .. })
        ),
        "dirty derived DTO cannot be served"
    );
    assert!(!index::fallout_empty(owner.app.store(), room_id).unwrap());
    // Room readiness recovery must not turn channelA's dirty marker into
    // a false room-wide permission denial for clean channelB.
    index::ensure_index_ready(&owner.app, room_id).unwrap();
    assert!(
        index::listed_message(&owner.app, room_id, clean_channel, clean_message.message_id)
            .unwrap()
            .is_some()
    );
    let room_owner = owner.app.scoped_rooms().room_owner(room_id).unwrap();
    let _guard = room_owner.lock().unwrap();
    let mut iterations = 0;
    loop {
        knobs.take_permission_pairs();
        knobs.take_permission_chains();
        let chunk = index::reconcile_permission_chunk(&owner.app, room_id).unwrap();
        assert!(
            knobs.take_permission_pairs() <= 8,
            "actual pair work stays within one chunk"
        );
        assert!(
            knobs.take_permission_chains() <= 8,
            "actual chain work stays within one chunk"
        );
        iterations += 1;
        assert!(iterations <= 64, "bounded fixture must complete");
        if !chunk.pending {
            break;
        }
    }
    drop(_guard);
    assert!(
        index::listed_message(&owner.app, room_id, channel_id, first.message_id)
            .unwrap()
            .is_some()
    );
    assert!(
        chip_counts(&owner, first).is_empty(),
        "the revoked reaction stops counting"
    );
    // A sender that has not learned the permission change still signs a
    // later state. The receiver independently refuses it.
    let late = member
        .app
        .scoped_rooms()
        .set_reaction(
            member.device(),
            room_id,
            channel_id,
            first.message_id,
            THUMBS_UP,
            false,
            1_400,
        )
        .unwrap();
    assert_ne!(late, kept);
    move_states(&member, &owner, room_id, channel_id);
    let topic = index::channel_topic(room_id, channel_id).expect("the topic");
    assert_eq!(
        reaction_states::stored(
            owner.app.store(),
            topic,
            first.create_operation_id,
            member.account_id()
        )
        .expect("read the state")
        .map(|state| state.record.unsigned.revision),
        Some(1),
        "the later state is not taken"
    );
    assert_index_rebuilds(&owner, room_id, "permission queue and cutoff reconciled");
}

#[test]
fn permission_reconciliation_keeps_one_500_message_pair_bounded_and_resumes_a_persisted_cursor() {
    use hub_core::{
        room_permission_controls::RoomPermissionOverrideTarget, room_permissions::RoomPermissions,
    };
    let owner = TestAccount::create("7f-deep-pair-owner");
    let member = TestAccount::create("7f-deep-pair-member");
    let (room, channel) = room_with_member(&owner, &member, &[]);
    for index in 0..500_u64 {
        send(&member, room, channel, "retained history", 1_100 + index);
    }
    import_lanes_of(&member, &owner, room, channel, member.account_id());
    let originals = lane_operations_of(&owner, room, channel, member.account_id());
    owner
        .app
        .scoped_rooms()
        .set_channel_permission_override(
            owner.device(),
            room,
            channel,
            RoomPermissionOverrideTarget::Everyone,
            RoomPermissions::NONE,
            RoomPermissions::ATTACH_FILES,
            2_000,
        )
        .unwrap();
    let knobs = owner.app.scoped_room_runtime.index_knobs();
    assert_eq!(
        knobs.take_permission_pairs(),
        0,
        "permission event reads no history pair"
    );
    let room_owner = owner.app.scoped_rooms().room_owner(room).unwrap();
    let guard = room_owner.lock().unwrap();
    knobs.take_permission_rows();
    let first = index::reconcile_permission_chunk(&owner.app, room).unwrap();
    assert!(
        first.pending,
        "cursor/marker remain until the actual queue completes"
    );
    assert!(knobs.take_permission_chains() <= 8);
    assert!(
        knobs.take_permission_rows() < 128,
        "one profile chunk cannot enumerate 500 message rows"
    );
    drop(guard);
    // The next chunk has no in-memory IndexBatch cursor or source tip cache;
    // it resumes the durable row exactly, as a restarted owned worker does.
    let guard = room_owner.lock().unwrap();
    for _ in 0..64 {
        knobs.take_permission_pairs();
        knobs.take_permission_chains();
        let chunk = index::reconcile_permission_chunk(&owner.app, room).unwrap();
        assert!(knobs.take_permission_pairs() <= 8);
        assert!(knobs.take_permission_chains() <= 8);
        assert!(knobs.take_permission_rows() < 128);
        if !chunk.pending {
            break;
        }
    }
    drop(guard);
    assert!(index::fallout_empty(owner.app.store(), room).unwrap());
    assert_eq!(
        lane_operations_of(&owner, room, channel, member.account_id()),
        originals,
        "the cursor never changes or drops a SignedOriginal"
    );
    assert_index_rebuilds(&owner, room, "one deep pair reconciles from durable state");
}

/// SC-06/SP-07: a leave is a statement-free loss of one account, so it
/// reconciles that account's pairs instead of setting the Space-wide marker.
#[test]
fn a_leave_sets_no_space_wide_permission_marker() {
    let owner = TestAccount::create("sp07-leave-owner");
    let leaver = TestAccount::create("sp07-leave-leaver");
    let first = TestAccount::create("sp07-leave-first");
    let second = TestAccount::create("sp07-leave-second");
    let (room, channels) = space_with_members(&owner, &[&leaver, &first, &second], 3, 1_000);
    let writers = [&owner, &leaver, &first, &second];
    for (writer_index, writer) in writers.iter().enumerate() {
        for (channel_index, channel) in channels.iter().enumerate() {
            send(
                writer,
                room,
                *channel,
                "seed",
                3_000 + 10 * writer_index as u64 + channel_index as u64,
            );
        }
    }
    for writer in writers {
        for channel in &channels {
            import_lanes_of(writer, &first, room, *channel, writer.account_id());
        }
    }
    settle_permissions(&first, room);
    let knobs = first.app.scoped_room_runtime.index_knobs();
    knobs.take_permission_pairs();

    leaver
        .app
        .scoped_rooms()
        .leave_space(leaver.device(), room, 4_000)
        .expect("the member leaves");
    import_scope(&leaver, &first, room, authoring::space_scope(room));
    for channel in &channels {
        import_scope(
            &leaver,
            &first,
            room,
            authoring::channel_scope(room, *channel),
        );
    }

    let pairs = knobs.take_permission_pairs();
    assert!(
        pairs <= channels.len(),
        "a leave read {pairs} pairs, more than its {} channels",
        channels.len()
    );
    assert!(
        !PermissionTarget::All
            .pending(first.app.store(), room)
            .unwrap(),
        "a leave sets no Space-wide permission marker"
    );
    first
        .app
        .scoped_rooms()
        .send_text(first.device(), room, channels[0], "after the leave", 5_000)
        .expect("a remaining member's message is admitted, not Pending");
    assert_index_rebuilds(&first, room, "a leave reconciled on the subject path");
}

/// SC-06/SP-07: an unassignment is a statement-free loss of the assignment's
/// subject, so it takes the same one-account path as a leave.
#[test]
fn a_role_unassignment_reconciles_one_account() {
    use hub_core::room_permissions::RoomPermissions;

    let owner = TestAccount::create("sp07-unassign-owner");
    let subject = TestAccount::create("sp07-unassign-subject");
    let first = TestAccount::create("sp07-unassign-first");
    let second = TestAccount::create("sp07-unassign-second");
    let (room, channels) = space_with_members(&owner, &[&subject, &first, &second], 3, 1_000);
    let writers = [&owner, &subject, &first, &second];
    for writer in writers {
        for channel in &channels {
            send(writer, room, *channel, "seed", 3_000);
        }
    }
    for writer in writers {
        for channel in &channels {
            import_lanes_of(writer, &first, room, *channel, writer.account_id());
        }
    }
    settle_permissions(&first, room);
    let role = owner
        .app
        .scoped_rooms()
        .define_role(
            owner.device(),
            room,
            "unassigned",
            RoomPermissions::VIEW_CHANNEL,
            super::ScopedRoleLook::default(),
            4_000,
        )
        .expect("define the role");
    owner
        .app
        .scoped_rooms()
        .assign_role(owner.device(), room, role, subject.account_id(), 4_010)
        .expect("assign the role");
    import_scope(&owner, &first, room, authoring::space_scope(room));
    settle_permissions(&first, room);
    let knobs = first.app.scoped_room_runtime.index_knobs();
    knobs.take_permission_pairs();

    owner
        .app
        .scoped_rooms()
        .unassign_role(owner.device(), room, role, subject.account_id(), 5_000)
        .expect("unassign the role");
    import_scope(&owner, &first, room, authoring::space_scope(room));
    for channel in &channels {
        import_scope(
            &owner,
            &first,
            room,
            authoring::channel_scope(room, *channel),
        );
    }

    let pairs = knobs.take_permission_pairs();
    assert!(
        pairs <= channels.len(),
        "an unassignment read {pairs} pairs, more than its {} channels",
        channels.len()
    );
    assert!(
        !PermissionTarget::All
            .pending(first.app.store(), room)
            .unwrap(),
        "an unassignment sets no Space-wide permission marker"
    );
    first
        .app
        .scoped_rooms()
        .send_text(
            first.device(),
            room,
            channels[0],
            "after the unassignment",
            6_000,
        )
        .expect("a remaining member's message is admitted, not Pending");
    assert_index_rebuilds(
        &first,
        room,
        "an unassignment reconciled on the subject path",
    );
}

/// SC-06/SP-07 oracle: the rows the one-account path leaves equal the rows
/// the old Space-wide walk leaves from the same store, byte for byte.
#[test]
fn the_subject_path_leaves_the_rows_of_the_space_wide_walk() {
    let owner = TestAccount::create("sp07-oracle-owner");
    let leaver = TestAccount::create("sp07-oracle-leaver");
    let receiver = TestAccount::create("sp07-oracle-receiver");
    let (room, channels) = space_with_members(&owner, &[&leaver, &receiver], 3, 1_000);
    let target = send(&owner, room, channels[0], "target", 3_000);
    import_lanes_of(&owner, &leaver, room, channels[0], owner.account_id());
    send(&leaver, room, channels[0], "one", 3_010);
    send(&leaver, room, channels[1], "two", 3_020);
    leaver
        .app
        .scoped_rooms()
        .set_reaction(
            leaver.device(),
            room,
            channels[0],
            target.message_id,
            THUMBS_UP,
            true,
            3_030,
        )
        .expect("the leaver reacts");
    for channel in [channels[0], channels[1]] {
        import_lanes_of(&owner, &receiver, room, channel, owner.account_id());
        import_lanes_of(&leaver, &receiver, room, channel, leaver.account_id());
    }
    settle_permissions(&receiver, room);

    send(&leaver, room, channels[1], "arrives after the leave", 3_040);
    leaver
        .app
        .scoped_rooms()
        .leave_space(leaver.device(), room, 3_050)
        .expect("the member leaves");
    import_scope(&leaver, &receiver, room, authoring::space_scope(room));
    for channel in [channels[0], channels[1]] {
        import_scope(
            &leaver,
            &receiver,
            room,
            authoring::channel_scope(room, channel),
        );
    }
    import_lanes_of(&leaver, &receiver, room, channels[1], leaver.account_id());
    settle_permissions(&receiver, room);
    let new_path = permission_rows(receiver.app.store());
    assert_index_rebuilds(&receiver, room, "the subject path");

    let (directory, old_path_app) = copied_store(receiver);
    index::force_space_wide_permission_walk(&old_path_app, room)
        .expect("force the old Space-wide walk");
    settle_app(&old_path_app, room);
    let old_path = permission_rows(old_path_app.store());
    assert_eq!(new_path, old_path, "the subject path missed no row");
    assert_app_index_rebuilds(&old_path_app, room, "the Space-wide walk");
    drop(directory);
}

/// One hundred member lanes: the owner and four members each write once in
/// each of twenty channels.
fn seed_one_hundred_member_lanes(
    owner: &TestAccount,
    members: &[TestAccount],
) -> (RoomId, Vec<RoomChannelId>) {
    let refs: Vec<&TestAccount> = members.iter().collect();
    let (room, channels) = space_with_members(owner, &refs, 20, 1_000);
    let mut writers: Vec<&TestAccount> = vec![owner];
    writers.extend(refs);
    for writer in &writers {
        for channel in &channels {
            send(writer, room, *channel, "seed", 3_000);
        }
    }
    for writer in &writers {
        for channel in &channels {
            import_lanes_of(writer, owner, room, *channel, writer.account_id());
        }
    }
    settle_permissions(owner, room);
    index::drain(&owner.app, room).expect("drain the ordinary fallout");
    (room, channels)
}

/// SC-06/SP-07: the Space-wide walk examines many pairs per chunk, so an
/// edit that changes no fingerprint finishes in very few chunks.
#[test]
fn an_unchanged_space_is_walked_in_few_chunks() {
    let owner = TestAccount::create("sp07-unchanged-owner");
    let members: Vec<TestAccount> = (0..4)
        .map(|index| TestAccount::create(&format!("sp07-unchanged-{index}")))
        .collect();
    let (room, _channels) = seed_one_hundred_member_lanes(&owner, &members);
    let current = governance::state(&owner.app, room)
        .unwrap()
        .everyone_permissions()
        .standing;
    owner
        .app
        .scoped_rooms()
        .set_everyone_permissions(owner.device(), room, current, 5_000)
        .expect("write the same Everyone permissions");
    let knobs = owner.app.scoped_room_runtime.index_knobs();
    knobs.take_permission_pairs();
    knobs.take_permission_chains();
    knobs.take_permission_recomputes();
    let room_owner = owner.app.scoped_rooms().room_owner(room).unwrap();
    let _guard = room_owner.lock().unwrap();
    let mut chunks = 0;
    loop {
        let chunk = index::reconcile_permission_chunk(&owner.app, room).unwrap();
        chunks += 1;
        let _ = knobs.take_permission_pairs();
        let _ = knobs.take_permission_chains();
        assert!(
            chunks <= 2,
            "an unchanged 100-lane Space took {chunks} chunks"
        );
        assert_eq!(
            owner
                .app
                .scoped_room_runtime
                .index_knobs()
                .take_permission_recomputes(),
            0,
            "an unchanged Space recomputes no chain"
        );
        if !chunk.pending {
            break;
        }
    }
}

/// SC-06/SP-07: a Space-wide walk writes at most one pair chunk of
/// recomputed chains per chunk, however many pairs it examines.
#[test]
fn a_changed_space_writes_a_bounded_chunk() {
    use hub_core::room_permissions::RoomPermissions;

    let owner = TestAccount::create("sp07-changed-owner");
    let members: Vec<TestAccount> = (0..4)
        .map(|index| TestAccount::create(&format!("sp07-changed-{index}")))
        .collect();
    let (room, _channels) = seed_one_hundred_member_lanes(&owner, &members);
    let current = governance::state(&owner.app, room)
        .unwrap()
        .everyone_permissions()
        .standing;
    owner
        .app
        .scoped_rooms()
        .set_everyone_permissions(
            owner.device(),
            room,
            current.union(RoomPermissions::MANAGE_CHANNELS),
            5_000,
        )
        .expect("change the Everyone permissions");
    let knobs = owner.app.scoped_room_runtime.index_knobs();
    knobs.take_permission_recomputes();
    let room_owner = owner.app.scoped_rooms().room_owner(room).unwrap();
    let _guard = room_owner.lock().unwrap();
    loop {
        let chunk = index::reconcile_permission_chunk(&owner.app, room).unwrap();
        assert!(
            knobs.take_permission_recomputes() <= index::PERMISSION_PAIR_CHUNK,
            "one chunk recomputed more than a pair chunk of chains"
        );
        if !chunk.pending {
            break;
        }
    }
    drop(_guard);
    index::drain(&owner.app, room).expect("drain the ordinary fallout");
    assert_index_rebuilds(&owner, room, "a bounded Space-wide walk");
}

#[test]
fn pin_permission_is_independent_from_delete_others_and_preflight_authors_nothing() {
    use super::{ScopedRoleLook, ScopedRoomError};
    use hub_core::room_permissions::RoomPermissions;
    let owner = TestAccount::create("7f-pin-owner");
    let member = TestAccount::create("7f-pin-member");
    let (room, channel) = room_with_member(&owner, &member, &[]);
    let target = send(&owner, room, channel, "pin target", 1_100);
    import_lanes_of(&owner, &member, room, channel, owner.account_id());
    let role = owner
        .app
        .scoped_rooms()
        .define_role(
            owner.device(),
            room,
            "deletion only",
            RoomPermissions::DELETE_OTHERS_MESSAGES,
            ScopedRoleLook::default(),
            1_200,
        )
        .unwrap();
    owner
        .app
        .scoped_rooms()
        .assign_role(owner.device(), room, role, member.account_id(), 1_210)
        .unwrap();
    import_governance(&owner, &member, room, channel);
    let scope = authoring::channel_scope(room, channel);
    let before = authoring::fetch_scope_operations(member.app.store(), scope).unwrap();
    assert!(matches!(
        member.app.scoped_rooms().pin_message(
            member.device(),
            room,
            channel,
            target.message_id,
            1_220
        ),
        Err(ScopedRoomError::Rejected(
            ScopedRejectReason::PinPermissionDenied
        ))
    ));
    assert_eq!(
        authoring::fetch_scope_operations(member.app.store(), scope).unwrap(),
        before
    );
    owner
        .app
        .scoped_rooms()
        .update_role(
            owner.device(),
            room,
            role,
            "pinning only",
            RoomPermissions::PIN_MESSAGES,
            ScopedRoleLook::default(),
            1_230,
        )
        .unwrap();
    import_governance(&owner, &member, room, channel);
    assert!(
        member
            .app
            .scoped_rooms()
            .pin_message(member.device(), room, channel, target.message_id, 1_240)
            .is_ok()
    );
}

/// Drives distinct owned transactions, preserving every old rebuild assertion.
fn finish_index_upgrade(app: &Arc<HubApp>, room: RoomId) {
    let owner = app.scoped_rooms().room_owner(room).unwrap();
    for _ in 0..8192 {
        let metrics = app.scoped_room_runtime.index_knobs();
        metrics.take_upgrade_work();
        metrics.take_permission_rows();
        let held = owner.lock().unwrap();
        let done = index::reconcile_index_upgrade_chunk(app, room).unwrap();
        assert!(
            metrics.take_upgrade_work() <= 8,
            "at most eight source work records per upgrade transaction"
        );
        assert!(
            metrics.take_permission_rows() < 1024,
            "dependency receipts and row mutations are bounded too"
        );
        drop(held);
        if done {
            return;
        }
    }
    panic!("bounded index upgrade did not finish");
}

#[test]
fn stale_index_rebuild_resumes_after_cold_open_and_resets_on_source_change_without_history_vector()
{
    let owner = TestAccount::create("7f-upgrade-cold-owner");
    let member = TestAccount::create("7f-upgrade-cold-member");
    let (room, channel) = room_with_member(&owner, &member, &[]);
    for n in 0..80 {
        send(
            &owner,
            room,
            channel,
            &format!("deep migration {n}"),
            1_100 + n,
        );
    }
    let originals = lane_operations_of(&owner, room, channel, owner.account_id());
    let rows_before = index::index_rows(owner.app.store()).unwrap();
    let last = originals
        .iter()
        .max_by_key(|op| (op.unsigned.id_body.author_seq, op.unsigned.operation_id))
        .unwrap();
    let original_chain = hub_store::RoomScopedAuthorChain {
        room_id: room,
        scope_id: hub_core::room_scope::derive_room_scope_id(&last.unsigned.id_body.scope).unwrap(),
        author_account_id: last.unsigned.id_body.author_account_id,
        author_device_id: last.unsigned.id_body.author_device_id,
        author_device_generation: last.unsigned.id_body.author_device_generation,
    };
    let frozen_tip = owner
        .app
        .store()
        .room_scoped_author_chain_tip(&original_chain)
        .unwrap();
    index::force_stale_for_test(owner.app.store(), room).unwrap();
    let lock = owner.app.scoped_rooms().room_owner(room).unwrap();
    for _ in 0..10 {
        let metrics = owner.app.scoped_room_runtime.index_knobs();
        metrics.take_upgrade_work();
        metrics.take_permission_rows();
        let held = lock.lock().unwrap();
        assert!(!index::reconcile_index_upgrade_chunk(&owner.app, room).unwrap());
        assert!(metrics.take_upgrade_work() <= 8);
        assert!(metrics.take_permission_rows() < 1024);
        drop(held);
    }
    let mut job = room.as_bytes().to_vec();
    job.push(0x73);
    let old_source = owner
        .app
        .store()
        .room_scoped_index_get(RoomScopedIndexTable::IndexMeta, &job)
        .unwrap()
        .unwrap();
    // Serving must not trust a half-rebuilt index. A metadata-only rename
    // can still change the source while the owned upgrade is in progress.
    assert!(matches!(
        index::require_scope_permission_fresh(owner.app.store(), room, channel),
        Err(super::ScopedRoomError::Pending { .. })
    ));
    owner
        .app
        .scoped_rooms()
        .rename_space(owner.device(), room, "renamed during the upgrade", 2_000)
        .unwrap();
    let new_revision = owner.app.store().room_scoped_revision(room).unwrap();
    {
        let held = lock.lock().unwrap();
        assert!(!index::reconcile_index_upgrade_chunk(&owner.app, room).unwrap());
        drop(held);
    }
    let reset = owner
        .app
        .store()
        .room_scoped_index_get(RoomScopedIndexTable::IndexMeta, &job)
        .unwrap()
        .unwrap();
    assert_ne!(&old_source[..8], &reset[..8]);
    assert_eq!(
        u64::from_be_bytes(reset[..8].try_into().unwrap()),
        new_revision
    );
    assert!(!index::index_ready(owner.app.store(), room));
    let dir = owner._dir;
    drop(owner.unlocked);
    drop(owner.app);
    let app = Arc::new(HubApp::open(Some(dir.path())).unwrap());
    let unlocked = app
        .unlock_local_device_password(&VaultPassword::new("7f-upgrade-cold-owner"), 3)
        .unwrap();
    assert_eq!(
        app.store()
            .room_scoped_index_get(RoomScopedIndexTable::IndexMeta, &job)
            .unwrap()
            .unwrap(),
        reset
    );
    finish_index_upgrade(&app, room);
    assert!(index::index_ready(app.store(), room));
    // The finished re-judge leaves no job row behind.
    assert!(
        app.store()
            .room_scoped_index_get(RoomScopedIndexTable::IndexMeta, &job)
            .unwrap()
            .is_none()
    );
    assert!(index::fallout_empty(app.store(), room).unwrap());
    assert_eq!(
        app.store()
            .room_scoped_author_chain_tip(&original_chain)
            .unwrap(),
        frozen_tip
    );
    for original in &originals {
        let scope =
            hub_core::room_scope::derive_room_scope_id(&original.unsigned.id_body.scope).unwrap();
        assert_eq!(
            app.store()
                .room_scoped_durable_operation(scope, original.unsigned.operation_id)
                .unwrap()
                .as_ref(),
            Some(original)
        );
    }
    let rows_after = index::index_rows(app.store()).unwrap();
    for ((table, key), raw) in &rows_before {
        if *table == RoomScopedIndexTable::ChainPositions {
            assert_eq!(
                rows_after.get(&(*table, key.clone())),
                Some(raw),
                "signed lane positions and frozen tips survive upgrade"
            );
        }
    }
    assert_eq!(
        rows_after,
        index::rebuild(&app, room).unwrap(),
        "resumed migration has current-governance oracle parity"
    );
    drop(unlocked);
}

#[test]
fn stale_index_rebuild_with_original_but_missing_derived_chain_stays_pending_without_dropping_bytes()
 {
    let owner = TestAccount::create("7f-upgrade-missing-owner");
    let member = TestAccount::create("7f-upgrade-missing-member");
    let (room, channel) = room_with_member(&owner, &member, &[]);
    send(&owner, room, channel, "signed evidence remains", 1_100);
    let originals = lane_operations_of(&owner, room, channel, owner.account_id());
    index::force_stale_for_test(owner.app.store(), room).unwrap();
    let rows = index::index_rows(owner.app.store()).unwrap();
    let chain = rows
        .keys()
        .find(|(table, _)| *table == RoomScopedIndexTable::Chains)
        .unwrap()
        .1
        .clone();
    let mut delta = hub_store::RoomScopedIndexDelta::for_room(room);
    delta.delete(RoomScopedIndexTable::Chains, &chain);
    owner.app.store().commit_room_scoped_index(&delta).unwrap();
    let lock = owner.app.scoped_rooms().room_owner(room).unwrap();
    let mut stopped = false;
    for _ in 0..128 {
        let held = lock.lock().unwrap();
        let result = index::reconcile_index_upgrade_chunk(&owner.app, room);
        drop(held);
        match result {
            Err(super::ScopedRoomError::Pending { .. }) => {
                stopped = true;
                break;
            }
            Ok(false) => {}
            other => panic!("missing derived coverage cannot become Ready: {other:?}"),
        }
    }
    assert!(stopped);
    assert!(!index::index_ready(owner.app.store(), room));
    assert_eq!(
        lane_operations_of(&owner, room, channel, owner.account_id()),
        originals
    );
}

#[tokio::test]
async fn attachment_permission_preflight_precedes_epoch_signing_and_actual_encryption_then_explicit_allow_stages()
 {
    use hub_core::{
        room_permission_controls::RoomPermissionOverrideTarget, room_permissions::RoomPermissions,
    };
    let owner = TestAccount::create("7f-attach-owner");
    let member = TestAccount::create("7f-attach-member");
    let (room, channel) = room_with_member(&owner, &member, &[]);
    let blobs = hub_net::FilesystemBlobStore::load(member._dir.path().join("permission-blobs"))
        .await
        .unwrap();
    let staging = tempfile::tempdir().unwrap();
    let source = tempfile::tempdir().unwrap();
    let file = source.path().join("one.bin");
    std::fs::write(&file, b"permission bytes").unwrap();
    let outgoing = || super::ScopedOutgoingAttachment {
        source_path: file.clone(),
        file_name: hub_core::content::ContentFileName::new("one.bin".to_owned()).unwrap(),
        media_type: hub_core::wire::ContentType::new("application/octet-stream".to_owned())
            .unwrap(),
    };
    owner
        .app
        .scoped_rooms()
        .set_channel_permission_override(
            owner.device(),
            room,
            channel,
            RoomPermissionOverrideTarget::Everyone,
            RoomPermissions::NONE,
            RoomPermissions::ATTACH_FILES,
            1_200,
        )
        .unwrap();
    import_governance(&owner, &member, room, channel);
    let scope = authoring::channel_scope(room, channel);
    let before = authoring::fetch_scope_operations(member.app.store(), scope).unwrap();
    assert!(matches!(
        member
            .app
            .scoped_rooms()
            .stage_attachments(
                member.device(),
                &blobs,
                room,
                channel,
                vec![outgoing()],
                1_210,
                None,
            )
            .await,
        Err(super::ScopedRoomError::Rejected(
            ScopedRejectReason::AttachPermissionDenied
        ))
    ));
    assert_eq!(
        authoring::fetch_scope_operations(member.app.store(), scope).unwrap(),
        before,
        "denied preflight must sign no epoch or publication"
    );
    assert_eq!(
        std::fs::read_dir(staging.path()).unwrap().count(),
        0,
        "denied preflight performs no ciphertext staging"
    );
    for account in [&owner, &member] {
        let lock = account.app.scoped_rooms().room_owner(room).unwrap();
        let guard = lock.lock().unwrap();
        for _ in 0..128 {
            if !index::reconcile_permission_chunk(&account.app, room)
                .unwrap()
                .pending
            {
                break;
            }
        }
        drop(guard);
    }
    owner
        .app
        .scoped_rooms()
        .set_channel_permission_override(
            owner.device(),
            room,
            channel,
            RoomPermissionOverrideTarget::Everyone,
            RoomPermissions::ATTACH_FILES,
            RoomPermissions::NONE,
            1_220,
        )
        .unwrap();
    import_governance(&owner, &member, room, channel);
    for account in [&owner, &member] {
        let lock = account.app.scoped_rooms().room_owner(room).unwrap();
        let guard = lock.lock().unwrap();
        for _ in 0..128 {
            if !index::reconcile_permission_chunk(&account.app, room)
                .unwrap()
                .pending
            {
                break;
            }
        }
        drop(guard);
    }
    assert!(
        member
            .app
            .scoped_rooms()
            .stage_attachments(
                member.device(),
                &blobs,
                room,
                channel,
                vec![outgoing()],
                1_230,
                None,
            )
            .await
            .is_ok()
    );
}

#[test]
fn absent_all_derived_metadata_cannot_hide_signed_sources_and_ciphertext() {
    let owner = TestAccount::create("7f-entire-index-missing-owner");
    let member = TestAccount::create("7f-entire-index-missing-member");
    let (room, channel) = room_with_member(&owner, &member, &[]);
    send(&owner, room, channel, "immutable evidence", 1_100);
    let originals = lane_operations_of(&owner, room, channel, owner.account_id());
    let objects: Vec<_> = originals
        .iter()
        .filter_map(|op| object_of(&owner, op))
        .collect();
    assert!(!objects.is_empty());
    let last = originals
        .iter()
        .max_by_key(|op| (op.unsigned.id_body.author_seq, op.unsigned.operation_id))
        .unwrap();
    let chain = hub_store::RoomScopedAuthorChain {
        room_id: room,
        scope_id: hub_core::room_scope::derive_room_scope_id(&last.unsigned.id_body.scope).unwrap(),
        author_account_id: last.unsigned.id_body.author_account_id,
        author_device_id: last.unsigned.id_body.author_device_id,
        author_device_generation: last.unsigned.id_body.author_device_generation,
    };
    let tip = owner
        .app
        .store()
        .room_scoped_author_chain_tip(&chain)
        .unwrap();
    let rows = index::index_rows(owner.app.store()).unwrap();
    let mut delta = hub_store::RoomScopedIndexDelta::for_room(room);
    for ((table, key), _) in rows {
        delta.delete(table, &key);
    }
    // index_rows inventories rebuilt tables, not the version metadata.
    delta.delete(RoomScopedIndexTable::IndexMeta, room.as_bytes());
    owner.app.store().commit_room_scoped_index(&delta).unwrap();
    assert!(
        owner
            .app
            .store()
            .room_scoped_index_get(RoomScopedIndexTable::IndexMeta, room.as_bytes())
            .unwrap()
            .is_none()
    );
    assert!(!index::index_ready(owner.app.store(), room));
    assert!(matches!(
        index::ensure_index_ready(&owner.app, room),
        Err(super::ScopedRoomError::Pending { .. })
    ));
    let lock = owner.app.scoped_rooms().room_owner(room).unwrap();
    let mut coverage_pending = false;
    for _ in 0..128 {
        let held = lock.lock().unwrap();
        let result = index::reconcile_index_upgrade_chunk(&owner.app, room);
        drop(held);
        match result {
            Err(super::ScopedRoomError::Pending { .. }) => {
                coverage_pending = true;
                break;
            }
            Ok(false) => {}
            other => panic!("missing entire index must not become Ready: {other:?}"),
        }
    }
    assert!(coverage_pending);
    assert!(!index::index_ready(owner.app.store(), room));
    assert_eq!(
        lane_operations_of(&owner, room, channel, owner.account_id()),
        originals
    );
    assert_eq!(
        owner
            .app
            .store()
            .room_scoped_author_chain_tip(&chain)
            .unwrap(),
        tip
    );
    let after: Vec<_> = originals
        .iter()
        .filter_map(|op| object_of(&owner, op))
        .collect();
    assert_eq!(
        after, objects,
        "admitted ciphertext byte owners remain intact"
    );
}

#[test]
fn genuinely_empty_new_space_stamps_current_index_before_its_first_signed_admission() {
    let owner = TestAccount::create("7f-empty-index-owner");
    let room = owner
        .app
        .scoped_rooms()
        .create_space(owner.device(), "fresh", 1_000)
        .unwrap()
        .room_id;
    assert!(index::index_ready(owner.app.store(), room));
    index::ensure_index_ready(&owner.app, room).unwrap();
    let channel = owner
        .app
        .scoped_rooms()
        .create_channel(owner.device(), room, "first", 1_010)
        .unwrap();
    send(&owner, room, channel, "first content", 1_020);
    assert!(index::index_ready(owner.app.store(), room));
    assert_index_rebuilds(&owner, room, "empty genesis is not stuck Pending");
}

/// BE-09: an edit's admission reads a bounded number of touch rows however many edits its
/// message already has, so N edits read O(N) touch rows in total, not 1 + 2 + ... + N -- on the
/// device that authors them and on one that imports the whole edit history.
#[test]
fn edits_read_touch_rows_linearly_in_their_number() {
    const EDITS: usize = 24;
    let owner = TestAccount::create("be09-edit-cost-owner");
    let member = TestAccount::create("be09-edit-cost-member");
    let (room_id, channel_id) = room_with_member(&owner, &member, &[]);
    let owner_knobs = owner.app.scoped_room_runtime.index_knobs();
    let member_knobs = member.app.scoped_room_runtime.index_knobs();
    let mut at_ms = 2_000;
    let mut measure = |edits: usize, label: &str| {
        let message = send(&owner, room_id, channel_id, label, at_ms);
        at_ms += 1;
        import_lanes_of(&owner, &member, room_id, channel_id, owner.account_id());
        owner_knobs.take_touch_rows();
        for index in 0..edits {
            owner
                .app
                .scoped_rooms()
                .edit_text(
                    owner.device(),
                    room_id,
                    channel_id,
                    message.create_operation_id,
                    &format!("{label} {index}"),
                    &[],
                    at_ms,
                )
                .expect("edit the message");
            at_ms += 1;
        }
        let authored = owner_knobs.take_touch_rows();
        member_knobs.take_touch_rows();
        import_lanes_of(&owner, &member, room_id, channel_id, owner.account_id());
        (authored, member_knobs.take_touch_rows())
    };
    let (authored_n, imported_n) = measure(EDITS, "n");
    let (authored_2n, imported_2n) = measure(2 * EDITS, "2n");
    eprintln!(
        "BE-09 touch rows read: authoring {EDITS} edits {authored_n}, {} edits {authored_2n}; \
         importing {EDITS} edits {imported_n}, {} edits {imported_2n}",
        2 * EDITS,
        2 * EDITS
    );
    for (what, n, two_n) in [
        ("authoring", authored_n, authored_2n),
        ("importing", imported_n, imported_2n),
    ] {
        assert!(
            n <= 2 * EDITS,
            "{what}: {n} touch rows read for {EDITS} edits"
        );
        assert!(
            two_n <= 2 * n + 8,
            "{what}: {two_n} touch rows read for {} edits against {n} for {EDITS}",
            2 * EDITS
        );
    }
    assert_index_rebuilds(&owner, room_id, "the author");
    assert_index_rebuilds(&member, room_id, "the importer");
}

/// BE-09: the winning edit is the greatest `(created_at, op)` with effect whatever order the
/// edits are authored or arrive in -- an edit authored later with an earlier time never wins
/// over a later one -- on the author, on a device that takes the lane in two imports and on
/// one that takes it at once, and each index equals its rebuild.
#[test]
fn the_winning_edit_is_the_latest_whatever_order_edits_arrive_in() {
    let owner = TestAccount::create("be09-order-owner");
    let member = TestAccount::create("be09-order-member");
    let third = TestAccount::create("be09-order-third");
    let (room_id, channel_id) = room_with_member(&owner, &member, &[&third]);
    import_governance(&owner, &third, room_id, channel_id);
    let message = send(&owner, room_id, channel_id, "original", 1_100);
    let edit = |text: &str, at_ms: u64| {
        owner
            .app
            .scoped_rooms()
            .edit_text(
                owner.device(),
                room_id,
                channel_id,
                message.create_operation_id,
                text,
                &[],
                at_ms,
            )
            .expect("edit the message")
            .operation_id
    };
    let latest = edit("latest", 3_000);
    import_lanes_of(&owner, &member, room_id, channel_id, owner.account_id());
    edit("earlier", 2_000);
    edit("between", 2_500);
    import_lanes_of(&owner, &member, room_id, channel_id, owner.account_id());
    import_lanes_of(&owner, &third, room_id, channel_id, owner.account_id());
    for (holder, context) in [
        (&owner, "the author"),
        (&member, "two imports"),
        (&third, "one import"),
    ] {
        assert_eq!(
            index::stored_aggregate(holder.app.store(), message.create_operation_id)
                .expect("read the message row"),
            Some((Some(latest), 0)),
            "{context}"
        );
        assert_index_rebuilds(holder, room_id, context);
    }
}

/// BE-09: when a kick's cutoff takes effect away from edits a device already counted, the
/// message's winner falls back to the last edit the cutoff keeps -- found walking down a few
/// rows, or past [`index::EDIT_WINNER_WALK_ROWS`] by a recount in bounded transactions -- a
/// deleted message's cut tombstone stops counting, and the index equals its rebuild, also
/// after the device opens its store again.
#[test]
fn a_cut_winning_edit_falls_back_to_the_last_kept_edit() {
    for (cut_edits, context) in [
        (3, "short"),
        (index::EDIT_WINNER_WALK_ROWS as u64 + 8, "long"),
    ] {
        let owner = TestAccount::create("be09-cut-owner");
        let member = TestAccount::create("be09-cut-member");
        let third_password = "be09-cut-third";
        let third = TestAccount::create(third_password);
        let (room_id, channel_id) = room_with_member(&owner, &member, &[&third]);
        let edited = send(&member, room_id, channel_id, "edited", 1_100);
        let deleted = send(&member, room_id, channel_id, "deleted", 1_101);
        let edit = |text: &str, at_ms: u64| {
            member
                .app
                .scoped_rooms()
                .edit_text(
                    member.device(),
                    room_id,
                    channel_id,
                    edited.create_operation_id,
                    text,
                    &[],
                    at_ms,
                )
                .expect("edit the message")
                .operation_id
        };
        let kept = edit("kept", 1_110);
        import_lanes_of(&member, &owner, room_id, channel_id, member.account_id());
        let mut last_cut = kept;
        for index in 0..cut_edits {
            last_cut = edit(&format!("cut {index}"), 1_200 + index);
        }
        member
            .app
            .scoped_rooms()
            .delete_message(
                member.device(),
                room_id,
                channel_id,
                deleted.create_operation_id,
                1_300,
            )
            .expect("delete the message");
        import_governance(&owner, &third, room_id, channel_id);
        import_lanes_of(&member, &third, room_id, channel_id, member.account_id());
        let aggregate = |holder: &TestAccount, create: RoomOperationId| {
            index::stored_aggregate(holder.app.store(), create).expect("read the message row")
        };
        assert_eq!(
            aggregate(&third, edited.create_operation_id),
            Some((Some(last_cut), 0)),
            "{context}: before the kick"
        );
        assert_eq!(
            aggregate(&third, deleted.create_operation_id),
            Some((None, 1)),
            "{context}: before the kick"
        );

        owner
            .app
            .scoped_rooms()
            .kick_member(owner.device(), room_id, member.account_id(), 2_000)
            .expect("the owner kicks the member");
        super::test_support::finish_deferred_index(&owner.app, room_id);
        let knobs = third.app.scoped_room_runtime.index_knobs();
        knobs.take_recounts();
        knobs.take_touch_rows();
        import_governance(&owner, &third, room_id, channel_id);
        assert!(
            knobs.take_recounts() <= 1,
            "{context}: a held winner may fall back to one bounded recount"
        );
        let touch_rows = knobs.take_touch_rows();
        assert!(
            touch_rows <= 8 * (cut_edits as usize + 3),
            "bounded aggregate work stays linear: {touch_rows} reads for {cut_edits} edits"
        );
        eprintln!("BE-09 {context}: {cut_edits} cut edits, {touch_rows} touch rows read");
        // Fail-closed: the held rows settle only when the opening arrives.
        super::automatic_cuts::relay_for_tests(&owner.app, &third.app, room_id, true);
        super::test_support::finish_deferred_index(&third.app, room_id);
        assert_eq!(
            aggregate(&third, edited.create_operation_id),
            Some((Some(kept), 0)),
            "{context}: the winner falls back to the kept edit"
        );
        assert_eq!(
            aggregate(&third, deleted.create_operation_id),
            Some((None, 0)),
            "{context}: the cut tombstone stops counting"
        );
        assert_index_rebuilds(&third, room_id, context);

        let rows = index::index_rows(third.app.store()).expect("read the index");
        let TestAccount {
            _dir: dir,
            app,
            unlocked,
            ..
        } = third;
        drop(unlocked);
        drop(app);
        let app = Arc::new(HubApp::open(Some(dir.path())).expect("open the store again"));
        let unlocked = app
            .unlock_local_device_password(&VaultPassword::new(third_password), 3)
            .expect("unlock the device again");
        assert_eq!(
            index::index_rows(app.store()).expect("read the index"),
            rows,
            "{context}: the reopened index"
        );
        assert_eq!(
            index::rebuild(&app, room_id).expect("rebuild the index"),
            rows,
            "{context}: the reopened index equals its rebuild"
        );
        assert_eq!(
            index::stored_aggregate(app.store(), edited.create_operation_id)
                .expect("read the message row"),
            Some((Some(kept), 0)),
            "{context}: after reopening"
        );
        drop(unlocked);
    }
}

#[test]
fn p8_malformed_fallout_parks_its_scope_without_aborting_an_unrelated_send() {
    let owner = TestAccount::create("p8-fallout-owner");
    let member = TestAccount::create("p8-fallout-member");
    let (room, affected) = room_with_member(&owner, &member, &[]);
    let original = send(&owner, room, affected, "kept signed source", 1100);
    let clean = owner
        .app
        .scoped_rooms()
        .create_channel(owner.device(), room, "clean", 1200)
        .unwrap();
    let topic = index::channel_topic(room, affected).unwrap();
    let key = hub_store::fallout_key(room, topic, 123);
    let mut delta = hub_store::RoomScopedIndexDelta::for_room(room);
    delta.put(RoomScopedIndexTable::Fallout, &key, &[255]);
    owner.app.store().commit_room_scoped_index(&delta).unwrap();
    let written = send(&owner, room, clean, "independent send", 1300);
    assert!(
        owner
            .app
            .store()
            .room_scoped_index_get(RoomScopedIndexTable::Fallout, &key)
            .unwrap()
            .is_none()
    );
    assert!(
        index::listed_message(&owner.app, room, clean, written.message_id)
            .unwrap()
            .is_some()
    );
    assert!(matches!(
        index::listed_message(&owner.app, room, affected, original.message_id),
        Err(super::ScopedRoomError::Pending { .. })
    ));
    let lock = owner.app.scoped_rooms().room_owner(room).unwrap();
    let _guard = lock.lock().unwrap();
    let mut finished = false;
    for _ in 0..100 {
        if !index::reconcile_permission_chunk(&owner.app, room)
            .unwrap()
            .pending
        {
            finished = true;
            break;
        }
    }
    assert!(finished, "repair has a finite cursor");
    assert!(
        index::listed_message(&owner.app, room, affected, original.message_id)
            .unwrap()
            .is_some()
    );
    assert_index_rebuilds(&owner, room, "bad fallout repaired from signed sources");
}

#[test]
fn an_admin_gain_recounts_a_retained_reaction_without_a_new_state() {
    use hub_core::{
        room_permission_controls::RoomPermissionOverrideTarget, room_permissions::RoomPermissions,
    };
    let owner = TestAccount::create("reaction-gain-owner");
    let member = TestAccount::create("reaction-gain-member");
    let (room, channel) = room_with_member(&owner, &member, &[]);
    let message = send(&owner, room, channel, "retained reaction", 1_100);
    import_lanes_of(&owner, &member, room, channel, owner.account_id());
    member
        .app
        .scoped_rooms()
        .set_reaction(
            member.device(),
            room,
            channel,
            message.message_id,
            THUMBS_UP,
            true,
            1_200,
        )
        .unwrap();
    move_states(&member, &owner, room, channel);
    let rooms = owner.app.scoped_rooms();
    rooms
        .set_channel_permission_override(
            owner.device(),
            room,
            channel,
            RoomPermissionOverrideTarget::Everyone,
            RoomPermissions::NONE,
            RoomPermissions::ADD_REACTIONS,
            1_300,
        )
        .unwrap();
    rooms
        .settle_permissions(room, PermissionTarget::Channel(channel))
        .unwrap();
    assert!(chip_counts(&owner, message).is_empty());
    rooms
        .appoint_admin(owner.device(), room, member.account_id(), 1_400)
        .unwrap();
    assert_eq!(
        chip_counts(&owner, message),
        vec![(THUMBS_UP.to_owned(), 1)]
    );
    assert_index_rebuilds(&owner, room, "gain recount agrees with a rebuild");
}

#[test]
fn statement_free_role_loss_does_not_snapshot_5000_subjects_in_ten_channels() {
    use hub_core::room_permissions::RoomPermissions;
    let owner = TestAccount::create("loss-scale-owner");
    let member = TestAccount::create("loss-scale-member");
    let (room, _) = room_with_member(&owner, &member, &[]);
    let rooms = owner.app.scoped_rooms();
    for n in 0..9 {
        rooms
            .create_channel(owner.device(), room, &format!("scale-{n}"), 1_100 + n)
            .unwrap();
    }
    let role = rooms
        .define_role(
            owner.device(),
            room,
            "writers",
            RoomPermissions::DELETE_OTHERS_MESSAGES,
            super::ScopedRoleLook::default(),
            1_200,
        )
        .unwrap();
    rooms
        .assign_role(owner.device(), room, role, member.account_id(), 1_210)
        .unwrap();
    let records_before =
        authoring::fetch_scope_operations(owner.app.store(), authoring::space_scope(room))
            .unwrap()
            .len();
    let loss = rooms
        .update_role(
            owner.device(),
            room,
            role,
            "writers",
            RoomPermissions::NONE,
            super::ScopedRoleLook::default(),
            1_220,
        )
        .unwrap();
    assert_eq!(
        authoring::fetch_scope_operations(owner.app.store(), authoring::space_scope(room))
            .unwrap()
            .len(),
        records_before + 1,
        "a role removal from 500 holders authors one governance record"
    );
    let state = governance::state(&owner.app, room).unwrap();
    assert!(state.automatic_cut_root(loss).is_some());
    let accounts = (1..5_000_u32).map(|n| {
        let mut id = [0x9d; 32];
        id[..4].copy_from_slice(&n.to_be_bytes());
        AccountId::from_bytes(id)
    });
    let shaped = state.with_loss_subjects_for_test(loss, member.account_id(), accounts);
    assert_eq!(shaped.loss_subjects(loss).len(), 5_000);
    assert_eq!(shaped.channels().count(), 10);
    let operation =
        authoring::fetch_scope_operations(owner.app.store(), authoring::space_scope(room))
            .unwrap()
            .into_iter()
            .find(|operation| operation.unsigned.operation_id == loss)
            .unwrap();
    let mut batch = index::IndexBatch::new(&owner.app, room);
    batch.state = Some(Arc::new(shaped));
    batch
        .plan_governance(&BTreeSet::new(), &[operation], &BTreeSet::from([loss]))
        .unwrap();
    let result = batch.finish().unwrap();
    assert!(
        result.rows.len() < 32,
        "loss is retained by reference, not 50,000 subject markers"
    );
}

#[test]
fn a_role_grant_does_not_scan_5000_unrelated_writer_lanes() {
    use hub_core::room_permissions::RoomPermissions;
    let owner = TestAccount::create("grant-work-owner");
    let member = TestAccount::create("grant-work-member");
    let (room, channel) = room_with_member(&owner, &member, &[]);
    send(&member, room, channel, "writer", 1_100);
    import_lanes_of(&member, &owner, room, channel, member.account_id());
    let rooms = owner.app.scoped_rooms();
    let role = rooms
        .define_role(
            owner.device(),
            room,
            "pin",
            RoomPermissions::PIN_MESSAGES,
            super::ScopedRoleLook::default(),
            1_200,
        )
        .unwrap();
    rooms
        .settle_permissions(room, PermissionTarget::Channel(channel))
        .unwrap();
    let topic = index::channel_topic(room, channel).unwrap();
    let mut delta = hub_store::RoomScopedIndexDelta::default();
    for n in 1..=5_000_u32 {
        let mut id = [0x9a; 32];
        id[..4].copy_from_slice(&n.to_be_bytes());
        delta.put(
            RoomScopedIndexTable::Lanes,
            &hub_store::lanes_key(
                topic,
                AccountId::from_bytes(id),
                RoomOperationId::from_bytes(id),
            ),
            &id,
        );
    }
    owner.app.store().commit_room_scoped_index(&delta).unwrap();
    let knobs = owner.app.scoped_room_runtime.index_knobs();
    knobs.take_permission_pairs();
    knobs.take_permission_chains();
    rooms
        .assign_role(owner.device(), room, role, member.account_id(), 1_300)
        .unwrap();
    assert!(
        !index::permission_target_dirty(owner.app.store(), room, Some(channel)).unwrap(),
        "an individual grant needs no room-wide reconciliation"
    );
    assert!(knobs.take_permission_pairs() <= 2);
    assert!(knobs.take_permission_chains() <= 8);
    let rows = index::index_rows(owner.app.store()).unwrap();
    assert!(
        rows.keys()
            .filter(|(table, _)| *table == RoomScopedIndexTable::Fingerprints)
            .count()
            < 10,
        "no fingerprints for unrelated writers"
    );
}

#[test]
fn foreground_permission_settle_is_bounded_and_role_retry_finishes_channel_work() {
    use hub_core::{
        room_permission_controls::RoomPermissionOverrideTarget, room_permissions::RoomPermissions,
    };
    let owner = TestAccount::create("foreground-permission-owner");
    let member = TestAccount::create("foreground-permission-member");
    let (room, channel) = room_with_member(&owner, &member, &[]);
    send(&owner, room, channel, "retained", 1_100);
    let rooms = owner.app.scoped_rooms();
    rooms
        .set_channel_permission_override(
            owner.device(),
            room,
            channel,
            RoomPermissionOverrideTarget::Everyone,
            RoomPermissions::NONE,
            RoomPermissions::ADD_REACTIONS,
            1_200,
        )
        .unwrap();
    assert!(!index::permission_target_dirty(owner.app.store(), room, None).unwrap());
    assert!(index::permission_target_dirty(owner.app.store(), room, Some(channel)).unwrap());
    let revision = owner.app.store().room_scoped_revision(room).unwrap();
    let lock = rooms.room_owner(room).unwrap();
    {
        let _guard = lock.lock().unwrap();
        assert!(matches!(
            index::settle_permissions_held(
                &owner.app,
                room,
                PermissionTarget::All,
                std::time::Duration::ZERO
            ),
            Err(super::ScopedRoomError::Pending { missing: 0 })
        ));
    }
    assert_eq!(
        owner.app.store().room_scoped_revision(room).unwrap(),
        revision
    );
    assert!(index::permission_target_dirty(owner.app.store(), room, Some(channel)).unwrap());
    // No background worker exists in this fixture. The real authoring preflight
    // must finish the channel marker, not just look for a room-wide marker.
    rooms
        .define_role(
            owner.device(),
            room,
            "retry",
            RoomPermissions::NONE,
            super::ScopedRoleLook::default(),
            1_300,
        )
        .unwrap();
    assert!(
        !PermissionTarget::All
            .pending(owner.app.store(), room)
            .unwrap()
    );
    assert_eq!(
        owner.app.store().room_scoped_revision(room).unwrap(),
        revision + 1
    );
}

/// Drains `owner`'s permission reconciliation for `room_id`.
fn reconcile_permissions(owner: &TestAccount, room_id: RoomId) {
    let room_owner = owner.app.scoped_rooms().room_owner(room_id).unwrap();
    let _guard = room_owner.lock().unwrap();
    for _ in 0..64 {
        if !index::reconcile_permission_chunk(&owner.app, room_id)
            .unwrap()
            .pending
        {
            return;
        }
    }
    panic!("bounded fixture must complete");
}

/// ADR 0061 review F1: a move changes no permission, so stored reaction
/// profiles stay; a sync to the category switches the layer and is
/// reconciled like an override, so a reaction the category denies stops
/// counting on the device that holds it.
#[test]
fn a_sync_reconciles_stored_profiles_and_a_move_changes_nothing() {
    use super::{ScopedChannelNeighbors, ScopedRoomError};
    use hub_core::{
        room_permission_controls::RoomPermissionOverrideTarget, room_permissions::RoomPermissions,
    };
    let owner = TestAccount::create("61-sync-owner");
    let member = TestAccount::create("61-sync-member");
    let (room_id, channel_id) = room_with_member(&owner, &member, &[]);
    let first = send(&owner, room_id, channel_id, "reaction target", 1_100);
    import_lanes_of(&owner, &member, room_id, channel_id, owner.account_id());
    member
        .app
        .scoped_rooms()
        .set_reaction(
            member.device(),
            room_id,
            channel_id,
            first.message_id,
            THUMBS_UP,
            true,
            1_200,
        )
        .unwrap();
    move_states(&member, &owner, room_id, channel_id);
    assert_eq!(chip_counts(&owner, first), vec![(THUMBS_UP.to_owned(), 1)]);
    let rooms = owner.app.scoped_rooms();
    let category = rooms
        .create_category(owner.device(), room_id, "quiet", 1_250)
        .unwrap();
    rooms
        .set_category_permission_override(
            owner.device(),
            room_id,
            category,
            RoomPermissionOverrideTarget::Everyone,
            RoomPermissions::NONE,
            RoomPermissions::ADD_REACTIONS,
            1_260,
        )
        .unwrap();
    rooms
        .move_channel(
            owner.device(),
            room_id,
            channel_id,
            Some(category),
            ScopedChannelNeighbors {
                after: None,
                before: None,
            },
            1_270,
        )
        .unwrap();
    reconcile_permissions(&owner, room_id);
    assert_eq!(
        chip_counts(&owner, first),
        vec![(THUMBS_UP.to_owned(), 1)],
        "a move changes no permission"
    );
    rooms
        .sync_channel_permissions(owner.device(), room_id, channel_id, 1_300)
        .unwrap();
    assert!(
        matches!(
            index::listed_message(&owner.app, room_id, channel_id, first.message_id),
            Err(ScopedRoomError::Pending { .. })
        ),
        "a sync leaves permission work"
    );
    reconcile_permissions(&owner, room_id);
    assert!(
        chip_counts(&owner, first).is_empty(),
        "the category's deny reaches the stored reaction"
    );
}

/// ADR 0061 review G4: a move into a category whose sync the rules refuse
/// (the category allows a bit the mover lacks) still moves the channel; the
/// answer says it was not synced, and the channel keeps its own.
#[test]
fn a_refused_sync_leaves_the_move_to_stand_alone() {
    use super::{ScopedChannelNeighbors, roles::ScopedRoleLook};
    use hub_core::{
        room_permission_controls::RoomPermissionOverrideTarget, room_permissions::RoomPermissions,
    };
    let owner = TestAccount::create("61-g4-owner");
    let member = TestAccount::create("61-g4-member");
    let (room_id, channel_id) = room_with_member(&owner, &member, &[]);
    let rooms = owner.app.scoped_rooms();
    let role = rooms
        .define_role(
            owner.device(),
            room_id,
            "mods",
            RoomPermissions::MANAGE_ROLES.union(RoomPermissions::MANAGE_CHANNELS),
            ScopedRoleLook {
                color: None,
                badge: None,
                hoist: false,
            },
            1_100,
        )
        .unwrap();
    rooms
        .assign_role(owner.device(), room_id, role, member.account_id(), 1_110)
        .unwrap();
    let category = rooms
        .create_category(owner.device(), room_id, "pins", 1_120)
        .unwrap();
    rooms
        .set_category_permission_override(
            owner.device(),
            room_id,
            category,
            RoomPermissionOverrideTarget::Everyone,
            RoomPermissions::PIN_MESSAGES,
            RoomPermissions::NONE,
            1_130,
        )
        .unwrap();
    import_governance(&owner, &member, room_id, channel_id);
    let (_, synced) = member
        .app
        .scoped_rooms()
        .move_channel_and_sync(
            member.device(),
            room_id,
            channel_id,
            category,
            ScopedChannelNeighbors {
                after: None,
                before: None,
            },
            1_200,
        )
        .expect("the move stands alone");
    assert!(!synced, "the mover lacks pin_messages");
    let state = governance::state(&member.app, room_id).unwrap();
    assert_eq!(
        state
            .channel_placement(channel_id)
            .and_then(|placement| placement.category_id),
        Some(category)
    );
    assert_eq!(state.channel_permission_source(channel_id), None);
    // The owner, holding every bit, moves and syncs in one batch.
    let (_, synced) = rooms
        .move_channel_and_sync(
            owner.device(),
            room_id,
            channel_id,
            category,
            ScopedChannelNeighbors {
                after: None,
                before: None,
            },
            1_300,
        )
        .unwrap();
    assert!(synced);
    assert_eq!(
        governance::state(&owner.app, room_id)
            .unwrap()
            .channel_permission_source(channel_id),
        Some(category)
    );
}

/// S9: a pin changes what a reader's page shows above its after-cursor, so the next after-read
/// asks for the newest page instead of returning nothing.
#[test]
fn a_pin_gives_an_after_read_a_gap() {
    let owner = TestAccount::create("s9-pin-owner");
    let member = TestAccount::create("s9-pin-member");
    let (room_id, channel_id) = room_with_member(&owner, &member, &[]);
    let target = send(&owner, room_id, channel_id, "pin target", 1_100);
    let after = owner
        .app
        .scoped_rooms()
        .messages(
            owner.device(),
            room_id,
            channel_id,
            ScopedMessagePageRequest {
                before: None,
                limit: 10,
            },
        )
        .expect("read the newest page")
        .after_cursor
        .expect("a newest page starts an after-read");
    owner
        .app
        .scoped_rooms()
        .pin_message(
            owner.device(),
            room_id,
            channel_id,
            target.message_id,
            1_120,
        )
        .expect("pin the message");
    assert!(
        owner
            .app
            .scoped_rooms()
            .messages_after(owner.device(), room_id, channel_id, after, 10)
            .expect("read after the pin")
            .is_none(),
        "the pin changes a message below the cursor and asks for the newest page"
    );
}

/// S9: a pin admitted from a peer bumps the channel counter too, so an after-read over the
/// reader's page gaps as well.
#[test]
fn a_received_pin_gives_an_after_read_a_gap() {
    let owner = TestAccount::create("s9-peer-pin-owner");
    let member = TestAccount::create("s9-peer-pin-member");
    let (room_id, channel_id) = room_with_member(&owner, &member, &[]);
    let target = send(&owner, room_id, channel_id, "pin target", 1_100);
    import_lanes_of(&owner, &member, room_id, channel_id, owner.account_id());
    let after = member
        .app
        .scoped_rooms()
        .messages(
            member.device(),
            room_id,
            channel_id,
            ScopedMessagePageRequest {
                before: None,
                limit: 10,
            },
        )
        .expect("read the newest page")
        .after_cursor
        .expect("a newest page starts an after-read");
    owner
        .app
        .scoped_rooms()
        .pin_message(
            owner.device(),
            room_id,
            channel_id,
            target.message_id,
            1_120,
        )
        .expect("pin the message");
    import_scope(
        &owner,
        &member,
        room_id,
        authoring::channel_scope(room_id, channel_id),
    );
    assert!(
        member
            .app
            .scoped_rooms()
            .messages_after(member.device(), room_id, channel_id, after, 10)
            .expect("read after the received pin")
            .is_none(),
        "the received pin changes a message below the cursor and asks for the newest page"
    );
}

/// Deep red-team finding 9: the tip walk has no step bound, so a prefix more
/// than 65,536 operations below a forked tip stays on the committed path.
#[test]
fn a_cut_tip_walk_has_no_step_bound() {
    use std::collections::BTreeMap;
    let id = |value: u32| {
        let mut bytes = [0u8; 32];
        bytes[..4].copy_from_slice(&value.to_be_bytes());
        RoomOperationId::from_bytes(bytes)
    };
    let tip = id(70_000);
    let candidate = id(0);
    let mut previous = BTreeMap::new();
    for value in 1..=70_000u32 {
        previous.insert(id(value), id(value - 1));
    }
    assert!(
        super::index::predecessor_path_contains(tip, candidate, |current| {
            Ok::<_, ()>(previous.get(&current).copied())
        })
        .unwrap(),
        "a 70,000-step prefix is still on the tip's path"
    );
}
