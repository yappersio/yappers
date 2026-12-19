//! In-process tests for ADR 0055 plan slice S32: a channel's key epoch
//! rotates when a member loses access -- in the same batch as a kick or a
//! ban, and after a leave before a `manage_channels` holder next writes
//! there -- and every message stays readable under the epoch it binds to
//! every device that holds that epoch, and to no other. Accounts exchange
//! operations with [`super::ScopedRoomUseCases::import_operations`], exactly
//! like `tests.rs` and `denial_tests.rs`, so every admission step is
//! explicit; no session or runtime runs, so every test authors against small
//! constants. `TestAccount`, `import_scope`, `room_with_members` and the
//! message listing helpers are trimmed copies of those modules' own, per
//! their doc comments about copying rather than sharing helpers across
//! sibling test modules.

use std::{
    collections::{BTreeMap, BTreeSet},
    sync::Arc,
};

use hub_core::{
    channel_object::derive_channel_object_commitment_digest,
    channel_publication::decode_scoped_channel_publication,
    ids::{AccountId, ChannelKeyEpochId, RoomChannelId, RoomId, RoomOperationId},
    room_operation::RoomOperationKind,
    room_permissions::{RoomHistoryEntitlement, RoomPermissions},
    room_scope::RoomScopeIdBody,
    room_scoped_control::{
        ChannelKeyEpochReasonKind, DecodedRoomScopedControlAction, RoomChannelAccessGrantee,
        RoomChannelAccessMode, RoomScopedJoinPolicy, decode_room_scoped_control_action,
    },
};
use hub_crypto::{ChannelEpochKey, DeviceKeyBundle, VaultPassword};
use hub_room::{GovernanceState, ScopedChannelKeyEpoch, ScopedSpaceState};
use hub_store::LocalIdentity;

use crate::{HubApp, InitialVaultProtector, UnlockedLocalDevice};

use super::{
    ScopedAdmissionReport, ScopedMessageContent, ScopedMessagePageRequest, ScopedMessageView,
    authoring,
    epoch_rotation::{EpochRefresh, epoch_refresh},
    governance, index,
};

/// One locally created account plus its data directory, closed over its own
/// `HubApp`. `restart` closes and reopens it from the same directory to
/// simulate a process restart.
struct TestAccount {
    dir: tempfile::TempDir,
    app: Arc<HubApp>,
    identity: LocalIdentity,
    unlocked: UnlockedLocalDevice,
    password: String,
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
            dir,
            app,
            identity,
            unlocked,
            password: password.to_string(),
        }
    }

    fn device(&self) -> &DeviceKeyBundle {
        self.unlocked.signing_device()
    }

    fn account_id(&self) -> AccountId {
        self.identity.account_id()
    }

    /// Closes this account's `HubApp` and reopens it from the same
    /// directory, exactly like a process restart: every peer authority the
    /// old process had registered, and every epoch key it had opened, is
    /// gone.
    fn restart(self, now_ms: u64) -> Self {
        let TestAccount {
            dir,
            password,
            app,
            unlocked,
            ..
        } = self;
        // Release the data directory lock exactly like a process exit before
        // reopening; unbound fields would otherwise live until this function
        // returns.
        drop(unlocked);
        drop(app);
        let app = Arc::new(HubApp::open(Some(dir.path())).expect("reopen app"));
        let identity = app
            .store()
            .local_identity()
            .expect("read local identity")
            .expect("local identity survives restart");
        let vault_password = VaultPassword::new(&password);
        let unlocked = app
            .unlock_local_device_password(&vault_password, now_ms)
            .expect("unlock device after restart");
        Self {
            dir,
            app,
            identity,
            unlocked,
            password,
        }
    }
}

/// Imports `from`'s whole `scope` into `to`, with the channel object of
/// every message in it, and requires nothing to be rejected.
fn import_scope(
    from: &TestAccount,
    to: &TestAccount,
    room_id: RoomId,
    scope: RoomScopeIdBody,
) -> ScopedAdmissionReport {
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
    report
}

/// Creates a Space and one channel as `owner`, then admits every account in
/// `members` as a member holding access to that channel -- each importing
/// only what its own join needs -- and, once everyone has joined, imports
/// the owner's whole Space and channel scopes and its writer lane of the
/// channel, which carries the channel's keys (ADR 0055 plan slice S46a),
/// into every member, so each starts from the owner's own view. Every pair registers the other's
/// account authority first: a join imports the Space scope, which already
/// holds the earlier members' acceptances. Consumes
/// `base_ms ..= base_ms + 20 + 40 * members.len()`.
fn room_with_members(
    owner: &TestAccount,
    members: &[&TestAccount],
    base_ms: u64,
) -> (RoomId, RoomChannelId) {
    let room_id = owner
        .app
        .scoped_rooms()
        .create_space(owner.device(), "Space", base_ms)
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
    let channel_id = owner
        .app
        .scoped_rooms()
        .create_channel(owner.device(), room_id, "general", base_ms + 10)
        .expect("create channel");

    let mut step_ms = base_ms + 20;
    for member in members {
        let ticket = owner
            .app
            .scoped_rooms()
            .invite(owner.device(), room_id, member.account_id(), step_ms)
            .expect("invite member");
        import_scope(owner, member, room_id, authoring::space_scope(room_id));
        let request = member
            .app
            .scoped_rooms()
            .request_join(member.device(), &ticket, step_ms + 10)
            .expect("build join request");
        let acceptance = member
            .app
            .scoped_rooms()
            .accept_join(member.device(), &ticket, request, step_ms + 20)
            .expect("member accepts the invite");
        let report = owner
            .app
            .scoped_rooms()
            .import_operations(room_id, vec![acceptance.clone()], Vec::new())
            .expect("owner imports the acceptance");
        assert!(
            report.admitted.contains(&acceptance.unsigned.operation_id),
            "{report:?}"
        );
        owner
            .app
            .scoped_rooms()
            .grant_channel_access(
                owner.device(),
                room_id,
                channel_id,
                RoomChannelAccessGrantee::Member {
                    account_id: member.account_id(),
                    membership_operation_id: acceptance.unsigned.operation_id,
                },
                RoomChannelAccessMode::READ_WRITE,
                step_ms + 30,
            )
            .expect("grant channel access");
        step_ms += 40;
    }
    let channel = authoring::channel_scope(room_id, channel_id);
    let owner_lane = writer_lane(owner, room_id, channel_id, owner);
    for member in members {
        import_scope(owner, member, room_id, authoring::space_scope(room_id));
        import_scope(owner, member, room_id, channel);
        import_scope(owner, member, room_id, owner_lane);
    }
    (room_id, channel_id)
}

/// `account`'s governance of `room_id`.
fn space_state(account: &TestAccount, room_id: RoomId) -> Arc<GovernanceState> {
    governance::state(&account.app, room_id).expect("read the Space's governance")
}

fn content_state(
    account: &TestAccount,
    room_id: RoomId,
    channel_id: RoomChannelId,
) -> Arc<ScopedSpaceState> {
    authoring::fetch_channel_content_state(&account.app, room_id, channel_id)
        .expect("fold the channel's content")
}

/// `channel_id`'s current epoch, as `account` sees it.
fn current_epoch(
    account: &TestAccount,
    room_id: RoomId,
    channel_id: RoomChannelId,
) -> ScopedChannelKeyEpoch {
    space_state(account, room_id)
        .channel_key_epoch(channel_id)
        .expect("the channel has an epoch")
        .clone()
}

/// Asserts that `account`'s current epoch of `channel_id` rotated
/// `replaced` away for a membership change -- one number higher, announced
/// as `MEMBERSHIP_CHANGED` naming `replaced` as its previous epoch, which
/// stays resolvable -- and returns it.
fn rotated_epoch(
    account: &TestAccount,
    room_id: RoomId,
    channel_id: RoomChannelId,
    replaced: &ScopedChannelKeyEpoch,
) -> ScopedChannelKeyEpoch {
    let state = space_state(account, room_id);
    let rotated = state
        .channel_key_epoch(channel_id)
        .expect("the channel has an epoch")
        .clone();
    assert_eq!(rotated.epoch, replaced.epoch + 1);
    assert_eq!(
        state.channel_key_epoch_by_id(channel_id, replaced.epoch_id),
        Some(replaced),
        "the replaced epoch stays resolvable"
    );
    let channel = authoring::channel_scope(room_id, channel_id);
    let store = account.app.store();
    let operation = authoring::find_scope_operation(store, channel, rotated.operation_id)
        .expect("read the channel scope")
        .expect("the channel scope holds the new epoch's announcement");
    let Ok(DecodedRoomScopedControlAction::ChannelKeyEpoch(action)) =
        decode_room_scoped_control_action(&operation)
    else {
        panic!("an epoch is announced by a CHANNEL_KEY_EPOCH operation");
    };
    assert_eq!(action.reason, ChannelKeyEpochReasonKind::MEMBERSHIP_CHANGED);
    assert_eq!(action.epoch.previous_epoch_id, Some(replaced.epoch_id));
    rotated
}

/// The accounts the sealed keys of `epoch_id` that count reach in `state`,
/// `account`'s governance, as its content index holds the seals (ADR 0055
/// plan slice S46a).
fn sealed_accounts(
    account: &TestAccount,
    state: &GovernanceState,
    epoch_id: ChannelKeyEpochId,
) -> BTreeSet<AccountId> {
    index::counted_key_holders(account.app.store(), state, epoch_id)
        .expect("read the sealed keys")
        .into_iter()
        .map(|(account_id, _, _)| account_id)
        .collect()
}

/// What `channel_id`'s current epoch needs in `state`, `account`'s
/// governance ([`epoch_refresh`]).
fn refresh(
    account: &TestAccount,
    state: &GovernanceState,
    channel_id: RoomChannelId,
) -> EpochRefresh {
    epoch_refresh(&account.app, state, channel_id).expect("read the epoch's refresh")
}

/// `author`'s writer lane in `channel_id`, under the membership incarnation
/// it writes under there (ADR 0055 plan slice S34b) as `holder` sees it.
fn writer_lane(
    holder: &TestAccount,
    room_id: RoomId,
    channel_id: RoomChannelId,
    author: &TestAccount,
) -> RoomScopeIdBody {
    let membership = space_state(holder, room_id)
        .channel_lane_basis(channel_id, author.account_id())
        .expect("the author holds channel access");
    authoring::writer_scope(room_id, channel_id, author.account_id(), membership)
}

/// Sends `text` in `channel_id` as `author`, opening its writer lane first
/// if it has none, and returns the message's operation id.
fn send(
    author: &TestAccount,
    room_id: RoomId,
    channel_id: RoomChannelId,
    text: &str,
    now_ms: u64,
) -> RoomOperationId {
    let scoped = author.app.scoped_rooms();
    scoped
        .ensure_writer_lane(author.device(), room_id, channel_id, now_ms)
        .expect("open the author's writer lane");
    scoped
        .send_text(author.device(), room_id, channel_id, text, now_ms)
        .expect("send a message")
        .operation_id
}

/// The epoch message `operation_id`'s publication binds (ADR 0055 plan
/// slice S32), read back out of its author's own writer lane.
fn bound_epoch(
    author: &TestAccount,
    room_id: RoomId,
    channel_id: RoomChannelId,
    operation_id: RoomOperationId,
) -> ChannelKeyEpochId {
    let lane = writer_lane(author, room_id, channel_id, author);
    let operation = authoring::find_scope_operation(author.app.store(), lane, operation_id)
        .expect("read the writer lane")
        .expect("the message is in its author's writer lane");
    decode_scoped_channel_publication(&operation)
        .expect("decode publication")
        .epoch_id
}

/// Whether `key` opens the ciphertext of message `operation_id` in `lane`,
/// both as `holder` stores them.
fn opens(
    holder: &TestAccount,
    lane: RoomScopeIdBody,
    operation_id: RoomOperationId,
    key: &ChannelEpochKey,
) -> bool {
    let operation = authoring::find_scope_operation(holder.app.store(), lane, operation_id)
        .expect("read the writer lane")
        .expect("the message is in the writer lane");
    let publication = decode_scoped_channel_publication(&operation).expect("decode publication");
    let object_id = derive_channel_object_commitment_digest(&publication.commitment)
        .expect("derive channel object id");
    let object = holder
        .app
        .store()
        .room_scoped_object(object_id)
        .expect("read channel object")
        .expect("the message's ciphertext is stored");
    hub_crypto::open_channel_object_with_epoch(key, &publication.commitment, &object.ciphertext)
        .is_ok()
}

/// Every message `account` lists in `channel_id`, oldest first.
fn channel_messages(
    account: &TestAccount,
    room_id: RoomId,
    channel_id: RoomChannelId,
) -> Vec<ScopedMessageView> {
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
    page
}

fn text_of(view: &ScopedMessageView) -> Option<&str> {
    match &view.content {
        ScopedMessageContent::Available { text, .. } => text.as_deref(),
        _ => None,
    }
}

/// The text of every message `account` lists in `channel_id`, oldest
/// first, each of which it must be able to read.
fn readable_texts(
    account: &TestAccount,
    room_id: RoomId,
    channel_id: RoomChannelId,
) -> Vec<String> {
    channel_messages(account, room_id, channel_id)
        .iter()
        .map(|view| text_of(view).expect("a readable message").to_owned())
        .collect()
}

/// A kick by the owner rotates nothing in its own batch; the owner's next
/// send in each exposed channel rotates it -- the one the kicked member was
/// granted when it joined and one granted to every member later -- and leaves
/// alone the one it never held: each new epoch succeeds the replaced one,
/// which stays resolvable, and is sealed to exactly the remaining members with
/// access.
#[test]
fn a_kick_rotates_at_the_kickers_next_send() {
    let owner = TestAccount::create("s32-kick-owner");
    let bob = TestAccount::create("s32-kick-bob");
    let carol = TestAccount::create("s32-kick-carol");
    let (room_id, general) = room_with_members(&owner, &[&bob, &carol], 1_000);
    let random = owner
        .app
        .scoped_rooms()
        .create_channel_with_access(owner.device(), room_id, "random", &[], 1_500)
        .expect("create a private channel every member is granted later");
    owner
        .app
        .scoped_rooms()
        .grant_channel_access_to_members(owner.device(), room_id, random, 1_510)
        .expect("grant the members the new channel");
    let staff = owner
        .app
        .scoped_rooms()
        .create_channel_with_access(owner.device(), room_id, "staff", &[], 1_520)
        .expect("create a private channel only the owner reads");
    let general_before = current_epoch(&owner, room_id, general);
    let random_before = current_epoch(&owner, room_id, random);
    let staff_before = current_epoch(&owner, room_id, staff);

    owner
        .app
        .scoped_rooms()
        .kick_member(owner.device(), room_id, bob.account_id(), 2_000)
        .expect("owner kicks bob");
    assert_eq!(
        current_epoch(&owner, room_id, general),
        general_before,
        "a kick rotates nothing by itself"
    );
    assert_eq!(current_epoch(&owner, room_id, random), random_before);
    send(&owner, room_id, general, "after the kick", 2_010);
    send(&owner, room_id, random, "after the kick", 2_020);

    let remaining = BTreeSet::from([owner.account_id(), carol.account_id()]);
    for (channel_id, replaced) in [(general, general_before), (random, random_before)] {
        let rotated = rotated_epoch(&owner, room_id, channel_id, &replaced);
        let state = space_state(&owner, room_id);
        assert_eq!(sealed_accounts(&owner, &state, rotated.epoch_id), remaining);
        assert_eq!(refresh(&owner, &state, channel_id), EpochRefresh::Fresh);
    }
    assert_eq!(
        current_epoch(&owner, room_id, staff),
        staff_before,
        "bob never held the staff channel's key"
    );
}

/// F3: a single kick whose line epoch is older than ten minutes rotates in
/// the kick's own batch.
#[test]
fn a_single_kick_rotates_in_its_own_batch() {
    let owner = TestAccount::create("f3-single-kick-owner");
    let bob = TestAccount::create("f3-single-kick-bob");
    let (room_id, channel_id) = room_with_members(&owner, &[&bob], 1_000);
    let line = space_state(&owner, room_id).space_line();
    let channel_before = current_epoch(&owner, room_id, channel_id);
    let root_before = current_epoch(&owner, room_id, line);

    owner
        .app
        .scoped_rooms()
        .kick_member(owner.device(), room_id, bob.account_id(), 700_000)
        .expect("owner kicks bob");

    let rotated = current_epoch(&owner, room_id, channel_id);
    assert_ne!(rotated, channel_before, "the kick rotates its channel");
    assert_ne!(
        current_epoch(&owner, room_id, line),
        root_before,
        "and the Space root, in the same batch"
    );
    assert_eq!(
        sealed_accounts(&owner, &space_state(&owner, room_id), rotated.epoch_id),
        BTreeSet::from([owner.account_id()])
    );
}

/// F3: a second kick within ten minutes of the first rotates nothing
/// in-batch; the manager's next send makes the rotation.
#[test]
fn a_second_kick_within_ten_minutes_stays_lazy() {
    let owner = TestAccount::create("f3-second-kick-owner");
    let bob = TestAccount::create("f3-second-kick-bob");
    let carol = TestAccount::create("f3-second-kick-carol");
    let (room_id, channel_id) = room_with_members(&owner, &[&bob, &carol], 1_000);
    let line = space_state(&owner, room_id).space_line();
    owner
        .app
        .scoped_rooms()
        .kick_member(owner.device(), room_id, bob.account_id(), 700_000)
        .expect("owner kicks bob");
    let channel_after_first = current_epoch(&owner, room_id, channel_id);
    let root_after_first = current_epoch(&owner, room_id, line);

    owner
        .app
        .scoped_rooms()
        .kick_member(owner.device(), room_id, carol.account_id(), 700_010)
        .expect("owner kicks carol");
    assert_eq!(
        current_epoch(&owner, room_id, channel_id),
        channel_after_first,
        "a second kick inside the window stays lazy"
    );
    assert_eq!(
        current_epoch(&owner, room_id, line),
        root_after_first,
        "nor does it rotate the Space root"
    );

    send(
        &owner,
        room_id,
        channel_id,
        "after the second kick",
        700_010 + super::denial::rotation_window_ms() + 1,
    );
    assert_ne!(
        current_epoch(&owner, room_id, channel_id),
        channel_after_first,
        "the manager's send makes the lazy rotation"
    );
    assert_ne!(current_epoch(&owner, room_id, line), root_after_first);
}

/// A run of kicks carries no rotation; one send by the manager rotates the
/// channel once for all of them.
#[test]
fn five_kicks_in_a_row_share_one_rotation() {
    let owner = TestAccount::create("s6-five-owner");
    let victims: Vec<_> = (0..5)
        .map(|index| TestAccount::create(&format!("s6-five-{index}")))
        .collect();
    let members: Vec<&TestAccount> = victims.iter().collect();
    let (room_id, channel_id) = room_with_members(&owner, &members, 1_000);
    let before = current_epoch(&owner, room_id, channel_id);
    for (index, victim) in victims.iter().enumerate() {
        owner
            .app
            .scoped_rooms()
            .kick_member(
                owner.device(),
                room_id,
                victim.account_id(),
                2_000 + index as u64 * 10,
            )
            .expect("the owner kicks a member");
    }
    assert_eq!(
        current_epoch(&owner, room_id, channel_id),
        before,
        "five kicks rotate nothing by themselves"
    );
    send(&owner, room_id, channel_id, "one rotation", 2_100);
    let rotated = current_epoch(&owner, room_id, channel_id);
    assert_eq!(
        rotated.epoch,
        before.epoch + 1,
        "the five losses share one rotation"
    );
}

/// The devices `account` counts as holding `epoch_id` in `state`.
fn holders(
    account: &TestAccount,
    state: &GovernanceState,
    epoch_id: ChannelKeyEpochId,
) -> Vec<(AccountId, hub_core::ids::DeviceId, u32)> {
    let mut holders =
        index::counted_key_holders(account.app.store(), state, epoch_id).expect("read the holders");
    holders.sort_unstable();
    holders
}

/// Review finding 2: a seal of another account's device counts toward who
/// holds the key only from a `manage_channels` holder; a reader's -- junk or
/// not -- leaves that device unsealed for a manager to seal. A device's own
/// account still vouches for its own devices.
#[test]
fn a_seal_from_a_reader_does_not_count_for_another_account() {
    let owner = TestAccount::create("rf2-junk-owner");
    let bob = TestAccount::create("rf2-junk-bob");
    let carol = TestAccount::create("rf2-junk-carol");
    let (room_id, _general) = room_with_members(&owner, &[&bob, &carol], 1_000);
    let state = space_state(&owner, room_id);
    let bob_membership = state.membership(bob.account_id()).expect("bob is a member");
    let bob_key = (
        bob.account_id(),
        bob.device().device_id(),
        bob.device().generation(),
    );
    let epoch = ChannelKeyEpochId::from_bytes([7; 32]);
    let mut delta = hub_store::RoomScopedIndexDelta::for_room(room_id);
    for (seal, grantor) in [
        (1_u8, carol.account_id()),
        (2, owner.account_id()),
        (3, bob.account_id()),
    ] {
        let row = index::SealHolders {
            lane_scope: hub_core::ids::RoomScopeId::from_bytes([9; 32]),
            grantor,
            effective: true,
            grants: vec![(bob_membership, bob_key.0, bob_key.1, bob_key.2)],
        };
        delta.put(
            hub_store::RoomScopedIndexTable::SealHolders,
            &hub_store::seal_holders_key(epoch, RoomOperationId::from_bytes([seal; 32])),
            &row.encode(),
        );
        if seal == 1 {
            owner
                .app
                .store()
                .commit_room_scoped_index(&delta)
                .expect("store the reader's seal");
            assert!(
                holders(&owner, &state, epoch).is_empty(),
                "a reader's seal counts"
            );
            delta = hub_store::RoomScopedIndexDelta::for_room(room_id);
        }
    }
    owner
        .app
        .store()
        .commit_room_scoped_index(&delta)
        .expect("store the manager's and bob's own seals");
    assert_eq!(holders(&owner, &state, epoch), vec![bob_key, bob_key]);
}

