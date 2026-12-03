//! In-process tests for ADR 0055 plan slice S34d's second half, owner
//! decisions 29, 32 and 33: the channel keys an Admin appointment and a role
//! assignment carry, the record and rotation an Admin removal carries, and
//! the sweep (`super::sweep`) that completes, from another member's device,
//! what a batch's author could not reach -- a role assignment by a member
//! outside the channel, and a leave, rotated by two devices at once.
//!
//! Every test moves data between accounts with
//! [`super::ScopedRoomUseCases::import_operations`] and runs a sweep by
//! calling [`super::ScopedRoomUseCases::sweep_channels`] directly, so every
//! admission and every sweep is explicit; no session runs, so every test
//! authors against small constants. `TestAccount` and the fixtures are
//! trimmed copies of `channel_access_tests.rs`' own, per its doc comment
//! about copying rather than sharing helpers across sibling test modules.

use std::{
    collections::{BTreeMap, BTreeSet},
    sync::Arc,
    time::Duration,
};

use hub_core::{
    channel_object::derive_channel_object_commitment_digest,
    channel_publication::decode_scoped_channel_publication,
    ids::{AccountId, ChannelKeyEpochId, DeviceId, RoomChannelId, RoomId, RoomOperationId},
    room_operation::RoomOperationKind,
    room_permissions::RoomPermissions,
    room_scope::RoomScopeIdBody,
    room_scoped_control::{RoomChannelAccessGrantee, RoomChannelAccessMode},
};
use hub_crypto::{DeviceKeyBundle, VaultPassword};
use hub_room::GovernanceState;
use hub_store::LocalIdentity;

use tokio_util::sync::CancellationToken;

use crate::{HubApp, InitialVaultProtector, StateInvalidationScope};

use super::{
    ScopedMessageContent, ScopedMessagePageRequest, authoring, epoch_rotation, governance, index,
    registry::{ScopedAdmissionPath, ScopedLiveAdmission, ScopedLiveOperation},
    session_runtime::current_time_ms,
    sweep::{
        DeferredSteps, RankedSteps, RankedSweep, ScopedSweeps, SweepPass, SweepTarget,
        SweptChannels, rank_wait, run_ranked, sweep_rank, sweep_trigger,
    },
};

const READ_WRITE: RoomChannelAccessMode = RoomChannelAccessMode::READ_WRITE;

/// One locally created account plus its data directory, closed over its own
/// `HubApp`: `channel_access_tests.rs`' own.
struct TestAccount {
    _dir: tempfile::TempDir,
    app: Arc<HubApp>,
    identity: LocalIdentity,
    device: Arc<DeviceKeyBundle>,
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
        Self {
            _dir: dir,
            app,
            identity,
            device: unlocked.into_shared_signing_device(),
        }
    }

    fn device(&self) -> &DeviceKeyBundle {
        &self.device
    }

    fn shared_device(&self) -> Arc<DeviceKeyBundle> {
        Arc::clone(&self.device)
    }

    fn account_id(&self) -> AccountId {
        self.identity.account_id()
    }
}

/// Imports `from`'s whole `scope` into `to`, with the channel object of
/// every message in it, and requires nothing to be rejected. Copied from
/// `channel_access_tests.rs`.
fn import_scope(from: &TestAccount, to: &TestAccount, room_id: RoomId, scope: RoomScopeIdBody) {
    let operations = authoring::fetch_scope_operations(from.app.store(), scope)
        .expect("read the source scope's operations");
    let mut objects = Vec::new();
    for operation in &operations {
        if operation.unsigned.id_body.operation_kind != RoomOperationKind::MESSAGE {
            continue;
        }
        let publication = decode_scoped_channel_publication(operation).expect("decode publication");
        let object_id = derive_channel_object_commitment_digest(&publication.commitment)
            .expect("derive channel object id");
        if let Some(object) = from
            .app
            .store()
            .room_scoped_object(object_id)
            .expect("read channel object")
        {
            objects.push(object);
        }
    }
    let report = to
        .app
        .scoped_rooms()
        .import_operations(room_id, operations, objects)
        .expect("import the scope");
    assert!(report.rejected.is_empty(), "import rejected: {report:?}");
}

/// Imports `from`'s whole Space scope into `to`.
fn import_space(from: &TestAccount, to: &TestAccount, room_id: RoomId) {
    import_scope(from, to, room_id, authoring::space_scope(room_id));
}

/// Imports `from`'s whole authority scope of `channel_id` into `to`.
fn import_channel(
    from: &TestAccount,
    to: &TestAccount,
    room_id: RoomId,
    channel_id: RoomChannelId,
) {
    import_scope(
        from,
        to,
        room_id,
        authoring::channel_scope(room_id, channel_id),
    );
}

/// Imports into `to` the writer lane `author` writes under in `channel_id`,
/// as `author`'s own store holds it.
fn import_lane(author: &TestAccount, to: &TestAccount, room_id: RoomId, channel_id: RoomChannelId) {
    let membership = space_state(author, room_id)
        .channel_lane_basis(channel_id, author.account_id())
        .expect("the author reads the channel");
    let lane = authoring::writer_scope(room_id, channel_id, author.account_id(), membership);
    import_scope(author, to, room_id, lane);
}

