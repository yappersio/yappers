//! In-process tests for ADR 0055 plan slice S34d, owner decision 32: private
//! channels, grants to a member, a role or everyone, revokes and read-only
//! channels through [`super::ScopedRoomUseCases`], and what the projection
//! shows of them -- an account outside a private channel never sees it, a
//! role holder reads a channel once the role's grant seals it the key, a
//! grant to everyone reaches a joiner without a grant of its own, and a
//! revoke records the loss and rotates the key away from the revoked
//! member.
//!
//! Every test moves data between accounts with
//! [`super::ScopedRoomUseCases::import_operations`], as `roles_tests.rs`
//! does, so every admission step is explicit; no session runs, so every test
//! authors against small constants. `TestAccount` and the fixtures are
//! trimmed copies of `roles_tests.rs`' own, per its doc comment about
//! copying rather than sharing helpers across sibling test modules.

use std::{
    collections::{BTreeMap, BTreeSet},
    sync::Arc,
};

use hub_core::{
    channel_object::derive_channel_object_commitment_digest,
    channel_publication::decode_scoped_channel_publication,
    content::ContentFileName,
    ids::{AccountId, ChannelKeyEpochId, RoomChannelId, RoomId, RoomOperationId},
    room_operation::RoomOperationKind,
    room_permissions::RoomPermissions,
    room_scope::{RoomScopeIdBody, RoomScopeKind},
    room_scoped_control::{RoomChannelAccessGrantee, RoomChannelAccessMode},
    wire::ContentType,
};
use hub_crypto::{DeviceKeyBundle, VaultPassword};
use hub_net::FilesystemBlobStore;
use hub_room::{GovernanceState, ScopedRejectReason};
use hub_store::LocalIdentity;

use crate::{HubApp, InitialVaultProtector, UnlockedLocalDevice};

use super::{
    ScopedMessageContent, ScopedMessagePageRequest, ScopedOutgoingAttachment,
    ScopedProjectionError, ScopedRoomError, authoring, governance, index, sync,
};

const READ_WRITE: RoomChannelAccessMode = RoomChannelAccessMode::READ_WRITE;
const READ_ONLY: RoomChannelAccessMode = RoomChannelAccessMode::READ_ONLY;

/// One locally created account plus its data directory, closed over its own
/// `HubApp`: `roles_tests.rs`' own.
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

/// Imports `from`'s whole `scope` into `to`, with the channel object of
/// every message in it, and requires nothing to be rejected. Copied from
/// `roles_tests.rs`.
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

/// Creates a Space as `owner` and has it and every one of `accounts`
/// register the others' account authority. Returns the room.
fn new_space(owner: &TestAccount, accounts: &[&TestAccount], at_ms: u64) -> RoomId {
    let room_id = owner
        .app
        .scoped_rooms()
        .create_space(owner.device(), "Space", at_ms)
        .expect("create space")
        .room_id;
    let mut everyone: Vec<&TestAccount> = vec![owner];
    everyone.extend(accounts.iter().copied());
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
    room_id
}

/// Admits `member` into `owner`'s Space: the owner's invite and `member`'s
/// acceptance, admitted into the owner's store. Consumes
/// `at_ms ..= at_ms + 20`.
fn join(owner: &TestAccount, member: &TestAccount, room_id: RoomId, at_ms: u64) {
    let owner_rooms = owner.app.scoped_rooms();
    let member_rooms = member.app.scoped_rooms();
    let ticket = owner_rooms
        .invite(owner.device(), room_id, member.account_id(), at_ms)
        .expect("invite member");
    import_space(owner, member, room_id);
    let request = member_rooms
        .request_join(member.device(), &ticket, at_ms + 10)
        .expect("build join request");
    let acceptance = member_rooms
        .accept_join(member.device(), &ticket, request, at_ms + 20)
        .expect("member accepts the invite");
    let acceptance_id = acceptance.unsigned.operation_id;
    let report = owner_rooms
        .import_operations(room_id, vec![acceptance], Vec::new())
        .expect("owner imports the acceptance");
    assert!(report.admitted.contains(&acceptance_id), "{report:?}");
}