/// Never-brick SP-7: a device whose key does not open while no manager is
/// connected sends nothing and notes nothing, so it asks again once one is,
/// instead of never until a restart.
#[tokio::test]
async fn key_wanted_with_no_manager_connected_is_asked_again_later() {
    let owner = TestAccount::create("sp7-wanted-owner");
    let bob = TestAccount::create("sp7-wanted-bob");
    let (room_id, general) = room_with_members(&owner, &[&bob], 1_000);
    let epoch = current_epoch(&bob, room_id, general);
    let state = space_state(&bob, room_id);
    super::key_wanted::want(&bob.app, &state, &epoch, bob.device());
    assert!(
        bob.app.scoped_room_runtime.note_key_wanted(
            epoch.epoch_id,
            bob.device().device_id(),
            bob.device().generation()
        ),
        "a request no manager received is not noted as asked"
    );
}

/// Review finding 2: a device whose counted key does not open asks once per
/// epoch; a `manage_channels` holder stops counting that device's seals of
/// the epoch, once per (epoch, device), and its reseal counts again.
#[tokio::test]
async fn key_wanted_is_bounded_and_reaches_a_reseal() {
    let owner = TestAccount::create("rf2-wanted-owner");
    let bob = TestAccount::create("rf2-wanted-bob");
    let (room_id, general) = room_with_members(&owner, &[&bob], 1_000);
    let epoch = current_epoch(&owner, room_id, general);
    let topic = index::channel_topic(room_id, general).expect("the channel's topic");
    let bob_key = (
        bob.account_id(),
        bob.device().device_id(),
        bob.device().generation(),
    );
    let state = space_state(&owner, room_id);
    assert!(holders(&owner, &state, epoch.epoch_id).contains(&bob_key));
    assert!(bob.app.scoped_room_runtime.note_key_wanted(
        epoch.epoch_id,
        bob.device().device_id(),
        bob.device().generation()
    ));
    assert!(!bob.app.scoped_room_runtime.note_key_wanted(
        epoch.epoch_id,
        bob.device().device_id(),
        bob.device().generation()
    ));

    assert!(bob.app.scoped_room_runtime.note_key_wanted(
        epoch.epoch_id,
        bob.device().device_id(),
        bob.device().generation() + 1
    ));
    assert!(!bob.app.scoped_room_runtime.note_key_wanted(
        epoch.epoch_id,
        bob.device().device_id(),
        bob.device().generation() + 1
    ));
    let disown = || {
        super::key_wanted::disown(
            &owner.app,
            room_id,
            bob.account_id(),
            topic,
            epoch.epoch_id,
            bob_key.1,
            bob_key.2,
        )
    };
    assert_eq!(disown(), Some(general));
    assert!(!holders(&owner, &state, epoch.epoch_id).contains(&bob_key));
    assert_eq!(disown(), None, "one request per epoch and device");
    owner
        .app
        .scoped_rooms()
        .refresh_channel_epoch_under_room_lock(owner.device(), room_id, general, 2_000)
        .expect("reseal the epoch");
    let state = space_state(&owner, room_id);
    assert!(holders(&owner, &state, epoch.epoch_id).contains(&bob_key));
    assert_eq!(disown(), None, "still one request per epoch and device");
}

/// A `KeyWanted` from one device of an account another device of which
/// still holds a counted key is answered with a seal to the asking device:
/// the account-level holder set must not hide it.
#[test]
fn key_wanted_reseals_the_device_when_a_sibling_device_still_holds_the_key() {
    let owner = TestAccount::create("rf2-sibling-owner");
    let bob = TestAccount::create("rf2-sibling-bob");
    let (room_id, general) = room_with_members(&owner, &[&bob], 1_000);
    let epoch = current_epoch(&owner, room_id, general);
    let state = space_state(&owner, room_id);
    let bob_key = (
        bob.account_id(),
        bob.device().device_id(),
        bob.device().generation(),
    );
    // A manager's seal to another device of bob's, which opens fine there.
    let sibling = hub_core::ids::DeviceId::from_bytes([0x42; 32]);
    let row = index::SealHolders {
        lane_scope: hub_core::ids::RoomScopeId::from_bytes([9; 32]),
        grantor: owner.account_id(),
        effective: true,
        grants: vec![(
            state.membership(bob.account_id()).unwrap(),
            bob.account_id(),
            sibling,
            1,
        )],
    };
    let mut delta = hub_store::RoomScopedIndexDelta::for_room(room_id);
    delta.put(
        hub_store::RoomScopedIndexTable::SealHolders,
        &hub_store::seal_holders_key(epoch.epoch_id, RoomOperationId::from_bytes([0xAB; 32])),
        &row.encode(),
    );
    owner.app.store().commit_room_scoped_index(&delta).unwrap();
    owner.app.scoped_room_runtime.note_seal_written(room_id);
    let topic = index::channel_topic(room_id, general).unwrap();
    assert_eq!(
        super::key_wanted::disown(
            &owner.app,
            room_id,
            bob.account_id(),
            topic,
            epoch.epoch_id,
            bob_key.1,
            bob_key.2,
        ),
        Some(general)
    );
    assert!(!holders(&owner, &state, epoch.epoch_id).contains(&bob_key));
    owner
        .app
        .scoped_rooms()
        .reseal_wanted_under_room_lock(owner.device(), room_id, general, bob.account_id(), 2_000)
        .expect("answer the KeyWanted");
    let state = space_state(&owner, room_id);
    assert!(
        holders(&owner, &state, epoch.epoch_id).contains(&bob_key),
        "the asking device is sealed again"
    );
}

/// A `KeyWanted` answered after the channel was found complete still
/// reseals: stopping to count a device's seals changes who holds the key.
#[test]
fn key_wanted_reseals_a_channel_already_found_complete() {
    let owner = TestAccount::create("rf2-complete-owner");
    let bob = TestAccount::create("rf2-complete-bob");
    let (room_id, general) = room_with_members(&owner, &[&bob], 1_000);
    owner
        .app
        .scoped_rooms()
        .refresh_channel_epoch_under_room_lock(owner.device(), room_id, general, 1_900)
        .expect("find the channel complete");
    let epoch = current_epoch(&owner, room_id, general);
    assert!(
        owner.app.scoped_room_runtime.channel_keys_complete(
            room_id,
            general,
            &space_state(&owner, room_id)
        ),
        "the refresh noted the channel complete"
    );
    let bob_key = (
        bob.account_id(),
        bob.device().device_id(),
        bob.device().generation(),
    );
    let topic = index::channel_topic(room_id, general).unwrap();
    assert_eq!(
        super::key_wanted::disown(
            &owner.app,
            room_id,
            bob.account_id(),
            topic,
            epoch.epoch_id,
            bob_key.1,
            bob_key.2,
        ),
        Some(general)
    );
    owner
        .app
        .scoped_rooms()
        .reseal_wanted_under_room_lock(owner.device(), room_id, general, bob.account_id(), 2_000)
        .expect("answer the KeyWanted");
    let state = space_state(&owner, room_id);
    assert!(
        holders(&owner, &state, epoch.epoch_id).contains(&bob_key),
        "the asking device is sealed again"
    );
}

/// A `KeyWanted` for a Space root published as a bundle -- a reader whose
/// own part never opened -- is answered with an inline seal of the root to
/// that device, never left to the bundle's account-level standing.
#[test]
fn key_wanted_for_a_bundle_root_seals_the_device_inline() {
    let (owner, members, room, general, root) = bundle_root_space("rf2-bundle-wanted");
    let reader = &members[3];
    let reader_key = (
        reader.account_id(),
        reader.device().device_id(),
        reader.device().generation(),
    );
    let state = space_state(&owner, room);
    assert!(!holders(&owner, &state, root.epoch_id).contains(&reader_key));
    let topic = index::channel_topic(room, general).unwrap();
    assert_eq!(
        super::key_wanted::disown(
            &owner.app,
            room,
            reader.account_id(),
            topic,
            root.epoch_id,
            reader_key.1,
            reader_key.2,
        ),
        Some(general)
    );
    super::key_bundle_sources::drain_for_test(&owner.app, room).unwrap();
    owner
        .app
        .scoped_rooms()
        .reseal_wanted_under_room_lock(owner.device(), room, general, reader.account_id(), 10_100)
        .expect("answer the KeyWanted");
    let state = space_state(&owner, room);
    assert!(
        holders(&owner, &state, root.epoch_id).contains(&reader_key),
        "the asking device holds an inline seal of the root"
    );
}

/// A private channel keyed by a bundle: a reader the bundle names holds the
/// epoch by governance order, so the bundle's standing never owes it a
/// reseal. When an inline seal of that epoch to one of its devices does not
/// open and the device asks, the answer must still seal it.
#[test]
fn key_wanted_for_a_private_bundle_epoch_reseals_the_device() {
    let owner = TestAccount::create("rf2-private-bundle-owner");
    let members: Vec<_> = (0..65)
        .map(|index| TestAccount::create(&format!("rf2-private-bundle-{index}")))
        .collect();
    let refs: Vec<_> = members.iter().collect();
    let (room, _general) = room_with_members(&owner, &refs, 1_000);
    let before = space_state(&owner, room);
    let access: Vec<_> = members
        .iter()
        .map(|member| {
            (
                RoomChannelAccessGrantee::Member {
                    account_id: member.account_id(),
                    membership_operation_id: before.membership(member.account_id()).unwrap(),
                },
                RoomChannelAccessMode::READ_WRITE,
            )
        })
        .collect();
    let private = owner
        .app
        .scoped_rooms()
        .create_channel_with_access(owner.device(), room, "private-66", &access, 10_000)
        .expect("create a private channel for 66 devices");
    let state = space_state(&owner, room);
    let epoch = current_epoch(&owner, room, private);
    assert_eq!(
        super::key_bundle::epoch_sealing(&owner.app, &state, &epoch).unwrap(),
        super::key_bundle::EpochSealing::Bundle,
        "66 devices key the private channel by a bundle"
    );
    let reader = &members[3];
    let reader_key = (
        reader.account_id(),
        reader.device().device_id(),
        reader.device().generation(),
    );
    // An inline seal of the bundle epoch to the reader's device that does not
    // open there.
    let row = index::SealHolders {
        lane_scope: hub_core::ids::RoomScopeId::from_bytes([9; 32]),
        grantor: owner.account_id(),
        effective: true,
        grants: vec![(
            state.membership(reader.account_id()).unwrap(),
            reader_key.0,
            reader_key.1,
            reader_key.2,
        )],
    };
    let mut delta = hub_store::RoomScopedIndexDelta::for_room(room);
    delta.put(
        hub_store::RoomScopedIndexTable::SealHolders,
        &hub_store::seal_holders_key(epoch.epoch_id, RoomOperationId::from_bytes([0xCD; 32])),
        &row.encode(),
    );
    owner.app.store().commit_room_scoped_index(&delta).unwrap();
    owner.app.scoped_room_runtime.note_seal_written(room);
    let topic = index::channel_topic(room, private).unwrap();
    assert_eq!(
        super::key_wanted::disown(
            &owner.app,
            room,
            reader.account_id(),
            topic,
            epoch.epoch_id,
            reader_key.1,
            reader_key.2,
        ),
        Some(private)
    );
    assert!(!holders(&owner, &state, epoch.epoch_id).contains(&reader_key));
    // The bundle's sources are discovered, as the runtime does before any
    // exposure answer.
    super::key_bundle_sources::drain_for_test(&owner.app, room).unwrap();
    owner
        .app
        .scoped_rooms()
        .reseal_wanted_under_room_lock(owner.device(), room, private, reader.account_id(), 10_100)
        .expect("answer the KeyWanted");
    let state = space_state(&owner, room);
    assert!(
        holders(&owner, &state, epoch.epoch_id).contains(&reader_key),
        "the asking device holds a new inline seal"
    );
}

/// Holder answers come from the governance and the seals alone: two devices
/// that admit the same kick, its records and its rotation in opposite
/// orders count the same holders.
#[test]
fn holders_are_the_same_whatever_order_the_seals_arrive_in() {
    let owner = TestAccount::create("rf2-order-owner");
    let bob = TestAccount::create("rf2-order-bob");
    let carol = TestAccount::create("rf2-order-carol");
    let dave = TestAccount::create("rf2-order-dave");
    let (room_id, general) = room_with_members(&owner, &[&bob, &carol, &dave], 1_000);
    owner
        .app
        .scoped_rooms()
        .kick_member(owner.device(), room_id, bob.account_id(), 2_000)
        .expect("owner kicks bob");
    send(&owner, room_id, general, "after the kick", 2_010);
    let space = authoring::space_scope(room_id);
    let channel = authoring::channel_scope(room_id, general);
    let lane = writer_lane(&owner, room_id, general, &owner);
    for scope in [space, channel, lane] {
        import_scope(&owner, &carol, room_id, scope);
    }
    for scope in [lane, channel, space] {
        let operations = authoring::fetch_scope_operations(owner.app.store(), scope)
            .expect("read the owner's scope");
        dave.app
            .scoped_rooms()
            .import_operations(room_id, operations, Vec::new())
            .expect("import out of order");
    }
    let epoch = current_epoch(&owner, room_id, general);
    let expected = holders(&owner, &space_state(&owner, room_id), epoch.epoch_id);
    assert!(!expected.is_empty());
    for account in [&carol, &dave] {
        assert_eq!(
            holders(account, &space_state(account, room_id), epoch.epoch_id),
            expected
        );
    }
}

/// Every remaining member reads what was written before a kick's rotation,
/// under the epoch it replaced, next to what was written after it, under
/// the new one: each message binds the epoch its author's device encrypted
/// it under. A member that receives a message before its epoch stores it,
/// held on the epoch (ADR 0055 plan slice S46d), and shows it once the
/// epoch arrives.
#[test]
fn remaining_members_read_messages_from_before_and_after_a_rotation() {
    let owner = TestAccount::create("s32-read-owner");
    let bob = TestAccount::create("s32-read-bob");
    let carol = TestAccount::create("s32-read-carol");
    let (room_id, channel_id) = room_with_members(&owner, &[&bob, &carol], 1_000);
    let bound = |author: &TestAccount, message| bound_epoch(author, room_id, channel_id, message);
    let replaced = current_epoch(&owner, room_id, channel_id).epoch_id;
    let owner_before = send(&owner, room_id, channel_id, "owner before", 2_000);
    let carol_before = send(&carol, room_id, channel_id, "carol before", 2_010);
    let carol_lane = writer_lane(&carol, room_id, channel_id, &carol);
    import_scope(&carol, &owner, room_id, carol_lane);

    owner
        .app
        .scoped_rooms()
        .kick_member(owner.device(), room_id, bob.account_id(), 3_000)
        .expect("owner kicks bob");
    let owner_after = send(&owner, room_id, channel_id, "owner after", 3_010);
    let rotated = current_epoch(&owner, room_id, channel_id).epoch_id;
    assert_ne!(rotated, replaced);

    // Carol receives the owner's lane before the kick and its rotation: the
    // message written after it rests on a lane anchor naming the kick
    // (P-SPACE-AUTHZ rule 1), so it waits for the kick, then is stored held
    // on its epoch until the rotation arrives.
    let owner_lane = writer_lane(&owner, room_id, channel_id, &owner);
    let report = import_scope(&owner, &carol, room_id, owner_lane);
    assert!(report.admitted.contains(&owner_before), "{report:?}");
    assert!(!report.admitted.contains(&owner_after), "{report:?}");
    import_scope(&owner, &carol, room_id, authoring::space_scope(room_id));
    let channel = authoring::channel_scope(room_id, channel_id);
    import_scope(&owner, &carol, room_id, channel);
    let carol_after = send(&carol, room_id, channel_id, "carol after", 3_020);
    import_scope(&carol, &owner, room_id, carol_lane);

    assert_eq!(bound(&owner, owner_before), replaced);
    assert_eq!(bound(&carol, carol_before), replaced);
    assert_eq!(bound(&owner, owner_after), rotated);
    assert_eq!(bound(&carol, carol_after), rotated);
    let expected = ["owner before", "carol before", "owner after", "carol after"];
    assert_eq!(readable_texts(&owner, room_id, channel_id), expected);
    assert_eq!(readable_texts(&carol, room_id, channel_id), expected);
}

/// A kicked member's device that obtains everything the owner holds of the
/// channel -- its kick, the rotation and a message written after it, with
/// its ciphertext -- knows the new epoch but holds no key for it: the key of
/// the epoch it does hold opens what was written before the rotation and
/// not that ciphertext, which the new epoch's key does.
#[test]
fn kicked_device_cannot_open_a_message_written_after_the_rotation() {
    let owner = TestAccount::create("s32-leak-owner");
    let bob = TestAccount::create("s32-leak-bob");
    let (room_id, channel_id) = room_with_members(&owner, &[&bob], 1_000);
    let replaced = current_epoch(&owner, room_id, channel_id).epoch_id;
    let before = send(&owner, room_id, channel_id, "before the kick", 2_000);

    owner
        .app
        .scoped_rooms()
        .kick_member(owner.device(), room_id, bob.account_id(), 3_000)
        .expect("owner kicks bob");
    assert_eq!(
        current_epoch(&owner, room_id, channel_id).epoch_id,
        replaced,
        "a kick rotates nothing by itself"
    );
    let after = send(&owner, room_id, channel_id, "after the kick", 3_010);
    let rotated = current_epoch(&owner, room_id, channel_id).epoch_id;
    assert_ne!(rotated, replaced);
    assert_eq!(bound_epoch(&owner, room_id, channel_id, after), rotated);

    import_scope(&owner, &bob, room_id, authoring::space_scope(room_id));
    let channel = authoring::channel_scope(room_id, channel_id);
    import_scope(&owner, &bob, room_id, channel);
    let owner_lane = writer_lane(&owner, room_id, channel_id, &owner);
    import_scope(&owner, &bob, room_id, owner_lane);
    assert_eq!(current_epoch(&bob, room_id, channel_id).epoch_id, rotated);

    let bob_rooms = bob.app.scoped_rooms();
    assert!(
        bob_rooms
            .resolve_channel_epoch_key(room_id, channel_id, bob.device(), rotated)
            .expect("resolve bob's key for the new epoch")
            .is_none(),
        "no key of the new epoch was ever sealed to bob"
    );
    let replaced_key = bob_rooms
        .resolve_channel_epoch_key(room_id, channel_id, bob.device(), replaced)
        .expect("resolve bob's key for the replaced epoch")
        .expect("bob keeps the replaced epoch's key");
    assert!(opens(&bob, owner_lane, before, &replaced_key));
    assert!(
        !opens(&bob, owner_lane, after, &replaced_key),
        "the replaced epoch's key cannot open what the new epoch encrypted"
    );
    let rotated_key = owner
        .app
        .scoped_rooms()
        .resolve_channel_epoch_key(room_id, channel_id, owner.device(), rotated)
        .expect("resolve the owner's key for the new epoch")
        .expect("the owner holds the new epoch's key");
    assert!(opens(&bob, owner_lane, after, &rotated_key));
}

/// A leave rotates nothing by itself. Inside the ten-minute coalescing
/// window a member that admitted the leave writes on under the old epoch
/// too; the owner's device, once it admitted the leave, rotates the channel
/// the next time it writes there, before encrypting anything, and only that
/// once.
#[test]
fn leave_is_rotated_by_the_owners_next_send() {
    let owner = TestAccount::create("s32-leave-owner");
    let bob = TestAccount::create("s32-leave-bob");
    let carol = TestAccount::create("s32-leave-carol");
    let (room_id, channel_id) = room_with_members(&owner, &[&bob, &carol], 1_000);
    let bound = |author: &TestAccount, message| bound_epoch(author, room_id, channel_id, message);
    let replaced = current_epoch(&owner, room_id, channel_id);

    bob.app
        .scoped_rooms()
        .leave_space(bob.device(), room_id, 2_000)
        .expect("bob leaves");
    let channel = authoring::channel_scope(room_id, channel_id);
    for member in [&owner, &carol] {
        import_scope(&bob, member, room_id, authoring::space_scope(room_id));
        import_scope(&bob, member, room_id, channel);
    }
    let state = space_state(&owner, room_id);
    assert_eq!(state.channel_key_epoch(channel_id), Some(&replaced));
    assert_eq!(refresh(&owner, &state, channel_id), EpochRefresh::Rotate);

    let carol_first = send(&carol, room_id, channel_id, "carol first", 2_010);
    assert_eq!(bound(&carol, carol_first), replaced.epoch_id);
    assert_eq!(current_epoch(&carol, room_id, channel_id), replaced);

    let owner_first = send(&owner, room_id, channel_id, "owner first", 2_020);
    let rotated = rotated_epoch(&owner, room_id, channel_id, &replaced);
    let state = space_state(&owner, room_id);
    let remaining = BTreeSet::from([owner.account_id(), carol.account_id()]);
    assert_eq!(sealed_accounts(&owner, &state, rotated.epoch_id), remaining);
    assert_eq!(refresh(&owner, &state, channel_id), EpochRefresh::Fresh);
    assert_eq!(bound(&owner, owner_first), rotated.epoch_id);
    let owner_second = send(&owner, room_id, channel_id, "owner second", 2_030);
    assert_eq!(current_epoch(&owner, room_id, channel_id), rotated);
    assert_eq!(bound(&owner, owner_second), rotated.epoch_id);

    import_scope(&owner, &carol, room_id, authoring::space_scope(room_id));
    import_scope(&owner, &carol, room_id, channel);
    let owner_lane = writer_lane(&owner, room_id, channel_id, &owner);
    import_scope(&owner, &carol, room_id, owner_lane);
    let carol_lane = writer_lane(&carol, room_id, channel_id, &carol);
    import_scope(&carol, &owner, room_id, carol_lane);
    let expected = ["carol first", "owner first", "owner second"];
    assert_eq!(readable_texts(&owner, room_id, channel_id), expected);
    assert_eq!(readable_texts(&carol, room_id, channel_id), expected);
}