/// A Space of `owner` and every one of `members`, each registering the
/// others' account authority and admitted in order -- the owner's invite,
/// the member's acceptance -- with the owner's Space scope imported into
/// each at the end. Consumes `at_ms ..= at_ms + 20 + 40 * members.len()`.
fn space_with_members(owner: &TestAccount, members: &[&TestAccount], at_ms: u64) -> RoomId {
    let owner_rooms = owner.app.scoped_rooms();
    let room_id = owner_rooms
        .create_space(owner.device(), "Space", at_ms)
        .expect("create space")
        .room_id;
    let mut everyone: Vec<&TestAccount> = vec![owner];
    everyone.extend(members.iter().copied());
    for a in &everyone {
        for b in &everyone {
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
    let mut step_ms = at_ms + 20;
    for member in members {
        let member_rooms = member.app.scoped_rooms();
        let ticket = owner_rooms
            .invite(owner.device(), room_id, member.account_id(), step_ms)
            .expect("invite member");
        import_space(owner, member, room_id);
        let request = member_rooms
            .request_join(member.device(), &ticket, step_ms + 10)
            .expect("build join request");
        let acceptance = member_rooms
            .accept_join(member.device(), &ticket, request, step_ms + 20)
            .expect("member accepts the invite");
        let acceptance_id = acceptance.unsigned.operation_id;
        let report = owner_rooms
            .import_operations(room_id, vec![acceptance], Vec::new())
            .expect("owner imports the acceptance");
        assert!(report.admitted.contains(&acceptance_id), "{report:?}");
        step_ms += 40;
    }
    for member in members {
        import_space(owner, member, room_id);
    }
    room_id
}

fn space_state(account: &TestAccount, room_id: RoomId) -> Arc<GovernanceState> {
    governance::state(&account.app, room_id).expect("read the Space's governance")
}

/// `subject`'s current membership incarnation as `owner` sees it, as a
/// channel access grantee.
fn member_grantee(
    owner: &TestAccount,
    room_id: RoomId,
    subject: &TestAccount,
) -> RoomChannelAccessGrantee {
    let account_id = subject.account_id();
    let membership_operation_id = space_state(owner, room_id)
        .membership(account_id)
        .expect("a current member");
    RoomChannelAccessGrantee::Member {
        account_id,
        membership_operation_id,
    }
}

/// `author` opens its writer lane in `channel_id` and sends `text` there.
/// Consumes `at_ms ..= at_ms + 1`.
fn send(author: &TestAccount, room_id: RoomId, channel_id: RoomChannelId, text: &str, at_ms: u64) {
    let rooms = author.app.scoped_rooms();
    rooms
        .ensure_writer_lane(author.device(), room_id, channel_id, at_ms)
        .expect("open the writer lane");
    rooms
        .send_text(author.device(), room_id, channel_id, text, at_ms + 1)
        .expect("send a message");
}

/// Every message `account` lists in `channel_id`, oldest first.
fn channel_contents(
    account: &TestAccount,
    room_id: RoomId,
    channel_id: RoomChannelId,
) -> Vec<ScopedMessageContent> {
    super::test_support::finish_deferred_index(&account.app, room_id);
    let mut page = account
        .app
        .scoped_rooms()
        .messages(
            account.device(),
            room_id,
            channel_id,
            ScopedMessagePageRequest {
                before: None,
                limit: 50,
            },
        )
        .expect("read the channel's messages")
        .messages;
    page.reverse();
    page.into_iter().map(|view| view.content).collect()
}

fn available(text: &str) -> ScopedMessageContent {
    ScopedMessageContent::Available {
        text: Some(text.to_owned()),
        attachments: Vec::new(),
        gif: None,
        gif_invalid: false,
        sticker: None,
    }
}

/// The channels `account`'s channel list shows in `room_id`, with the mode
/// it shows for each.
fn listed_channels(
    account: &TestAccount,
    room_id: RoomId,
) -> BTreeMap<RoomChannelId, RoomChannelAccessMode> {
    super::test_support::finish_deferred_index(&account.app, room_id);
    account
        .app
        .scoped_rooms()
        .channels(room_id)
        .expect("list the channels")
        .into_iter()
        .map(|summary| (summary.channel_id, summary.mode))
        .collect()
}

/// `channel_id`'s current key epoch, as `account` sees it.
fn current_epoch(
    account: &TestAccount,
    room_id: RoomId,
    channel_id: RoomChannelId,
) -> ChannelKeyEpochId {
    account
        .app
        .scoped_rooms()
        .channel_current_epoch_id(room_id, channel_id)
        .expect("read the channel's current epoch")
        .expect("the channel has an epoch")
}

/// The accounts a sealed key of `epoch_id` that counts reached in `state`,
/// `account`'s governance, as its content index holds the seals (ADR 0055
/// plan slice S46a).
fn sealed_accounts(
    account: &TestAccount,
    state: &GovernanceState,
    epoch_id: ChannelKeyEpochId,
) -> BTreeSet<AccountId> {
    index::counted_key_grants(account.app.store(), state, epoch_id, None)
        .expect("read the sealed keys")
        .into_iter()
        .map(|counted| counted.target_account_id)
        .collect()
}

/// Every current reader of `channel_id` in `state`, `account`'s governance,
/// that no sealed key of its current epoch reaches
/// ([`epoch_rotation::unsealed_readers`]).
fn unsealed_readers(
    account: &TestAccount,
    state: &GovernanceState,
    channel_id: RoomChannelId,
) -> Vec<(AccountId, RoomOperationId)> {
    epoch_rotation::unsealed_readers(&account.app, state, channel_id)
        .expect("read the unsealed readers")
}

/// Sweeps every channel and every loss of `room_id` on `account`'s device at
/// `at_ms`, as its session runtime's watcher would once the sweep is due.
fn sweep(account: &TestAccount, room_id: RoomId, at_ms: u64) {
    let target = SweepTarget {
        channels: SweptChannels::Every,
        losses: None,
        accounts: Some(BTreeSet::new()),
        seal_others: true,
    };
    account
        .app
        .scoped_rooms()
        .sweep_channels(account.device(), room_id, &target, at_ms)
        .expect("sweep the room's channels");
}

/// An Admin reads a private channel's whole retained history (ADR 0055
/// owner decision 32): the owner's appointment seals every admitted epoch of
/// the channel -- the one the owner's next send rotated away included -- to
/// the new Admin in the same batch, so it reads what was written before and
/// after that rotation, in a channel no grant names it in.
#[test]
fn an_appointed_admin_reads_a_private_channels_whole_history() {
    let owner = TestAccount::create("s34d2-history-owner");
    let bob = TestAccount::create("s34d2-history-bob");
    let carol = TestAccount::create("s34d2-history-carol");
    let dave = TestAccount::create("s34d2-history-dave");
    let bob_account = bob.account_id();
    let room_id = space_with_members(&owner, &[&bob, &carol, &dave], 1_000);
    let owner_rooms = owner.app.scoped_rooms();
    let dave_grantee = member_grantee(&owner, room_id, &dave);
    let staff = owner_rooms
        .create_channel_with_access(
            owner.device(),
            room_id,
            "staff",
            &[
                (member_grantee(&owner, room_id, &carol), READ_WRITE),
                (dave_grantee, READ_WRITE),
            ],
            2_000,
        )
        .expect("create a private channel for carol and dave");
    send(&owner, room_id, staff, "first", 2_100);
    let first_epoch = current_epoch(&owner, room_id, staff);
    let dave_grant = space_state(&owner, room_id)
        .live_access_grants(staff)
        .into_iter()
        .find(|(_, (grantee, _))| *grantee == dave_grantee)
        .map(|(grant_id, _)| grant_id)
        .expect("dave's grant is live");
    owner_rooms
        .revoke_channel_access(owner.device(), room_id, staff, dave_grant, 2_200)
        .expect("revoke dave's grant");
    assert_eq!(
        current_epoch(&owner, room_id, staff),
        first_epoch,
        "a revoke rotates nothing by itself"
    );
    send(&owner, room_id, staff, "second", 2_300);
    let second_epoch = current_epoch(&owner, room_id, staff);
    assert_ne!(
        second_epoch, first_epoch,
        "the owner's send rotates the key"
    );

    owner_rooms
        .appoint_admin(owner.device(), room_id, bob_account, 3_000)
        .expect("appoint bob");
    let owner_staff = space_state(&owner, room_id);
    for epoch_id in [first_epoch, second_epoch] {
        assert!(
            sealed_accounts(&owner, &owner_staff, epoch_id).contains(&bob_account),
            "the appointment's batch seals every epoch to bob"
        );
    }

    import_space(&owner, &bob, room_id);
    import_channel(&owner, &bob, room_id, staff);
    import_lane(&owner, &bob, room_id, staff);
    assert_eq!(
        listed_channels(&bob, room_id).get(&staff),
        Some(&READ_WRITE)
    );
    assert_eq!(
        channel_contents(&bob, room_id, staff),
        vec![available("first"), available("second")]
    );
}

/// Removing an Admin (ADR 0055 owner decisions 32 and 33) states nothing in
/// a private channel where the Admin wrote (P-SPACE-AUTHZ): what it wrote
/// there is kept by its anchor, and the owner's next send rotates the
/// channel's key to its remaining readers: the former Admin no longer lists
/// the channel and holds no key of the new epoch, while a member the
/// channel's grant names reads everything.
#[test]
fn a_removed_admin_stops_reading_a_private_channel_after_its_rotation() {
    let owner = TestAccount::create("s34d2-removal-owner");
    let bob = TestAccount::create("s34d2-removal-bob");
    let carol = TestAccount::create("s34d2-removal-carol");
    let bob_account = bob.account_id();
    let room_id = space_with_members(&owner, &[&bob, &carol], 1_000);
    let owner_rooms = owner.app.scoped_rooms();
    let staff = owner_rooms
        .create_channel_with_access(
            owner.device(),
            room_id,
            "staff",
            &[(member_grantee(&owner, room_id, &carol), READ_WRITE)],
            2_000,
        )
        .expect("create a private channel for carol");
    owner_rooms
        .appoint_admin(owner.device(), room_id, bob_account, 2_100)
        .expect("appoint bob");
    import_space(&owner, &bob, room_id);
    import_channel(&owner, &bob, room_id, staff);
    import_lane(&owner, &bob, room_id, staff);
    send(&bob, room_id, staff, "from bob", 2_200);
    import_lane(&bob, &owner, room_id, staff);
    let replaced = current_epoch(&owner, room_id, staff);

    owner_rooms
        .remove_admin(owner.device(), room_id, bob_account, 3_000)
        .expect("remove bob's appointment");
    let owner_staff = space_state(&owner, room_id);
    assert_eq!(owner_staff.channel_access(bob_account, staff), None);
    assert_eq!(
        channel_contents(&owner, room_id, staff),
        vec![available("from bob")]
    );
    assert_eq!(
        current_epoch(&owner, room_id, staff),
        replaced,
        "the removal rotates nothing by itself"
    );
    send(&owner, room_id, staff, "after", 3_100);
    let rotated = current_epoch(&owner, room_id, staff);
    assert_ne!(rotated, replaced, "the owner's send rotates the key");
    assert_eq!(
        sealed_accounts(&owner, &owner_staff, rotated),
        BTreeSet::from([owner.account_id(), carol.account_id()])
    );

    import_space(&owner, &carol, room_id);
    import_channel(&owner, &carol, room_id, staff);
    import_lane(&owner, &carol, room_id, staff);
    import_lane(&bob, &carol, room_id, staff);
    assert_eq!(
        channel_contents(&carol, room_id, staff),
        vec![available("from bob"), available("after")]
    );
    import_space(&owner, &bob, room_id);
    import_channel(&owner, &bob, room_id, staff);
    assert!(!listed_channels(&bob, room_id).contains_key(&staff));
    let bob_key = bob
        .app
        .scoped_rooms()
        .resolve_channel_epoch_key(room_id, staff, bob.device(), rotated)
        .expect("resolve bob's key for the new epoch");
    assert!(bob_key.is_none(), "no key of the new epoch reached bob");
}

/// A role assignment gives its subject the channels the role's grant opens
/// (ADR 0055 owner decision 32): its own batch seals the current epoch of
/// such a channel to the subject, which then reads what was written there
/// before, while a member without the role still sees nothing of it.
/// F4: a kicker that sends nothing still rotates once its sweep is due. The
/// first kick is in-batch, the second inside the window is lazy, and the
/// owner's due sweep makes the rotation.
#[test]
fn an_in_window_kick_rotates_when_the_kickers_sweep_is_due() {
    let owner = TestAccount::create("f4-sweep-owner");
    let bob = TestAccount::create("f4-sweep-bob");
    let carol = TestAccount::create("f4-sweep-carol");
    let room_id = space_with_members(&owner, &[&bob, &carol], 1_000);
    let channel = owner
        .app
        .scoped_rooms()
        .create_channel(owner.device(), room_id, "general", 1_100)
        .expect("create a public channel");
    owner
        .app
        .scoped_rooms()
        .kick_member(owner.device(), room_id, bob.account_id(), 700_000)
        .expect("the owner kicks bob");
    let before = current_epoch(&owner, room_id, channel);
    owner
        .app
        .scoped_rooms()
        .kick_member(owner.device(), room_id, carol.account_id(), 700_010)
        .expect("the owner kicks carol inside the window");
    assert_eq!(
        current_epoch(&owner, room_id, channel),
        before,
        "the second kick is lazy"
    );

    sweep(
        &owner,
        room_id,
        700_000 + super::denial::rotation_window_ms() + 1,
    );

    assert_ne!(
        current_epoch(&owner, room_id, channel),
        before,
        "the due sweep rotates the lazy loss"
    );
}

/// External review (perf #1): a due sweep seals its rotation off the room
/// lock and takes the lock only to commit it. The off-lock rotation's hook
/// runs between the sealing and the commit: it runs at all only on that path,
/// and a sweep still holding the lock there would deadlock on the commit's
/// own lock.
#[test]
fn a_due_sweep_seals_its_rotation_off_the_room_lock() {
    let owner = TestAccount::create("perf1-sweep-owner");
    let bob = TestAccount::create("perf1-sweep-bob");
    let carol = TestAccount::create("perf1-sweep-carol");
    let room_id = space_with_members(&owner, &[&bob, &carol], 1_000);
    let channel = owner
        .app
        .scoped_rooms()
        .create_channel(owner.device(), room_id, "general", 1_100)
        .expect("create a public channel");
    owner
        .app
        .scoped_rooms()
        .kick_member(owner.device(), room_id, bob.account_id(), 700_000)
        .expect("the owner kicks bob");
    let before = current_epoch(&owner, room_id, channel);
    owner
        .app
        .scoped_rooms()
        .kick_member(owner.device(), room_id, carol.account_id(), 700_010)
        .expect("the owner kicks carol inside the window");
    let sealed_off_lock = std::rc::Rc::new(std::cell::Cell::new(false));
    let seen = std::rc::Rc::clone(&sealed_off_lock);
    super::epoch_rotation::set_before_off_lock_commit_for_test(move || seen.set(true));

    sweep(
        &owner,
        room_id,
        700_000 + super::denial::rotation_window_ms() + 1,
    );

    assert!(
        sealed_off_lock.get(),
        "the sweep sealed its rotation off the lock"
    );
    assert_ne!(current_epoch(&owner, room_id, channel), before);
}

/// Creates a Space whose public channel is exposed by two kicks: the first
/// rotates in its batch, the second inside the window leaves an owed rotation
/// due a minute after `now_ms`.
fn space_with_an_owed_rotation(
    owner: &TestAccount,
    bob: &TestAccount,
    carol: &TestAccount,
    now_ms: u64,
) -> (RoomId, RoomChannelId) {
    let room_id = space_with_members(owner, &[bob, carol], 1_000);
    let channel = owner
        .app
        .scoped_rooms()
        .create_channel(owner.device(), room_id, "general", 1_100)
        .expect("create a public channel");
    owner
        .app
        .scoped_rooms()
        .kick_member(owner.device(), room_id, bob.account_id(), now_ms - 1_000)
        .expect("the first kick rotates in its batch");
    let before = current_epoch(owner, room_id, channel);
    owner
        .app
        .scoped_rooms()
        .kick_member(owner.device(), room_id, carol.account_id(), now_ms)
        .expect("the second kick records an owed rotation");
    assert_eq!(
        current_epoch(owner, room_id, channel),
        before,
        "the second kick waits"
    );
    assert_eq!(
        owner
            .app
            .store()
            .room_scoped_owed_rotation_earliest(room_id)
            .expect("read the owed rotation"),
        Some(now_ms + 60_000)
    );
    (room_id, channel)
}

async fn wait_for_owed_payment(mut condition: impl FnMut() -> bool) {
    for _ in 0..20_000 {
        if condition() {
            return;
        }
        tokio::task::yield_now().await;
    }
    // The pay runs on a blocking thread the paused clock does not wait for:
    // under a loaded test binary the yields above can end before it does, so
    // give it real time too.
    let deadline = std::time::Instant::now() + Duration::from_secs(30);
    while std::time::Instant::now() < deadline {
        if condition() {
            return;
        }
        tokio::task::yield_now().await;
    }
    panic!("the watcher never paid the owed rotation");
}

/// Advances the paused clock a second at a time until the watcher's pass has
/// done what `condition` reads: its own task's start is not observable, so a
/// fixed advance could run before its first pass.
async fn advance_until_watcher(mut condition: impl FnMut() -> bool) {
    for _ in 0..200 {
        if condition() {
            return;
        }
        tokio::time::advance(Duration::from_secs(1)).await;
        for _ in 0..200 {
            tokio::task::yield_now().await;
        }
    }
    // The pass runs on a blocking thread the paused clock does not wait for: a fast machine
    // can spend the yields above before it ends, so give it real time without advancing.
    let deadline = std::time::Instant::now() + Duration::from_secs(30);
    while std::time::Instant::now() < deadline {
        if condition() {
            return;
        }
        tokio::task::yield_now().await;
    }
    panic!("the watcher never paid the owed rotation");
}

/// CLK-3: a row written while the clock was far ahead is paid once the clock
/// is set right, not when the clock reaches that date.
#[tokio::test(start_paused = true)]
async fn the_watcher_pays_a_row_dated_far_ahead_now() {
    let owner = TestAccount::create("clk3-pay-owner");
    let bob = TestAccount::create("clk3-pay-bob");
    let carol = TestAccount::create("clk3-pay-carol");
    let now_ms = current_time_ms().expect("the local clock is readable");
    let far_ms = now_ms + 4 * 365 * 24 * 60 * 60 * 1_000;
    let (room_id, channel) = space_with_an_owed_rotation(&owner, &bob, &carol, now_ms);
    // The row as a clock four years ahead wrote it.
    let store = owner.app.store();
    let owed = store.room_scoped_owed_rotations(room_id).unwrap();
    store
        .clear_room_scoped_owed_rotations_if_unchanged(room_id, &owed)
        .unwrap();
    for (line, _) in &owed {
        store
            .record_room_scoped_owed_rotation(room_id, *line, far_ms)
            .unwrap();
    }
    assert_eq!(
        store.room_scoped_owed_rotation_earliest(room_id).unwrap(),
        Some(far_ms)
    );
    let before = current_epoch(&owner, room_id, channel);

    let cancel = CancellationToken::new();
    let mut sweeps = ScopedSweeps::new(cancel.clone());
    sweeps.watch(&owner.app, &owner.shared_device(), [room_id]);
    advance_until_watcher(|| {
        current_epoch(&owner, room_id, channel) != before
            && owner
                .app
                .store()
                .room_scoped_owed_rotation_earliest(room_id)
                .expect("read the owed rotation")
                .is_none()
    })
    .await;

    cancel.cancel();
    sweeps.shutdown().await;
}

/// SEC-1: the watcher pays a row due a minute after the loss, with no send
/// and no second trigger.
#[tokio::test(start_paused = true)]
async fn the_watcher_pays_a_row_due_in_sixty_seconds() {
    let owner = TestAccount::create("sec1-pay-owner");
    let bob = TestAccount::create("sec1-pay-bob");
    let carol = TestAccount::create("sec1-pay-carol");
    let now_ms = current_time_ms().expect("the local clock is readable");
    let (room_id, channel) = space_with_an_owed_rotation(&owner, &bob, &carol, now_ms);
    let before = current_epoch(&owner, room_id, channel);

    let cancel = CancellationToken::new();
    let mut sweeps = ScopedSweeps::new(cancel.clone());
    sweeps.watch(&owner.app, &owner.shared_device(), [room_id]);
    advance_until_watcher(|| {
        current_epoch(&owner, room_id, channel) != before
            && owner
                .app
                .store()
                .room_scoped_owed_rotation_earliest(room_id)
                .expect("read the owed rotation")
                .is_none()
    })
    .await;

    cancel.cancel();
    sweeps.shutdown().await;
}

/// SEC-1: a watcher starts before the loss, so the row exists only in the
/// watcher's own running life: the authored loss batch re-arms it, and the
/// next due row is paid. Without the re-arm the watcher sleeps for ever.
/// The coalescing window is judged on the test's own clock
/// (`governance::owed_rotation_clock_ms`), never on how fast the machine
/// ran, so the test is deterministic.
#[tokio::test(start_paused = true)]
async fn a_watcher_started_before_the_loss_pays_the_row_it_records() {
    let owner = TestAccount::create("sec1-live-owner");
    let bob = TestAccount::create("sec1-live-bob");
    let carol = TestAccount::create("sec1-live-carol");
    let dave = TestAccount::create("sec1-live-dave");
    let now_ms = current_time_ms().expect("the local clock is readable");
    let room_id = space_with_members(&owner, &[&bob, &carol, &dave], 1_000);
    let channel = owner
        .app
        .scoped_rooms()
        .create_channel(owner.device(), room_id, "general", 1_100)
        .expect("create a public channel");
    owner
        .app
        .scoped_rooms()
        .kick_member(owner.device(), room_id, bob.account_id(), now_ms - 1_000)
        .expect("the first kick rotates in its batch");
    owner
        .app
        .scoped_rooms()
        .kick_member(owner.device(), room_id, carol.account_id(), now_ms)
        .expect("the second kick records a row");
    let before = current_epoch(&owner, room_id, channel);
    // When the first row is paid, the line's epoch is past its window.
    governance::set_admission_clock(&owner.app, now_ms + 1_000);

    let cancel = CancellationToken::new();
    let mut sweeps = ScopedSweeps::new(cancel.clone());
    sweeps.watch(&owner.app, &owner.shared_device(), [room_id]);
    advance_until_watcher(|| {
        current_epoch(&owner, room_id, channel) != before
            && owner
                .app
                .store()
                .room_scoped_owed_rotation_earliest(room_id)
                .expect("read the owed rotation")
                .is_none()
    })
    .await;
    let paid = current_epoch(&owner, room_id, channel);
    // The paid rotation was signed at the test's clock; the second row is
    // paid once that epoch is past its window too.
    governance::set_admission_clock(&owner.app, now_ms + 2_000);

    owner
        .app
        .scoped_rooms()
        .kick_member(owner.device(), room_id, dave.account_id(), now_ms + 10)
        .expect("a later loss inside the window records a new row");
    assert_eq!(
        owner
            .app
            .store()
            .room_scoped_owed_rotation_earliest(room_id)
            .expect("read the owed rotation"),
        Some(now_ms + 60_010)
    );
    advance_until_watcher(|| {
        current_epoch(&owner, room_id, channel) != paid
            && owner
                .app
                .store()
                .room_scoped_owed_rotation_earliest(room_id)
                .expect("read the owed rotation")
                .is_none()
    })
    .await;

    cancel.cancel();
    sweeps.shutdown().await;
}

/// SEC-1: the pay itself rotates the exposed line and clears its row in the
/// same write.
#[test]
fn paying_an_owed_rotation_rotates_and_clears_it() {
    let owner = TestAccount::create("sec1-direct-owner");
    let bob = TestAccount::create("sec1-direct-bob");
    let carol = TestAccount::create("sec1-direct-carol");
    let now_ms = current_time_ms().expect("the local clock is readable");
    let (room_id, channel) = space_with_an_owed_rotation(&owner, &bob, &carol, now_ms);
    let before = current_epoch(&owner, room_id, channel);
    let state = space_state(&owner, room_id);
    let line = state.space_line();
    assert_eq!(
        owner
            .app
            .store()
            .room_scoped_owed_rotations_due(room_id, now_ms + 60_000)
            .expect("read due rows")
            .into_iter()
            .map(|(line, _)| line)
            .collect::<Vec<_>>(),
        vec![line]
    );
    assert_eq!(
        epoch_rotation::epoch_refresh_with_bundles(&owner.app, &state, line)
            .expect("read the refresh"),
        epoch_rotation::EpochRefresh::Rotate
    );

    owner
        .app
        .scoped_rooms()
        .pay_owed_rotations(owner.device(), room_id, now_ms + 60_000)
        .expect("pay the owed rotation");

    assert_eq!(
        owner
            .app
            .store()
            .room_scoped_owed_rotation_earliest(room_id)
            .expect("read the owed rotation"),
        None,
        "the pay leaves the row when it does not rotate"
    );
    assert_ne!(current_epoch(&owner, room_id, channel), before);
}

/// SEC-1: the row survives a restart, and the new watcher's first pass after
/// its due time pays it.
#[tokio::test(start_paused = true)]
async fn a_restart_pays_the_owed_rotation_left_by_the_old_watcher() {
    let owner = TestAccount::create("sec1-restart-owner");
    let bob = TestAccount::create("sec1-restart-bob");
    let carol = TestAccount::create("sec1-restart-carol");
    let now_ms = current_time_ms().expect("the local clock is readable");
    let (room_id, channel) = space_with_an_owed_rotation(&owner, &bob, &carol, now_ms);
    let before = current_epoch(&owner, room_id, channel);

    let first_cancel = CancellationToken::new();
    let mut first = ScopedSweeps::new(first_cancel.clone());
    first.watch(&owner.app, &owner.shared_device(), [room_id]);
    tokio::time::advance(Duration::from_secs(10)).await;
    first_cancel.cancel();
    first.shutdown().await;

    let second_cancel = CancellationToken::new();
    let mut second = ScopedSweeps::new(second_cancel.clone());
    second.watch(&owner.app, &owner.shared_device(), [room_id]);
    advance_until_watcher(|| {
        current_epoch(&owner, room_id, channel) != before
            && owner
                .app
                .store()
                .room_scoped_owed_rotation_earliest(room_id)
                .expect("read the owed rotation")
                .is_none()
    })
    .await;

    second_cancel.cancel();
    second.shutdown().await;
}

/// SEC-1: a line another manager already rotated is no longer exposed, so the
/// watcher only clears the row and authors no second rotation.
#[tokio::test(start_paused = true)]
async fn an_already_rotated_line_clears_its_row_without_a_second_rotation() {
    let owner = TestAccount::create("sec1-already-owner");
    let bob = TestAccount::create("sec1-already-bob");
    let carol = TestAccount::create("sec1-already-carol");
    let now_ms = current_time_ms().expect("the local clock is readable");
    let (room_id, channel) = space_with_an_owed_rotation(&owner, &bob, &carol, now_ms);

    let state = space_state(&owner, room_id);
    owner
        .app
        .scoped_rooms()
        .rotate_channel_epoch(owner.device(), &state, channel, now_ms)
        .expect("another rotation lands first");
    let rotated = current_epoch(&owner, room_id, channel);

    let cancel = CancellationToken::new();
    let mut sweeps = ScopedSweeps::new(cancel.clone());
    sweeps.watch(&owner.app, &owner.shared_device(), [room_id]);
    advance_until_watcher(|| {
        owner
            .app
            .store()
            .room_scoped_owed_rotation_earliest(room_id)
            .expect("read the owed rotation")
            .is_none()
    })
    .await;
    assert_eq!(
        current_epoch(&owner, room_id, channel),
        rotated,
        "the watcher authors no second rotation"
    );

    cancel.cancel();
    sweeps.shutdown().await;
}

/// SEC-1: a non-manager is told only after the channel has been exposed for
/// more than ten minutes; a manager is never told, and an unexposed channel is
/// not either.
#[test]
fn the_removed_member_notice_needs_a_non_manager_exposure_older_than_ten_minutes() {
    let owner = TestAccount::create("sec1-notice-owner");
    let bob = TestAccount::create("sec1-notice-bob");
    let carol = TestAccount::create("sec1-notice-carol");
    let dave = TestAccount::create("sec1-notice-dave");
    let now_ms = current_time_ms().expect("the local clock is readable");
    let room_id = space_with_members(&owner, &[&bob, &carol, &dave], 1_000);
    let channel = owner
        .app
        .scoped_rooms()
        .create_channel(owner.device(), room_id, "general", 1_100)
        .expect("create a public channel");
    owner
        .app
        .scoped_rooms()
        .kick_member(owner.device(), room_id, bob.account_id(), now_ms - 1_000)
        .expect("the first kick rotates in its batch");
    owner
        .app
        .scoped_rooms()
        .kick_member(owner.device(), room_id, carol.account_id(), now_ms)
        .expect("the second kick leaves the channel exposed");
    import_space(&owner, &dave, room_id);
    import_channel(&owner, &dave, room_id, channel);
    import_lane(&owner, &dave, room_id, channel);
    let state = space_state(&dave, room_id);
    assert_eq!(
        epoch_rotation::note_exposures(&dave.app, &state, [channel], now_ms),
        Some(now_ms)
    );
    assert_eq!(
        epoch_rotation::epoch_refresh_with_bundles(&dave.app, &state, channel)
            .expect("read the exposure"),
        epoch_rotation::EpochRefresh::Rotate
    );

    assert!(
        !epoch_rotation::removed_member_may_read_at(&dave.app, &state, channel, now_ms),
        "the line stays quiet at first sight"
    );
    assert!(
        !epoch_rotation::removed_member_may_read_at(
            &dave.app,
            &state,
            channel,
            now_ms + 10 * 60 * 1_000,
        ),
        "ten minutes exactly is not more than ten minutes"
    );
    assert!(epoch_rotation::removed_member_may_read_at(
        &dave.app,
        &state,
        channel,
        now_ms + 10 * 60 * 1_000 + 1,
    ));
    assert!(
        !epoch_rotation::removed_member_may_read_at(
            &owner.app,
            &space_state(&owner, room_id),
            channel,
            now_ms + 10 * 60 * 1_000 + 1,
        ),
        "a manager is never told"
    );

    let quiet = owner
        .app
        .scoped_rooms()
        .create_channel(owner.device(), room_id, "quiet", now_ms + 1)
        .expect("create an unexposed channel");
    import_channel(&owner, &dave, room_id, quiet);
    assert!(
        !epoch_rotation::removed_member_may_read_at(
            &dave.app,
            &space_state(&dave, room_id),
            quiet,
            now_ms + 10 * 60 * 1_000 + 1,
        ),
        "an unexposed channel is quiet"
    );
}

/// SEC-1: the notice scan runs in the watcher, never in a channel read: after
/// the watcher's first pass, listing channels on a non-manager scans no key
/// rows, and the line turns on once the stored first sight is over ten
/// minutes old.
#[tokio::test(start_paused = true)]
async fn a_non_managers_channel_listing_never_scans_keys_for_the_notice() {
    let owner = TestAccount::create("sec1-notice-scan-owner");
    let bob = TestAccount::create("sec1-notice-scan-bob");
    let carol = TestAccount::create("sec1-notice-scan-carol");
    let dave = TestAccount::create("sec1-notice-scan-dave");
    let now_ms = current_time_ms().expect("the local clock is readable");
    let room_id = space_with_members(&owner, &[&bob, &carol, &dave], 1_000);
    let channel = owner
        .app
        .scoped_rooms()
        .create_channel(owner.device(), room_id, "general", 1_100)
        .expect("create a public channel");
    owner
        .app
        .scoped_rooms()
        .kick_member(owner.device(), room_id, bob.account_id(), now_ms - 1_000)
        .expect("the first kick rotates in its batch");
    owner
        .app
        .scoped_rooms()
        .kick_member(owner.device(), room_id, carol.account_id(), now_ms)
        .expect("the second kick leaves the channel exposed");
    import_space(&owner, &dave, room_id);
    import_channel(&owner, &dave, room_id, channel);
    import_lane(&owner, &dave, room_id, channel);
    let state = space_state(&dave, room_id);
    let epoch = state
        .channel_key_epoch(channel)
        .expect("the channel has an epoch")
        .epoch_id;

    let cancel = CancellationToken::new();
    let mut sweeps = ScopedSweeps::new(cancel.clone());
    sweeps.watch(&dave.app, &dave.shared_device(), [room_id]);
    advance_until_watcher(|| {
        dave.app
            .scoped_room_runtime
            .exposure_first_seen(room_id, channel, epoch)
            .is_some()
    })
    .await;

    let listed = |account: &TestAccount| {
        account
            .app
            .scoped_rooms()
            .channels(room_id)
            .expect("list the channels")
            .into_iter()
            .find(|summary| summary.channel_id == channel)
            .expect("the channel is listed")
    };
    let before = super::epoch_rotation::key_refresh_reads();
    for _ in 0..8 {
        assert!(
            !listed(&dave).removed_member_may_read,
            "the notice waits ten minutes"
        );
    }
    assert_eq!(
        super::epoch_rotation::key_refresh_reads(),
        before,
        "a channel listing scans no key rows"
    );

    let first_seen_ms = now_ms - 10 * 60 * 1_000 - 1;
    dave.app
        .scoped_room_runtime
        .forget_exposure(room_id, channel);
    dave.app
        .scoped_room_runtime
        .note_exposure(room_id, channel, epoch, first_seen_ms);
    assert!(
        listed(&dave).removed_member_may_read,
        "an exposure first seen more than ten minutes ago is told"
    );
    assert_eq!(
        super::epoch_rotation::key_refresh_reads(),
        before,
        "the aged listing still scans no key rows"
    );

    cancel.cancel();
    sweeps.shutdown().await;
}

/// SEC-1: the notice's line appears when its ten minutes are up and goes as
/// soon as the rotation that ends the exposure is admitted; each event wakes
/// a Space read once.
#[tokio::test(start_paused = true)]
async fn the_removed_member_notice_appears_and_goes_with_its_invalidation() {
    let owner = TestAccount::create("sec1-notice-time-owner");
    let bob = TestAccount::create("sec1-notice-time-bob");
    let carol = TestAccount::create("sec1-notice-time-carol");
    let dave = TestAccount::create("sec1-notice-time-dave");
    let now_ms = current_time_ms().expect("the local clock is readable");
    let room_id = space_with_members(&owner, &[&bob, &carol, &dave], 1_000);
    let channel = owner
        .app
        .scoped_rooms()
        .create_channel_with_access(
            owner.device(),
            room_id,
            "staff",
            &[
                (member_grantee(&owner, room_id, &carol), READ_WRITE),
                (member_grantee(&owner, room_id, &dave), READ_WRITE),
            ],
            1_100,
        )
        .expect("create a private channel");
    owner
        .app
        .scoped_rooms()
        .kick_member(owner.device(), room_id, bob.account_id(), now_ms - 1_000)
        .expect("the first kick rotates in its batch");
    owner
        .app
        .scoped_rooms()
        .kick_member(owner.device(), room_id, carol.account_id(), now_ms)
        .expect("the second kick leaves the channel exposed");
    import_space(&owner, &dave, room_id);
    import_channel(&owner, &dave, room_id, channel);
    import_lane(&owner, &dave, room_id, channel);
    let epoch = space_state(&dave, room_id)
        .channel_key_epoch(channel)
        .expect("the channel has an epoch")
        .epoch_id;
    assert_eq!(
        epoch_rotation::notice_wait_ms(now_ms, now_ms),
        10 * 60 * 1_000,
        "a new exposure falls due ten minutes later"
    );
    // The paused clock moves no wall clock, so seed the first sight just past
    // its ten minutes and check the timer fires from it.
    dave.app.scoped_room_runtime.note_exposure(
        room_id,
        channel,
        epoch,
        now_ms - 10 * 60 * 1_000 - 1,
    );

    let mut invalidations = dave.app.subscribe_state_invalidations();
    let mut space_notices = 0;
    let mut drain =
        |invalidations: &mut tokio::sync::broadcast::Receiver<crate::StateInvalidation>| {
            while let Ok(notice) = invalidations.try_recv() {
                if notice
                    .scopes
                    .as_slice()
                    .contains(&StateInvalidationScope::Space { room_id })
                {
                    space_notices += 1;
                }
            }
            space_notices
        };
    let cancel = CancellationToken::new();
    let mut sweeps = ScopedSweeps::new(cancel.clone());
    sweeps.watch(&dave.app, &dave.shared_device(), [room_id]);
    advance_until_watcher(|| {
        dave.app
            .scoped_room_runtime
            .exposure_first_seen(room_id, channel, epoch)
            .is_some()
    })
    .await;
    advance_until_watcher(|| drain(&mut invalidations) >= 1).await;
    let listed = dave
        .app
        .scoped_rooms()
        .channels(room_id)
        .expect("list the channels")
        .into_iter()
        .find(|summary| summary.channel_id == channel)
        .expect("the channel is listed");
    assert!(
        listed.removed_member_may_read,
        "the line shows after ten minutes"
    );

    let owner_state = space_state(&owner, room_id);
    owner
        .app
        .scoped_rooms()
        .rotate_channel_epoch(owner.device(), &owner_state, channel, now_ms)
        .expect("rotate the exposed channel");
    let owner_epoch = space_state(&owner, room_id)
        .channel_key_epoch(channel)
        .expect("the owner has the epoch")
        .epoch_id;
    import_channel(&owner, &dave, room_id, channel);
    import_lane(&owner, &dave, room_id, channel);
    let dave_epoch = space_state(&dave, room_id)
        .channel_key_epoch(channel)
        .expect("dave has an epoch")
        .epoch_id;
    assert_eq!(dave_epoch, owner_epoch, "dave admits the rotation");
    advance_until_watcher(|| drain(&mut invalidations) >= 2).await;
    let listed = dave
        .app
        .scoped_rooms()
        .channels(room_id)
        .expect("list the channels")
        .into_iter()
        .find(|summary| summary.channel_id == channel)
        .expect("the channel is listed");
    assert!(
        !listed.removed_member_may_read,
        "the line goes with the rotation"
    );

    cancel.cancel();
    sweeps.shutdown().await;
}

/// SEC-1: a Space-scope loss inside the window exposes a public and a private
/// channel the manager reads; one pay rotates both and clears the row.
#[test]
fn one_pay_rotates_a_public_and_a_private_exposed_channel() {
    let owner = TestAccount::create("sec1-pay-both-owner");
    let bob = TestAccount::create("sec1-pay-both-bob");
    let carol = TestAccount::create("sec1-pay-both-carol");
    let now_ms = current_time_ms().expect("the local clock is readable");
    let room_id = space_with_members(&owner, &[&bob, &carol], 1_000);
    let general = owner
        .app
        .scoped_rooms()
        .create_channel(owner.device(), room_id, "general", 1_100)
        .expect("create a public channel");
    let staff = owner
        .app
        .scoped_rooms()
        .create_channel_with_access(
            owner.device(),
            room_id,
            "staff",
            &[(member_grantee(&owner, room_id, &carol), READ_WRITE)],
            2_000,
        )
        .expect("create a private channel for carol");
    assert!(
        space_state(&owner, room_id)
            .channel_lane_basis(staff, owner.account_id())
            .is_some(),
        "the owner reads the private channel"
    );
    owner
        .app
        .scoped_rooms()
        .kick_member(owner.device(), room_id, bob.account_id(), now_ms - 1_000)
        .expect("the first kick rotates in its batch");
    let general_before = current_epoch(&owner, room_id, general);
    let staff_before = current_epoch(&owner, room_id, staff);
    owner
        .app
        .scoped_rooms()
        .kick_member(owner.device(), room_id, carol.account_id(), now_ms)
        .expect("the second kick leaves both channels exposed");
    assert_eq!(
        owner
            .app
            .store()
            .room_scoped_owed_rotation_earliest(room_id)
            .expect("read the owed rotation"),
        Some(now_ms + 60_000)
    );

    owner
        .app
        .scoped_rooms()
        .pay_owed_rotations(owner.device(), room_id, now_ms + 60_000)
        .expect("pay the owed rotation");

    assert_ne!(current_epoch(&owner, room_id, general), general_before);
    assert_ne!(current_epoch(&owner, room_id, staff), staff_before);
    assert_eq!(
        owner
            .app
            .store()
            .room_scoped_owed_rotation_earliest(room_id)
            .expect("read the owed rotation"),
        None,
        "the row is cleared once nothing is left exposed"
    );
}

/// SEC-1: a private channel the manager does not read is not rotated and
/// authors nothing; the public channel still rotates and the row clears.
#[test]
fn one_pay_keeps_the_row_for_a_channel_the_manager_cannot_read() {
    let owner = TestAccount::create("sec1-pay-skip-owner");
    let manager = TestAccount::create("sec1-pay-skip-manager");
    let carol = TestAccount::create("sec1-pay-skip-carol");
    let dave = TestAccount::create("sec1-pay-skip-dave");
    let now_ms = current_time_ms().expect("the local clock is readable");
    let room_id = space_with_members(&owner, &[&manager, &carol, &dave], 1_000);
    let manager_role = owner
        .app
        .scoped_rooms()
        .define_role(
            owner.device(),
            room_id,
            "Manager",
            RoomPermissions::MANAGE_CHANNELS,
            Default::default(),
            1_100,
        )
        .expect("define a manage-channels role");
    owner
        .app
        .scoped_rooms()
        .assign_role(
            owner.device(),
            room_id,
            manager_role,
            manager.account_id(),
            1_200,
        )
        .expect("give the manager its role");
    let general = owner
        .app
        .scoped_rooms()
        .create_channel(owner.device(), room_id, "general", 1_300)
        .expect("create a public channel");
    let staff = owner
        .app
        .scoped_rooms()
        .create_channel_with_access(
            owner.device(),
            room_id,
            "staff",
            &[
                (member_grantee(&owner, room_id, &manager), READ_WRITE),
                (member_grantee(&owner, room_id, &carol), READ_WRITE),
            ],
            2_000,
        )
        .expect("create a private channel for the manager and carol");
    import_channel(&owner, &manager, room_id, staff);
    import_lane(&owner, &manager, room_id, staff);
    let manager_grant = space_state(&owner, room_id)
        .live_access_grants(staff)
        .into_iter()
        .find(|(_, (grantee, _))| *grantee == member_grantee(&owner, room_id, &manager))
        .map(|(grant_id, _)| grant_id)
        .expect("the manager's grant is live");
    owner
        .app
        .scoped_rooms()
        .revoke_channel_access(owner.device(), room_id, staff, manager_grant, now_ms - 500)
        .expect("take the private channel from the manager");
    import_channel(&owner, &manager, room_id, staff);
    import_lane(&owner, &manager, room_id, staff);
    owner
        .app
        .scoped_rooms()
        .kick_member(owner.device(), room_id, dave.account_id(), now_ms - 1_000)
        .expect("the first kick rotates in its batch");
    let general_before = current_epoch(&owner, room_id, general);
    let staff_before = current_epoch(&owner, room_id, staff);
    owner
        .app
        .scoped_rooms()
        .kick_member(owner.device(), room_id, carol.account_id(), now_ms)
        .expect("the second kick exposes both channels to the owner");
    import_space(&owner, &manager, room_id);
    import_channel(&owner, &manager, room_id, general);
    import_lane(&owner, &manager, room_id, general);
    import_channel(&owner, &manager, room_id, staff);
    let manager_state = space_state(&manager, room_id);
    assert!(
        manager_state
            .permission_of(manager.account_id())
            .is_some_and(|held| held.contains(RoomPermissions::MANAGE_CHANNELS)),
        "the manager may rotate"
    );
    assert!(
        manager_state.channels().any(|(id, _)| id == staff),
        "the manager knows the private channel"
    );
    assert!(
        manager_state
            .channel_lane_basis(staff, manager.account_id())
            .is_none(),
        "the manager does not read the private channel"
    );
    manager
        .app
        .store()
        .record_room_scoped_owed_rotation(room_id, manager_state.space_line(), now_ms + 60_000)
        .expect("record a row on the manager's device");
    let staff_epochs_before = space_state(&owner, room_id)
        .channel_key_epochs(staff)
        .count();
    let manager_staff_before = manager_state
        .channel_key_epoch(staff)
        .map(|epoch| epoch.epoch_id);

    manager
        .app
        .scoped_rooms()
        .pay_owed_rotations(manager.device(), room_id, now_ms + 60_000)
        .expect("pay the owed rotation");

    assert_ne!(
        current_epoch(&manager, room_id, general),
        general_before,
        "the public channel rotates"
    );
    assert_eq!(
        current_epoch(&owner, room_id, staff),
        staff_before,
        "nothing is authored in the private channel"
    );
    assert_eq!(
        space_state(&owner, room_id)
            .channel_key_epochs(staff)
            .count(),
        staff_epochs_before,
        "the private channel gains no epoch"
    );
    assert_eq!(
        space_state(&manager, room_id)
            .channel_key_epoch(staff)
            .map(|epoch| epoch.epoch_id),
        manager_staff_before,
        "the manager authors no epoch in the private channel"
    );
    assert_eq!(
        manager
            .app
            .store()
            .room_scoped_owed_rotation_earliest(room_id)
            .expect("read the owed rotation"),
        Some(now_ms + 60_000),
        "the row stays for a manager who can read the private channel"
    );

    // The owner reads both channels: its own row rotates the private one, and
    // the kicked member cannot open the new staff epoch.
    let owner_state = space_state(&owner, room_id);
    owner
        .app
        .store()
        .record_room_scoped_owed_rotation(room_id, owner_state.space_line(), now_ms + 60_000)
        .expect("record the owner's row");
    let staff_before_owner = current_epoch(&owner, room_id, staff);
    owner
        .app
        .scoped_rooms()
        .pay_owed_rotations(owner.device(), room_id, now_ms + 60_000)
        .expect("the owner pays the Space line");
    let staff_after = current_epoch(&owner, room_id, staff);
    assert_ne!(staff_after, staff_before_owner, "the owner rotates staff");
    import_channel(&owner, &carol, room_id, staff);
    import_lane(&owner, &carol, room_id, staff);
    assert!(
        carol
            .app
            .scoped_rooms()
            .resolve_channel_epoch_key(room_id, staff, carol.device(), staff_after)
            .expect("resolve the new staff key")
            .is_none(),
        "the kicked member cannot read staff after the window"
    );
}

/// SEC-1: a rotation that fails leaves the row, and the next pass pays it.
#[test]
fn a_failed_pay_leaves_the_row_for_the_next_pass() {
    let owner = TestAccount::create("sec1-pay-fail-owner");
    let bob = TestAccount::create("sec1-pay-fail-bob");
    let carol = TestAccount::create("sec1-pay-fail-carol");
    let now_ms = current_time_ms().expect("the local clock is readable");
    let room_id = space_with_members(&owner, &[&bob, &carol], 1_000);
    let general = owner
        .app
        .scoped_rooms()
        .create_channel(owner.device(), room_id, "general", 1_100)
        .expect("create a public channel");
    owner
        .app
        .scoped_rooms()
        .kick_member(owner.device(), room_id, bob.account_id(), now_ms - 1_000)
        .expect("the first kick rotates in its batch");
    let before = current_epoch(&owner, room_id, general);
    owner
        .app
        .scoped_rooms()
        .kick_member(owner.device(), room_id, carol.account_id(), now_ms)
        .expect("the second kick leaves an owed rotation");

    let reopens = owner.app.store().database_reopens();
    owner.app.store().set_disk_full_for_test(true);
    owner
        .app
        .scoped_rooms()
        .pay_owed_rotations(owner.device(), room_id, now_ms + 60_000)
        .expect("a failed rotation is kept for the next pass");
    owner.app.store().set_disk_full_for_test(false);
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while owner.app.store().database_reopens() == reopens {
        assert!(
            std::time::Instant::now() < deadline,
            "the database never opened again after the full disk"
        );
        let _ = owner
            .app
            .store()
            .room_scoped_owed_rotation_earliest(room_id);
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
    assert_eq!(current_epoch(&owner, room_id, general), before);
    assert_eq!(
        owner
            .app
            .store()
            .room_scoped_owed_rotation_earliest(room_id)
            .expect("read the owed rotation"),
        Some(now_ms + 60_000),
        "the row survives a failed pass"
    );

    owner
        .app
        .scoped_rooms()
        .pay_owed_rotations(owner.device(), room_id, now_ms + 120_000)
        .expect("the next pass pays it");
    assert_ne!(current_epoch(&owner, room_id, general), before);
    assert_eq!(
        owner
            .app
            .store()
            .room_scoped_owed_rotation_earliest(room_id)
            .expect("read the owed rotation"),
        None
    );
}

/// SEC-1: a watcher's first pass over a room that owes nothing costs one read:
/// even with the disk full, a non-manager's pay writes nothing and succeeds.
#[test]
fn a_room_that_owes_nothing_costs_no_write_at_start() {
    let owner = TestAccount::create("sec1-no-row-owner");
    let bob = TestAccount::create("sec1-no-row-bob");
    let room_id = space_with_members(&owner, &[&bob], 1_000);
    bob.app.store().set_disk_full_for_test(true);
    bob.app
        .scoped_rooms()
        .pay_owed_rotations(
            bob.device(),
            room_id,
            current_time_ms().expect("the local clock is readable"),
        )
        .expect("a room with no row writes nothing");
    bob.app.store().set_disk_full_for_test(false);
    assert!(
        bob.app
            .store()
            .room_scoped_owed_rotations_due(room_id, u64::MAX)
            .expect("read the owed rotations")
            .is_empty()
    );
}

/// SEC-1: a pay whose first exposure pass finds nothing takes no room lock:
/// the row is only cleared, while another writer holds the lock.
#[test]
fn a_pay_that_finds_nothing_exposed_never_takes_the_room_lock() {
    let owner = TestAccount::create("sec1-pay-unlocked-owner");
    let bob = TestAccount::create("sec1-pay-unlocked-bob");
    let carol = TestAccount::create("sec1-pay-unlocked-carol");
    let now_ms = current_time_ms().expect("the local clock is readable");
    let (room_id, channel) = space_with_an_owed_rotation(&owner, &bob, &carol, now_ms);
    let state = space_state(&owner, room_id);
    owner
        .app
        .scoped_rooms()
        .rotate_channel_epoch(owner.device(), &state, channel, now_ms)
        .expect("a rotation ahead of the pay leaves nothing exposed");
    assert_eq!(
        epoch_rotation::epoch_refresh_with_bundles(
            &owner.app,
            &space_state(&owner, room_id),
            channel,
        )
        .expect("read the exposure"),
        epoch_rotation::EpochRefresh::Fresh,
        "nothing is left exposed"
    );

    let use_cases = owner.app.scoped_rooms();
    let room = use_cases.room_owner(room_id).expect("the room's lock");
    let _held = room
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);

    let app = Arc::clone(&owner.app);
    let device = owner.shared_device();
    let (sent, received) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let paid = app
            .scoped_rooms()
            .pay_owed_rotations(&device, room_id, now_ms + 60_000);
        let _ = sent.send(paid.is_ok());
    });
    assert!(
        received
            .recv_timeout(Duration::from_secs(5))
            .expect("a pay with nothing exposed never waits for the room lock"),
        "the pay succeeds"
    );
    assert_eq!(
        owner
            .app
            .store()
            .room_scoped_owed_rotation_earliest(room_id)
            .expect("read the owed rotation"),
        None,
        "the pay clears the row"
    );
}