/// A Space of `owner` and every one of `members`, admitted in order, with
/// the owner's Space scope imported into each at the end. Consumes
/// `at_ms ..= at_ms + 20 + 40 * members.len()`.
fn space_with_members(owner: &TestAccount, members: &[&TestAccount], at_ms: u64) -> RoomId {
    let room_id = new_space(owner, members, at_ms);
    let mut step_ms = at_ms + 20;
    for member in members {
        join(owner, member, room_id, step_ms);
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
    account
        .app
        .scoped_rooms()
        .channels(room_id)
        .expect("list the channels")
        .into_iter()
        .map(|summary| (summary.channel_id, summary.mode))
        .collect()
}

/// How many channels `account`'s summary of `room_id`'s Space counts.
fn channel_count(account: &TestAccount, room_id: RoomId) -> usize {
    account
        .app
        .scoped_rooms()
        .list_spaces()
        .expect("list the Spaces")
        .into_iter()
        .find(|summary| summary.room_id == room_id)
        .expect("the Space is listed")
        .channel_count
}

/// The channel of every channel and writer lane scope `owner`'s device
/// serves `peer` in `room_id` (`sync::visible_scopes_for_peer`).
fn channels_served(
    owner: &TestAccount,
    room_id: RoomId,
    peer: &TestAccount,
) -> BTreeSet<Option<RoomChannelId>> {
    sync::visible_scopes_for_peer(&owner.app, room_id, peer.account_id())
        .expect("compute visibility")
        .into_iter()
        .filter(|scope| scope.kind != RoomScopeKind::SPACE_GOVERNANCE)
        .map(|scope| scope.channel_id)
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

/// Every loss `account` holds with no record in `channel_id` yet, as the
/// loss records' own path decides it (`fetch_loss_state`).
fn unrecorded_losses(
    account: &TestAccount,
    room_id: RoomId,
    channel_id: RoomChannelId,
) -> BTreeSet<(RoomOperationId, AccountId)> {
    let (state, lanes) = account
        .app
        .scoped_rooms()
        .fetch_loss_state(room_id, channel_id)
        .expect("read the channel's loss state");
    state.unrecorded_losses_among(channel_id, &lanes)
}

/// Whether `result` is a refusal with the reducer's own `reason`.
fn is_rejected<T>(result: Result<T, ScopedRoomError>, reason: ScopedRejectReason) -> bool {
    matches!(result, Err(ScopedRoomError::Rejected(actual)) if actual == reason)
}

/// A private channel stays out of the channel list and the Space summary of
/// every member outside it, even one whose store holds the channel's
/// operations and a message in it, and a peer outside it is served none of
/// its scopes; the member it was created for sees it read-write, beside the
/// open channel every member sees.
#[test]
fn members_outside_a_private_channel_never_see_it_in_the_channel_list() {
    let owner = TestAccount::create("s34d-private-owner");
    let bob = TestAccount::create("s34d-private-bob");
    let carol = TestAccount::create("s34d-private-carol");
    let room_id = space_with_members(&owner, &[&bob, &carol], 1_000);
    let owner_rooms = owner.app.scoped_rooms();
    let bob_grantee = member_grantee(&owner, room_id, &bob);
    let staff = owner_rooms
        .create_channel_with_access(
            owner.device(),
            room_id,
            "staff",
            &[(bob_grantee, READ_WRITE)],
            2_000,
        )
        .expect("create a private channel for bob");
    let general = owner_rooms
        .create_channel(owner.device(), room_id, "general", 2_100)
        .expect("create an open channel");
    send(&owner, room_id, staff, "staff only", 2_200);
    for member in [&bob, &carol] {
        import_channel(&owner, member, room_id, staff);
        import_channel(&owner, member, room_id, general);
        import_lane(&owner, member, room_id, staff);
    }

    let both = BTreeMap::from([(staff, READ_WRITE), (general, READ_WRITE)]);
    assert_eq!(listed_channels(&owner, room_id), both);
    assert_eq!(listed_channels(&bob, room_id), both);
    assert_eq!(
        listed_channels(&carol, room_id),
        BTreeMap::from([(general, READ_WRITE)])
    );
    assert_eq!(channel_count(&bob, room_id), 2);
    assert_eq!(channel_count(&carol, room_id), 1);
    assert_eq!(
        channel_contents(&bob, room_id, staff),
        vec![available("staff only")]
    );
    // Before her first opening exchange in the Space, a member's device cannot
    // tell a private channel it was left out of from one whose grant has not
    // arrived yet: the read says so, and still returns no content (SPC-02).
    assert!(
        !carol.app.scoped_room_runtime.room_exchanged(room_id),
        "the fixture has not completed an opening exchange"
    );
    let catching_up = carol.app.scoped_rooms().messages(
        carol.device(),
        room_id,
        staff,
        ScopedMessagePageRequest {
            before: None,
            limit: 50,
        },
    );
    assert!(
        matches!(
            catching_up,
            Err(ScopedProjectionError::Room(
                ScopedRoomError::ChannelCatchingUp { .. }
            ))
        ),
        "carol reads nothing of a channel she is outside of before an exchange: {catching_up:?}"
    );
    carol.app.scoped_room_runtime.note_room_exchanged(room_id);
    let refused = carol.app.scoped_rooms().messages(
        carol.device(),
        room_id,
        staff,
        ScopedMessagePageRequest {
            before: None,
            limit: 50,
        },
    );
    assert!(
        matches!(
            refused,
            Err(ScopedProjectionError::Room(
                ScopedRoomError::NoChannelAccess { .. }
            ))
        ),
        "carol reads nothing of a channel she is outside of: {refused:?}"
    );
    assert_eq!(
        channels_served(&owner, room_id, &bob),
        BTreeSet::from([Some(staff), Some(general)])
    );
    assert_eq!(
        channels_served(&owner, room_id, &carol),
        BTreeSet::from([Some(general)])
    );
}

/// A grant to a role gives every holder of the role the channel (ADR 0055
/// owner decision 32): its batch seals the channel's current epoch to the
/// holder, which then reads what was written before the grant and writes
/// there itself, while a member without the role still sees nothing of the
/// channel.
#[test]
fn a_role_holder_reads_the_channel_once_the_role_grant_seals_it_the_key() {
    let owner = TestAccount::create("s34d-role-owner");
    let bob = TestAccount::create("s34d-role-bob");
    let carol = TestAccount::create("s34d-role-carol");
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
    owner_rooms
        .assign_role(owner.device(), room_id, role_id, bob.account_id(), 1_510)
        .expect("assign it to bob");
    let staff = owner_rooms
        .create_channel_with_access(owner.device(), room_id, "staff", &[], 2_000)
        .expect("create a private channel");
    send(&owner, room_id, staff, "before the grant", 2_010);
    let epoch = current_epoch(&owner, room_id, staff);

    owner_rooms
        .grant_channel_access(
            owner.device(),
            room_id,
            staff,
            RoomChannelAccessGrantee::Role { role_id },
            READ_WRITE,
            2_100,
        )
        .expect("grant the role the channel");
    let owner_staff = space_state(&owner, room_id);
    assert_eq!(
        sealed_accounts(&owner, &owner_staff, epoch),
        BTreeSet::from([owner.account_id(), bob.account_id()]),
        "the grant's batch seals the current epoch to the role's holder alone"
    );
    assert_eq!(
        owner_staff.channel_access(bob.account_id(), staff),
        Some(READ_WRITE)
    );
    assert_eq!(owner_staff.channel_access(carol.account_id(), staff), None);

    for member in [&bob, &carol] {
        import_space(&owner, member, room_id);
        import_channel(&owner, member, room_id, staff);
        import_lane(&owner, member, room_id, staff);
    }
    assert_eq!(
        listed_channels(&bob, room_id),
        BTreeMap::from([(staff, READ_WRITE)])
    );
    assert_eq!(
        channel_contents(&bob, room_id, staff),
        vec![available("before the grant")]
    );
    assert!(listed_channels(&carol, room_id).is_empty());

    send(&bob, room_id, staff, "from bob", 2_200);
    import_lane(&bob, &owner, room_id, staff);
    assert_eq!(
        channel_contents(&owner, room_id, staff),
        vec![available("before the grant"), available("from bob")]
    );
}

/// An open channel reaches a member who joins after it was created through
/// its grant to everyone alone (ADR 0055 plan slice S34d): the join's issuer
/// seals the channel's current epoch to the joiner and grants it nothing, and
/// the joiner reads what was written before it joined and writes there.
#[test]
fn a_grant_to_everyone_gives_a_joiner_the_channel_without_a_member_grant() {
    let owner = TestAccount::create("s34d-everyone-owner");
    let bob = TestAccount::create("s34d-everyone-bob");
    let bob_account = bob.account_id();
    let room_id = new_space(&owner, &[&bob], 1_000);
    let owner_rooms = owner.app.scoped_rooms();
    let general = owner_rooms
        .create_channel(owner.device(), room_id, "general", 1_010)
        .expect("create an open channel");
    send(&owner, room_id, general, "welcome", 1_020);

    join(&owner, &bob, room_id, 1_100);
    owner_rooms
        .seal_open_channels(owner.device(), room_id, bob_account, 1_200)
        .expect("the issuer seals the open channels to the joiner");
    let owner_general = space_state(&owner, room_id);
    let epoch = current_epoch(&owner, room_id, general);
    let sealed = sealed_accounts(&owner, &owner_general, epoch);
    assert!(sealed.contains(&bob_account));
    let granted_to_bob =
        owner_general
            .live_access_grants(general)
            .into_values()
            .any(|(grantee, _)| match grantee {
                RoomChannelAccessGrantee::Member { account_id, .. } => account_id == bob_account,
                _ => false,
            });
    assert!(!granted_to_bob, "the joiner holds no grant of its own");

    import_space(&owner, &bob, room_id);
    import_channel(&owner, &bob, room_id, general);
    import_lane(&owner, &bob, room_id, general);
    assert_eq!(
        listed_channels(&bob, room_id),
        BTreeMap::from([(general, READ_WRITE)])
    );
    assert_eq!(
        channel_contents(&bob, room_id, general),
        vec![available("welcome")]
    );
    send(&bob, room_id, general, "thanks", 1_300);
    import_lane(&bob, &owner, room_id, general);
    assert_eq!(
        channel_contents(&owner, room_id, general),
        vec![available("welcome"), available("thanks")]
    );
}

/// Revoking a member's grant (`CHANNEL_ACCESS_REVOKED`, ADR 0055 owner
/// decisions 32 and 33) is one statement-free record (P-SPACE-AUTHZ): what
/// the member wrote before is kept by its anchor, and the key rotates to the
/// remaining readers: the revoked member's device learns the new epoch but
/// holds no key for it and reads the channel no more, while the others read
/// what came before and after.
#[test]
fn revoking_a_member_grant_states_nothing_and_rotates_the_key() {
    let owner = TestAccount::create("s34d-revoke-owner");
    let bob = TestAccount::create("s34d-revoke-bob");
    let carol = TestAccount::create("s34d-revoke-carol");
    let bob_account = bob.account_id();
    let room_id = space_with_members(&owner, &[&bob, &carol], 1_000);
    let owner_rooms = owner.app.scoped_rooms();
    let bob_grantee = member_grantee(&owner, room_id, &bob);
    let carol_grantee = member_grantee(&owner, room_id, &carol);
    let staff = owner_rooms
        .create_channel_with_access(
            owner.device(),
            room_id,
            "staff",
            &[(bob_grantee, READ_WRITE), (carol_grantee, READ_WRITE)],
            2_000,
        )
        .expect("create a private channel for bob and carol");
    // The keys ride the owner's lane (ADR 0055 plan slice S46a).
    for member in [&bob, &carol] {
        import_channel(&owner, member, room_id, staff);
        import_lane(&owner, member, room_id, staff);
    }
    send(&bob, room_id, staff, "bob before", 2_100);
    import_lane(&bob, &owner, room_id, staff);
    import_lane(&bob, &carol, room_id, staff);
    let replaced = current_epoch(&owner, room_id, staff);
    let bob_grant = space_state(&owner, room_id)
        .live_access_grants(staff)
        .into_iter()
        .find(|(_, (grantee, _))| *grantee == bob_grantee)
        .map(|(grant_id, _)| grant_id)
        .expect("bob's grant is live");

    let revocation = owner_rooms
        .revoke_channel_access(owner.device(), room_id, staff, bob_grant, 3_000)
        .expect("revoke bob's grant");
    let owner_staff = space_state(&owner, room_id);
    assert_eq!(owner_staff.channel_access(bob_account, staff), None);
    assert!(
        owner_staff
            .revocation_record(revocation, staff, bob_account)
            .is_none(),
        "the revocation states nothing in the channel"
    );
    assert!(unrecorded_losses(&owner, room_id, staff).is_empty());
    // The revocation records the loss and hands the rotation to the send
    // path: the batch itself states nothing, so the epoch stays the one bob
    // already holds.
    assert_eq!(
        current_epoch(&owner, room_id, staff),
        replaced,
        "the revoke's batch leaves the rotation to the send path"
    );
    let again = owner_rooms.revoke_channel_access(owner.device(), room_id, staff, bob_grant, 3_010);
    assert!(
        matches!(
            again,
            Err(ScopedRoomError::ChannelAccessGrantNotFound { .. })
        ),
        "a revoked grant is live no more"
    );

    send(&owner, room_id, staff, "after the revoke", 3_100);
    let rotated = current_epoch(&owner, room_id, staff);
    assert_ne!(
        rotated, replaced,
        "the send after the revoke rotates the key"
    );
    let owner_after = space_state(&owner, room_id);
    assert_eq!(
        sealed_accounts(&owner, &owner_after, rotated),
        BTreeSet::from([owner.account_id(), carol.account_id()]),
        "the rotated epoch is sealed to the remaining readers alone"
    );
    for member in [&bob, &carol] {
        import_channel(&owner, member, room_id, staff);
        import_lane(&owner, member, room_id, staff);
    }
    assert_eq!(
        channel_contents(&carol, room_id, staff),
        vec![available("bob before"), available("after the revoke")]
    );
    assert!(listed_channels(&bob, room_id).is_empty());
    // The security property after the lazy rotation: bob holds no key of the
    // epoch "after the revoke" was sealed under and reads no content there.
    let bob_key = bob
        .app
        .scoped_rooms()
        .resolve_channel_epoch_key(room_id, staff, bob.device(), rotated)
        .expect("resolve bob's key for the new epoch");
    assert!(bob_key.is_none(), "no key of the new epoch reached bob");
    assert!(
        !bob.app.scoped_room_runtime.room_exchanged(room_id),
        "the fixture has not completed an opening exchange"
    );
    bob.app.scoped_room_runtime.note_room_exchanged(room_id);
    let refused = bob.app.scoped_rooms().messages(
        bob.device(),
        room_id,
        staff,
        ScopedMessagePageRequest {
            before: None,
            limit: 50,
        },
    );
    assert!(
        matches!(
            refused,
            Err(ScopedProjectionError::Room(
                ScopedRoomError::NoChannelAccess { .. }
            ))
        ),
        "the revoked member reads nothing sent after the revoke: {refused:?}"
    );
}

/// A channel every member reads only (an announcement channel, ADR 0055
/// owner decision 34) refuses a member's send before anything is signed with
/// the reducer's own `ChannelReadOnly`, lists it read-only, and still seals
/// its key to the member, which reads what the owner posts.
#[test]
fn a_read_only_channel_refuses_a_members_send() {
    let owner = TestAccount::create("s34d-read-only-owner");
    let bob = TestAccount::create("s34d-read-only-bob");
    let room_id = space_with_members(&owner, &[&bob], 1_000);
    let news = owner
        .app
        .scoped_rooms()
        .create_channel_with_access(
            owner.device(),
            room_id,
            "news",
            &[(RoomChannelAccessGrantee::Everyone, READ_ONLY)],
            2_000,
        )
        .expect("create an announcement channel");
    import_scope(&owner, &bob, room_id, authoring::space_scope(room_id));
    import_channel(&owner, &bob, room_id, news);
    assert_eq!(
        listed_channels(&bob, room_id),
        BTreeMap::from([(news, READ_ONLY)])
    );
    let news_scope = authoring::channel_scope(room_id, news);
    let channel_operations = || {
        authoring::fetch_scope_operations(bob.app.store(), news_scope)
            .expect("read the channel scope")
            .len()
    };
    let before = channel_operations();
    let refused = bob
        .app
        .scoped_rooms()
        .send_text(bob.device(), room_id, news, "may I?", 2_100);
    assert!(is_rejected(refused, ScopedRejectReason::ChannelReadOnly));
    assert_eq!(channel_operations(), before);

    send(&owner, room_id, news, "news", 2_200);
    import_lane(&owner, &bob, room_id, news);
    assert_eq!(
        channel_contents(&bob, room_id, news),
        vec![available("news")]
    );
}

/// The same refusal [`a_read_only_channel_refuses_a_members_send`] proves
/// for a text-only send holds for a send with attachments too, and just as
/// early: [`super::ScopedRoomUseCases::stage_attachments`] reaches the same
/// `authoring::writing_membership` check right after resolving channel
/// access, before it ever encrypts, imports or pins the attachment's
/// ciphertext -- so the send is refused before anything is staged, signed
/// or committed, not merely before it is signed.
#[tokio::test]
async fn a_read_only_channel_refuses_a_members_attachment_send() {
    let owner = TestAccount::create("s23b2-read-only-owner");
    let bob = TestAccount::create("s23b2-read-only-bob");
    let room_id = space_with_members(&owner, &[&bob], 1_000);
    let news = owner
        .app
        .scoped_rooms()
        .create_channel_with_access(
            owner.device(),
            room_id,
            "news",
            &[(RoomChannelAccessGrantee::Everyone, READ_ONLY)],
            2_000,
        )
        .expect("create an announcement channel");
    import_channel(&owner, &bob, room_id, news);

    let news_scope = authoring::channel_scope(room_id, news);
    let channel_operations = || {
        authoring::fetch_scope_operations(bob.app.store(), news_scope)
            .expect("read the channel scope")
            .len()
    };
    let before = channel_operations();

    let blob_dir = tempfile::tempdir().expect("create a blob directory");
    let blobs = FilesystemBlobStore::load(blob_dir.path())
        .await
        .expect("load a blob store");
    let source_dir = tempfile::tempdir().expect("create a source directory");
    let source_path = source_dir.path().join("proposal.txt");
    std::fs::write(&source_path, b"may I attach this?").expect("write a test source file");
    let attachment = ScopedOutgoingAttachment {
        source_path,
        file_name: ContentFileName::new("proposal.txt".to_owned()).unwrap(),
        media_type: ContentType::new("text/plain".to_owned()).unwrap(),
    };

    let refused = bob
        .app
        .scoped_rooms()
        .send_with_attachments(
            bob.device(),
            &blobs,
            room_id,
            news,
            "may I?",
            vec![attachment],
            2_100,
        )
        .await;
    assert!(is_rejected(refused, ScopedRejectReason::ChannelReadOnly));
    assert_eq!(channel_operations(), before);
}

/// Every channel access use case refuses, before anything is signed, what
/// the reducer would refuse or leave without effect: a grant by a member
/// without `manage_channels`, a second grant to a grantee a live grant
/// names, a grant to a role that does not stand, a revoke naming no live
/// grant and a channel naming one grantee twice.
#[test]
fn channel_access_use_cases_refuse_before_signing() {
    let owner = TestAccount::create("s34d-refuse-owner");
    let bob = TestAccount::create("s34d-refuse-bob");
    let room_id = space_with_members(&owner, &[&bob], 1_000);
    let owner_rooms = owner.app.scoped_rooms();
    let general = owner_rooms
        .create_channel(owner.device(), room_id, "general", 2_000)
        .expect("create an open channel");
    import_channel(&owner, &bob, room_id, general);
    let general_scope = authoring::channel_scope(room_id, general);
    let operation_count = |account: &TestAccount| {
        authoring::fetch_scope_operations(account.app.store(), general_scope)
            .expect("read the channel scope")
            .len()
    };
    let owner_before = operation_count(&owner);
    let bob_before = operation_count(&bob);
    let everyone = RoomChannelAccessGrantee::Everyone;

    let by_bob = bob.app.scoped_rooms().grant_channel_access(
        bob.device(),
        room_id,
        general,
        everyone,
        READ_ONLY,
        2_100,
    );
    assert!(is_rejected(
        by_bob,
        ScopedRejectReason::ChannelAccessGrantPermissionDenied
    ));
    let repeated = owner_rooms.grant_channel_access(
        owner.device(),
        room_id,
        general,
        everyone,
        READ_WRITE,
        2_110,
    );
    assert!(is_rejected(
        repeated,
        ScopedRejectReason::ChannelAccessAlreadyGranted
    ));
    let unknown_role = RoomOperationId::from_bytes([9; 32]);
    let to_unknown_role = owner_rooms.grant_channel_access(
        owner.device(),
        room_id,
        general,
        RoomChannelAccessGrantee::Role {
            role_id: unknown_role,
        },
        READ_WRITE,
        2_120,
    );
    assert!(matches!(
        to_unknown_role,
        Err(ScopedRoomError::RoleNotFound { role_id, .. }) if role_id == unknown_role
    ));
    let unknown_revoke =
        owner_rooms.revoke_channel_access(owner.device(), room_id, general, unknown_role, 2_130);
    assert!(matches!(
        unknown_revoke,
        Err(ScopedRoomError::ChannelAccessGrantNotFound { .. })
    ));
    let bob_grantee = member_grantee(&owner, room_id, &bob);
    let twice = owner_rooms.create_channel_with_access(
        owner.device(),
        room_id,
        "twice",
        &[(bob_grantee, READ_WRITE), (bob_grantee, READ_ONLY)],
        2_140,
    );
    assert!(is_rejected(
        twice,
        ScopedRejectReason::ChannelAccessAlreadyGranted
    ));
    assert_eq!(operation_count(&owner), owner_before);
    assert_eq!(operation_count(&bob), bob_before);
    assert_eq!(
        listed_channels(&owner, room_id),
        BTreeMap::from([(general, READ_WRITE)])
    );
}

#[test]
fn replacement_refuses_self_lockout_before_revoking_and_allows_independent_access() {
    let owner = TestAccount::create("replacement-owner");
    let manager = TestAccount::create("replacement-manager");
    let room = space_with_members(&owner, &[&manager], 1_000);
    let rooms = owner.app.scoped_rooms();
    let role = rooms
        .define_role(
            owner.device(),
            room,
            "Manager",
            RoomPermissions::MANAGE_CHANNELS,
            Default::default(),
            2_000,
        )
        .unwrap();
    rooms
        .assign_role(owner.device(), room, role, manager.account_id(), 2_100)
        .unwrap();
    let channel = rooms
        .create_channel(owner.device(), room, "general", 2_200)
        .unwrap();
    import_space(&owner, &manager, room);
    import_channel(&owner, &manager, room, channel);
    let state = space_state(&manager, room);
    let grants = state.live_access_grants(channel);
    let everyone = *grants
        .iter()
        .find(|(_, (grantee, _))| *grantee == RoomChannelAccessGrantee::Everyone)
        .unwrap()
        .0;
    let scope = authoring::channel_scope(room, channel);
    let before = authoring::fetch_scope_operations(manager.app.store(), scope)
        .unwrap()
        .len();
    assert!(matches!(
        manager.app.scoped_rooms().replace_channel_access(
            manager.device(),
            room,
            channel,
            everyone,
            READ_ONLY,
            None,
            2_300
        ),
        Err(ScopedRoomError::NoChannelAccess { .. })
    ));
    assert_eq!(
        space_state(&manager, room).live_access_grants(channel),
        grants
    );
    assert_eq!(
        authoring::fetch_scope_operations(manager.app.store(), scope)
            .unwrap()
            .len(),
        before
    );
    rooms
        .grant_channel_access(
            owner.device(),
            room,
            channel,
            member_grantee(&owner, room, &manager),
            READ_WRITE,
            2_400,
        )
        .unwrap();
    import_channel(&owner, &manager, room, channel);
    manager
        .app
        .scoped_rooms()
        .replace_channel_access(
            manager.device(),
            room,
            channel,
            everyone,
            READ_ONLY,
            None,
            2_500,
        )
        .unwrap();
    let after = space_state(&manager, room).live_access_grants(channel);
    assert!(!after.contains_key(&everyone));
    assert!(after.values().any(
        |(grantee, mode)| *grantee == RoomChannelAccessGrantee::Everyone && *mode == READ_ONLY
    ));
    assert_eq!(
        space_state(&manager, room).channel_access(manager.account_id(), channel),
        Some(READ_WRITE)
    );
}