/// Final red-team finding 3: the inline rotation cost at the 5,000-member
/// design point, measured from the exact fixture and the codec's maxima.
/// Every account's five served devices gets one HPKE seal; the grants travel
/// in `KEYS_SEALED` groups of 64 accounts.
#[test]
fn w5_inline_rotation_cost_at_5000_members() {
    use hub_core::limits::{
        KEY_GRANT_DEVICES_PER_ACCOUNT, ROOM_SCOPED_KEYS_SEALED_GROUPS,
        ROOM_SCOPED_WRITER_KEYS_SEALED_ACTION_BYTES,
    };

    let owner = TestAccount::create("w5-cost-owner");
    let (room, _) = room_with_members(&owner, &[], 1_000);
    let mut others: BTreeSet<_> = (1..5_000u32)
        .map(|n| {
            let mut bytes = [0x6e; 32];
            bytes[..4].copy_from_slice(&n.to_le_bytes());
            AccountId::from_bytes(bytes)
        })
        .collect();
    others.insert(owner.account_id());
    let shaped = space_state(&owner, room).with_member_roster_for_test(others.iter().copied());
    let members = shaped.members().count();
    assert_eq!(members, 5_000);
    let seals = members * KEY_GRANT_DEVICES_PER_ACCOUNT;
    let groups = members.div_ceil(ROOM_SCOPED_KEYS_SEALED_GROUPS);
    let lane_bytes = groups * ROOM_SCOPED_WRITER_KEYS_SEALED_ACTION_BYTES;
    assert_eq!(seals, 25_000);
    assert_eq!(groups, 79);
    assert!(lane_bytes > 4_600_000 && lane_bytes < 4_800_000);
}

/// Cost round: a 5,000-member rotation's seals exceed half the loss-batch
/// seal budget, so a Space-scope loss across many private channels can
/// author at most one full rotation in one batch.
#[test]
fn a_5000_member_loss_batch_bounds_rotations_by_seals() {
    let owner = TestAccount::create("w5-batch-bound-owner");
    let (room, channel) = room_with_members(&owner, &[], 1_000);
    let mut others: BTreeSet<_> = (1..5_000u32)
        .map(|n| {
            let mut bytes = [0x6f; 32];
            bytes[..4].copy_from_slice(&n.to_le_bytes());
            AccountId::from_bytes(bytes)
        })
        .collect();
    others.insert(owner.account_id());
    let shaped = space_state(&owner, room).with_member_roster_for_test(others.iter().copied());
    let (_, seals, bytes) = super::denial::rotation_cost_bound_for(&shaped, channel);
    assert_eq!(seals, 25_000);
    assert!(bytes <= super::denial::MAX_LOSS_BATCH_ROTATION_BYTES);
    let mut seal_budget = super::denial::MAX_LOSS_BATCH_SEALS;
    assert!(seals <= seal_budget, "one full rotation fits");
    seal_budget -= seals;
    assert!(
        seals > seal_budget,
        "a second full rotation cannot fit the same batch"
    );
    let mut byte_budget = super::denial::MAX_LOSS_BATCH_ROTATION_BYTES;
    byte_budget -= bytes;
    assert!(bytes > byte_budget, "nor a second full byte budget");
}

/// Cost round: with bundle custody on, a reader's per-rotation storage is one
/// own part and its traffic is the header plus one chunk, tens of KB rather
/// than the inline megabytes. The sealer still performs 25,000 HPKE seals;
/// this measures a representative batch and extrapolates.
#[test]
fn w5_bundle_reader_cost_and_sealer_cpu_at_5000_members() {
    use hub_core::{
        channel_epoch_key_grant::{CompactKeyGrantAad, KeyGrantor},
        codec::{decode_canonical_body, encode_canonical_body},
        ids::{DeviceId, ManifestId, RoomChannelId, RoomId},
        key_bundle::{KeyBundle, KeyBundleChunk, KeyBundleEntry, KeyBundleIdentity},
        wire::WireVersion,
    };
    use hub_crypto::{OsEntropy, seal_compact_key_grant};

    // The design point: 5,000 reader accounts of 5 devices each. Every seal
    // is a real HPKE seal; one recipient key stands for all (the HPKE cost
    // does not depend on whose key it is), each device under its own id.
    let accounts = 5_000_u32;
    let per_account = u32::try_from(hub_core::limits::KEY_GRANT_DEVICES_PER_ACCOUNT).unwrap();
    let recipient = DeviceKeyBundle::generate(1, &mut OsEntropy).unwrap();
    let epoch_key = ChannelEpochKey::generate(&mut OsEntropy).unwrap();
    let epoch_id = ChannelKeyEpochId::from_bytes([7; 32]);
    let sealer = KeyGrantor {
        account_id: AccountId::from_bytes([8; 32]),
        device_id: DeviceId::from_bytes([9; 32]),
        device_generation: 1,
        manifest_id: ManifestId::from_bytes([10; 32]),
    };
    let id = |kind: u8, index: u32| {
        let mut bytes = [kind; 32];
        bytes[..4].copy_from_slice(&index.to_be_bytes());
        bytes
    };
    let started = std::time::Instant::now();
    let mut entries = Vec::with_capacity((accounts * per_account) as usize);
    for account in 0..accounts {
        let target_account_id = AccountId::from_bytes(id(11, account));
        let target_manifest_id = ManifestId::from_bytes(id(12, account));
        let membership = RoomOperationId::from_bytes(id(13, account));
        for device in 0..per_account {
            let aad = CompactKeyGrantAad {
                version: WireVersion::new(),
                epoch_id,
                grantor_account_id: sealer.account_id,
                grantor_device_id: sealer.device_id,
                grantor_device_generation: sealer.device_generation,
                grantor_manifest_id: sealer.manifest_id,
                target_account_id,
                target_device_id: DeviceId::from_bytes(id(14, account * per_account + device)),
                target_device_generation: 1,
                target_manifest_id,
                target_encryption_key_id: recipient.encryption_key().key_id(),
                recipient_membership_operation_id: membership,
            };
            let sealed = seal_compact_key_grant(
                recipient.encryption_key().public_key(),
                &aad,
                &epoch_key,
                None,
                &mut OsEntropy,
            )
            .unwrap();
            entries.push(KeyBundleEntry {
                target_account_id,
                recipient_membership_operation_id: membership,
                target_manifest_id,
                device: sealed,
            });
        }
    }
    let sealed_in = started.elapsed();
    let assembling = std::time::Instant::now();
    let bundle = KeyBundle::assemble(
        KeyBundleIdentity {
            room_id: RoomId::from_bytes([15; 32]),
            line_id: RoomChannelId::from_bytes([16; 32]),
            epoch_id,
            sealer,
        },
        entries,
    )
    .unwrap();
    let assembled_in = assembling.elapsed();
    assert_eq!(bundle.header.entry_count, accounts * per_account);
    let header_bytes = bundle.header_bytes.len();
    let largest_chunk = bundle.chunks.iter().map(Vec::len).max().unwrap();
    let total = header_bytes + bundle.chunks.iter().map(Vec::len).sum::<usize>();
    // One reader: the header and its own chunk on the wire, its own part on
    // disk.
    let reader = DeviceId::from_bytes(id(14, 12_345));
    let index = bundle.header.chunk_for(reader).unwrap();
    let chunk = decode_canonical_body::<KeyBundleChunk>(&bundle.chunks[index]).unwrap();
    let part =
        super::key_bundle::own_part(&bundle.header, &chunk, index, &bundle.chunks[index], reader)
            .unwrap();
    // Its stored row: the room/line/epoch key, the bundle hash, the sealer
    // (account, device, generation, manifest) and its own one-device group,
    // counted as a one-group chunk's encoding (a slight overestimate).
    let own = KeyBundleChunk {
        groups: hub_core::bounded::BoundedVec::new(vec![part.group.clone()]).unwrap(),
        ..chunk.clone()
    };
    let part_bytes = 3 * 32 + 32 + (32 + 32 + 4 + 32) + encode_canonical_body(&own).unwrap().len();
    let traffic = header_bytes + bundle.chunks[index].len();
    eprintln!(
        "W5_BUNDLE_COST accounts={accounts} devices={} chunks={} header_bytes={header_bytes} largest_chunk_bytes={largest_chunk} reader_traffic_bytes={traffic} reader_stored_part_bytes={part_bytes} bundle_total_bytes={total} seal_25k_ms={} assemble_ms={} build={}",
        bundle.header.entry_count,
        bundle.chunks.len(),
        sealed_in.as_millis(),
        assembled_in.as_millis(),
        if cfg!(debug_assertions) {
            "debug"
        } else {
            "release"
        },
    );
    assert!(
        traffic < 64 * 1_024,
        "per-reader traffic {traffic} bytes must stay in KBs"
    );
    assert!(
        part_bytes < 1_024,
        "per-reader stored part {part_bytes} bytes"
    );
    assert!(
        total < 8 * 1_024 * 1_024,
        "the whole bundle, held by its sealer only, is {total} bytes"
    );
}

/// Final red-team finding 3: the ten-minute coalescing window holds on the
/// manager's send path. Leave/rejoin churn inside one window produces no
/// rotation; the first send after the window rotates once, and churn inside
/// the next window again waits.
#[test]
fn a_manager_send_rotates_at_most_once_per_coalescing_window() {
    let owner = TestAccount::create("window-owner");
    let bob = TestAccount::create("window-bob");
    let carol = TestAccount::create("window-carol");
    let (room, channel) = room_with_members(&owner, &[&bob, &carol], 1_000);
    let window = super::denial::rotation_window_ms();
    let first = current_epoch(&owner, room, channel);
    let created = space_state(&owner, room)
        .created_at(first.operation_id)
        .expect("the first epoch has an admission time");

    owner
        .app
        .scoped_rooms()
        .kick_member(owner.device(), room, bob.account_id(), created + 100)
        .expect("kick bob inside the window");
    send(
        &owner,
        room,
        channel,
        "inside the first window",
        created + 50,
    );
    assert_eq!(
        current_epoch(&owner, room, channel).epoch_id,
        first.epoch_id,
        "a send inside the window does not rotate"
    );

    send(
        &owner,
        room,
        channel,
        "after the first window",
        created + window + 1,
    );
    let second = current_epoch(&owner, room, channel);
    assert_ne!(second.epoch_id, first.epoch_id);
    let second_created = space_state(&owner, room)
        .created_at(second.operation_id)
        .expect("the second epoch has an admission time");

    owner
        .app
        .scoped_rooms()
        .kick_member(
            owner.device(),
            room,
            carol.account_id(),
            second_created + 100,
        )
        .expect("kick carol inside the second window");
    send(
        &owner,
        room,
        channel,
        "inside the second window",
        second_created + 50,
    );
    assert_eq!(
        current_epoch(&owner, room, channel).epoch_id,
        second.epoch_id,
        "churn inside the next window still does not rotate"
    );
    send(
        &owner,
        room,
        channel,
        "after the second window",
        second_created + window + 1,
    );
    assert_ne!(
        current_epoch(&owner, room, channel).epoch_id,
        second.epoch_id,
        "the first send after the window rotates"
    );
}

/// The deep red-team round: a current reader cannot author an epoch, even
/// after a kick. Its send writes under the epoch it already has; only a
/// manager rotates, and the reader's direct attempt is refused.
#[test]
fn a_non_manager_cannot_author_a_rotation() {
    let owner = TestAccount::create("deep-nonmanager-owner");
    let bob = TestAccount::create("deep-nonmanager-bob");
    let carol = TestAccount::create("deep-nonmanager-carol");
    let (room_id, channel_id) = room_with_members(&owner, &[&bob, &carol], 1_000);
    let replaced = current_epoch(&owner, room_id, channel_id);

    owner
        .app
        .scoped_rooms()
        .kick_member(owner.device(), room_id, bob.account_id(), 2_000)
        .expect("owner kicks bob");
    import_scope(&owner, &carol, room_id, authoring::space_scope(room_id));
    let channel = authoring::channel_scope(room_id, channel_id);
    import_scope(&owner, &carol, room_id, channel);

    let sent = send(
        &carol,
        room_id,
        channel_id,
        "reader after the kick",
        700_000,
    );
    assert_eq!(
        current_epoch(&carol, room_id, channel_id),
        replaced,
        "a reader's send does not author an epoch"
    );
    assert_eq!(
        bound_epoch(&carol, room_id, channel_id, sent),
        replaced.epoch_id
    );
    let state = space_state(&carol, room_id);
    let refused = carol
        .app
        .scoped_rooms()
        .rotate_channel_epoch(carol.device(), &state, channel_id, 700_001)
        .expect_err("a reader cannot author a rotation");
    assert!(
        matches!(
            refused,
            super::ScopedRoomError::Rejected(
                hub_room::ScopedRejectReason::ChannelKeyEpochPermissionDenied
            )
        ),
        "{refused:?}"
    );

    let owner_sent = send(
        &owner,
        room_id,
        channel_id,
        "manager after the kick",
        700_010,
    );
    let rotated = rotated_epoch(&owner, room_id, channel_id, &replaced);
    assert_eq!(
        bound_epoch(&owner, room_id, channel_id, owner_sent),
        rotated.epoch_id
    );
}

/// A manager whose device cannot open the current epoch -- a peer's epoch it
/// never received the key for -- rotates to a fresh epoch it can key before
/// writing, so the line always recovers; but only once the epoch is older
/// than the coalescing window, and never for a member's `KeyWanted` (review
/// R2): a part not fetched yet is no reason to rotate.
#[test]
fn a_manager_recovers_a_channel_it_cannot_open() {
    let owner = TestAccount::create("deep-recover-owner");
    let carol = TestAccount::create("deep-recover-carol");
    let (room_id, channel_id) = room_with_members(&owner, &[&carol], 1_000);
    let owner_rooms = owner.app.scoped_rooms();
    let role = owner_rooms
        .define_role(
            owner.device(),
            room_id,
            "Managers",
            RoomPermissions::MANAGE_CHANNELS,
            Default::default(),
            1_500,
        )
        .expect("define a manager role");
    owner_rooms
        .assign_role(owner.device(), room_id, role, carol.account_id(), 1_510)
        .expect("assign the manager role");
    let space = authoring::space_scope(room_id);
    let channel = authoring::channel_scope(room_id, channel_id);
    import_scope(&owner, &carol, room_id, space);
    import_scope(&owner, &carol, room_id, channel);
    let owner_lane = writer_lane(&owner, room_id, channel_id, &owner);
    import_scope(&owner, &carol, room_id, owner_lane);

    let owner_state = space_state(&owner, room_id);
    owner_rooms
        .rotate_channel_epoch(owner.device(), &owner_state, channel_id, 700_000)
        .expect("owner rotates");
    let hidden = current_epoch(&owner, room_id, channel_id);
    import_scope(&owner, &carol, room_id, space);
    import_scope(&owner, &carol, room_id, channel);
    assert_eq!(
        current_epoch(&carol, room_id, channel_id).epoch_id,
        hidden.epoch_id,
        "carol admits the announcement"
    );
    assert!(
        carol
            .app
            .scoped_rooms()
            .resolve_channel_epoch_key(room_id, channel_id, carol.device(), hidden.epoch_id)
            .expect("resolve the hidden key")
            .is_none(),
        "carol did not receive the hidden epoch's key"
    );

    let carol_rooms = carol.app.scoped_rooms();
    carol_rooms
        .refresh_channel_epoch_under_room_lock(carol.device(), room_id, channel_id, 700_010)
        .expect("refresh inside the window");
    assert_eq!(
        current_epoch(&carol, room_id, channel_id).epoch_id,
        hidden.epoch_id,
        "no recovery rotation inside the coalescing window"
    );
    carol_rooms
        .reseal_wanted_under_room_lock(
            carol.device(),
            room_id,
            channel_id,
            owner.account_id(),
            800_000,
        )
        .expect("answer a member's KeyWanted");
    assert_eq!(
        current_epoch(&carol, room_id, channel_id).epoch_id,
        hidden.epoch_id,
        "a KeyWanted never rotates, whatever the epoch's age"
    );
    send(&carol, room_id, channel_id, "manager recovers", 800_010);
    let recovered = current_epoch(&carol, room_id, channel_id);
    assert_ne!(
        recovered.epoch_id, hidden.epoch_id,
        "the manager rotated instead of waiting for a key it cannot open"
    );
    assert!(
        carol
            .app
            .scoped_rooms()
            .resolve_channel_epoch_key(room_id, channel_id, carol.device(), recovered.epoch_id)
            .expect("resolve the recovered key")
            .is_some(),
        "the manager holds the recovered epoch's key"
    );
}

/// P-KEY-BUNDLE D2: a voluntary leave from an OPEN Space buys nothing -- the
/// leaver can rejoin through the open link -- so the next send exposes no
/// root: neither the channel's epoch nor the Space line's root rotates.
#[test]
fn a_leave_from_an_open_space_does_not_rotate_the_space_root() {
    let owner = TestAccount::create("s7-open-leave-owner");
    let bob = TestAccount::create("s7-open-leave-bob");
    let (room_id, channel_id) = room_with_members(&owner, &[&bob], 1_000);
    owner
        .app
        .scoped_rooms()
        .set_join_policy(owner.device(), room_id, RoomScopedJoinPolicy::OPEN, 1_100)
        .expect("open the Space");
    import_scope(&owner, &bob, room_id, authoring::space_scope(room_id));
    let line = space_state(&owner, room_id).space_line();
    let channel_before = current_epoch(&owner, room_id, channel_id);
    let root_before = current_epoch(&owner, room_id, line);

    bob.app
        .scoped_rooms()
        .leave_space(bob.device(), room_id, 2_000)
        .expect("bob leaves");
    import_scope(&bob, &owner, room_id, authoring::space_scope(room_id));
    send(&owner, room_id, channel_id, "after the leave", 2_100);

    assert_eq!(
        current_epoch(&owner, room_id, channel_id),
        channel_before,
        "an OPEN Space's voluntary leave rotates no channel"
    );
    assert_eq!(
        current_epoch(&owner, room_id, line),
        root_before,
        "nor the Space root"
    );
}

/// The same leave in an invite-only Space still rotates the channel and the
/// Space root on the next send.
#[test]
fn a_leave_from_an_invite_only_space_still_rotates() {
    let owner = TestAccount::create("s7-invite-leave-owner");
    let bob = TestAccount::create("s7-invite-leave-bob");
    let (room_id, channel_id) = room_with_members(&owner, &[&bob], 1_000);
    let line = space_state(&owner, room_id).space_line();
    let channel_before = current_epoch(&owner, room_id, channel_id);
    let root_before = current_epoch(&owner, room_id, line);

    bob.app
        .scoped_rooms()
        .leave_space(bob.device(), room_id, 2_000)
        .expect("bob leaves");
    import_scope(&bob, &owner, room_id, authoring::space_scope(room_id));
    send(&owner, room_id, channel_id, "after the leave", 2_100);

    assert_ne!(current_epoch(&owner, room_id, channel_id), channel_before);
    assert_ne!(current_epoch(&owner, room_id, line), root_before);
}

/// A kick is never a voluntary leave, so an OPEN Space's next send rotates
/// the channel and the Space root away from the kicked member.
#[test]
fn a_kick_from_an_open_space_still_rotates() {
    let owner = TestAccount::create("s7-open-kick-owner");
    let bob = TestAccount::create("s7-open-kick-bob");
    let (room_id, channel_id) = room_with_members(&owner, &[&bob], 1_000);
    owner
        .app
        .scoped_rooms()
        .set_join_policy(owner.device(), room_id, RoomScopedJoinPolicy::OPEN, 1_100)
        .expect("open the Space");
    import_scope(&owner, &bob, room_id, authoring::space_scope(room_id));
    let line = space_state(&owner, room_id).space_line();
    let channel_before = current_epoch(&owner, room_id, channel_id);
    let root_before = current_epoch(&owner, room_id, line);

    owner
        .app
        .scoped_rooms()
        .kick_member(owner.device(), room_id, bob.account_id(), 2_000)
        .expect("owner kicks bob");
    send(&owner, room_id, channel_id, "after the kick", 2_100);

    assert_ne!(current_epoch(&owner, room_id, channel_id), channel_before);
    assert_ne!(current_epoch(&owner, room_id, line), root_before);
}

/// A member kicked once and later readmitted still exposes the root when it
/// leaves: not every denial naming it is a voluntary leave.
#[test]
fn a_member_once_kicked_who_later_leaves_an_open_space_still_rotates() {
    let owner = TestAccount::create("s7-kick-leave-owner");
    let bob = TestAccount::create("s7-kick-leave-bob");
    let (room_id, channel_id) = room_with_members(&owner, &[&bob], 1_000);
    owner
        .app
        .scoped_rooms()
        .set_join_policy(owner.device(), room_id, RoomScopedJoinPolicy::OPEN, 1_100)
        .expect("open the Space");
    owner
        .app
        .scoped_rooms()
        .kick_member(owner.device(), room_id, bob.account_id(), 1_200)
        .expect("owner kicks bob");
    join_new_member(&owner, &bob, &[], room_id, channel_id, 1_300);
    let line = space_state(&owner, room_id).space_line();
    let channel_before = current_epoch(&owner, room_id, channel_id);
    let root_before = current_epoch(&owner, room_id, line);

    bob.app
        .scoped_rooms()
        .leave_space(bob.device(), room_id, 1_500)
        .expect("bob leaves after rejoining");
    import_scope(&bob, &owner, room_id, authoring::space_scope(room_id));
    send(&owner, room_id, channel_id, "after the leave", 1_600);

    assert_ne!(current_epoch(&owner, room_id, channel_id), channel_before);
    assert_ne!(current_epoch(&owner, room_id, line), root_before);
}