/// SEC-1 round 4: a loss this device authors after the pay's unlocked exposure
/// pass has read nothing refreshes the row; the clear keeps it, and the next
/// pass rotates what that loss exposed.
#[test]
fn a_loss_authored_after_the_exposure_pass_keeps_its_owed_rotation() {
    let owner = TestAccount::create("sec1-interleave-owner");
    let bob = TestAccount::create("sec1-interleave-bob");
    let carol = TestAccount::create("sec1-interleave-carol");
    let dave = TestAccount::create("sec1-interleave-dave");
    let now_ms = current_time_ms().expect("the local clock is readable");
    let room_id = space_with_members(&owner, &[&bob, &carol, &dave], 1_000);
    let channel = owner
        .app
        .scoped_rooms()
        .create_channel(owner.device(), room_id, "general", 1_100)
        .expect("create a public channel");
    owner
        .app
        .scoped_rooms()
        .kick_member(owner.device(), room_id, bob.account_id(), now_ms - 1_000)
        .expect("the first kick rotates in its batch");
    owner
        .app
        .scoped_rooms()
        .kick_member(owner.device(), room_id, carol.account_id(), now_ms)
        .expect("the second kick leaves an owed rotation");
    let state = space_state(&owner, room_id);
    owner
        .app
        .scoped_rooms()
        .rotate_channel_epoch(owner.device(), &state, channel, now_ms)
        .expect("a rotation ahead of the pay leaves nothing exposed");
    let before = current_epoch(&owner, room_id, channel);
    let line = space_state(&owner, room_id).space_line();
    assert_eq!(
        owner
            .app
            .store()
            .room_scoped_owed_rotation(room_id, line)
            .expect("read the owed rotation")
            .map(|row| row.due_at_ms),
        Some(now_ms + 60_000)
    );

    // The row is read and the exposure pass is done; this loss lands before
    // the clear, as an authored loss under the room lock can.
    let app = Arc::clone(&owner.app);
    let device = owner.shared_device();
    let dave_id = dave.account_id();
    epoch_rotation::set_before_owed_rotation_clear_for_test(Some(Box::new(move || {
        app.scoped_rooms()
            .kick_member(&device, room_id, dave_id, now_ms)
            .expect("the authored loss refreshes the row");
    })));
    owner
        .app
        .scoped_rooms()
        .pay_owed_rotations(owner.device(), room_id, now_ms + 60_000)
        .expect("the empty pass clears only the row it read");

    let kept = owner
        .app
        .store()
        .room_scoped_owed_rotation(room_id, line)
        .expect("read the owed rotation")
        .expect("the row a later loss refreshed survives the clear");
    assert_eq!(
        kept.due_at_ms,
        now_ms + 60_000,
        "the loss coalesced into the row as the pass read it"
    );

    owner
        .app
        .scoped_rooms()
        .pay_owed_rotations(owner.device(), room_id, now_ms + 60_000)
        .expect("the next pass pays the kept row");
    assert_ne!(
        current_epoch(&owner, room_id, channel),
        before,
        "the next pass rotates the channel the authored loss exposed"
    );
    assert_eq!(
        owner
            .app
            .store()
            .room_scoped_owed_rotation_earliest(room_id)
            .expect("read the owed rotation"),
        None,
        "the next pass clears the row"
    );
}