/// A message a member writes under the old epoch before it hears of a
/// rotation -- concurrently with it -- is admitted with effect after it and
/// stays readable to every remaining member, next to what was written under
/// the new epoch; once the member admits the rotation, it writes under the
/// new epoch too.
#[test]
fn message_written_under_the_old_epoch_during_a_rotation_stays_readable() {
    let owner = TestAccount::create("s32-race-owner");
    let bob = TestAccount::create("s32-race-bob");
    let carol = TestAccount::create("s32-race-carol");
    let (room_id, channel_id) = room_with_members(&owner, &[&bob, &carol], 1_000);
    let bound = |author: &TestAccount, message| bound_epoch(author, room_id, channel_id, message);
    let replaced = current_epoch(&owner, room_id, channel_id).epoch_id;

    owner
        .app
        .scoped_rooms()
        .kick_member(owner.device(), room_id, bob.account_id(), 2_000)
        .expect("owner kicks bob");
    // Written before carol hears of the kick or the owner's rotation.
    let concurrent = send(&carol, room_id, channel_id, "carol concurrent", 2_005);
    let after = send(&owner, room_id, channel_id, "owner after", 2_010);
    let rotated = current_epoch(&owner, room_id, channel_id).epoch_id;
    assert_ne!(rotated, replaced);
    assert_eq!(bound(&carol, concurrent), replaced);
    assert_eq!(bound(&owner, after), rotated);

    let carol_lane = writer_lane(&carol, room_id, channel_id, &carol);
    let report = import_scope(&carol, &owner, room_id, carol_lane);
    assert!(report.admitted.contains(&concurrent), "{report:?}");
    let owner_content = content_state(&owner, room_id, channel_id);
    assert!(owner_content.is_effective(concurrent));

    import_scope(&owner, &carol, room_id, authoring::space_scope(room_id));
    let channel = authoring::channel_scope(room_id, channel_id);
    import_scope(&owner, &carol, room_id, channel);
    let owner_lane = writer_lane(&owner, room_id, channel_id, &owner);
    import_scope(&owner, &carol, room_id, owner_lane);
    let expected = ["carol concurrent", "owner after"];
    assert_eq!(readable_texts(&owner, room_id, channel_id), expected);
    assert_eq!(readable_texts(&carol, room_id, channel_id), expected);

    let caught_up = send(&carol, room_id, channel_id, "carol caught up", 2_020);
    assert_eq!(bound(&carol, caught_up), rotated);
}

/// A rotation seals the new epoch only to the members whose authority its
/// device can resolve. One it could not -- here, after a restart dropped
/// every peer authority the owner's process had registered -- holds access
/// but no key for the current epoch and sees what is written under it as
/// waiting for a key, until a send by the owner, once it can resolve that
/// member again, seals it the key without another rotation.
#[test]
fn member_a_rotation_could_not_reach_is_sealed_the_key_on_a_later_send() {
    let owner = TestAccount::create("s32-reseal-owner");
    let bob = TestAccount::create("s32-reseal-bob");
    let carol = TestAccount::create("s32-reseal-carol");
    let (room_id, channel_id) = room_with_members(&owner, &[&bob, &carol], 1_000);
    let owner = owner.restart(1_500);

    owner
        .app
        .scoped_rooms()
        .kick_member(owner.device(), room_id, bob.account_id(), 2_000)
        .expect("owner kicks bob");
    let unreachable = send(&owner, room_id, channel_id, "unreachable", 2_010);
    let rotated = current_epoch(&owner, room_id, channel_id);
    let state = space_state(&owner, room_id);
    let owner_only = BTreeSet::from([owner.account_id()]);
    assert_eq!(
        sealed_accounts(&owner, &state, rotated.epoch_id),
        owner_only
    );
    let carol_membership = state
        .channel_lane_basis(channel_id, carol.account_id())
        .expect("carol holds channel access");
    let reseal = EpochRefresh::Reseal(vec![(carol.account_id(), carol_membership)]);
    assert_eq!(refresh(&owner, &state, channel_id), reseal);

    import_scope(&owner, &carol, room_id, authoring::space_scope(room_id));
    let channel = authoring::channel_scope(room_id, channel_id);
    import_scope(&owner, &carol, room_id, channel);
    let owner_lane = writer_lane(&owner, room_id, channel_id, &owner);
    import_scope(&owner, &carol, room_id, owner_lane);
    let shown = channel_messages(&carol, room_id, channel_id);
    assert_eq!(shown.len(), 1, "{shown:?}");
    assert_eq!(shown[0].create_operation_id, unreachable);
    assert_eq!(shown[0].content, ScopedMessageContent::KeyPending);
    let after_key_pending = carol
        .app
        .scoped_rooms()
        .messages(
            carol.device(),
            room_id,
            channel_id,
            ScopedMessagePageRequest {
                before: None,
                limit: 10,
            },
        )
        .expect("read the key-pending page")
        .after_cursor
        .expect("a newest page starts an after-read");

    owner.app.scoped_rooms().register_account_authority(
        carol
            .app
            .scoped_rooms()
            .local_account_authority(room_id)
            .expect("carol's local authority"),
    );
    let resealed = send(&owner, room_id, channel_id, "resealed", 2_020);
    let state = space_state(&owner, room_id);
    assert_eq!(state.channel_key_epoch(channel_id), Some(&rotated));
    let remaining = BTreeSet::from([owner.account_id(), carol.account_id()]);
    assert_eq!(sealed_accounts(&owner, &state, rotated.epoch_id), remaining);
    assert_eq!(refresh(&owner, &state, channel_id), EpochRefresh::Fresh);
    let resealed_epoch = bound_epoch(&owner, room_id, channel_id, resealed);
    assert_eq!(resealed_epoch, rotated.epoch_id);

    import_scope(&owner, &carol, room_id, channel);
    import_scope(&owner, &carol, room_id, owner_lane);
    let expected = ["unreachable", "resealed"];
    assert_eq!(readable_texts(&carol, room_id, channel_id), expected);
    assert!(
        carol
            .app
            .scoped_rooms()
            .messages_after(carol.device(), room_id, channel_id, after_key_pending, 10)
            .expect("read after the key arrival")
            .is_none(),
        "the arriving key changes a message below the cursor and asks for the newest page"
    );
}

/// A `manage_channels` holder whose governance holds no verifiable ORIGINAL
/// of the channel's epochs -- as one a checkpoint or stubs gave it -- still
/// sends while bundle rotations are off, and the key refresh its send runs
/// reads the store as often as the channel's epochs say, however many
/// members read the channel.
#[test]
fn an_unverifiable_epoch_original_sends_with_member_independent_refresh_reads() {
    fn send_reads(members: usize) -> usize {
        let owner = TestAccount::create(&format!("kb-off-owner-{members}"));
        let others: Vec<_> = (0..members)
            .map(|index| TestAccount::create(&format!("kb-off-{members}-{index}")))
            .collect();
        let refs: Vec<_> = others.iter().collect();
        let (room_id, channel_id) = room_with_members(&owner, &refs, 1_000);
        // A second epoch makes the send's history reseal read every epoch.
        owner
            .app
            .scoped_rooms()
            .rotate_channel_epoch(
                owner.device(),
                &space_state(&owner, room_id),
                channel_id,
                5_000,
            )
            .expect("rotate the channel");
        super::key_bundle::hide_originals_for_test(true);
        let before = super::epoch_rotation::key_refresh_reads();
        let sent = send(&owner, room_id, channel_id, "no ORIGINAL here", 5_010);
        let reads = super::epoch_rotation::key_refresh_reads() - before;
        super::key_bundle::hide_originals_for_test(false);
        assert_eq!(
            bound_epoch(&owner, room_id, channel_id, sent),
            current_epoch(&owner, room_id, channel_id).epoch_id,
            "the send wrote under the current epoch"
        );
        reads
    }
    let few = send_reads(1);
    assert!(few > 0, "the send refreshed the channel's keys");
    assert_eq!(
        send_reads(6),
        few,
        "a send's key refresh reads per epoch, never per member"
    );
}

/// Cost round: a public channel's Space root also travels as one bundle at
/// 65 devices, not as inline seals.
#[test]
fn a_65_device_public_root_is_one_bundle_carrier() {
    use hub_core::room_scoped_control::{
        DecodedRoomScopedControlAction, decode_room_scoped_control_action,
    };
    let owner = TestAccount::create("kb4-root65-owner");
    let members: Vec<_> = (0..64)
        .map(|index| TestAccount::create(&format!("kb4-root65-{index}")))
        .collect();
    let refs: Vec<_> = members.iter().collect();
    let (room, channel) = room_with_members(&owner, &refs, 1_000);
    let rooms = owner.app.scoped_rooms();
    let authority = rooms.local_account_authority(room).unwrap();
    let state = governance::state(&owner.app, room).unwrap();
    let prepared = rooms
        .author_channel_epoch_with_bundles(
            owner.device(),
            &authority,
            &state,
            channel,
            &[],
            10_000,
            true,
        )
        .unwrap();
    assert_eq!(
        prepared.operations.len(),
        2,
        "the root carrier and its bound channel announcement, no seals"
    );
    let root = prepared
        .operations
        .iter()
        .find_map(|operation| {
            decode_room_scoped_control_action(operation)
                .ok()
                .and_then(|action| match action {
                    DecodedRoomScopedControlAction::ChannelKeyEpoch(action)
                        if action.ext.audience_root.is_some() =>
                    {
                        action.ext.key_bundle
                    }
                    _ => None,
                })
        })
        .expect("the root carrier names a bundle");
    assert_ne!(root.hash, [0; 32]);
}

/// An owner and 65 members (66 devices) whose Space root the owner rotated
/// at 10,000 ms into a bundle: the Space, its first channel and that root.
fn bundle_root_space(
    prefix: &str,
) -> (
    TestAccount,
    Vec<TestAccount>,
    RoomId,
    RoomChannelId,
    ScopedChannelKeyEpoch,
) {
    let owner = TestAccount::create(&format!("{prefix}-owner"));
    let members: Vec<_> = (0..65)
        .map(|index| TestAccount::create(&format!("{prefix}-{index}")))
        .collect();
    let refs: Vec<_> = members.iter().collect();
    let (room, general) = room_with_members(&owner, &refs, 1_000);
    let line = space_state(&owner, room).space_line();
    owner
        .app
        .scoped_rooms()
        .rotate_channel_epoch(owner.device(), &space_state(&owner, room), general, 10_000)
        .expect("rotate to a bundle root");
    let state = space_state(&owner, room);
    let root = current_epoch(&owner, room, line);
    assert_eq!(
        super::key_bundle::epoch_sealing(&owner.app, &state, &root).unwrap(),
        super::key_bundle::EpochSealing::Bundle,
        "66 devices publish the Space root as a bundle"
    );
    (owner, members, room, general, root)
}

/// A public channel bound to a Space root published as a bundle: the
/// manager's next key refresh finds every reader holding the root through
/// the bundle and seals nothing inline.
#[test]
fn a_refresh_after_a_bundle_root_rotation_seals_nothing_inline() {
    let (owner, _members, room, general, root) = bundle_root_space("kb-root-refresh");
    let state = space_state(&owner, room);
    let before = holders(&owner, &state, root.epoch_id).len();
    super::key_bundle_sources::drain_for_test(&owner.app, room).unwrap();
    owner
        .app
        .scoped_rooms()
        .refresh_channel_epoch_under_room_lock(owner.device(), room, general, 10_100)
        .expect("refresh the channel's keys");
    let state = space_state(&owner, room);
    let after = holders(&owner, &state, root.epoch_id).len();
    assert_eq!(
        after,
        before,
        "the refresh resealed the bundle root inline to {} devices",
        after - before
    );
}

/// A Space root published as a bundle follows the inline root's rules once
/// the refresh reads the bundle: in an OPEN Space a voluntary leave rotates
/// nothing (P-KEY-BUNDLE D2), while a kick past the coalescing window
/// rotates the root in its own batch.
#[test]
fn a_bundle_root_ignores_an_open_space_leave_and_rotates_on_a_kick() {
    let owner = TestAccount::create("kb-root-open-owner");
    let members: Vec<_> = (0..65)
        .map(|index| TestAccount::create(&format!("kb-root-open-{index}")))
        .collect();
    let refs: Vec<_> = members.iter().collect();
    let (room, general) = room_with_members(&owner, &refs, 1_000);
    owner
        .app
        .scoped_rooms()
        .set_join_policy(owner.device(), room, RoomScopedJoinPolicy::OPEN, 9_000)
        .expect("open the Space");
    owner
        .app
        .scoped_rooms()
        .rotate_channel_epoch(owner.device(), &space_state(&owner, room), general, 10_000)
        .expect("rotate to a bundle root");
    let line = space_state(&owner, room).space_line();
    let root = current_epoch(&owner, room, line);
    assert_eq!(
        super::key_bundle::epoch_sealing(&owner.app, &space_state(&owner, room), &root).unwrap(),
        super::key_bundle::EpochSealing::Bundle
    );
    super::key_bundle_sources::drain_for_test(&owner.app, room).unwrap();
    let leaver = &members[0];
    import_scope(&owner, leaver, room, authoring::space_scope(room));
    leaver
        .app
        .scoped_rooms()
        .leave_space(leaver.device(), room, 2_000_000)
        .expect("a member leaves");
    import_scope(leaver, &owner, room, authoring::space_scope(room));
    // The sweep's source worker catches up with the membership change.
    super::key_bundle_sources::drain_for_test(&owner.app, room).unwrap();
    send(&owner, room, general, "after the leave", 2_000_100);
    assert_eq!(
        current_epoch(&owner, room, line).epoch_id,
        root.epoch_id,
        "an OPEN Space's voluntary leave rotates no bundle root"
    );
    owner
        .app
        .scoped_rooms()
        .kick_member(owner.device(), room, members[1].account_id(), 3_000_000)
        .expect("owner kicks a member");
    assert_ne!(
        current_epoch(&owner, room, line).epoch_id,
        root.epoch_id,
        "a kick past the window rotates the bundle root"
    );
}

/// A manager's send right after a member joins a Space whose root is a
/// bundle resolves at once: the one new member's bundle source is captured
/// on the send path, without waiting for the sweep's next source pass.
#[test]
fn a_manager_send_right_after_a_join_to_a_bundle_root_space_resolves() {
    let (owner, members, room, general, _root) = bundle_root_space("kb-join-send");
    super::key_bundle_sources::drain_for_test(&owner.app, room).unwrap();
    send(&owner, room, general, "before the join", 10_100);
    let late = TestAccount::create("kb-join-send-late");
    // The Space scope the late member imports holds every earlier join.
    for member in &members {
        late.app.scoped_rooms().register_account_authority(
            member
                .app
                .scoped_rooms()
                .local_account_authority(room)
                .expect("member authority"),
        );
    }
    owner.app.scoped_rooms().register_account_authority(
        late.app
            .scoped_rooms()
            .local_account_authority(room)
            .expect("late authority"),
    );
    late.app.scoped_rooms().register_account_authority(
        owner
            .app
            .scoped_rooms()
            .local_account_authority(room)
            .expect("owner authority"),
    );
    let ticket = owner
        .app
        .scoped_rooms()
        .invite(owner.device(), room, late.account_id(), 20_000)
        .expect("invite the late member");
    import_scope(&owner, &late, room, authoring::space_scope(room));
    let request = late
        .app
        .scoped_rooms()
        .request_join(late.device(), &ticket, 20_010)
        .expect("build join request");
    let acceptance = late
        .app
        .scoped_rooms()
        .accept_join(late.device(), &ticket, request, 20_020)
        .expect("accept the invite");
    let report = owner
        .app
        .scoped_rooms()
        .import_operations(room, vec![acceptance.clone()], Vec::new())
        .expect("owner imports the acceptance");
    assert!(report.admitted.contains(&acceptance.unsigned.operation_id));
    // No source pass runs between the join and the send.
    send(&owner, room, general, "right after the join", 20_100);
}

/// A Space root published as a bundle (more than 64 devices) is exposed by a
/// kick inside the coalescing window just as an inline one is: a public
/// channel opened before the lazy rotation must get a new root, never the
/// root the kicked member was sealed.
#[test]
fn a_channel_opened_after_a_lazy_kick_never_reuses_an_exposed_bundle_root() {
    let (owner, members, room, _general, root) = bundle_root_space("kb-exposed-root");
    let line = space_state(&owner, room).space_line();
    let exposed_root = root.audience.unwrap().root_id;
    owner
        .app
        .scoped_rooms()
        .kick_member(owner.device(), room, members[0].account_id(), 10_010)
        .expect("owner kicks a member");
    assert_eq!(
        current_epoch(&owner, room, line).epoch_id,
        root.epoch_id,
        "the kick inside the window stays lazy"
    );
    let opened = owner
        .app
        .scoped_rooms()
        .create_channel(owner.device(), room, "opened-after", 10_020)
        .expect("open a public channel");
    let binding = current_epoch(&owner, room, opened)
        .audience
        .expect("a public channel binds the Space root");
    assert_ne!(
        binding.root_id, exposed_root,
        "the new channel must not be keyed from the root the kicked member holds"
    );
}

/// KB4's real sealer at 65 current reader devices, plus the actual
/// custodian server/reader handlers. No network poll or synthetic grants.
#[test]
fn a_65_reader_rotation_is_a_bundle_own_fetch_survives_custody_and_pending_original_fails_closed() {
    use hub_core::{
        codec::decode_canonical_body,
        key_bundle::{KeyBundle, KeyBundleHeader},
        room_scoped_session::RoomScopedFrameKind,
    };
    use std::collections::BTreeMap;
    let owner = TestAccount::create("kb4-real-65-owner");
    let members: Vec<_> = (0..64)
        .map(|index| TestAccount::create(&format!("kb4-real-65-{index}")))
        .collect();
    let refs: Vec<_> = members.iter().collect();
    let (room, _public) = room_with_members(&owner, &refs, 1000);
    let before = space_state(&owner, room);
    let access: Vec<_> = members
        .iter()
        .map(|member| {
            (
                RoomChannelAccessGrantee::Member {
                    account_id: member.account_id(),
                    membership_operation_id: before
                        .membership(member.account_id())
                        .expect("a current member"),
                },
                RoomChannelAccessMode::READ_WRITE,
            )
        })
        .collect();
    let channel = owner
        .app
        .scoped_rooms()
        .create_channel_with_access(owner.device(), room, "private-65", &access, 1_100)
        .expect("create a private channel for the 64 readers");
    let rooms = owner.app.scoped_rooms();
    let authority = rooms.local_account_authority(room).unwrap();
    let state = governance::state(&owner.app, room).unwrap();
    let prepared = rooms
        .author_channel_epoch_with_bundles(
            owner.device(),
            &authority,
            &state,
            channel,
            &[],
            10000,
            true,
        )
        .unwrap();
    assert_eq!(
        prepared.operations.len(),
        1,
        "65 devices must not produce inline seal operations"
    );
    let operation = prepared.operations[0].clone();
    let DecodedRoomScopedControlAction::ChannelKeyEpoch(action) =
        decode_room_scoped_control_action(&operation).unwrap()
    else {
        panic!("announcement");
    };
    let commitment = action.ext.key_bundle.unwrap();
    let epoch = prepared.epoch_id;
    owner
        .app
        .scoped_room_runtime
        .cache_channel_epoch_key(epoch, prepared.epoch_key);
    assert!(
        rooms
            .resolve_channel_epoch_key(room, channel, owner.device(), epoch)
            .unwrap()
            .is_some(),
        "the sealer may use the key it just authored and cached"
    );
    let mut authorities = BTreeMap::new();
    authorities.insert((room, owner.account_id()), authority);
    rooms
        .commit_operations(
            room,
            prepared.operations,
            Vec::new(),
            &authorities,
            Vec::new(),
        )
        .unwrap();
    let state = governance::state(&owner.app, room).unwrap();
    assert!(
        matches!(
            super::epoch_rotation::epoch_refresh_with_bundles(&owner.app, &state, channel),
            Err(super::ScopedRoomError::Pending { .. })
        ),
        "actual startup capture is required before a bundle negative"
    );
    super::key_bundle_sources::drain_for_test(&owner.app, room).unwrap();
    assert_eq!(
        super::epoch_rotation::epoch_refresh_with_bundles(&owner.app, &state, channel).unwrap(),
        EpochRefresh::Fresh
    );
    let header_bytes = owner
        .app
        .store()
        .room_scoped_key_bundle_part(&commitment.hash, 0)
        .unwrap()
        .unwrap();
    let header = decode_canonical_body::<KeyBundleHeader>(&header_bytes).unwrap();
    assert_eq!(header.entry_count, 65);
    let chunks = (1..=header.chunks.len())
        .map(|index| {
            owner
                .app
                .store()
                .room_scoped_key_bundle_part(&commitment.hash, u16::try_from(index).unwrap())
                .unwrap()
                .unwrap()
        })
        .collect();
    let bundle = KeyBundle {
        header: header.clone(),
        header_bytes: header_bytes.clone(),
        chunks,
    };
    let reader = &members[0];
    let custodian = &members[1];
    import_scope(
        &owner,
        reader,
        room,
        authoring::channel_scope(room, channel),
    );
    import_scope(
        &owner,
        custodian,
        room,
        authoring::channel_scope(room, channel),
    );
    assert!(
        reader
            .app
            .scoped_rooms()
            .resolve_channel_epoch_key(room, channel, reader.device(), epoch)
            .unwrap()
            .is_none(),
        "a bundle Root with no verified own part has no inline key fallback"
    );
    custodian
        .app
        .store()
        .put_room_scoped_key_bundle(
            room,
            channel,
            &bundle,
            10000,
            hub_store::HeldBundleBudget {
                line_devices: 1_000,
                space_devices: 1_000,
            },
        )
        .unwrap();
    let (request_queue, mut requested) = super::sync::WriterQueue::new_for_test();
    let (serve_queue, mut served) = super::sync::WriterQueue::new_for_test();
    let mut probe = super::sync::BundleReadProbe::new();
    probe.request(&reader.app, room, &request_queue).unwrap();
    let wanted = match requested.try_recv().unwrap().frame.kind {
        RoomScopedFrameKind::KeyBundleFetch { hash, parts } => {
            assert_eq!(hash, commitment.hash);
            parts
        }
        other => panic!("header fetch, got {other:?}"),
    };
    assert_eq!(wanted.as_slice(), &[0]);
    // All replies are served by the actual custodian, with no call to the
    // sealer after its bundle was copied into custody.
    super::sync::serve_bundle_parts_for_test(
        &custodian.app,
        room,
        reader.account_id(),
        &serve_queue,
        commitment.hash,
        wanted.as_slice(),
    )
    .unwrap();
    let RoomScopedFrameKind::KeyBundlePart { hash, index, bytes } =
        served.try_recv().unwrap().frame.kind
    else {
        panic!("header reply");
    };
    let mut wrong = bytes.as_slice().to_vec();
    wrong[0] ^= 1;
    probe
        .receive(
            &reader.app,
            room,
            reader.device(),
            &request_queue,
            hash,
            index,
            &wrong,
        )
        .unwrap();
    assert!(
        requested.try_recv().is_err(),
        "bad header must not authorize any chunk request"
    );
    let due = probe
        .next_due()
        .expect("missing header must retain a retry deadline");
    probe
        .retry_due(
            &reader.app,
            room,
            reader.device(),
            &request_queue,
            due - std::time::Duration::from_millis(1),
        )
        .unwrap();
    assert!(
        requested.try_recv().is_err(),
        "retry must honor its deadline"
    );
    probe
        .retry_due(&reader.app, room, reader.device(), &request_queue, due)
        .unwrap();
    let RoomScopedFrameKind::KeyBundleFetch {
        hash: retried,
        parts,
    } = requested.try_recv().unwrap().frame.kind
    else {
        panic!("lost header retry");
    };
    assert_eq!(retried, hash);
    assert_eq!(parts.as_slice(), &[0]);
    probe
        .receive(
            &reader.app,
            room,
            reader.device(),
            &request_queue,
            hash,
            index,
            bytes.as_slice(),
        )
        .unwrap();
    let wanted = match requested.try_recv().unwrap().frame.kind {
        RoomScopedFrameKind::KeyBundleFetch { parts, .. } => parts,
        other => panic!("own chunk fetch, got {other:?}"),
    };
    assert_eq!(
        wanted.as_slice(),
        &[u16::try_from(header.chunk_for(reader.device().device_id()).unwrap() + 1).unwrap()]
    );
    let due = probe.next_due().unwrap();
    probe
        .receive(
            &reader.app,
            room,
            reader.device(),
            &request_queue,
            hash,
            0,
            &header_bytes,
        )
        .unwrap();
    assert_eq!(
        probe.next_due(),
        Some(due),
        "duplicate header must not extend an unavailable chunk's deadline"
    );
    assert!(requested.try_recv().is_err());
    probe
        .retry_due(&reader.app, room, reader.device(), &request_queue, due)
        .unwrap();
    let RoomScopedFrameKind::KeyBundleFetch {
        hash: retried,
        parts,
    } = requested.try_recv().unwrap().frame.kind
    else {
        panic!("lost own chunk retry");
    };
    assert_eq!(retried, hash);
    assert_eq!(parts.as_slice(), wanted.as_slice());
    super::sync::serve_bundle_parts_for_test(
        &custodian.app,
        room,
        reader.account_id(),
        &serve_queue,
        hash,
        wanted.as_slice(),
    )
    .unwrap();
    let RoomScopedFrameKind::KeyBundlePart { hash, index, bytes } =
        served.try_recv().unwrap().frame.kind
    else {
        panic!("chunk reply");
    };
    probe
        .receive(
            &reader.app,
            room,
            reader.device(),
            &request_queue,
            hash,
            index,
            bytes.as_slice(),
        )
        .unwrap();
    assert!(
        probe.next_due().is_none(),
        "verified completion cancels its deadline"
    );
    let saved = reader
        .app
        .store()
        .room_scoped_key_part(room, channel, epoch)
        .unwrap()
        .unwrap();
    assert_eq!(
        saved.group.devices.len(),
        1,
        "another reader's grant must not be stored locally"
    );
    assert_eq!(saved.group.target_account_id, reader.account_id());
    assert!(
        reader
            .app
            .scoped_rooms()
            .resolve_channel_epoch_key(room, channel, reader.device(), epoch)
            .unwrap()
            .is_some()
    );
    // A checkpoint/stub-delivered epoch has no ORIGINAL here, but the reader
    // still opens its own sealed part by the committed bundle hash.
    super::key_bundle::hide_originals_for_test(true);
    let checkpoint_state = governance::state(&reader.app, room).unwrap();
    let checkpoint_epoch = checkpoint_state
        .channel_key_epoch_by_id(channel, epoch)
        .unwrap();
    assert!(
        super::key_bundle::open_saved_part(
            &reader.app,
            reader.device(),
            &checkpoint_state,
            checkpoint_epoch,
        )
        .unwrap()
        .is_some(),
        "the reader opens its own part after a checkpoint"
    );
    // A reader with no part yet and no ORIGINAL asks any holder for the
    // bundle by the commitment its checkpoint state carries.
    let late = &members[2];
    import_scope(&owner, late, room, authoring::channel_scope(room, channel));
    let (late_queue, mut late_requested) = super::sync::WriterQueue::new_for_test();
    let mut late_probe = super::sync::BundleReadProbe::new();
    late_probe.request(&late.app, room, &late_queue).unwrap();
    let fetched = match late_requested.try_recv().unwrap().frame.kind {
        RoomScopedFrameKind::KeyBundleFetch { hash, .. } => hash,
        other => panic!("checkpoint reader asks for the bundle header, got {other:?}"),
    };
    assert_eq!(fetched, commitment.hash);
    // ... and completes: the holder serves the header and the late reader's
    // own chunk, and the late reader keeps its part and opens the key, all
    // with no ORIGINAL. Before the cost round the receipt stopped at the
    // ORIGINAL-only custody note and the part was never kept.
    let (late_serve, mut late_served) = super::sync::WriterQueue::new_for_test();
    super::sync::serve_bundle_parts_for_test(
        &custodian.app,
        room,
        late.account_id(),
        &late_serve,
        commitment.hash,
        &[0],
    )
    .unwrap();
    let RoomScopedFrameKind::KeyBundlePart { hash, index, bytes } =
        late_served.try_recv().unwrap().frame.kind
    else {
        panic!("header reply to the late reader");
    };
    late_probe
        .receive(
            &late.app,
            room,
            late.device(),
            &late_queue,
            hash,
            index,
            bytes.as_slice(),
        )
        .unwrap();
    let late_chunk = match late_requested.try_recv().unwrap().frame.kind {
        RoomScopedFrameKind::KeyBundleFetch { parts, .. } => parts,
        other => panic!("late reader's own chunk fetch, got {other:?}"),
    };
    super::sync::serve_bundle_parts_for_test(
        &custodian.app,
        room,
        late.account_id(),
        &late_serve,
        commitment.hash,
        late_chunk.as_slice(),
    )
    .unwrap();
    let RoomScopedFrameKind::KeyBundlePart { hash, index, bytes } =
        late_served.try_recv().unwrap().frame.kind
    else {
        panic!("chunk reply to the late reader");
    };
    late_probe
        .receive(
            &late.app,
            room,
            late.device(),
            &late_queue,
            hash,
            index,
            bytes.as_slice(),
        )
        .unwrap();
    let late_part = late
        .app
        .store()
        .room_scoped_key_part(room, channel, epoch)
        .unwrap()
        .expect("the late reader keeps its own part with no ORIGINAL");
    assert_eq!(late_part.group.target_account_id, late.account_id());
    let late_state = governance::state(&late.app, room).unwrap();
    assert!(
        super::key_bundle::open_saved_part(
            &late.app,
            late.device(),
            &late_state,
            late_state.channel_key_epoch_by_id(channel, epoch).unwrap(),
        )
        .unwrap()
        .is_some(),
        "the late reader opens its key from a holder with no ORIGINAL"
    );
    super::key_bundle::hide_originals_for_test(false);
    // A reader whose session peer never serves the bundle dials the sealer
    // once its retries run out, rather than waiting for session rotation to
    // meet it.
    let stranded = &members[3];
    import_scope(
        &owner,
        stranded,
        room,
        authoring::channel_scope(room, channel),
    );
    let (stranded_queue, _stranded_requested) = super::sync::WriterQueue::new_for_test();
    let mut stranded_probe = super::sync::BundleReadProbe::new();
    stranded_probe
        .request(&stranded.app, room, &stranded_queue)
        .unwrap();
    let introductions = stranded.app.scoped_room_runtime.introductions();
    for _ in 0..8 {
        if introductions.requested_count(room, owner.account_id()) > 0 {
            break;
        }
        let due = stranded_probe.next_due().expect("a pending bundle request");
        stranded_probe
            .retry_due(&stranded.app, room, stranded.device(), &stranded_queue, due)
            .unwrap();
    }
    assert!(
        introductions.requested_count(room, owner.account_id()) > 0,
        "an unserved bundle request dials the epoch's sealer"
    );
    assert!(
        super::key_bundle::open_part(
            &reader.app,
            custodian.device(),
            &governance::state(&reader.app, room).unwrap(),
            state.channel_key_epoch_by_id(channel, epoch).unwrap(),
            &saved
        )
        .unwrap()
        .is_none(),
        "foreign device cannot open this own part"
    );
    // The account query used by role deltas equals KB2's full oracle but
    // visits only this account's access sources, with a memoized frontier.
    let standing = governance::bundle_epoch_standing(&reader.app, room, epoch)
        .unwrap()
        .unwrap();
    assert_eq!(
        governance::bundle_reader_owed(&reader.app, room, epoch, reader.account_id()).unwrap(),
        Some(standing.owed.contains(&reader.account_id()))
    );
    // Actual 33 additional current roots exercise the pending cap and its
    // continuation: a successful own-part admission immediately starts #33.
    let mut extra_channels = Vec::new();
    for ordinal in 0..33u64 {
        let extra = rooms
            .create_channel_with_access(
                owner.device(),
                room,
                &format!("bundle-refill-{ordinal}"),
                &access,
                11000 + ordinal * 20,
            )
            .unwrap();
        let current = governance::state(&owner.app, room).unwrap();
        let auth = rooms.local_account_authority(room).unwrap();
        let authored = rooms
            .author_channel_epoch_with_bundles(
                owner.device(),
                &auth,
                &current,
                extra,
                &[],
                11001 + ordinal * 20,
                true,
            )
            .unwrap();
        assert_eq!(
            authored.operations.len(),
            1,
            "actual 65-device Root must be bundled"
        );
        let mut authorities = BTreeMap::new();
        authorities.insert((room, owner.account_id()), auth);
        rooms
            .commit_operations(
                room,
                authored.operations,
                Vec::new(),
                &authorities,
                Vec::new(),
            )
            .unwrap();
        extra_channels.push(extra);
    }
    import_scope(&owner, reader, room, authoring::space_scope(room));
    for extra in extra_channels {
        import_scope(&owner, reader, room, authoring::channel_scope(room, extra));
    }
    let (burst_queue, mut burst_requests) = super::sync::WriterQueue::new_for_test();
    let mut burst_probe = super::sync::BundleReadProbe::new();
    burst_probe
        .request(&reader.app, room, &burst_queue)
        .unwrap();
    let mut first_round = BTreeSet::new();
    while let Ok(request) = burst_requests.try_recv() {
        let RoomScopedFrameKind::KeyBundleFetch { hash, parts } = request.frame.kind else {
            panic!("bounded Root request");
        };
        assert_eq!(parts.as_slice(), &[0]);
        assert!(first_round.insert(hash));
    }
    assert_eq!(
        first_round.len(),
        32,
        "only32 current requests may enter the session"
    );
    // The Space's custody budget keeps the newest bundles, not all 33; pick
    // one the sealer still holds.
    let completed = *first_round
        .iter()
        .find(|hash| {
            owner
                .app
                .store()
                .room_scoped_key_bundle_part(hash, 0)
                .unwrap()
                .is_some()
        })
        .expect("the sealer still holds a requested bundle");
    let bytes = owner
        .app
        .store()
        .room_scoped_key_bundle_part(&completed, 0)
        .unwrap()
        .unwrap();
    burst_probe
        .receive(
            &reader.app,
            room,
            reader.device(),
            &burst_queue,
            completed,
            0,
            &bytes,
        )
        .unwrap();
    let RoomScopedFrameKind::KeyBundleFetch { hash, parts } =
        burst_requests.try_recv().unwrap().frame.kind
    else {
        panic!("own chunk");
    };
    assert_eq!(hash, completed);
    assert_eq!(parts.as_slice().len(), 1);
    assert_ne!(parts.as_slice()[0], 0);
    let part = parts.as_slice()[0];
    let bytes = owner
        .app
        .store()
        .room_scoped_key_bundle_part(&completed, part)
        .unwrap()
        .unwrap();
    burst_probe
        .receive(
            &reader.app,
            room,
            reader.device(),
            &burst_queue,
            completed,
            part,
            &bytes,
        )
        .unwrap();
    let RoomScopedFrameKind::KeyBundleFetch { hash, parts } =
        burst_requests.try_recv().unwrap().frame.kind
    else {
        panic!("released slot refill");
    };
    assert!(
        !first_round.contains(&hash),
        "the previously capped33rd Root must receive the released slot"
    );
    assert_eq!(parts.as_slice(), &[0]);
    assert!(burst_requests.try_recv().is_err());
    let last_root = hash;
    // Use the real charged writer queue, filled with a genuine custodian
    // part. Refused initial requests must not consume a slot or skip the
    // candidate; draining the writer resumes exactly the remaining roots.
    let (full_queue, mut full_frames) = super::sync::WriterQueue::new_for_test();
    let payload = owner
        .app
        .store()
        .room_scoped_key_bundle_part(&completed, 1)
        .unwrap()
        .unwrap();
    let frame = hub_core::room_scoped_session::RoomScopedFrame {
        version: hub_core::wire::WireVersion::new(),
        kind: RoomScopedFrameKind::KeyBundlePart {
            hash: completed,
            index: 1,
            bytes: hub_core::room_scoped_session::RoomScopedKeyBundlePartBytes::new(payload)
                .unwrap(),
        },
    };
    let mut charged = 0;
    while full_queue.enqueue_bulk(frame.clone()).unwrap() {
        charged += 1;
    }
    let small = hub_core::room_scoped_session::RoomScopedFrame {
        version: hub_core::wire::WireVersion::new(),
        kind: RoomScopedFrameKind::KeyBundleFetch {
            hash: completed,
            parts: hub_core::room_scoped_session::RoomScopedKeyBundleParts::new(vec![0]).unwrap(),
        },
    };
    while full_queue.enqueue_bulk(small.clone()).unwrap() {
        charged += 1;
    }
    assert!(charged > 0);
    let mut full_probe = super::sync::BundleReadProbe::new();
    full_probe.request(&reader.app, room, &full_queue).unwrap();
    assert_eq!(
        full_probe.pending_count(),
        0,
        "refused requests cannot consume pending slots"
    );
    let due = full_probe
        .next_due()
        .expect("backpressure keeps a bounded continuation deadline");
    let mut written = 0;
    while let Ok(queued) = full_frames.try_recv() {
        assert!(matches!(
            full_queue.written_for_test(queued).kind,
            RoomScopedFrameKind::KeyBundlePart { .. } | RoomScopedFrameKind::KeyBundleFetch { .. }
        ));
        written += 1;
    }
    assert_eq!(written, charged);
    full_probe
        .retry_due(&reader.app, room, reader.device(), &full_queue, due)
        .unwrap();
    let mut resumed = BTreeSet::new();
    while let Ok(queued) = full_frames.try_recv() {
        let RoomScopedFrameKind::KeyBundleFetch { hash, parts } =
            full_queue.written_for_test(queued).kind
        else {
            panic!("writer drain must resume genuine Root header requests");
        };
        assert_eq!(parts.as_slice(), &[0]);
        assert!(resumed.insert(hash));
    }
    let mut expected = first_round.clone();
    expected.remove(&completed);
    expected.insert(last_root);
    assert_eq!(
        resumed, expected,
        "writer refusal must skip no Root and invent no request"
    );
    assert_eq!(full_probe.pending_count(), 32);
    let denied = &members[63];
    import_scope(
        &owner,
        denied,
        room,
        authoring::channel_scope(room, channel),
    );
    let (denied_queue, mut denied_requests) = super::sync::WriterQueue::new_for_test();
    let mut denied_probe = super::sync::BundleReadProbe::new();
    denied_probe
        .request(&denied.app, room, &denied_queue)
        .unwrap();
    assert!(matches!(denied_requests.try_recv().unwrap().frame.kind,
        RoomScopedFrameKind::KeyBundleFetch { hash,.. } if hash==commitment.hash));
    let denied_due = denied_probe.next_due().unwrap();
    let lost = members[63].account_id();
    rooms
        .kick_member(owner.device(), room, lost, 15000)
        .unwrap();
    import_scope(&owner, denied, room, authoring::space_scope(room));
    assert!(
        governance::state(&denied.app, room)
            .unwrap()
            .membership(lost)
            .is_none()
    );
    denied_probe
        .retry_due(
            &denied.app,
            room,
            denied.device(),
            &denied_queue,
            denied_due,
        )
        .unwrap();
    assert!(
        denied_requests.try_recv().is_err(),
        "fresh denial must prevent the pending header retry"
    );
    assert!(
        denied_probe.next_due().is_none(),
        "denied request releases its timer and slot"
    );
    send(&owner, room, channel, "after loss", 15_010);
    let after_loss = governance::state(&owner.app, room).unwrap();
    let rotated = after_loss.channel_key_epoch(channel).unwrap();
    assert_ne!(
        rotated.epoch_id, epoch,
        "a bundle holder loss rekeys on the next send"
    );
    assert!(
        !index::counted_key_holders(owner.app.store(), &after_loss, rotated.epoch_id)
            .unwrap()
            .iter()
            .any(|(account, _, _)| *account == lost),
        "lost reader receives no replacement key"
    );
    let inline = rooms
        .author_channel_epoch_with_bundles(
            owner.device(),
            &rooms.local_account_authority(room).unwrap(),
            &after_loss,
            channel,
            &[],
            16000,
            true,
        )
        .unwrap();
    assert!(
        inline.operations.len() > 1,
        "64 actual reader devices must stay inline"
    );
    let DecodedRoomScopedControlAction::ChannelKeyEpoch(inline_action) =
        decode_room_scoped_control_action(&inline.operations[0]).unwrap()
    else {
        panic!("64 reader announcement");
    };
    assert!(inline_action.ext.key_bundle.is_none());
    let reader = members.into_iter().next().unwrap().restart(20000);
    assert!(
        reader
            .app
            .scoped_rooms()
            .resolve_channel_epoch_key(room, channel, reader.device(), epoch)
            .unwrap()
            .is_some(),
        "restart opens only verified saved ciphertext, not the old plaintext cache"
    );
}

/// TH-37: the parts of a key bundle this device holds go to a current member
/// of the bundle's Space alone, judged as for an authority request; a
/// non-member's fetch is served nothing, though every part is ciphertext.
#[test]
fn key_bundle_parts_are_served_to_current_members_only() {
    use hub_core::{
        channel_epoch_key_grant::{CompactKeyGrantDevice, KeyGrantor},
        ids::{DeviceId, ManifestId},
        key_bundle::{KeyBundle, KeyBundleEntry, KeyBundleIdentity, derive_key_bundle_hash},
        room_scoped_session::RoomScopedFrameKind,
        wire::{ContentKeyCiphertext, HpkeEncapsulation},
    };
    let owner = TestAccount::create("th37-owner");
    let member = TestAccount::create("th37-member");
    let (room, channel) = room_with_members(&owner, &[&member], 1000);
    let bundle = KeyBundle::assemble(
        KeyBundleIdentity {
            room_id: room,
            line_id: channel,
            epoch_id: ChannelKeyEpochId::from_bytes([1; 32]),
            sealer: KeyGrantor {
                account_id: owner.account_id(),
                device_id: owner.device().device_id(),
                device_generation: owner.device().generation(),
                manifest_id: ManifestId::from_bytes([2; 32]),
            },
        },
        vec![KeyBundleEntry {
            target_account_id: member.account_id(),
            recipient_membership_operation_id: RoomOperationId::from_bytes([3; 32]),
            target_manifest_id: ManifestId::from_bytes([4; 32]),
            device: CompactKeyGrantDevice {
                device_id: DeviceId::from_bytes([5; 32]),
                device_generation: 1,
                hpke_enc: HpkeEncapsulation::from_bytes([6; 32]),
                wrapped_key: ContentKeyCiphertext::from_bytes([7; 48]),
                wrapped_history_key: None,
            },
        }],
    )
    .expect("a one-device bundle");
    owner
        .app
        .store()
        .put_room_scoped_key_bundle(
            room,
            channel,
            &bundle,
            10_000,
            hub_store::HeldBundleBudget {
                line_devices: 1_000,
                space_devices: 1_000,
            },
        )
        .expect("hold the bundle");
    let hash = derive_key_bundle_hash(&bundle.header_bytes);
    let (queue, mut served) = super::sync::WriterQueue::new_for_test();

    let stranger = AccountId::from_bytes([0x37; 32]);
    super::sync::serve_bundle_parts_for_test(&owner.app, room, stranger, &queue, hash, &[0, 1])
        .expect("a fetch is answered");
    assert!(served.try_recv().is_err(), "a non-member is served no part");

    super::sync::serve_bundle_parts_for_test(
        &owner.app,
        room,
        member.account_id(),
        &queue,
        hash,
        &[0, 1],
    )
    .expect("a fetch is answered");
    for expected in [0, 1] {
        let RoomScopedFrameKind::KeyBundlePart { index, .. } =
            served.try_recv().expect("a member is served").frame.kind
        else {
            panic!("a bundle part");
        };
        assert_eq!(index, expected);
    }
}

#[test]
fn p8_complete_keys_are_reused_until_governance_or_seals_change() {
    let owner = TestAccount::create("p8-complete-owner");
    let member = TestAccount::create("p8-complete-member");
    let (room, channel) = room_with_members(&owner, &[&member], 1000);
    let cases = owner.app.scoped_rooms();
    cases
        .refresh_channel_epoch_under_room_lock(owner.device(), room, channel, 2000)
        .unwrap();
    let state = space_state(&owner, room);
    assert!(
        owner
            .app
            .scoped_room_runtime
            .channel_keys_complete(room, channel, &state)
    );
    let before = super::epoch_rotation::key_refresh_reads();
    for now in 2001..2006 {
        cases
            .refresh_channel_epoch_under_room_lock(owner.device(), room, channel, now)
            .unwrap();
    }
    assert_eq!(super::epoch_rotation::key_refresh_reads(), before);
    owner.app.scoped_room_runtime.note_seal_written(room);
    assert!(
        !owner
            .app
            .scoped_room_runtime
            .channel_keys_complete(room, channel, &state)
    );
    cases
        .refresh_channel_epoch_under_room_lock(owner.device(), room, channel, 2010)
        .unwrap();
    assert!(owner.app.scoped_room_runtime.channel_keys_complete(
        room,
        channel,
        &space_state(&owner, room)
    ));
}