/// SEC-1: a kick whose rotations do not fit the batch leaves an owed row due
/// a minute later, and the pay rotates what it left exposed.
#[test]
fn a_kick_whose_rotations_do_not_fit_the_batch_owes_them() {
    let owner = TestAccount::create("sec1-bound-owner");
    let bob = TestAccount::create("sec1-bound-bob");
    let now_ms = current_time_ms().expect("the local clock is readable");
    let room_id = space_with_members(&owner, &[&bob], 1_000);
    let channel = owner
        .app
        .scoped_rooms()
        .create_channel(owner.device(), room_id, "general", 1_100)
        .expect("create a public channel");
    let before = current_epoch(&owner, room_id, channel);

    super::denial::LOSS_BATCH_LIMIT.with(|limit| limit.set(Some(2)));
    let kick =
        owner
            .app
            .scoped_rooms()
            .kick_member(owner.device(), room_id, bob.account_id(), now_ms);
    super::denial::LOSS_BATCH_LIMIT.with(|limit| limit.set(None));
    kick.expect("the loss itself fits the bound");
    assert_eq!(
        owner
            .app
            .store()
            .room_scoped_owed_rotation_earliest(room_id)
            .expect("read the owed rotation"),
        Some(now_ms + 60_000),
        "the rotation left out for the bound is owed"
    );
    assert_eq!(
        current_epoch(&owner, room_id, channel),
        before,
        "nothing rotated in the batch"
    );

    owner
        .app
        .scoped_rooms()
        .pay_owed_rotations(owner.device(), room_id, now_ms + 60_000)
        .expect("pay the owed rotation");
    assert_ne!(current_epoch(&owner, room_id, channel), before);
    assert_eq!(
        owner
            .app
            .store()
            .room_scoped_owed_rotation_earliest(room_id)
            .expect("read the owed rotation"),
        None
    );
}

/// SEC-1 (coordinator decision): a manager device that admits another
/// device's loss owes the room's rotation too, and its watcher pays it.
#[tokio::test(start_paused = true)]
async fn a_manager_device_that_admits_anothers_loss_owes_a_rotation() {
    let owner = TestAccount::create("sec1-admit-owner");
    let manager = TestAccount::create("sec1-admit-manager");
    let carol = TestAccount::create("sec1-admit-carol");
    let dave = TestAccount::create("sec1-admit-dave");
    let now_ms = current_time_ms().expect("the local clock is readable");
    let room_id = space_with_members(&owner, &[&manager, &carol, &dave], 1_000);
    owner
        .app
        .scoped_rooms()
        .appoint_admin(owner.device(), room_id, manager.account_id(), 1_100)
        .expect("appoint the manager");
    let channel = owner
        .app
        .scoped_rooms()
        .create_channel(owner.device(), room_id, "general", 1_200)
        .expect("create a public channel");
    owner
        .app
        .scoped_rooms()
        .kick_member(owner.device(), room_id, dave.account_id(), now_ms - 1_000)
        .expect("the first kick rotates in its batch");
    let before = current_epoch(&owner, room_id, channel);

    let cancel = CancellationToken::new();
    let mut sweeps = ScopedSweeps::new(cancel.clone());
    sweeps.watch(&manager.app, &manager.shared_device(), [room_id]);
    // The watcher subscribes when its task first runs; let it start before the
    // loss it must admit.
    tokio::time::advance(Duration::from_secs(1)).await;
    for _ in 0..50 {
        tokio::task::yield_now().await;
    }
    owner
        .app
        .scoped_rooms()
        .kick_member(owner.device(), room_id, carol.account_id(), now_ms)
        .expect("the second kick leaves an owed rotation");
    import_space(&owner, &manager, room_id);
    import_channel(&owner, &manager, room_id, channel);
    import_lane(&owner, &manager, room_id, channel);
    advance_until_watcher(|| {
        manager
            .app
            .store()
            .room_scoped_owed_rotation_earliest(room_id)
            .expect("read the owed rotation")
            .is_some()
    })
    .await;
    advance_until_watcher(|| {
        current_epoch(&manager, room_id, channel) != before
            && manager
                .app
                .store()
                .room_scoped_owed_rotation_earliest(room_id)
                .expect("read the owed rotation")
                .is_none()
    })
    .await;

    cancel.cancel();
    sweeps.shutdown().await;
}

/// Multi-account Seeder (review HIGH-2): a manager device whose app only serves still records
/// the room's owed rotation for a loss it admits (a local row, never a signed record), and
/// authors nothing; its next full open pays the row, so the channel key rotates.
#[tokio::test(start_paused = true)]
async fn a_serving_only_manager_records_the_owed_rotation_its_full_open_pays() {
    let owner = TestAccount::create("seeder-owed-owner");
    let manager = TestAccount::create("seeder-owed-manager");
    let carol = TestAccount::create("seeder-owed-carol");
    let dave = TestAccount::create("seeder-owed-dave");
    let now_ms = current_time_ms().expect("the local clock is readable");
    let room_id = space_with_members(&owner, &[&manager, &carol, &dave], 1_000);
    owner
        .app
        .scoped_rooms()
        .appoint_admin(owner.device(), room_id, manager.account_id(), 1_100)
        .expect("appoint the manager");
    let channel = owner
        .app
        .scoped_rooms()
        .create_channel(owner.device(), room_id, "general", 1_200)
        .expect("create a public channel");
    owner
        .app
        .scoped_rooms()
        .kick_member(owner.device(), room_id, dave.account_id(), now_ms - 1_000)
        .expect("the first kick rotates in its batch");
    import_space(&owner, &manager, room_id);
    import_channel(&owner, &manager, room_id, channel);
    import_lane(&owner, &manager, room_id, channel);
    let before = current_epoch(&manager, room_id, channel);
    let own_operations = || {
        [
            authoring::space_scope(room_id),
            authoring::channel_scope(room_id, channel),
        ]
        .into_iter()
        .map(|scope| {
            authoring::fetch_scope_operations(manager.app.store(), scope)
                .expect("read the scope")
                .iter()
                .filter(|operation| {
                    operation.unsigned.id_body.author_account_id == manager.account_id()
                })
                .count()
        })
        .sum::<usize>()
    };
    let own_before = own_operations();

    manager.app.set_serving_only();
    let cancel = CancellationToken::new();
    let mut sweeps = ScopedSweeps::new(cancel.clone());
    sweeps.watch(&manager.app, &manager.shared_device(), [room_id]);
    tokio::time::advance(Duration::from_secs(1)).await;
    for _ in 0..50 {
        tokio::task::yield_now().await;
    }
    owner
        .app
        .scoped_rooms()
        .kick_member(owner.device(), room_id, carol.account_id(), now_ms)
        .expect("the second kick leaves an owed rotation");
    import_space(&owner, &manager, room_id);
    import_channel(&owner, &manager, room_id, channel);
    import_lane(&owner, &manager, room_id, channel);
    advance_until_watcher(|| {
        manager
            .app
            .store()
            .room_scoped_owed_rotation_earliest(room_id)
            .expect("read the owed rotation")
            .is_some()
    })
    .await;
    // Well past the row's due time: a serving-only device still pays nothing.
    tokio::time::advance(Duration::from_secs(300)).await;
    for _ in 0..200 {
        tokio::task::yield_now().await;
    }
    assert_eq!(current_epoch(&manager, room_id, channel), before);
    assert_eq!(
        own_operations(),
        own_before,
        "a serving-only manager authors nothing"
    );
    cancel.cancel();
    sweeps.shutdown().await;

    // The next full open of the same store pays the row.
    manager.app.clear_serving_only_for_test();
    let cancel = CancellationToken::new();
    let mut sweeps = ScopedSweeps::new(cancel.clone());
    sweeps.watch(&manager.app, &manager.shared_device(), [room_id]);
    advance_until_watcher(|| {
        current_epoch(&manager, room_id, channel) != before
            && manager
                .app
                .store()
                .room_scoped_owed_rotation_earliest(room_id)
                .expect("read the owed rotation")
                .is_none()
    })
    .await;
    cancel.cancel();
    sweeps.shutdown().await;
}