/// W5: measure the real sealer before changing it, including a separate private audience.
#[test]
fn ten_public_channels_share_ban_seals_and_keep_a_private_audience_separate() {
    for private in [false, true] {
        let owner = TestAccount::create("audience-owner");
        let bob = TestAccount::create("audience-bob");
        let carol = TestAccount::create("audience-carol");
        let (room, general) = room_with_members(&owner, &[&bob, &carol], 1_000);
        let rooms = owner.app.scoped_rooms();
        let mut public = vec![general];
        for index in 1..10 {
            public.push(
                rooms
                    .create_channel(
                        owner.device(),
                        room,
                        &format!("public-{index}"),
                        1_500 + index,
                    )
                    .unwrap(),
            );
        }
        let mut channels = public.clone();
        if private {
            let membership = space_state(&owner, room)
                .membership(bob.account_id())
                .unwrap();
            channels.push(
                rooms
                    .create_channel_with_access(
                        owner.device(),
                        room,
                        "private",
                        &[(
                            RoomChannelAccessGrantee::Member {
                                account_id: bob.account_id(),
                                membership_operation_id: membership,
                            },
                            RoomChannelAccessMode::READ_WRITE,
                        )],
                        1_600,
                    )
                    .unwrap(),
            );
        }
        let before = space_state(&owner, room);
        assert!(public.iter().all(|channel| !before.is_private(*channel)));
        let declared_lines: BTreeSet<_> = public
            .iter()
            .filter_map(|channel| before.channel_line(*channel))
            .collect();
        assert_eq!(
            declared_lines.len(),
            1,
            "the ten public channels already advertise one reader line"
        );
        let epochs = |state: &GovernanceState| {
            channels
                .iter()
                .filter_map(|channel| state.channel_key_epoch(*channel))
                .map(|epoch| {
                    epoch
                        .audience
                        .map_or((epoch.epoch_id.into_bytes(), epoch.epoch_id), |binding| {
                            (binding.root_id, binding.epoch)
                        })
                })
                .collect::<BTreeMap<_, _>>()
        };
        let before_ids = epochs(&before);
        rooms
            .ban_member(owner.device(), room, bob.account_id(), None, 2_000)
            .unwrap();
        // A ban carries no rotation: the owner's sends make one per audience.
        for (index, channel) in channels.iter().enumerate() {
            send(
                &owner,
                room,
                *channel,
                "after the ban",
                2_010 + index as u64,
            );
        }
        let after = space_state(&owner, room);
        let new_ids: Vec<_> = epochs(&after)
            .into_iter()
            .filter(|(id, _)| !before_ids.contains_key(id))
            .map(|(_, epoch)| epoch)
            .collect();
        let seals: usize = new_ids
            .iter()
            .map(|epoch| holders(&owner, &after, *epoch).len())
            .sum();
        eprintln!(
            "W5_BASELINE public_channels=10 private={private} declared_public_lines={} new_seal_sets={} recipient_seals={seals}",
            declared_lines.len(),
            new_ids.len()
        );
        assert_eq!(
            new_ids.len(),
            1 + usize::from(private),
            "one rotation and seal set per audience"
        );
        assert_eq!(
            seals,
            2 + usize::from(private),
            "owner + remaining public reader, and owner alone in private"
        );
    }
}

#[test]
fn w5_authorized_channel_reload_needs_no_foreign_private_scope() {
    let owner = TestAccount::create("w5-scope-owner");
    let late = TestAccount::create("w5-scope-late");
    let (room, a) = room_with_members(&owner, &[], 1_000);
    let rooms = owner.app.scoped_rooms();
    let b = rooms
        .create_channel(owner.device(), room, "public-b", 1_100)
        .unwrap();
    assert_eq!(
        current_epoch(&owner, room, a).audience.unwrap().root_id,
        current_epoch(&owner, room, b).audience.unwrap().root_id
    );
    let old_a = current_epoch(&owner, room, a);
    let old_b = current_epoch(&owner, room, b);
    let a_message = send(&owner, room, a, "private history", 1_110);
    let b_message = send(&owner, room, b, "allowed history", 1_120);
    let everyone = space_state(&owner, room)
        .live_access_grants(a)
        .into_iter()
        .find(|(_, (grantee, _))| *grantee == RoomChannelAccessGrantee::Everyone)
        .unwrap()
        .0;
    rooms
        .revoke_channel_access(owner.device(), room, a, everyone, 1_200)
        .unwrap();
    assert!(space_state(&owner, room).is_private(a));
    assert_eq!(
        current_epoch(&owner, room, b).audience.unwrap().root_id,
        old_b.audience.unwrap().root_id,
        "a revoke rotates nothing by itself"
    );
    send(&owner, room, b, "after split", 1_210);
    let current_root = current_epoch(&owner, room, b).audience.unwrap();
    assert_ne!(current_root.root_id, old_b.audience.unwrap().root_id);
    for (from, to) in [(&owner, &late), (&late, &owner)] {
        to.app.scoped_rooms().register_account_authority(
            from.app
                .scoped_rooms()
                .local_account_authority(room)
                .unwrap(),
        );
    }
    let ticket = rooms
        .invite(owner.device(), room, late.account_id(), 1_300)
        .unwrap();
    import_scope(&owner, &late, room, authoring::space_scope(room));
    let request = late
        .app
        .scoped_rooms()
        .request_join(late.device(), &ticket, 1_310)
        .unwrap();
    let acceptance = late
        .app
        .scoped_rooms()
        .accept_join(late.device(), &ticket, request, 1_320)
        .unwrap();
    rooms
        .import_operations(room, vec![acceptance], Vec::new())
        .unwrap();
    rooms
        .seal_open_channels(owner.device(), room, late.account_id(), 1_330)
        .unwrap();
    let owner_state = space_state(&owner, room);
    assert!(owner_state.channel_access(late.account_id(), a).is_none());
    assert!(owner_state.channel_access(late.account_id(), b).is_some());
    import_scope(&owner, &late, room, authoring::space_scope(room));
    let report = import_scope(&owner, &late, room, authoring::channel_scope(room, b));
    let late_state = space_state(&late, room);
    assert!(late_state.channel_access(late.account_id(), b).is_some());
    eprintln!(
        "W5_SCOPE_BOUNDARY authorized_b=true authorized_a=false pending={:?}",
        report.pending
    );
    assert!(
        late_state.channel_key_epoch(b).is_some(),
        "B's authorized current/history keys must not depend on importing A's private authority scope"
    );
    import_scope(&owner, &late, room, writer_lane(&owner, room, b, &owner));
    assert_eq!(
        readable_texts(&late, room, b),
        ["allowed history", "after split"]
    );
    let allowed = late
        .app
        .scoped_rooms()
        .resolve_channel_epoch_key(room, b, late.device(), old_b.epoch_id)
        .unwrap()
        .expect("selective historical grant");
    assert!(opens(
        &owner,
        writer_lane(&owner, room, b, &owner),
        b_message,
        &allowed
    ));
    assert!(
        !opens(
            &owner,
            writer_lane(&owner, room, a, &owner),
            a_message,
            &allowed
        ),
        "real AEAD rejects the other channel"
    );
    assert!(
        late.app
            .scoped_rooms()
            .open_audience_roots(late.device(), &late_state, &old_a, &[])
            .unwrap()
            .is_none(),
        "entitled history never gives the retired cross-channel root"
    );
    let late = late.restart(1_400);
    assert_eq!(
        readable_texts(&late, room, b),
        ["allowed history", "after split"]
    );
    rooms
        .grant_channel_access(
            owner.device(),
            room,
            a,
            RoomChannelAccessGrantee::Everyone,
            RoomChannelAccessMode::READ_WRITE,
            1_500,
        )
        .unwrap();
    let reopened = current_epoch(&owner, room, a).audience.unwrap();
    assert_eq!(
        reopened.root_id, current_root.root_id,
        "reopening uses the current public root"
    );
    assert_ne!(
        reopened.root_id,
        old_a.audience.unwrap().root_id,
        "never revive the retired root"
    );
}

/// F1: a root made after a channel left the public audience carries no link
/// to the root it replaced -- the split retired that root's distribution.
#[test]
fn a_root_made_after_a_channel_left_the_audience_carries_no_link() {
    let owner = TestAccount::create("f1-split-owner");
    let (room, a) = room_with_members(&owner, &[], 1_000);
    let b = owner
        .app
        .scoped_rooms()
        .create_channel(owner.device(), room, "public-b", 1_100)
        .expect("create a second public channel");
    let before = current_epoch(&owner, room, b).audience.unwrap();
    let everyone = space_state(&owner, room)
        .live_access_grants(a)
        .into_iter()
        .find(|(_, (grantee, _))| *grantee == RoomChannelAccessGrantee::Everyone)
        .unwrap()
        .0;
    owner
        .app
        .scoped_rooms()
        .revoke_channel_access(owner.device(), room, a, everyone, 1_200)
        .expect("make channel a private");
    assert_eq!(
        current_epoch(&owner, room, b).audience.unwrap().root_id,
        before.root_id,
        "a revoke within the in-batch window stays lazy"
    );
    send(&owner, room, b, "after split", 1_210);
    let after = current_epoch(&owner, room, b).audience.unwrap();
    assert_ne!(after.root_id, before.root_id);
    let line = space_state(&owner, room).space_line();
    let carrier = current_epoch(&owner, room, line);
    let root = carrier.audience_root.as_ref().unwrap();
    assert_eq!(root.previous_root_id, Some(before.root_id));
    assert!(
        root.ext.history_link.is_none(),
        "a root made across a policy split carries no link"
    );
}

#[test]
fn w5_offline_reader_recovers_every_epoch_after_many_bans_and_restart() {
    let owner = TestAccount::create("w5-offline-owner");
    let reader = TestAccount::create("w5-offline-reader");
    let victims: Vec<_> = (0..6)
        .map(|i| TestAccount::create(&format!("w5-victim-{i}")))
        .collect();
    let mut members = vec![&reader];
    members.extend(victims.iter());
    let (room, channel) = room_with_members(&owner, &members, 1_000);
    send(&owner, room, channel, "epoch-0", 2_000);
    let mut roots = BTreeSet::new();
    roots.insert(
        current_epoch(&owner, room, channel)
            .audience
            .unwrap()
            .root_id,
    );
    for (i, victim) in victims.iter().enumerate() {
        let now = 3_000 + i as u64 * (super::denial::rotation_window_ms() + 100);
        owner
            .app
            .scoped_rooms()
            .ban_member(owner.device(), room, victim.account_id(), None, now)
            .unwrap();
        send(
            &owner,
            room,
            channel,
            &format!("epoch-{}", i + 1),
            now + super::denial::rotation_window_ms() + 1,
        );
        assert!(
            roots.insert(
                current_epoch(&owner, room, channel)
                    .audience
                    .unwrap()
                    .root_id
            )
        );
    }
    for i in 0..256u64 {
        owner
            .app
            .scoped_rooms()
            .rename_space(owner.device(), room, &format!("Space-{i}"), 3_700 + i)
            .unwrap();
        owner
            .app
            .scoped_rooms()
            .update_channel(
                owner.device(),
                room,
                channel,
                Some(&format!("public-{i}")),
                None,
                None,
                3_700 + i,
            )
            .unwrap();
    }
    let checkpoints = owner
        .app
        .scoped_rooms()
        .author_checkpoints(owner.device(), room, 3_999)
        .unwrap();
    assert_eq!(
        checkpoints.len(),
        2,
        "both public Space roots and channel bindings cross a checkpoint"
    );
    let reader = reader.restart(4_000);
    for account in std::iter::once(&owner).chain(victims.iter()) {
        reader.app.scoped_rooms().register_account_authority(
            account
                .app
                .scoped_rooms()
                .local_account_authority(room)
                .unwrap(),
        );
    }
    // Content and channel bindings arrive before their Space roots.
    import_scope(
        &owner,
        &reader,
        room,
        writer_lane(&owner, room, channel, &owner),
    );
    import_scope(&owner, &reader, room, authoring::space_scope(room));
    import_scope(
        &owner,
        &reader,
        room,
        authoring::channel_scope(room, channel),
    );
    assert_eq!(
        readable_texts(&reader, room, channel),
        (0..=6).map(|i| format!("epoch-{i}")).collect::<Vec<_>>()
    );
    assert_eq!(roots.len(), 7);
    for checkpoint in checkpoints {
        assert!(space_state(&reader, room).is_effective(checkpoint));
    }
}

#[test]
fn w5_join_root_delivery_has_only_joiner_targets_in_a_5000_member_shape() {
    let owner = TestAccount::create("w5-join-owner");
    let joiner = TestAccount::create("w5-join-new");
    let (room, channel) = room_with_members(&owner, &[&joiner], 1_000);
    let state = space_state(&owner, room);
    let before = state.channel_key_epoch(state.space_line()).unwrap().clone();
    // The unit boundary takes the joiner recipient, not the room's member roster.
    // 4,999 distinct other recipient identities must never appear in its output.
    let mut others: BTreeSet<_> = (1..4_999u32)
        .map(|n| {
            let mut bytes = [0x6d; 32];
            bytes[..4].copy_from_slice(&n.to_le_bytes());
            AccountId::from_bytes(bytes)
        })
        .collect();
    others.insert(owner.account_id());
    let shaped = state.with_member_roster_for_test(others.iter().copied());
    assert_eq!(shaped.members().count(), 5_000);
    let rooms = owner.app.scoped_rooms();
    let author = rooms.local_account_authority(room).unwrap();
    let (same_root, planned) = rooms
        .author_audience_grants(
            owner.device(),
            &author,
            &shaped,
            channel,
            &[(
                joiner.account_id(),
                state.membership(joiner.account_id()).unwrap(),
            )],
            &[],
            2_000,
        )
        .unwrap()
        .unwrap();
    assert_eq!(same_root, before.epoch_id);
    assert!(
        planned
            .iter()
            .all(|op| op.unsigned.id_body.operation_kind != RoomOperationKind::GOVERNANCE),
        "no join-time root rotation"
    );
    let planned_grants: Vec<_> = planned
        .iter()
        .filter_map(|op| {
            hub_core::room_scoped_writer::decode_room_scoped_writer_keys_sealed(op).ok()
        })
        .collect();
    assert_eq!(planned_grants.len(), 1);
    for group in planned_grants.iter().flat_map(|g| g.groups.as_slice()) {
        assert_eq!(group.target_account_id, joiner.account_id());
        assert!(!others.contains(&group.target_account_id));
        assert!(group.device(joiner.device().device_id()).is_some());
        assert!(group.device(owner.device().device_id()).is_none());
    }
    owner
        .app
        .scoped_rooms()
        .seal_open_channels(owner.device(), room, joiner.account_id(), 2_000)
        .unwrap();
    let after = space_state(&owner, room);
    assert_eq!(
        after.channel_key_epoch(after.space_line()),
        Some(&before),
        "join never rotates"
    );
    let root = before.audience.unwrap();
    let operations = authoring::fetch_scope_operations(
        owner.app.store(),
        writer_lane(&owner, room, channel, &owner),
    )
    .unwrap();
    let seals: Vec<_> = operations
        .iter()
        .filter(|op| op.unsigned.id_body.created_at_ms == 2_000)
        .filter_map(|op| {
            hub_core::room_scoped_writer::decode_room_scoped_writer_keys_sealed(op).ok()
        })
        .collect();
    assert_eq!(seals.len(), 1);
    assert_eq!(seals[0].ext.audience_root, Some(root.root_id));
    for group in seals.iter().flat_map(|s| s.groups.as_slice()) {
        assert_eq!(group.target_account_id, joiner.account_id());
        assert!(!others.contains(&group.target_account_id));
        assert!(group.device(joiner.device().device_id()).is_some());
        assert!(group.device(owner.device().device_id()).is_none());
    }
}

#[test]
fn w5_last_public_channel_retires_the_space_root_before_becoming_private() {
    let owner = TestAccount::create("w5-last-owner");
    let (room, channel) = room_with_members(&owner, &[], 1_000);
    let before = current_epoch(&owner, room, channel).audience.unwrap();
    let everyone = space_state(&owner, room)
        .live_access_grants(channel)
        .into_iter()
        .find(|(_, (g, _))| *g == RoomChannelAccessGrantee::Everyone)
        .unwrap()
        .0;
    owner
        .app
        .scoped_rooms()
        .revoke_channel_access(owner.device(), room, channel, everyone, 2_000)
        .unwrap();
    let state = space_state(&owner, room);
    assert!(state.is_private(channel));
    let retired = state
        .channel_key_epoch(state.space_line())
        .unwrap()
        .audience
        .unwrap();
    assert_ne!(retired.root_id, before.root_id);
    assert!(!state.audience_active(before.root_id, before.audience_id));
    let next = owner
        .app
        .scoped_rooms()
        .create_channel(owner.device(), room, "new public", 2_100)
        .unwrap();
    assert_eq!(
        current_epoch(&owner, room, next).audience.unwrap().root_id,
        retired.root_id
    );
}

#[test]
fn w5_space_root_cannot_be_used_directly_as_a_channel_content_epoch() {
    let owner = TestAccount::create("w5-root-content-owner");
    let reader = TestAccount::create("w5-root-content-reader");
    let (room, channel) = room_with_members(&owner, &[&reader], 1_000);
    let good = send(&owner, room, channel, "channel content", 2_000);
    let operation = authoring::find_scope_operation(
        owner.app.store(),
        writer_lane(&owner, room, channel, &owner),
        good,
    )
    .unwrap()
    .unwrap();
    let mut publication = decode_scoped_channel_publication(&operation).unwrap();
    let object_id = derive_channel_object_commitment_digest(&publication.commitment).unwrap();
    let object = owner
        .app
        .store()
        .room_scoped_object(object_id)
        .unwrap()
        .unwrap();
    let state = space_state(&owner, room);
    publication.epoch_id = state
        .channel_key_epoch(state.space_line())
        .unwrap()
        .epoch_id;
    let mut unsigned = operation.unsigned.clone();
    unsigned.id_body.operation_body = hub_core::bounded::BoundedBytes::new(
        hub_core::codec::encode_canonical_body(&publication).unwrap(),
    )
    .unwrap();
    unsigned.operation_id =
        hub_core::room_scoped_operation::derive_room_scoped_operation_id(&unsigned.id_body)
            .unwrap();
    let forged = owner.device().sign_room_scoped_operation(unsigned).unwrap();
    let id = forged.unsigned.operation_id;
    reader
        .app
        .scoped_rooms()
        .import_operations(room, vec![forged], vec![object])
        .unwrap();
    assert_eq!(
        index::stored_standing(reader.app.store(), id).unwrap(),
        Some(index::ContentStanding::NoEffect(
            hub_room::ScopedRejectReason::ChannelKeyEpochMismatch
        ))
    );
}

/// Admits `member` into `room` after it was created, with the join's own
/// seals, and imports the owner's whole Space, `channel` and writer lane into
/// it.
fn join_new_member(
    owner: &TestAccount,
    member: &TestAccount,
    others: &[&TestAccount],
    room: RoomId,
    channel: RoomChannelId,
    base_ms: u64,
) {
    for from in std::iter::once(owner).chain(others.iter().copied()) {
        for (from, to) in [(from, member), (member, from)] {
            to.app.scoped_rooms().register_account_authority(
                from.app
                    .scoped_rooms()
                    .local_account_authority(room)
                    .unwrap(),
            );
        }
    }
    let rooms = owner.app.scoped_rooms();
    let ticket = rooms
        .invite(owner.device(), room, member.account_id(), base_ms)
        .unwrap();
    import_scope(owner, member, room, authoring::space_scope(room));
    let request = member
        .app
        .scoped_rooms()
        .request_join(member.device(), &ticket, base_ms + 10)
        .unwrap();
    let acceptance = member
        .app
        .scoped_rooms()
        .accept_join(member.device(), &ticket, request, base_ms + 20)
        .unwrap();
    rooms
        .import_operations(room, vec![acceptance], Vec::new())
        .unwrap();
    rooms
        .seal_open_channels(owner.device(), room, member.account_id(), base_ms + 30)
        .unwrap();
    import_scope(owner, member, room, authoring::space_scope(room));
    import_scope(owner, member, room, authoring::channel_scope(room, channel));
    import_scope(
        owner,
        member,
        room,
        writer_lane(owner, room, channel, owner),
    );
}

#[test]
fn a_rotated_root_carries_a_link_to_the_one_before() {
    let owner = TestAccount::create("s4-link-owner");
    let bob = TestAccount::create("s4-link-bob");
    let carol = TestAccount::create("s4-link-carol");
    let (room, channel) = room_with_members(&owner, &[&bob, &carol], 1_000);
    let line = space_state(&owner, room).space_line();
    let first = space_state(&owner, room)
        .channel_key_epoch(line)
        .unwrap()
        .clone();

    owner
        .app
        .scoped_rooms()
        .kick_member(owner.device(), room, bob.account_id(), 2_000)
        .unwrap();
    send(&owner, room, channel, "first rotation", 2_010);
    let second = space_state(&owner, room)
        .channel_key_epoch(line)
        .unwrap()
        .clone();
    assert!(
        second
            .audience_root
            .as_ref()
            .unwrap()
            .ext
            .history_link
            .is_some(),
        "the new root links to the one before"
    );
    assert!(
        first
            .audience_root
            .as_ref()
            .unwrap()
            .ext
            .history_link
            .is_none(),
        "the first root has nothing before it"
    );

    owner
        .app
        .scoped_rooms()
        .kick_member(owner.device(), room, carol.account_id(), 2_100)
        .unwrap();
    send(
        &owner,
        room,
        channel,
        "second rotation",
        2_010 + super::denial::rotation_window_ms() + 1,
    );
    let third = space_state(&owner, room)
        .channel_key_epoch(line)
        .unwrap()
        .clone();
    assert_eq!(
        third.audience_root.as_ref().unwrap().previous_root_id,
        Some(second.audience_root.as_ref().unwrap().root_id)
    );
    assert!(
        third
            .audience_root
            .as_ref()
            .unwrap()
            .ext
            .history_link
            .is_some()
    );
}