/// SEC-1: two manager devices that admit one loss owe the room at different,
/// stable instants; the earlier one rotates, and the later one sees that
/// rotation and pays nothing.
#[test]
fn two_manager_devices_owe_the_room_at_different_instants() {
    let owner = TestAccount::create("sec1-spread-owner");
    let manager_a = TestAccount::create("sec1-spread-manager-a");
    let manager_b = TestAccount::create("sec1-spread-manager-b");
    let manager_c = TestAccount::create("sec1-spread-manager-c");
    let carol = TestAccount::create("sec1-spread-carol");
    let dave = TestAccount::create("sec1-spread-dave");
    let now_ms = current_time_ms().expect("the local clock is readable");
    let managers = [&manager_a, &manager_b, &manager_c];
    let room_id = space_with_members(
        &owner,
        &[&manager_a, &manager_b, &manager_c, &carol, &dave],
        1_000,
    );
    for manager in managers {
        owner
            .app
            .scoped_rooms()
            .appoint_admin(owner.device(), room_id, manager.account_id(), 1_100)
            .expect("appoint the manager");
    }
    let channel = owner
        .app
        .scoped_rooms()
        .create_channel(owner.device(), room_id, "general", 1_200)
        .expect("create a public channel");
    owner
        .app
        .scoped_rooms()
        .kick_member(owner.device(), room_id, carol.account_id(), now_ms - 1_000)
        .expect("the first kick rotates in its batch");
    let before = current_epoch(&owner, room_id, channel);
    owner
        .app
        .scoped_rooms()
        .kick_member(owner.device(), room_id, dave.account_id(), now_ms)
        .expect("the second kick leaves an owed rotation");
    for manager in managers {
        import_space(&owner, manager, room_id);
        import_channel(&owner, manager, room_id, channel);
        import_lane(&owner, manager, room_id, channel);
    }
    let line = space_state(&manager_a, room_id).space_line();
    let spread = |manager: &TestAccount| {
        super::sweep::owed_rotation_spread_ms(manager.device().device_id(), room_id)
    };
    let mut pair = None;
    for (index, first) in managers.iter().enumerate() {
        for second in &managers[index + 1..] {
            if spread(first) != spread(second) {
                pair = Some((*first, *second));
                break;
            }
        }
        if pair.is_some() {
            break;
        }
    }
    let (first, second) = pair.expect("two manager devices have different spreads");
    let due = |manager: &TestAccount| {
        manager
            .app
            .store()
            .room_scoped_owed_rotation(room_id, line)
            .expect("read the owed rotation")
            .map(|row| row.due_at_ms)
    };
    let owe_start_ms = current_time_ms().expect("the local clock is readable");
    assert!(
        super::sweep::owe_room_rotation(&first.app, first.device(), room_id),
        "the first manager owes the room"
    );
    assert!(
        super::sweep::owe_room_rotation(&second.app, second.device(), room_id),
        "the second manager owes the room"
    );
    let owe_end_ms = current_time_ms().expect("the local clock is readable");
    let first_due = due(first).expect("the first manager's row");
    let second_due = due(second).expect("the second manager's row");
    let expected = |at_ms: u64, manager: &TestAccount| at_ms + 60_000 + spread(manager);
    assert!((expected(owe_start_ms, first)..=expected(owe_end_ms, first)).contains(&first_due));
    assert!((expected(owe_start_ms, second)..=expected(owe_end_ms, second)).contains(&second_due));
    assert_ne!(first_due, second_due, "the managers are spread apart");
    let (earlier, earlier_due, later, later_due) = if first_due < second_due {
        (first, first_due, second, second_due)
    } else {
        (second, second_due, first, first_due)
    };

    earlier
        .app
        .scoped_rooms()
        .pay_owed_rotations(earlier.device(), room_id, earlier_due)
        .expect("the earlier manager pays its rotation");
    let rotated = current_epoch(earlier, room_id, channel);
    assert_ne!(rotated, before, "the earlier manager rotates the channel");
    assert_eq!(due(earlier), None, "the earlier manager clears its row");

    import_space(earlier, later, room_id);
    import_channel(earlier, later, room_id, channel);
    import_lane(earlier, later, room_id, channel);
    assert_eq!(
        current_epoch(later, room_id, channel),
        rotated,
        "the later manager sees the earlier rotation"
    );
    let epochs = space_state(later, room_id)
        .channel_key_epochs(channel)
        .count();

    later
        .app
        .scoped_rooms()
        .pay_owed_rotations(later.device(), room_id, later_due)
        .expect("the later manager pays nothing");
    assert_eq!(
        current_epoch(later, room_id, channel),
        rotated,
        "the later manager authors no second rotation"
    );
    assert_eq!(
        space_state(later, room_id)
            .channel_key_epochs(channel)
            .count(),
        epochs,
        "the later manager gains no epoch"
    );
    assert_eq!(due(later), None, "the later manager clears its row");
}

/// SEC-1: the first inbound loss writes the room's row; the next 299 only
/// read it. A raid of 300 loss batches costs one durable write, not 300.
#[test]
fn three_hundred_inbound_losses_write_the_row_once() {
    let owner = TestAccount::create("sec1-one-write-owner");
    let manager = TestAccount::create("sec1-one-write-manager");
    let carol = TestAccount::create("sec1-one-write-carol");
    let dave = TestAccount::create("sec1-one-write-dave");
    let now_ms = current_time_ms().expect("the local clock is readable");
    let room_id = space_with_members(&owner, &[&manager, &carol, &dave], 1_000);
    owner
        .app
        .scoped_rooms()
        .appoint_admin(owner.device(), room_id, manager.account_id(), 1_100)
        .expect("appoint the manager");
    let channel = owner
        .app
        .scoped_rooms()
        .create_channel(owner.device(), room_id, "general", 1_200)
        .expect("create a public channel");
    owner
        .app
        .scoped_rooms()
        .kick_member(owner.device(), room_id, carol.account_id(), now_ms - 1_000)
        .expect("the first kick rotates in its batch");
    owner
        .app
        .scoped_rooms()
        .kick_member(owner.device(), room_id, dave.account_id(), now_ms)
        .expect("the second kick leaves an owed rotation");
    import_space(&owner, &manager, room_id);
    import_channel(&owner, &manager, room_id, channel);
    import_lane(&owner, &manager, room_id, channel);
    let line = space_state(&manager, room_id).space_line();

    assert!(super::sweep::owe_room_rotation(
        &manager.app,
        manager.device(),
        room_id
    ));
    let first = manager
        .app
        .store()
        .room_scoped_owed_rotation(room_id, line)
        .expect("read the owed rotation")
        .expect("the first inbound loss writes the row");

    manager.app.store().set_disk_full_for_test(true);
    for _ in 0..299 {
        assert!(
            super::sweep::owe_room_rotation(&manager.app, manager.device(), room_id),
            "a present row is only read"
        );
    }
    manager.app.store().set_disk_full_for_test(false);
    assert_eq!(
        manager
            .app
            .store()
            .room_scoped_owed_rotation(room_id, line)
            .expect("read the owed rotation"),
        Some(first),
        "nothing changed the row"
    );
}

/// SEC-1: a loss that fell out of a lagged admission broadcast still gets
/// this manager device's durable owed row.
#[tokio::test(start_paused = true)]
async fn a_lagged_admission_broadcast_still_owes_the_room_rotation() {
    let owner = TestAccount::create("sec1-lag-owner");
    let manager = TestAccount::create("sec1-lag-manager");
    let carol = TestAccount::create("sec1-lag-carol");
    let dave = TestAccount::create("sec1-lag-dave");
    let now_ms = current_time_ms().expect("the local clock is readable");
    let room_id = space_with_members(&owner, &[&manager, &carol, &dave], 1_000);
    owner
        .app
        .scoped_rooms()
        .appoint_admin(owner.device(), room_id, manager.account_id(), 1_100)
        .expect("appoint the manager");
    let channel = owner
        .app
        .scoped_rooms()
        .create_channel(owner.device(), room_id, "general", 1_200)
        .expect("create a public channel");
    owner
        .app
        .scoped_rooms()
        .kick_member(owner.device(), room_id, carol.account_id(), now_ms - 1_000)
        .expect("the first kick rotates in its batch");
    import_space(&owner, &manager, room_id);
    import_channel(&owner, &manager, room_id, channel);
    import_lane(&owner, &manager, room_id, channel);
    let line = space_state(&manager, room_id).space_line();

    let cancel = CancellationToken::new();
    let mut sweeps = ScopedSweeps::new(cancel.clone());
    sweeps.watch(&manager.app, &manager.shared_device(), [room_id]);
    // The watcher subscribes when its task first runs; let it start before
    // the loss it must admit.
    tokio::time::advance(Duration::from_secs(1)).await;
    for _ in 0..50 {
        tokio::task::yield_now().await;
    }

    let mut captured = manager.app.scoped_room_runtime.subscribe_live(room_id);
    // A non-loss admission to queue behind the loss: a repeated loss would
    // itself owe the row once the watcher caught up past the lag.
    send(&owner, room_id, channel, "filler", now_ms + 1);
    import_lane(&owner, &manager, room_id, channel);
    let filler = captured
        .try_recv()
        .expect("the message admission is on the live broadcast");
    owner
        .app
        .scoped_rooms()
        .kick_member(owner.device(), room_id, dave.account_id(), now_ms)
        .expect("the second kick leaves an owed rotation");
    // No await between the loss and the flood: the watcher cannot consume the
    // loss before more than its broadcast capacity is queued behind it.
    import_space(&owner, &manager, room_id);
    import_channel(&owner, &manager, room_id, channel);
    import_lane(&owner, &manager, room_id, channel);
    for _ in 0..300 {
        manager
            .app
            .scoped_room_runtime
            .publish_live(room_id, filler.clone());
    }
    advance_until_watcher(|| {
        manager
            .app
            .store()
            .room_scoped_owed_rotation(room_id, line)
            .expect("read the owed rotation")
            .is_some()
    })
    .await;

    cancel.cancel();
    sweeps.shutdown().await;
}

/// SEC-1 (coordinator decision): a manager's own leave asks for no in-batch
/// rotation, but it still carries the room's owed rotation.
#[test]
fn a_manager_leaving_owes_the_rooms_rotation() {
    let owner = TestAccount::create("sec1-leave-owner");
    let bob = TestAccount::create("sec1-leave-bob");
    let now_ms = current_time_ms().expect("the local clock is readable");
    let room_id = space_with_members(&owner, &[&bob], 1_000);
    owner
        .app
        .scoped_rooms()
        .appoint_admin(owner.device(), room_id, bob.account_id(), 1_100)
        .expect("appoint bob");
    import_space(&owner, &bob, room_id);

    bob.app
        .scoped_rooms()
        .leave_space(bob.device(), room_id, now_ms)
        .expect("the manager leaves");
    assert_eq!(
        bob.app
            .store()
            .room_scoped_owed_rotation_earliest(room_id)
            .expect("read the owed rotation"),
        Some(now_ms + 60_000)
    );
}

/// A device without `manage_channels` clears every row of the room and
/// authors nothing, whether or not a line is exposed.
#[tokio::test(start_paused = true)]
async fn a_non_manager_clears_a_row_that_exposes_nothing_and_authors_nothing() {
    let owner = TestAccount::create("sec1-nonmanager-owner");
    let bob = TestAccount::create("sec1-nonmanager-bob");
    let room_id = space_with_members(&owner, &[&bob], 1_000);
    let line = space_state(&bob, room_id).space_line();
    let now_ms = current_time_ms().expect("the local clock is readable");
    bob.app
        .store()
        .record_room_scoped_owed_rotation(room_id, line, now_ms)
        .expect("record a due row");
    let epochs = space_state(&bob, room_id).channel_key_epochs(line).count();

    let cancel = CancellationToken::new();
    let mut sweeps = ScopedSweeps::new(cancel.clone());
    sweeps.watch(&bob.app, &bob.shared_device(), [room_id]);
    wait_for_owed_payment(|| {
        bob.app
            .store()
            .room_scoped_owed_rotation_earliest(room_id)
            .expect("read the owed rotation")
            .is_none()
    })
    .await;
    assert_eq!(
        space_state(&bob, room_id).channel_key_epochs(line).count(),
        epochs,
        "a non-manager authors no rotation"
    );

    cancel.cancel();
    sweeps.shutdown().await;
}

/// F4 and ROOM-D01: inside the ten-minute coalescing window a non-manager's
/// send leaves the lazy loss for the delayed rotation; a manager's send still
/// makes it at once.
#[test]
fn a_non_managers_send_inside_the_window_leaves_the_lazy_loss() {
    let owner = TestAccount::create("f4-sender-owner");
    let bob = TestAccount::create("f4-sender-bob");
    let carol = TestAccount::create("f4-sender-carol");
    let dave = TestAccount::create("f4-sender-dave");
    let room_id = space_with_members(&owner, &[&bob, &carol, &dave], 1_000);
    let channel = owner
        .app
        .scoped_rooms()
        .create_channel(owner.device(), room_id, "general", 1_100)
        .expect("create a public channel");
    import_channel(&owner, &carol, room_id, channel);
    owner
        .app
        .scoped_rooms()
        .kick_member(owner.device(), room_id, bob.account_id(), 700_000)
        .expect("the owner kicks bob");
    import_space(&owner, &carol, room_id);
    import_channel(&owner, &carol, room_id, channel);
    import_lane(&owner, &carol, room_id, channel);
    let before = current_epoch(&owner, room_id, channel);
    owner
        .app
        .scoped_rooms()
        .kick_member(owner.device(), room_id, dave.account_id(), 700_010)
        .expect("the owner kicks dave inside the window");

    send(&carol, room_id, channel, "carol", 700_020);
    assert_eq!(
        current_epoch(&owner, room_id, channel),
        before,
        "a non-manager's send inside the window leaves the lazy loss"
    );

    send(
        &owner,
        room_id,
        channel,
        "owner",
        700_000 + super::denial::rotation_window_ms() + 1,
    );
    assert_ne!(
        current_epoch(&owner, room_id, channel),
        before,
        "the manager's send rotates it"
    );
}

/// A role assignment gives its subject the channels the role's grant opens
/// (ADR 0055 owner decision 32): its own batch seals the current epoch of
/// such a channel to the subject, which then reads what was written there
/// before, while a member without the role still sees nothing of it.
#[test]
fn a_role_assignment_seals_the_subject_the_channels_key_in_its_batch() {
    let owner = TestAccount::create("s34d2-assign-owner");
    let bob = TestAccount::create("s34d2-assign-bob");
    let carol = TestAccount::create("s34d2-assign-carol");
    let bob_account = bob.account_id();
    let room_id = space_with_members(&owner, &[&bob, &carol], 1_000);
    let owner_rooms = owner.app.scoped_rooms();
    let role_id = owner_rooms
        .define_role(
            owner.device(),
            room_id,
            "Staff",
            RoomPermissions::VIEW_CHANNEL,
            Default::default(),
            1_500,
        )
        .expect("define the staff role");
    let staff = owner_rooms
        .create_channel_with_access(owner.device(), room_id, "staff", &[], 2_000)
        .expect("create a private channel");
    owner_rooms
        .grant_channel_access(
            owner.device(),
            room_id,
            staff,
            RoomChannelAccessGrantee::Role { role_id },
            READ_WRITE,
            2_010,
        )
        .expect("grant the role the channel");
    send(&owner, room_id, staff, "before", 2_100);
    let epoch = current_epoch(&owner, room_id, staff);
    let granted = space_state(&owner, room_id);
    assert!(!sealed_accounts(&owner, &granted, epoch).contains(&bob_account));

    owner_rooms
        .assign_role(owner.device(), room_id, role_id, bob_account, 3_000)
        .expect("assign the role to bob");
    let owner_staff = space_state(&owner, room_id);
    assert_eq!(
        owner_staff.channel_access(bob_account, staff),
        Some(READ_WRITE)
    );
    assert_eq!(
        sealed_accounts(&owner, &owner_staff, epoch),
        BTreeSet::from([owner.account_id(), bob_account]),
        "the assignment's batch seals the current epoch to bob alone"
    );
    assert!(unsealed_readers(&owner, &owner_staff, staff).is_empty());

    for member in [&bob, &carol] {
        import_space(&owner, member, room_id);
        import_channel(&owner, member, room_id, staff);
        import_lane(&owner, member, room_id, staff);
    }
    assert_eq!(
        channel_contents(&bob, room_id, staff),
        vec![available("before")]
    );
    assert!(listed_channels(&carol, room_id).is_empty());
}