#[test]
fn a_retired_root_opens_through_the_history_link() {
    let owner = TestAccount::create("s4-open-owner");
    let bob = TestAccount::create("s4-open-bob");
    let (room, channel) = room_with_members(&owner, &[&bob], 1_000);
    let line = space_state(&owner, room).space_line();
    let first = space_state(&owner, room)
        .channel_key_epoch(line)
        .unwrap()
        .clone();
    owner
        .app
        .scoped_rooms()
        .kick_member(owner.device(), room, bob.account_id(), 2_000)
        .unwrap();
    send(&owner, room, channel, "rotate", 2_010);
    let second = space_state(&owner, room)
        .channel_key_epoch(line)
        .unwrap()
        .clone();
    assert_ne!(
        first.audience_root.as_ref().unwrap().root_id,
        second.audience_root.as_ref().unwrap().root_id
    );

    let late = TestAccount::create("s4-open-late");
    join_new_member(&owner, &late, &[&bob], room, channel, 2_100);
    let late_state = space_state(&late, room);
    let current = late_state
        .channel_key_epoch(line)
        .expect("the joiner sees the Space key line")
        .clone();
    assert_eq!(
        current.audience_root.as_ref().unwrap().root_id,
        second.audience_root.as_ref().unwrap().root_id
    );
    assert!(
        late.app
            .scoped_rooms()
            .open_audience_roots(late.device(), &late_state, &current, &[])
            .unwrap()
            .is_some(),
        "the joiner holds the current root's grant"
    );
    let opened = late
        .app
        .scoped_rooms()
        .open_audience_roots(late.device(), &late_state, &first, &[])
        .unwrap()
        .expect("the retired root opens through the link");
    let first_root = first.audience_root.as_ref().unwrap();
    let key = opened
        .0
        .channel_key(first_root, &first.epoch_id_body)
        .expect("the opened root derives the carrier's channel key");
    assert_eq!(
        hub_crypto::derive_channel_epoch_key_commitment(&key),
        first.key_commitment
    );
}

/// A retired root behind fifty exposure rotations opens with one pass over
/// the Space line, not one grant search per successor.
#[test]
fn opening_an_old_root_through_a_long_chain_scans_it_once() {
    let owner = TestAccount::create("f2-chain-owner");
    let bob = TestAccount::create("f2-chain-bob");
    let (room, channel) = room_with_members(&owner, &[&bob], 1_000);
    let line = space_state(&owner, room).space_line();
    let first = space_state(&owner, room)
        .channel_key_epoch(line)
        .unwrap()
        .clone();
    for index in 0..50_u64 {
        let at = 1_100 + index * 100;
        owner
            .app
            .scoped_rooms()
            .kick_member(owner.device(), room, bob.account_id(), at)
            .expect("the owner kicks the member");
        send(&owner, room, channel, "rotate", at + 1);
        join_new_member(&owner, &bob, &[], room, channel, at + 10);
    }
    let late = TestAccount::create("f2-chain-late");
    join_new_member(&owner, &late, &[&bob], room, channel, 6_200);
    let late_state = space_state(&late, room);
    let scans = super::audience_keys::audience_root_chain_scans();
    let opened = late
        .app
        .scoped_rooms()
        .open_audience_roots(late.device(), &late_state, &first, &[])
        .unwrap()
        .expect("the first root opens through fifty links");
    assert_eq!(
        super::audience_keys::audience_root_chain_scans() - scans,
        1,
        "one pass over the Space line"
    );
    let first_root = first.audience_root.as_ref().unwrap();
    let key = opened
        .0
        .channel_key(first_root, &first.epoch_id_body)
        .expect("the opened root derives the carrier's channel key");
    assert_eq!(
        hub_crypto::derive_channel_epoch_key_commitment(&key),
        first.key_commitment
    );
}

#[test]
fn a_reader_without_the_history_root_does_not_follow_the_link() {
    let owner = TestAccount::create("s4-nohist-owner");
    let bob = TestAccount::create("s4-nohist-bob");
    let (room, channel) = room_with_members(&owner, &[&bob], 1_000);
    let line = space_state(&owner, room).space_line();
    let first = space_state(&owner, room)
        .channel_key_epoch(line)
        .unwrap()
        .clone();
    owner
        .app
        .scoped_rooms()
        .kick_member(owner.device(), room, bob.account_id(), 2_000)
        .unwrap();
    send(&owner, room, channel, "rotate", 2_010);
    owner
        .app
        .scoped_rooms()
        .set_history_policy(
            owner.device(),
            room,
            RoomHistoryEntitlement::FROM_GRANT,
            2_020,
        )
        .unwrap();

    let late = TestAccount::create("s4-nohist-late");
    join_new_member(&owner, &late, &[&bob], room, channel, 2_100);
    let late_state = space_state(&late, room);
    let current = late_state
        .channel_key_epoch(line)
        .expect("the joiner sees the Space key line")
        .clone();
    let current_keys = late
        .app
        .scoped_rooms()
        .open_audience_roots(late.device(), &late_state, &current, &[])
        .unwrap()
        .expect("the joiner holds the current root's grant");
    assert!(
        current_keys.1.is_none(),
        "a from-grant reader gets no history root"
    );
    assert!(
        late.app
            .scoped_rooms()
            .open_audience_roots(late.device(), &late_state, &first, &[])
            .unwrap()
            .is_none(),
        "without the history root the link does not open"
    );
}

/// ROOM-D01 holders: a 65-reader private channel whose owner seals bundle
/// epochs. Returns the owner, the 64 readers, the room and the channel.
fn bundle_holder_fixture(tag: &str) -> (TestAccount, Vec<TestAccount>, RoomId, RoomChannelId) {
    let owner = TestAccount::create(&format!("{tag}-owner"));
    let members: Vec<_> = (0..64)
        .map(|index| TestAccount::create(&format!("{tag}-{index}")))
        .collect();
    let refs: Vec<_> = members.iter().collect();
    let (room, _public) = room_with_members(&owner, &refs, 1000);
    let before = space_state(&owner, room);
    let access: Vec<_> = members
        .iter()
        .map(|member| {
            (
                RoomChannelAccessGrantee::Member {
                    account_id: member.account_id(),
                    membership_operation_id: before
                        .membership(member.account_id())
                        .expect("a current member"),
                },
                RoomChannelAccessMode::READ_WRITE,
            )
        })
        .collect();
    let channel = owner
        .app
        .scoped_rooms()
        .create_channel_with_access(owner.device(), room, "holders-65", &access, 1_100)
        .expect("create a private channel for the 64 readers");
    (owner, members, room, channel)
}

/// The owner seals and commits a new bundle epoch of `channel`; returns its
/// epoch id and bundle hash.
fn seal_bundle_epoch(
    owner: &TestAccount,
    room: RoomId,
    channel: RoomChannelId,
    now_ms: u64,
) -> (ChannelKeyEpochId, [u8; 32]) {
    let rooms = owner.app.scoped_rooms();
    let authority = rooms.local_account_authority(room).unwrap();
    let state = governance::state(&owner.app, room).unwrap();
    let prepared = rooms
        .author_channel_epoch_with_bundles(
            owner.device(),
            &authority,
            &state,
            channel,
            &[],
            now_ms,
            true,
        )
        .unwrap();
    assert_eq!(prepared.operations.len(), 1, "a bundle, no inline seals");
    let DecodedRoomScopedControlAction::ChannelKeyEpoch(action) =
        decode_room_scoped_control_action(&prepared.operations[0]).unwrap()
    else {
        panic!("announcement");
    };
    let hash = action.ext.key_bundle.unwrap().hash;
    let epoch = prepared.epoch_id;
    let mut authorities = std::collections::BTreeMap::new();
    authorities.insert((room, owner.account_id()), authority);
    rooms
        .commit_operations(
            room,
            prepared.operations,
            Vec::new(),
            &authorities,
            Vec::new(),
        )
        .unwrap();
    (epoch, hash)
}

/// Turns `account` into a mirror of `room`: a holder of its bundles.
fn make_mirror(account: &TestAccount, room: RoomId) {
    account.app.scoped_room_runtime.cached_mirrors().configure(
        (
            account.account_id(),
            account.device().device_id(),
            account.device().generation(),
        ),
        1,
        [room].into_iter().collect(),
    );
}

/// Runs `asker`'s bundle requests against `source` until it asks no more;
/// returns how many fetch frames it sent.
fn serve_until_done(
    asker: &TestAccount,
    source: &TestAccount,
    room: RoomId,
    probe: &mut super::sync::BundleReadProbe,
    queue: &super::sync::WriterQueue,
    requested: &mut tokio::sync::mpsc::UnboundedReceiver<super::writer::QueuedFrame>,
) -> usize {
    use hub_core::room_scoped_session::RoomScopedFrameKind;
    let (serve_queue, mut served) = super::sync::WriterQueue::new_for_test();
    let mut fetches = 0;
    while let Ok(frame) = requested.try_recv() {
        let RoomScopedFrameKind::KeyBundleFetch { hash, parts } = frame.frame.kind else {
            continue;
        };
        fetches += 1;
        super::sync::serve_bundle_parts_for_test(
            &source.app,
            room,
            asker.account_id(),
            &serve_queue,
            hash,
            parts.as_slice(),
        )
        .unwrap();
        while let Ok(reply) = served.try_recv() {
            let RoomScopedFrameKind::KeyBundlePart { hash, index, bytes } = reply.frame.kind else {
                continue;
            };
            probe
                .receive(
                    &asker.app,
                    room,
                    asker.device(),
                    queue,
                    hash,
                    index,
                    bytes.as_slice(),
                )
                .unwrap();
        }
        assert!(fetches < 1_000, "a bounded fetch");
    }
    fetches
}

/// ROOM-D01 holders: a mirror fetches the whole bundle from the sealer in
/// batches, keeps its own part from it, and then serves a reader while the
/// sealer is offline (never asked again). The fetch costs one header ask
/// and one ask per batch of chunks: linear in the bundle.
#[test]
fn a_holder_serves_a_reader_while_the_sealer_is_offline() {
    let (owner, members, room, channel) = bundle_holder_fixture("kb-holder");
    let (epoch, hash) = seal_bundle_epoch(&owner, room, channel, 10_000);
    let holder = &members[1];
    let reader = &members[2];
    for account in [holder, reader] {
        import_scope(
            &owner,
            account,
            room,
            authoring::channel_scope(room, channel),
        );
    }
    make_mirror(holder, room);

    let (holder_queue, mut holder_requested) = super::sync::WriterQueue::new_for_test();
    let mut holder_probe = super::sync::BundleReadProbe::new();
    holder_probe
        .request(&holder.app, room, &holder_queue)
        .unwrap();
    let fetches = serve_until_done(
        holder,
        &owner,
        room,
        &mut holder_probe,
        &holder_queue,
        &mut holder_requested,
    );
    let chunks = {
        let header = owner
            .app
            .store()
            .room_scoped_key_bundle_part(&hash, 0)
            .unwrap()
            .unwrap();
        hub_core::codec::decode_canonical_body::<hub_core::key_bundle::KeyBundleHeader>(&header)
            .unwrap()
            .chunks
            .len()
    };
    assert_eq!(
        fetches,
        1 + chunks.div_ceil(hub_core::limits::ROOM_SCOPED_SESSION_KEY_BUNDLE_FETCH_PARTS),
        "one header ask and one ask per batch of chunks"
    );
    for part in 0..=chunks {
        let part = u16::try_from(part).unwrap();
        assert_eq!(
            holder
                .app
                .store()
                .room_scoped_key_bundle_part(&hash, part)
                .unwrap(),
            owner
                .app
                .store()
                .room_scoped_key_bundle_part(&hash, part)
                .unwrap(),
            "the holder keeps the whole bundle"
        );
    }
    assert!(
        holder
            .app
            .store()
            .room_scoped_key_part(room, channel, epoch)
            .unwrap()
            .is_some(),
        "the holder keeps its own part from the bundle it holds"
    );

    // The sealer is offline from here on: only the holder serves.
    let (reader_queue, mut reader_requested) = super::sync::WriterQueue::new_for_test();
    let mut reader_probe = super::sync::BundleReadProbe::new();
    reader_probe
        .request(&reader.app, room, &reader_queue)
        .unwrap();
    let asked = serve_until_done(
        reader,
        holder,
        room,
        &mut reader_probe,
        &reader_queue,
        &mut reader_requested,
    );
    assert_eq!(asked, 2, "a reader asks for the header and its own chunk");
    assert!(
        reader
            .app
            .scoped_rooms()
            .resolve_channel_epoch_key(room, channel, reader.device(), epoch)
            .unwrap()
            .is_some(),
        "the reader opens its key from the holder alone"
    );
}

/// ROOM-D01 holders: a holder keeps only the newest bundles of a line; a
/// superseded one leaves when the next rotation's bundle arrives.
#[test]
fn a_holder_drops_superseded_bundles() {
    let (owner, members, room, channel) = bundle_holder_fixture("kb-drop");
    let holder = &members[1];
    make_mirror(holder, room);
    let mut hashes = Vec::new();
    for round in 0..3_u64 {
        let (_, hash) = seal_bundle_epoch(&owner, room, channel, 10_000 + round * 1_000);
        hashes.push(hash);
        import_scope(
            &owner,
            holder,
            room,
            authoring::channel_scope(room, channel),
        );
        let (queue, mut requested) = super::sync::WriterQueue::new_for_test();
        let mut probe = super::sync::BundleReadProbe::new();
        probe.request(&holder.app, room, &queue).unwrap();
        serve_until_done(holder, &owner, room, &mut probe, &queue, &mut requested);
        assert!(
            holder
                .app
                .store()
                .room_scoped_key_bundle_part(&hash, 0)
                .unwrap()
                .is_some(),
            "round {round}: the holder fetched the current bundle"
        );
    }
    let held = holder
        .app
        .store()
        .room_scoped_key_bundles_of_line(room, channel)
        .unwrap();
    assert_eq!(held, vec![hashes[2], hashes[1]], "the two newest only");
    assert!(
        holder
            .app
            .store()
            .room_scoped_key_bundle_part(&hashes[0], 1)
            .unwrap()
            .is_none(),
        "the superseded bundle's chunks are gone"
    );
}

/// ROOM-D01 holders: an archived channel's own line drops its bundles and is
/// never scanned for a whole-bundle fetch again.
#[test]
fn an_archived_channel_drops_its_held_bundles() {
    let (owner, members, room, channel) = bundle_holder_fixture("kb-archive");
    let (_, hash) = seal_bundle_epoch(&owner, room, channel, 10_000);
    let holder = &members[1];
    import_scope(
        &owner,
        holder,
        room,
        authoring::channel_scope(room, channel),
    );
    make_mirror(holder, room);
    let (queue, mut requested) = super::sync::WriterQueue::new_for_test();
    let mut probe = super::sync::BundleReadProbe::new();
    probe.request(&holder.app, room, &queue).unwrap();
    serve_until_done(holder, &owner, room, &mut probe, &queue, &mut requested);
    assert!(
        holder
            .app
            .store()
            .room_scoped_key_bundles_of_line(room, channel)
            .unwrap()
            .contains(&hash),
        "the holder holds the channel's bundle first"
    );

    owner
        .app
        .scoped_rooms()
        .archive_channel(owner.device(), room, channel, 20_000)
        .unwrap();
    import_scope(
        &owner,
        holder,
        room,
        authoring::channel_scope(room, channel),
    );
    let (queue, mut requested) = super::sync::WriterQueue::new_for_test();
    let mut probe = super::sync::BundleReadProbe::new();
    probe.request(&holder.app, room, &queue).unwrap();
    assert!(
        holder
            .app
            .store()
            .room_scoped_key_bundles_of_line(room, channel)
            .unwrap()
            .is_empty(),
        "the archived line's bundle is released"
    );
    while let Ok(frame) = requested.try_recv() {
        assert!(
            !matches!(
                frame.frame.kind,
                hub_core::room_scoped_session::RoomScopedFrameKind::KeyBundleFetch {
                    hash: wanted,
                    ..
                } if wanted == hash
            ),
            "the archived channel is not fetched"
        );
    }
}

/// ROOM-D01 holders: one device runs at most two whole-bundle fetches; a
/// finished session frees its slot.
#[test]
fn a_device_runs_at_most_two_holder_fetches() {
    let (owner, members, room, channel) = bundle_holder_fixture("kb-cap");
    seal_bundle_epoch(&owner, room, channel, 10_000);
    let holder = &members[1];
    import_scope(
        &owner,
        holder,
        room,
        authoring::channel_scope(room, channel),
    );
    make_mirror(holder, room);

    let mut probes = Vec::new();
    for _ in 0..3 {
        let (queue, _requested) = super::sync::WriterQueue::new_for_test();
        let mut probe = super::sync::BundleReadProbe::new();
        probe.request(&holder.app, room, &queue).unwrap();
        probes.push(probe);
    }
    assert!(probes[0].holder_active(), "the first fetch runs");
    assert!(probes[1].holder_active(), "the second fetch runs");
    assert!(
        !probes[2].holder_active(),
        "a third whole-bundle fetch is refused"
    );

    drop(probes.remove(0));
    let (queue, _requested) = super::sync::WriterQueue::new_for_test();
    let mut fourth = super::sync::BundleReadProbe::new();
    fourth.request(&holder.app, room, &queue).unwrap();
    assert!(fourth.holder_active(), "a freed slot admits the next fetch");
}

/// ROOM-D01 holders: the 20 s patience is one total deadline per fetch. A
/// peer that sends the header at 15 s cannot keep the fetch alive to 35 s.
#[tokio::test(start_paused = true)]
async fn a_slow_peer_cannot_extend_a_holder_fetch_deadline() {
    let (owner, members, room, channel) = bundle_holder_fixture("kb-deadline");
    let (_, hash) = seal_bundle_epoch(&owner, room, channel, 10_000);
    let holder = &members[1];
    import_scope(
        &owner,
        holder,
        room,
        authoring::channel_scope(room, channel),
    );
    make_mirror(holder, room);
    let (queue, _requested) = super::sync::WriterQueue::new_for_test();
    let mut probe = super::sync::BundleReadProbe::new();
    probe.request(&holder.app, room, &queue).unwrap();
    assert!(probe.holder_active());

    tokio::time::advance(std::time::Duration::from_secs(15)).await;
    let header = owner
        .app
        .store()
        .room_scoped_key_bundle_part(&hash, 0)
        .unwrap()
        .unwrap();
    probe
        .receive(&holder.app, room, holder.device(), &queue, hash, 0, &header)
        .unwrap();
    assert!(
        probe.holder_active(),
        "the fetch is still alive before its total deadline"
    );

    tokio::time::advance(std::time::Duration::from_secs(10)).await;
    probe
        .retry_due(
            &holder.app,
            room,
            holder.device(),
            &queue,
            tokio::time::Instant::now(),
        )
        .unwrap();
    assert!(
        !probe.holder_active(),
        "the total deadline ends the fetch even after a late part"
    );
}

/// ROOM-D01 holders: after the first rounds a reader keeps cycling the
/// managers, and the sealer is only one of them.
#[test]
fn holder_rounds_keep_cycling_past_the_sealer() {
    let owner = TestAccount::create("kb-round-owner");
    let carol = TestAccount::create("kb-round-carol");
    let bob = TestAccount::create("kb-round-bob");
    let (room, channel) = room_with_members(&owner, &[&carol, &bob], 1_000);
    let role = owner
        .app
        .scoped_rooms()
        .define_role(
            owner.device(),
            room,
            "Managers",
            RoomPermissions::MANAGE_CHANNELS,
            Default::default(),
            1_500,
        )
        .unwrap();
    owner
        .app
        .scoped_rooms()
        .assign_role(owner.device(), room, role, carol.account_id(), 1_510)
        .unwrap();
    let state = space_state(&owner, room);
    let epoch = current_epoch(&owner, room, channel);
    let hash = [0x5a; 32];
    let picks: Vec<AccountId> = (0..6)
        .map(|round| {
            super::key_bundle_holders::holder_to_dial(
                &state,
                bob.account_id(),
                bob.device().device_id(),
                &epoch,
                hash,
                round,
            )
            .expect("a manager to dial")
        })
        .collect();
    assert!(
        picks.contains(&owner.account_id()),
        "the sealer is a candidate"
    );
    assert!(
        picks.contains(&carol.account_id()),
        "another manager is too"
    );
    assert!(
        picks[2..].contains(&carol.account_id()),
        "rounds after the sealer window keep cycling the other managers"
    );
}

/// Review R4/R5: a reader a bundle-sealed epoch skipped for want of its
/// authority stays owed a reseal until a counted seal reaches it; a reader a
/// seal already reaches is owed nothing.
#[test]
fn a_reader_a_bundle_skipped_stays_owed_until_sealed() {
    let owner = TestAccount::create("r5-skipped-owner");
    let bob = TestAccount::create("r5-skipped-bob");
    let (room_id, general) = room_with_members(&owner, &[&bob], 1_000);
    let epoch = current_epoch(&owner, room_id, general);
    let state = space_state(&owner, room_id);
    let stranger = AccountId::from_bytes([0x5a; 32]);
    super::epoch_rotation::note_skipped(
        owner.app.store(),
        epoch.epoch_id,
        &[bob.account_id(), stranger],
    )
    .expect("note the skipped readers");
    let owed = super::epoch_rotation::skipped_owed(owner.app.store(), &state, epoch.epoch_id)
        .expect("read the skipped readers");
    assert!(
        owed.contains(&stranger),
        "an unsealed skipped reader is owed"
    );
    assert!(
        !owed.contains(&bob.account_id()),
        "a reader a counted seal reaches is owed nothing"
    );
}