/// A role assignment by a member who does not read the channel the role
/// opens carries no key there, so another member's device completes it
/// (ADR 0055 plan slice S34d): admitting the assignment from elsewhere asks
/// for a sweep of every channel, and the owner's sweep seals the channel's
/// current epoch to the subject, which then reads the channel.
#[test]
fn another_members_sweep_completes_a_role_assignment_by_a_member_outside_the_channel() {
    let owner = TestAccount::create("s34d2-sweep-owner");
    let manager = TestAccount::create("s34d2-sweep-manager");
    let carol = TestAccount::create("s34d2-sweep-carol");
    let carol_account = carol.account_id();
    let room_id = space_with_members(&owner, &[&manager, &carol], 1_000);
    let owner_rooms = owner.app.scoped_rooms();
    let managers = owner_rooms
        .define_role(
            owner.device(),
            room_id,
            "Managers",
            RoomPermissions::MANAGE_ROLES.union(RoomPermissions::VIEW_CHANNEL),
            Default::default(),
            1_500,
        )
        .expect("define the managers' role");
    owner_rooms
        .assign_role(
            owner.device(),
            room_id,
            managers,
            manager.account_id(),
            1_510,
        )
        .expect("assign it to the manager");
    let staff_role = owner_rooms
        .define_role(
            owner.device(),
            room_id,
            "Staff",
            RoomPermissions::VIEW_CHANNEL,
            Default::default(),
            1_520,
        )
        .expect("define the staff role");
    let staff = owner_rooms
        .create_channel_with_access(
            owner.device(),
            room_id,
            "staff",
            &[(
                RoomChannelAccessGrantee::Role {
                    role_id: staff_role,
                },
                READ_WRITE,
            )],
            2_000,
        )
        .expect("create a private channel for the staff role");
    send(&owner, room_id, staff, "before", 2_100);
    import_space(&owner, &manager, room_id);

    let assignment = manager
        .app
        .scoped_rooms()
        .assign_role(manager.device(), room_id, staff_role, carol_account, 3_000)
        .expect("the manager assigns the staff role to carol");
    let assigned =
        authoring::fetch_scope_operations(manager.app.store(), authoring::space_scope(room_id))
            .expect("read the manager's Space scope")
            .into_iter()
            .find(|operation| operation.unsigned.operation_id == assignment)
            .expect("the manager holds its assignment");
    let admission = |path| ScopedLiveAdmission {
        operations: vec![ScopedLiveOperation {
            operation: assigned.clone(),
            path,
        }],
        origin: None,
    };
    assert_eq!(
        sweep_trigger(&admission(ScopedAdmissionPath::Pulled)),
        Some((
            SweepTarget {
                channels: SweptChannels::Every,
                losses: Some(BTreeSet::new()),
                accounts: Some(BTreeSet::new()),
                seal_others: true,
            },
            3_000,
            assignment.into_bytes()
        )),
        "an assignment admitted from elsewhere asks for a sweep of every channel"
    );
    assert_eq!(
        sweep_trigger(&admission(ScopedAdmissionPath::Broadcast)),
        None,
        "one this device authored asks for none"
    );

    import_space(&manager, &owner, room_id);
    let epoch = current_epoch(&owner, room_id, staff);
    let before_sweep = space_state(&owner, room_id);
    assert_eq!(
        before_sweep.channel_access(carol_account, staff),
        Some(READ_WRITE)
    );
    assert!(!sealed_accounts(&owner, &before_sweep, epoch).contains(&carol_account));

    sweep(&owner, room_id, 3_100);
    let swept = space_state(&owner, room_id);
    assert!(
        sealed_accounts(&owner, &swept, epoch).contains(&carol_account),
        "the owner's sweep seals the current epoch to carol"
    );
    assert!(unsealed_readers(&owner, &swept, staff).is_empty());

    import_space(&owner, &carol, room_id);
    import_channel(&owner, &carol, room_id, staff);
    import_lane(&owner, &carol, room_id, staff);
    assert_eq!(
        channel_contents(&carol, room_id, staff),
        vec![available("before")]
    );
}

/// A loss this device authored asks for a sweep of every channel: its batch
/// carries no rotation, so the ranked sweep owes it.
#[test]
fn an_authored_loss_asks_for_a_sweep_of_every_channel() {
    let owner = TestAccount::create("s6-authored-loss-owner");
    let bob = TestAccount::create("s6-authored-loss-bob");
    let room_id = space_with_members(&owner, &[&bob], 1_000);
    let kick = owner
        .app
        .scoped_rooms()
        .kick_member(owner.device(), room_id, bob.account_id(), 2_000)
        .expect("the owner kicks bob");
    let operation =
        authoring::fetch_scope_operations(owner.app.store(), authoring::space_scope(room_id))
            .expect("read the owner's Space scope")
            .into_iter()
            .find(|operation| operation.unsigned.operation_id == kick)
            .expect("the owner holds its kick");
    let created_at_ms = operation.unsigned.id_body.created_at_ms;
    let admission = ScopedLiveAdmission {
        operations: vec![ScopedLiveOperation {
            operation,
            path: ScopedAdmissionPath::Broadcast,
        }],
        origin: None,
    };
    let (target, floor_ms, trigger) =
        sweep_trigger(&admission).expect("an authored loss asks for a sweep");
    assert_eq!(target.channels, SweptChannels::Every);
    assert_eq!(target.losses, Some(BTreeSet::from([kick])));
    assert_eq!(floor_ms, created_at_ms);
    assert_eq!(trigger, kick.into_bytes());
}

/// A grant this device authored asks for no sweep: its batch carried its own
/// keys and records.
#[test]
fn an_authored_grant_asks_for_no_sweep() {
    let owner = TestAccount::create("s6-authored-grant-owner");
    let bob = TestAccount::create("s6-authored-grant-bob");
    let room_id = space_with_members(&owner, &[&bob], 1_000);
    let rooms = owner.app.scoped_rooms();
    let role = rooms
        .define_role(
            owner.device(),
            room_id,
            "Readers",
            RoomPermissions::VIEW_CHANNEL,
            Default::default(),
            1_500,
        )
        .expect("define a role");
    let assignment = rooms
        .assign_role(owner.device(), room_id, role, bob.account_id(), 2_000)
        .expect("assign the role");
    let operation =
        authoring::fetch_scope_operations(owner.app.store(), authoring::space_scope(room_id))
            .expect("read the owner's Space scope")
            .into_iter()
            .find(|operation| operation.unsigned.operation_id == assignment)
            .expect("the owner holds its assignment");
    let admission = ScopedLiveAdmission {
        operations: vec![ScopedLiveOperation {
            operation,
            path: ScopedAdmissionPath::Broadcast,
        }],
        origin: None,
    };
    assert_eq!(sweep_trigger(&admission), None);
}

/// A leave rotates nothing (its author holds no `manage_channels`), so both
/// `manage_channels` holders that read the channel -- the owner and an
/// Admin -- rotate it in their sweeps at once, each without the other's new
/// epoch (ADR 0055 owner decision 29): once they exchange the channel, both
/// hold the same current epoch, which reached neither the leaver nor anyone
/// but the two of them, and what one sends under it the other reads.
#[test]
fn two_sweeping_devices_converge_on_one_current_epoch() {
    let owner = TestAccount::create("s34d2-converge-owner");
    let bob = TestAccount::create("s34d2-converge-bob");
    let carol = TestAccount::create("s34d2-converge-carol");
    let bob_account = bob.account_id();
    let room_id = space_with_members(&owner, &[&bob, &carol], 1_000);
    let owner_rooms = owner.app.scoped_rooms();
    let staff = owner_rooms
        .create_channel_with_access(
            owner.device(),
            room_id,
            "staff",
            &[(member_grantee(&owner, room_id, &carol), READ_WRITE)],
            2_000,
        )
        .expect("create a private channel for carol");
    owner_rooms
        .appoint_admin(owner.device(), room_id, bob_account, 2_100)
        .expect("appoint bob");
    for member in [&bob, &carol] {
        import_space(&owner, member, room_id);
        import_channel(&owner, member, room_id, staff);
        import_lane(&owner, member, room_id, staff);
    }
    let left = current_epoch(&owner, room_id, staff);

    carol
        .app
        .scoped_rooms()
        .leave_space(carol.device(), room_id, 3_000)
        .expect("carol leaves");
    for sweeper in [&owner, &bob] {
        import_space(&carol, sweeper, room_id);
        let state = space_state(sweeper, room_id);
        assert_eq!(
            epoch_rotation::epoch_refresh(&sweeper.app, &state, staff)
                .expect("read the epoch's refresh"),
            epoch_rotation::EpochRefresh::Rotate,
            "the leave leaves staff's key with carol"
        );
    }
    sweep(&owner, room_id, 3_100);
    sweep(&bob, room_id, 3_100);
    let owner_rotation = current_epoch(&owner, room_id, staff);
    let bob_rotation = current_epoch(&bob, room_id, staff);
    assert_ne!(owner_rotation, left);
    assert_ne!(bob_rotation, left);
    assert_ne!(
        owner_rotation, bob_rotation,
        "each sweep rotated on its own"
    );

    // Each rotation's keys ride its sweeper's lane (ADR 0055 plan slice S46a).
    import_channel(&owner, &bob, room_id, staff);
    import_lane(&owner, &bob, room_id, staff);
    import_channel(&bob, &owner, room_id, staff);
    import_lane(&bob, &owner, room_id, staff);
    let converged = current_epoch(&owner, room_id, staff);
    assert_eq!(current_epoch(&bob, room_id, staff), converged);
    assert!([owner_rotation, bob_rotation].contains(&converged));
    assert_eq!(
        sealed_accounts(&owner, &space_state(&owner, room_id), converged),
        BTreeSet::from([owner.account_id(), bob_account])
    );

    send(&owner, room_id, staff, "after", 3_200);
    assert_eq!(current_epoch(&owner, room_id, staff), converged);
    import_channel(&owner, &bob, room_id, staff);
    import_lane(&owner, &bob, room_id, staff);
    assert_eq!(
        channel_contents(&bob, room_id, staff),
        vec![available("after")]
    );
}

/// A role holder that wrote in a private channel through the role's grant
/// alone -- no grant names its lane -- keeps its messages after the role is
/// unassigned (ADR 0055 owner decision 33): the unassignment states nothing
/// in any channel (P-SPACE-AUTHZ), the holder's anchor keeps what it wrote,
/// and the owner's next send rotates the key away from it.
#[test]
fn an_unassigned_role_holders_messages_stay_readable() {
    let owner = TestAccount::create("s34d2-unassign-owner");
    let bob = TestAccount::create("s34d2-unassign-bob");
    let bob_account = bob.account_id();
    let room_id = space_with_members(&owner, &[&bob], 1_000);
    let owner_rooms = owner.app.scoped_rooms();
    let staff_role = owner_rooms
        .define_role(
            owner.device(),
            room_id,
            "Staff",
            RoomPermissions::VIEW_CHANNEL,
            Default::default(),
            1_500,
        )
        .expect("define the staff role");
    let general = owner_rooms
        .create_channel(owner.device(), room_id, "general", 1_600)
        .expect("create an open channel");
    let staff = owner_rooms
        .create_channel_with_access(
            owner.device(),
            room_id,
            "staff",
            &[(
                RoomChannelAccessGrantee::Role {
                    role_id: staff_role,
                },
                READ_WRITE,
            )],
            2_000,
        )
        .expect("create a private channel for the staff role");
    owner_rooms
        .assign_role(owner.device(), room_id, staff_role, bob_account, 2_100)
        .expect("assign the role to bob");
    import_space(&owner, &bob, room_id);
    import_channel(&owner, &bob, room_id, staff);
    import_channel(&owner, &bob, room_id, general);
    import_lane(&owner, &bob, room_id, staff);
    send(&bob, room_id, staff, "from bob", 2_200);
    import_lane(&bob, &owner, room_id, staff);
    let replaced = current_epoch(&owner, room_id, staff);

    owner_rooms
        .unassign_role(owner.device(), room_id, staff_role, bob_account, 3_000)
        .expect("take the role from bob");
    assert_eq!(
        space_state(&owner, room_id).channel_access(bob_account, staff),
        None
    );
    assert_eq!(
        channel_contents(&owner, room_id, staff),
        vec![available("from bob")]
    );
    assert_eq!(
        current_epoch(&owner, room_id, staff),
        replaced,
        "the unassignment rotates nothing by itself"
    );
    send(&owner, room_id, staff, "after", 3_100);
    let rotated = current_epoch(&owner, room_id, staff);
    assert_ne!(rotated, replaced, "the owner's send rotates the key");
    assert_eq!(
        sealed_accounts(&owner, &space_state(&owner, room_id), rotated),
        BTreeSet::from([owner.account_id()])
    );
}

/// Revoking a role's grant of a private channel (ADR 0055 owner decisions
/// 32 and 33) states nothing there (P-SPACE-AUTHZ): the holder's message,
/// written before, stays shown by its anchor, and nothing in the channel
/// waits on a record.
#[test]
fn revoking_a_role_grant_keeps_its_holders_earlier_messages() {
    let owner = TestAccount::create("s34d2-role-revoke-owner");
    let bob = TestAccount::create("s34d2-role-revoke-bob");
    let bob_account = bob.account_id();
    let room_id = space_with_members(&owner, &[&bob], 1_000);
    let owner_rooms = owner.app.scoped_rooms();
    let staff_role = owner_rooms
        .define_role(
            owner.device(),
            room_id,
            "Staff",
            RoomPermissions::VIEW_CHANNEL,
            Default::default(),
            1_500,
        )
        .expect("define the staff role");
    owner_rooms
        .assign_role(owner.device(), room_id, staff_role, bob_account, 1_510)
        .expect("assign the role to bob");
    let role_grantee = RoomChannelAccessGrantee::Role {
        role_id: staff_role,
    };
    let staff = owner_rooms
        .create_channel_with_access(
            owner.device(),
            room_id,
            "staff",
            &[(role_grantee, READ_WRITE)],
            2_000,
        )
        .expect("create a private channel for the staff role");
    import_space(&owner, &bob, room_id);
    import_channel(&owner, &bob, room_id, staff);
    import_lane(&owner, &bob, room_id, staff);
    send(&bob, room_id, staff, "from bob", 2_100);
    import_lane(&bob, &owner, room_id, staff);
    let role_grant = space_state(&owner, room_id)
        .live_access_grants(staff)
        .into_iter()
        .find(|(_, (grantee, _))| *grantee == role_grantee)
        .map(|(grant_id, _)| grant_id)
        .expect("the role's grant is live");

    owner_rooms
        .revoke_channel_access(owner.device(), room_id, staff, role_grant, 3_000)
        .expect("revoke the role's grant");
    assert_eq!(
        space_state(&owner, room_id).channel_access(bob_account, staff),
        None
    );
    assert_eq!(
        channel_contents(&owner, room_id, staff),
        vec![available("from bob")]
    );
}

/// P-SPACE-SCALE SS6: every device ranks the devices eligible for a step alike, whatever order
/// it lists them in and whether it lists itself; every rank is taken once, and another trigger
/// ranks them anew.
#[test]
fn rank_is_the_same_on_every_device_for_one_trigger() {
    let trigger = [7_u8; 32];
    let channel_id = RoomChannelId::from_bytes([3; 32]);
    let devices: Vec<DeviceId> = (1..=20_u8)
        .map(|byte| DeviceId::from_bytes([byte; 32]))
        .collect();
    let rank = |trigger: &[u8; 32], device: DeviceId, listed: &[DeviceId]| {
        sweep_rank(trigger, channel_id, device, listed.iter().copied())
    };
    let ranks: Vec<u32> = devices
        .iter()
        .map(|device| rank(&trigger, *device, &devices))
        .collect();
    assert_eq!(
        ranks.iter().copied().collect::<BTreeSet<u32>>(),
        (0..20).collect::<BTreeSet<u32>>()
    );
    let reversed: Vec<DeviceId> = devices.iter().rev().copied().collect();
    for (device, expected) in devices.iter().zip(&ranks) {
        assert_eq!(rank(&trigger, *device, &reversed), *expected);
        let others: Vec<DeviceId> = devices
            .iter()
            .copied()
            .filter(|other| other != device)
            .collect();
        assert_eq!(rank(&trigger, *device, &others), *expected);
    }
    let other_trigger: Vec<u32> = devices
        .iter()
        .map(|device| rank(&[8; 32], *device, &devices))
        .collect();
    assert_ne!(other_trigger, ranks);
}

/// P-SPACE-SCALE SS6: a deferred step waits fifteen seconds per rank, and no longer than rank
/// forty's ten minutes, so every gap closes by then.
#[test]
fn every_gap_closes_by_rank_forty() {
    let device = [7; 32];
    assert_eq!(rank_wait(0, &device), Duration::ZERO);
    assert_eq!(rank_wait(1, &device), Duration::from_secs(15));
    assert_eq!(rank_wait(40, &device), Duration::from_secs(600));
    // Past rank 40 each device waits up to as long again, by its own hash
    // (verified-6 H3), and the same device always alike.
    for rank in [41, u32::MAX] {
        let wait = rank_wait(rank, &device);
        assert!(wait >= Duration::from_secs(600) && wait < Duration::from_secs(1_200));
        assert_eq!(wait, rank_wait(rank, &device));
    }
    let spread: BTreeSet<Duration> = (0..16_u8)
        .map(|marker| rank_wait(41, &[marker; 32]))
        .collect();
    assert!(spread.len() > 8, "devices past rank 40 spread out");
}

/// The two `manage_channels` holders of `two_sweeping_devices_converge_on_one_current_epoch`,
/// after carol's leave left them each a rotation of staff to do: the owner, bob, the channel
/// and its epoch before the rotation.
struct LeftChannel {
    owner: TestAccount,
    bob: TestAccount,
    _carol: TestAccount,
    room_id: RoomId,
    staff: RoomChannelId,
    left: ChannelKeyEpochId,
}

fn left_channel(name: &str) -> LeftChannel {
    let owner = TestAccount::create(&format!("{name}-owner"));
    let bob = TestAccount::create(&format!("{name}-bob"));
    let carol = TestAccount::create(&format!("{name}-carol"));
    let room_id = space_with_members(&owner, &[&bob, &carol], 1_000);
    let owner_rooms = owner.app.scoped_rooms();
    let staff = owner_rooms
        .create_channel_with_access(
            owner.device(),
            room_id,
            "staff",
            &[(member_grantee(&owner, room_id, &carol), READ_WRITE)],
            2_000,
        )
        .expect("create a private channel for carol");
    owner_rooms
        .appoint_admin(owner.device(), room_id, bob.account_id(), 2_100)
        .expect("appoint bob");
    for member in [&bob, &carol] {
        import_space(&owner, member, room_id);
        import_channel(&owner, member, room_id, staff);
        import_lane(&owner, member, room_id, staff);
    }
    let left = current_epoch(&owner, room_id, staff);
    carol
        .app
        .scoped_rooms()
        .leave_space(carol.device(), room_id, 3_000)
        .expect("carol leaves");
    for sweeper in [&owner, &bob] {
        import_space(&carol, sweeper, room_id);
    }
    LeftChannel {
        owner,
        bob,
        _carol: carol,
        room_id,
        staff,
        left,
    }
}

/// Every channel, loss and own device, as a trigger's sweep visits them.
fn every_channel() -> SweepTarget {
    SweepTarget {
        channels: SweptChannels::Every,
        losses: None,
        accounts: Some(BTreeSet::new()),
        seal_others: true,
    }
}

/// P-SPACE-SCALE SS6: of the two holders that may rotate staff after the leave, the one ranked
/// 0 rotates in its sweep and the other defers the rotation to rank 1; once the first rotation
/// reached it, its deferred pass finds the gap filled and authors nothing.
#[test]
fn rank_zero_acts_first_and_higher_ranks_skip_a_filled_gap() {
    let LeftChannel {
        owner,
        bob,
        _carol,
        room_id,
        staff,
        left,
    } = left_channel("ss6-rank");
    let pass = SweepPass::First { trigger: [9; 32] };
    let first = |account: &TestAccount| {
        account
            .app
            .scoped_rooms()
            .sweep_channels_in(account.device(), room_id, &every_channel(), pass, 3_100)
            .expect("sweep the room's channels")
            .into_iter()
            .filter(|deferred| deferred.channel_id == staff)
            .collect::<Vec<DeferredSteps>>()
    };
    let owner_deferred = first(&owner);
    let bob_deferred = first(&bob);
    let (leader, follower, deferred) = match (owner_deferred.is_empty(), bob_deferred.is_empty()) {
        (true, false) => (&owner, &bob, bob_deferred),
        (false, true) => (&bob, &owner, owner_deferred),
        _ => panic!("exactly one of the two holders ranks 0 for staff's rotation"),
    };
    assert_eq!(
        deferred,
        vec![DeferredSteps {
            channel_id: staff,
            steps: RankedSteps::ROTATE,
            rank: 1,
        }]
    );
    let rotated = current_epoch(leader, room_id, staff);
    assert_ne!(rotated, left, "rank 0 rotates in its sweep");
    assert_eq!(
        current_epoch(follower, room_id, staff),
        left,
        "rank 1 waits"
    );

    import_channel(leader, follower, room_id, staff);
    import_lane(leader, follower, room_id, staff);
    let deferred_pass = SweepPass::Deferred {
        steps: RankedSteps::ROTATE,
    };
    let again = follower
        .app
        .scoped_rooms()
        .sweep_channels_in(
            follower.device(),
            room_id,
            &every_channel(),
            deferred_pass,
            3_200,
        )
        .expect("run the deferred pass");
    assert!(again.is_empty());
    assert_eq!(
        current_epoch(follower, room_id, staff),
        rotated,
        "the deferred pass finds the gap filled and rotates nothing"
    );
}

/// P-SPACE-SCALE SS6: a deferred step acts only after an equal digest exchange on its channel
/// with another account since it was deferred; until then it waits, then rotates.
#[test]
fn fallback_rank_waits_for_an_equal_digest() {
    let LeftChannel {
        owner: _owner,
        bob,
        _carol,
        room_id,
        staff,
        left,
    } = left_channel("ss6-digest");
    let topic = index::channel_topic(room_id, staff).expect("derive staff's topic");
    let runtime = &bob.app.scoped_room_runtime;
    let deferred = DeferredSteps {
        channel_id: staff,
        steps: RankedSteps::ROTATE,
        rank: 0,
    };
    let mut ranked = BTreeMap::new();
    let exchanges = runtime.equal_exchanges(room_id, topic);
    ranked.insert(
        staff,
        RankedSweep::new(
            &deferred,
            Some(BTreeSet::new()),
            3_100,
            exchanges,
            DeviceId::from_bytes([3; 32]),
        ),
    );

    run_ranked(&bob.app, bob.device(), room_id, &mut ranked);
    assert!(ranked.contains_key(&staff), "no digest yet: it waits");
    assert_eq!(current_epoch(&bob, room_id, staff), left);

    runtime.note_digest_exchange(room_id, topic, false);
    due_now(&mut ranked);
    run_ranked(&bob.app, bob.device(), room_id, &mut ranked);
    assert!(
        ranked.contains_key(&staff),
        "an unequal digest is not enough"
    );
    assert_eq!(current_epoch(&bob, room_id, staff), left);

    runtime.note_digest_exchange(room_id, topic, true);
    due_now(&mut ranked);
    run_ranked(&bob.app, bob.device(), room_id, &mut ranked);
    assert!(ranked.is_empty());
    assert_ne!(
        current_epoch(&bob, room_id, staff),
        left,
        "after an equal digest the deferred rotation acts"
    );
}

/// Makes every waiting ranked step due now: a step that waited reschedules itself one rank
/// step on.
fn due_now(ranked: &mut BTreeMap<RoomChannelId, RankedSweep>) {
    for waiting in ranked.values_mut() {
        waiting.at = tokio::time::Instant::now();
    }
}

/// P-SPACE-SCALE SS5: a manage-channels holder's send finds the channel's keys complete once,
/// then is a memo hit until the governance or a seal changes; the next send scans again.
#[test]
fn refresh_is_a_memo_hit_until_governance_or_a_seal_changes() {
    let owner = TestAccount::create("ss5-memo-owner");
    let bob = TestAccount::create("ss5-memo-bob");
    let room_id = space_with_members(&owner, &[&bob], 1_000);
    let staff = owner
        .app
        .scoped_rooms()
        .create_channel_with_access(
            owner.device(),
            room_id,
            "staff",
            &[(member_grantee(&owner, room_id, &bob), READ_WRITE)],
            2_000,
        )
        .expect("create a private channel for bob");
    let runtime = &owner.app.scoped_room_runtime;
    let complete =
        |state: &Arc<GovernanceState>| runtime.channel_keys_complete(room_id, staff, state);

    send(&owner, room_id, staff, "first", 2_100);
    let before = space_state(&owner, room_id);
    assert!(complete(&before), "the send found the channel complete");
    send(&owner, room_id, staff, "second", 2_200);
    assert!(
        complete(&space_state(&owner, room_id)),
        "chat traffic keeps the memo"
    );

    runtime.note_seal_written(room_id);
    assert!(!complete(&space_state(&owner, room_id)), "a seal clears it");
    send(&owner, room_id, staff, "third", 2_300);
    assert!(complete(&space_state(&owner, room_id)));

    owner
        .app
        .scoped_rooms()
        .appoint_admin(owner.device(), room_id, bob.account_id(), 2_400)
        .expect("appoint bob");
    let after = space_state(&owner, room_id);
    assert!(!Arc::ptr_eq(&before, &after));
    assert!(!complete(&after), "a governance change clears it");
    send(&owner, room_id, staff, "fourth", 2_500);
    assert!(complete(&space_state(&owner, room_id)));
}

#[test]
fn p8_reader_sweep_skips_other_accounts_holder_scans() {
    let owner = TestAccount::create("p8-reader-owner");
    let reader = TestAccount::create("p8-reader-reader");
    let room = space_with_members(&owner, &[&reader], 1000);
    let channel = owner
        .app
        .scoped_rooms()
        .create_channel(owner.device(), room, "public", 2000)
        .unwrap();
    import_scope(&owner, &reader, room, authoring::space_scope(room));
    import_channel(&owner, &reader, room, channel);
    import_lane(&owner, &reader, room, channel);
    let before = super::epoch_rotation::key_refresh_reads();
    reader
        .app
        .scoped_rooms()
        .sweep_channels(
            reader.device(),
            room,
            &SweepTarget {
                channels: SweptChannels::Every,
                losses: None,
                accounts: None,
                seal_others: true,
            },
            2100,
        )
        .unwrap();
    assert_eq!(
        super::epoch_rotation::key_refresh_reads(),
        before,
        "a reader does not scan whole reader sets"
    );
    let state = space_state(&reader, room);
    let own = super::epoch_rotation::EpochDeviceHolders::own(
        reader.app.store(),
        &state,
        channel,
        &reader
            .app
            .scoped_rooms()
            .local_account_authority(room)
            .unwrap(),
    )
    .unwrap();
    let epoch = state.channel_key_epoch(channel).unwrap().epoch_id;
    assert!(
        own.devices(epoch, reader.account_id())
            .contains(&(reader.device().device_id(), reader.device().generation()))
    );
}