/// Holders review finding 6: a private channel's own key parts are never
/// pruned -- no root history covers them -- whatever their age.
#[test]
fn private_channel_parts_are_never_pruned() {
    let owner = TestAccount::create("f6-keep-owner");
    let bob = TestAccount::create("f6-keep-bob");
    let (room_id, _general) = room_with_members(&owner, &[&bob], 1_000);
    let private = owner
        .app
        .scoped_rooms()
        .create_channel_with_access(owner.device(), room_id, "keep", &[], 1_500)
        .expect("create a private channel");
    let state = space_state(&owner, room_id);
    let epoch = state
        .channel_key_epoch(private)
        .expect("the private channel's epoch")
        .clone();
    let pruned =
        super::audience_keys::prune_covered_root_parts(&owner.app, &state, &epoch, u64::MAX)
            .expect("prune");
    assert_eq!(pruned, 0, "a private channel's parts are never pruned");
}

/// External review (perf #1): a rotation seals off the room lock against the
/// governance it read, and commits only while that is still the room's. A
/// governance change that lands between the sealing and the commit -- here a
/// member's leave another session admits -- leaves nothing committed, and the
/// rotation that follows seals against the new governance.
#[test]
fn an_off_lock_rotation_commits_only_under_the_governance_it_sealed() {
    let owner = TestAccount::create("perf1-recheck-owner");
    let bob = TestAccount::create("perf1-recheck-bob");
    let carol = TestAccount::create("perf1-recheck-carol");
    let dave = TestAccount::create("perf1-recheck-dave");
    let (room_id, general) = room_with_members(&owner, &[&bob, &carol, &dave], 1_000);
    let before = current_epoch(&owner, room_id, general);
    let scoped = owner.app.scoped_rooms();
    scoped
        .kick_member(owner.device(), room_id, bob.account_id(), 2_000)
        .expect("owner kicks bob");
    // Dave leaves on his own device; his leave reaches the owner while the
    // owner's rotation is sealing.
    dave.app
        .scoped_rooms()
        .leave_space(dave.device(), room_id, 2_002)
        .expect("dave leaves");
    let leave =
        authoring::fetch_scope_operations(dave.app.store(), authoring::space_scope(room_id))
            .expect("read dave's space scope");
    let app = Arc::clone(&owner.app);
    super::epoch_rotation::set_before_off_lock_commit_for_test(move || {
        app.scoped_rooms()
            .import_operations(room_id, leave, Vec::new())
            .expect("the owner admits dave's leave");
    });
    let sealed_against = space_state(&owner, room_id);
    assert!(sealed_against.is_member(dave.account_id()));
    let committed = scoped
        .rotate_channel_epoch_off_lock(owner.device(), &sealed_against, general, 2_010)
        .expect("the off-lock rotation runs");
    assert!(
        !committed,
        "governance moved under the sealing: nothing commits"
    );
    assert_eq!(current_epoch(&owner, room_id, general), before);
    assert!(!space_state(&owner, room_id).is_member(dave.account_id()));

    let state = space_state(&owner, room_id);
    let committed = scoped
        .rotate_channel_epoch_off_lock(owner.device(), &state, general, 2_020)
        .expect("the off-lock rotation runs");
    assert!(committed, "unchanged governance: the sealed epoch commits");
    let rotated = rotated_epoch(&owner, room_id, general, &before);
    let state = space_state(&owner, room_id);
    assert_eq!(
        sealed_accounts(&owner, &state, rotated.epoch_id),
        BTreeSet::from([owner.account_id(), carol.account_id()]),
        "neither the kicked nor the departed member holds the new key"
    );
    assert_eq!(refresh(&owner, &state, general), EpochRefresh::Fresh);
}

/// External review (perf #1): a manager's send pays a due rotation off the
/// room lock, before its own locked refresh, for a private channel too, with
/// the same result as the locked rotation: every remaining reader sealed.
#[test]
fn a_send_pays_a_private_channels_due_rotation_off_the_lock() {
    let owner = TestAccount::create("perf1-private-owner");
    let bob = TestAccount::create("perf1-private-bob");
    let carol = TestAccount::create("perf1-private-carol");
    let (room_id, _) = room_with_members(&owner, &[&bob, &carol], 1_000);
    let scoped = owner.app.scoped_rooms();
    let random = scoped
        .create_channel_with_access(owner.device(), room_id, "random", &[], 1_500)
        .expect("create a private channel");
    scoped
        .grant_channel_access_to_members(owner.device(), room_id, random, 1_510)
        .expect("grant the members the channel");
    let before = current_epoch(&owner, room_id, random);
    scoped
        .kick_member(owner.device(), room_id, bob.account_id(), 2_000)
        .expect("owner kicks bob");
    scoped.pay_due_rotation_before_lock(owner.device(), room_id, random, 2_010);
    let rotated = rotated_epoch(&owner, room_id, random, &before);
    let state = space_state(&owner, room_id);
    assert_eq!(
        sealed_accounts(&owner, &state, rotated.epoch_id),
        BTreeSet::from([owner.account_id(), carol.account_id()])
    );
    send(&owner, room_id, random, "after the kick", 2_020);
    assert_eq!(
        current_epoch(&owner, room_id, random),
        rotated,
        "the locked refresh finds the channel fresh and rotates no more"
    );
}

/// An account of `devices` devices, built from its governance alone (no app,
/// no vault), as the room-scoped authority a member's handshake hands over:
/// what a rotation reads and seals to.
fn synthetic_authority(
    room_id: RoomId,
    devices: usize,
    marker: u32,
) -> Arc<hub_room::AcceptedRoomAccountAuthority> {
    use hub_core::{
        governance::GovernanceRefs, ids::IrohEndpointId,
        manifest_authority::ManifestAuthorityCommitment,
    };
    use hub_crypto::{AccountMnemonic, OsEntropy};
    let root = AccountMnemonic::generate(&mut OsEntropy)
        .expect("a mnemonic")
        .derive_root_signing_key()
        .expect("a root key");
    let account_id = root.account_id();
    let mut operations: Vec<hub_core::governance::GovernanceEnvelope> = Vec::new();
    for index in 0..devices {
        let device = DeviceKeyBundle::generate(1, &mut OsEntropy).expect("a device");
        let mut endpoint = [0_u8; 32];
        endpoint[..4].copy_from_slice(&marker.to_be_bytes());
        endpoint[4] = u8::try_from(index).expect("a device index");
        endpoint[31] = 1;
        let parents = operations
            .last()
            .map(|last| vec![last.unsigned.governance_op_id])
            .unwrap_or_default();
        operations.push(
            root.authorize_device(
                &device,
                IrohEndpointId::from_bytes(endpoint),
                GovernanceRefs::new(parents).expect("parents"),
                u64::try_from(index).expect("a height"),
            )
            .expect("authorize a device"),
        );
    }
    operations.sort_unstable_by_key(|operation| operation.unsigned.governance_op_id);
    let governance = hub_viewbase::validate_complete_governance(account_id, &operations)
        .expect("the governance validates");
    let manifest = governance
        .authority_snapshot()
        .expect("an authority")
        .manifest()
        .clone();
    let commitment =
        ManifestAuthorityCommitment::from_manifest_and_envelopes(&manifest, &operations)
            .expect("a commitment");
    Arc::new(
        hub_room::AcceptedRoomAccountAuthority::new(
            room_id,
            account_id,
            commitment,
            operations,
            Vec::new(),
        )
        .expect("the authority is accepted"),
    )
}

/// External review (perf #1), measured: how long a public channel's rotation
/// holds the room lock -- what every admission and send of the Space waits
/// for -- in a Space of `HUB_ROTATION_MEMBERS` members (default 1,000) of
/// `HUB_ROTATION_DEVICES` devices each (default 2) and 50 public channels,
/// and what the locked part spends its time on. Members are accounts built
/// from their governance, whose authorities the owner holds; the roster is
/// shaped onto the owner's governance, so no join is replayed. Each round
/// seals, then takes the lock, finishes and commits, as
/// `rotate_channel_epoch_off_lock` does; "before" is the old arrangement,
/// all of it under the lock. Run in release:
/// `cargo test --release -p hub-app --lib -- --ignored --nocapture rotation_lock_hold`.
#[test]
#[ignore = "measurement: run with --release --ignored --nocapture"]
fn rotation_lock_hold_before_and_after_at_scale() {
    use std::time::Instant;

    let env = |name: &str, default: usize| -> usize {
        std::env::var(name)
            .ok()
            .and_then(|text| text.parse().ok())
            .unwrap_or(default)
    };
    let members = env("HUB_ROTATION_MEMBERS", 1_000);
    let devices = env("HUB_ROTATION_DEVICES", 2);
    let owner = TestAccount::create("perf1-bench-owner");
    let (room_id, _) = room_with_members(&owner, &[], 1_000);
    let scoped = owner.app.scoped_rooms();
    let mut channels = Vec::new();
    for index in 0..50_u64 {
        channels.push(
            scoped
                .create_channel(owner.device(), room_id, &format!("c{index}"), 1_100 + index)
                .expect("create a public channel"),
        );
    }
    let created = Instant::now();
    let mut roster = BTreeSet::from([owner.account_id()]);
    for marker in 0..u32::try_from(members.saturating_sub(1)).expect("a member count") {
        let authority = synthetic_authority(room_id, devices, marker);
        roster.insert(authority.account_id());
        scoped.register_account_authority(authority);
    }
    let channel = channels[0];
    let author = scoped
        .local_account_authority(room_id)
        .expect("owner authority");
    println!(
        "PERF1 members={members} devices={devices} channels={} setup_s={} build={}",
        channels.len(),
        created.elapsed().as_secs(),
        if cfg!(debug_assertions) {
            "debug"
        } else {
            "release"
        }
    );
    let bundles = super::key_bundle::BUNDLE_ROTATIONS_ENABLED;
    let owner_lock = scoped.room_owner(room_id).expect("room lock");
    for round in 0..3_u64 {
        let shaped = Arc::new(
            space_state(&owner, room_id).with_member_roster_for_test(roster.iter().copied()),
        );
        assert_eq!(shaped.members().count(), members);
        let _ = super::epoch_rotation::take_locked_phases_for_test();
        let started = Instant::now();
        let sealed = scoped
            .seal_channel_epoch(owner.device(), &author, &shaped, channel, &[], bundles)
            .expect("seal");
        let seal_ms = started.elapsed().as_secs_f64() * 1e3;
        let locked = Instant::now();
        let guard = owner_lock.lock().unwrap();
        // The authority comparison an off-lock rotation makes under the lock.
        let _witness = super::epoch_rotation::locked_phase("authority_witness", || {
            scoped
                .authority_witness(&shaped)
                .expect("read the authorities")
        });
        let epoch = scoped
            .finish_channel_epoch(owner.device(), &author, &shaped, sealed, &[], 3_000 + round)
            .expect("finish");
        let finish_ms = locked.elapsed().as_secs_f64() * 1e3;
        let mut authorities = BTreeMap::new();
        authorities.insert((room_id, author.account_id()), Arc::clone(&author));
        let committing = Instant::now();
        let stale = scoped
            .commit_operations_keeping_stale_bundles(room_id, epoch.operations, &authorities)
            .expect("commit the rotation");
        let commit_ms = committing.elapsed().as_secs_f64() * 1e3;
        drop(guard);
        let held_ms = locked.elapsed().as_secs_f64() * 1e3;
        owner
            .app
            .store()
            .delete_room_scoped_key_bundle_parts(&stale)
            .expect("delete what the listing pushed out");
        let phases: Vec<String> = super::epoch_rotation::take_locked_phases_for_test()
            .into_iter()
            .map(|(phase, took)| format!("{phase}={:.1}", took.as_secs_f64() * 1e3))
            .collect();
        println!(
            "PERF1 round={round} seal_ms={seal_ms:.1} finish_ms={finish_ms:.1} commit_ms={commit_ms:.1} \
lock_held_before_ms={:.1} lock_held_after_ms={held_ms:.1} phases=[{}]",
            seal_ms + held_ms,
            phases.join(" ")
        );
    }
}

/// External review (perf #1): a rotation's staged key bundle is listed only
/// in the write that commits its announcement. A rotation finished under the
/// lock whose commit never lands -- an error, a crash -- leaves its line as it
/// was: no row names its bundle, and no listed bundle of the line is pushed
/// out; the next rotation that commits lists its own beside the line's
/// current one. A Space of 70 members seals a root bundle (above 64 grants).
#[test]
fn a_rotation_whose_commit_does_not_land_leaves_its_bundle_line_unchanged() {
    let owner = TestAccount::create("perf1-listing-owner");
    let (room_id, _) = room_with_members(&owner, &[], 1_000);
    let scoped = owner.app.scoped_rooms();
    let channel = scoped
        .create_channel(owner.device(), room_id, "general", 1_100)
        .expect("create a public channel");
    let mut roster = BTreeSet::from([owner.account_id()]);
    for marker in 0..69 {
        let authority = synthetic_authority(room_id, 1, marker);
        roster.insert(authority.account_id());
        scoped.register_account_authority(authority);
    }
    let author = scoped
        .local_account_authority(room_id)
        .expect("owner authority");
    let mut authorities = BTreeMap::new();
    authorities.insert((room_id, author.account_id()), Arc::clone(&author));
    let line = space_state(&owner, room_id).space_line();
    let bundles = super::key_bundle::BUNDLE_ROTATIONS_ENABLED;
    let rotate = |now_ms: u64, commit: bool| {
        let shaped = Arc::new(
            space_state(&owner, room_id).with_member_roster_for_test(roster.iter().copied()),
        );
        let sealed = scoped
            .seal_channel_epoch(owner.device(), &author, &shaped, channel, &[], bundles)
            .expect("seal");
        let staged = sealed.staged_bundles();
        assert_eq!(staged.len(), 1, "the root travels as one staged bundle");
        let owner_lock = scoped.room_owner(room_id).expect("room lock");
        let guard = owner_lock.lock().unwrap();
        let epoch = scoped
            .finish_channel_epoch(owner.device(), &author, &shaped, sealed, &[], now_ms)
            .expect("finish");
        if commit {
            let stale = scoped
                .commit_operations_keeping_stale_bundles(room_id, epoch.operations, &authorities)
                .expect("commit");
            drop(guard);
            owner
                .app
                .store()
                .delete_room_scoped_key_bundle_parts(&stale)
                .unwrap();
        } else {
            // The commit never lands: the lock drops with the announcement
            // uncommitted, as an error or a crash would leave it.
            drop(guard);
        }
        staged[0]
    };
    let listed = || {
        owner
            .app
            .store()
            .room_scoped_key_bundles_of_line(room_id, line)
            .unwrap()
    };

    let first = rotate(3_000, true);
    assert_eq!(listed(), vec![first]);
    let lost = rotate(3_100, false);
    assert_eq!(
        listed(),
        vec![first],
        "a rotation that did not commit lists nothing and pushes nothing out"
    );
    // Its staged parts are no line's: an open reclaims them.
    assert_eq!(
        owner
            .app
            .store()
            .reclaim_unlisted_room_scoped_key_bundle_parts()
            .unwrap(),
        1
    );
    assert_eq!(
        owner
            .app
            .store()
            .room_scoped_key_bundle_part(&lost, 0)
            .unwrap(),
        None
    );
    let second = rotate(3_200, true);
    assert_eq!(
        listed(),
        vec![second, first],
        "the next commit lists its own bundle beside the current one, never the lost one"
    );
}

/// `account_id`'s room authority from its whole governance `operations`.
fn authority_from_governance(
    room_id: RoomId,
    account_id: AccountId,
    mut operations: Vec<hub_core::governance::GovernanceEnvelope>,
) -> hub_room::AcceptedRoomAccountAuthority {
    operations.sort_unstable_by_key(|operation| operation.unsigned.governance_op_id);
    let governance = hub_viewbase::validate_complete_governance(account_id, &operations)
        .expect("the governance validates");
    let manifest = governance
        .authority_snapshot()
        .expect("an authority")
        .manifest()
        .clone();
    let commitment =
        hub_core::manifest_authority::ManifestAuthorityCommitment::from_manifest_and_envelopes(
            &manifest,
            &operations,
        )
        .expect("a commitment");
    hub_room::AcceptedRoomAccountAuthority::new(
        room_id,
        account_id,
        commitment,
        operations,
        Vec::new(),
    )
    .expect("the authority is accepted")
}

/// External review round 4, finding 3: a member's device revoked while an
/// off-lock rotation seals -- the revocation reaches this device through the
/// member's account authority (`persist_peer_account_authority`), which moves
/// no room governance -- must never get the new epoch: the commit under the
/// lock finds the member's authority changed since the sealing and commits
/// nothing, and the rotation that follows seals to the member's remaining
/// devices only.
#[tokio::test]
async fn an_off_lock_rotation_never_commits_over_a_device_revoked_while_it_sealed() {
    let bob_dir = tempfile::tempdir().expect("bob's data directory");
    let bob_app = Arc::new(HubApp::open(Some(bob_dir.path())).expect("open bob's app"));
    let created = bob_app
        .create_account_platform_user(None)
        .await
        .expect("create bob's account");
    let words = created
        .account()
        .backup_words()
        .expect("bob's recovery words")
        .to_owned();
    let bob_identity = created.account().identity();
    let bob_unlocked = bob_app
        .unlock_local_device_platform_user()
        .await
        .expect("unlock bob's device");
    let bob = TestAccount {
        dir: bob_dir,
        app: bob_app,
        identity: bob_identity,
        unlocked: bob_unlocked,
        password: "rot-revoke-bob".to_owned(),
    };
    check_revocation_during_rotation(bob, &words);
}

/// Exercise the same race on builders without a platform keychain.
#[test]
fn off_lock_rotation_checks_revocation_with_a_password_vault() {
    let bob = TestAccount::create("rot-revoke-bob");
    let root = bob
        .app
        .store()
        .vault()
        .unlock_root_password(
            hub_store::VaultKey::new(bob.account_id(), hub_crypto::VaultRecordKind::Root),
            &VaultPassword::new(&bob.password),
            1_000,
        )
        .unwrap();
    check_revocation_during_rotation(bob, &root.backup_words());
}

fn check_revocation_during_rotation(bob: TestAccount, words: &str) {
    use hub_core::{governance::GovernanceRefs, ids::IrohEndpointId};
    use hub_crypto::{AccountMnemonic, OsEntropy};

    let owner = TestAccount::create("rot-revoke-owner");
    let carol = TestAccount::create("rot-revoke-carol");
    let (room_id, _) = room_with_members(&owner, &[&bob, &carol], 1_000);
    let scoped = owner.app.scoped_rooms();
    let channel = scoped
        .create_channel_with_access(owner.device(), room_id, "random", &[], 1_500)
        .expect("create a private channel");
    scoped
        .grant_channel_access_to_members(owner.device(), room_id, channel, 1_510)
        .expect("grant the members the channel");
    let before = current_epoch(&owner, room_id, channel);

    // Bob adds a second device D, and the owner learns of it.
    let root = AccountMnemonic::import(words)
        .expect("bob's mnemonic")
        .derive_root_signing_key()
        .expect("bob's root key");
    let held = bob
        .app
        .scoped_rooms()
        .local_account_authority(room_id)
        .expect("bob's authority");
    let mut operations = held.governance_envelopes().to_vec();
    let height = operations
        .iter()
        .map(|operation| operation.unsigned.id_body.logical_height)
        .max()
        .unwrap_or(0)
        + 1;
    let extra = DeviceKeyBundle::generate(1, &mut OsEntropy).expect("device D");
    let mut endpoint = [7_u8; 32];
    endpoint[31] = 1;
    let authorize = root
        .authorize_device(
            &extra,
            IrohEndpointId::from_bytes(endpoint),
            held.current_manifest().id_body.governance_heads.clone(),
            height,
        )
        .expect("authorize device D");
    operations.push(authorize.clone());
    let with_extra = authority_from_governance(room_id, bob.account_id(), operations.clone());
    assert_eq!(
        with_extra.current_manifest().id_body.active_devices.len(),
        2
    );
    scoped
        .persist_peer_account_authority(&with_extra)
        .expect("the owner keeps bob's two devices");

    // While the owner's rotation seals, bob revokes D.
    let revoke = root
        .revoke_device(
            extra.device_id(),
            extra.generation(),
            0,
            None,
            GovernanceRefs::new(vec![authorize.unsigned.governance_op_id]).expect("parents"),
            height + 1,
        )
        .expect("revoke device D");
    operations.push(revoke);
    let without_extra = authority_from_governance(room_id, bob.account_id(), operations);
    assert_eq!(
        without_extra
            .current_manifest()
            .id_body
            .active_devices
            .len(),
        1
    );
    let app = Arc::clone(&owner.app);
    super::epoch_rotation::set_before_off_lock_commit_for_test(move || {
        app.scoped_rooms()
            .persist_peer_account_authority(&without_extra)
            .expect("the owner learns of the revocation");
    });
    let state = space_state(&owner, room_id);
    let committed = scoped
        .rotate_channel_epoch_off_lock(owner.device(), &state, channel, 2_000)
        .expect("the off-lock rotation runs");
    let holds_extra = |epoch_id| {
        index::counted_key_holders(owner.app.store(), &space_state(&owner, room_id), epoch_id)
            .expect("read the key holders")
            .iter()
            .any(|(account, device, _)| {
                *account == bob.account_id() && *device == extra.device_id()
            })
    };
    assert!(
        !committed,
        "an epoch sealed before the revocation landed was committed (sealed to D: {})",
        holds_extra(current_epoch(&owner, room_id, channel).epoch_id)
    );
    assert_eq!(current_epoch(&owner, room_id, channel), before);

    let state = space_state(&owner, room_id);
    assert!(
        scoped
            .rotate_channel_epoch_off_lock(owner.device(), &state, channel, 2_100)
            .expect("the rotation runs again")
    );
    let rotated = current_epoch(&owner, room_id, channel);
    assert_ne!(rotated, before);
    assert!(
        !holds_extra(rotated.epoch_id),
        "the revoked device holds no new key"
    );
}
