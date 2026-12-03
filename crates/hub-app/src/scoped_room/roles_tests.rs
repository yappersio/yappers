//! In-process tests for ADR 0055 plan slice S33b: the role and Admin use
//! cases on [`super::ScopedRoomUseCases`], their refusals, what the
//! projection shows of roles, and a kick by a moderator whose role gives it
//! `kick` alone -- the channel records it writes, and a `manage_channels`
//! holder's device completing the one it could not -- and, for plan slice
//! S34a, the channel records every role and Admin revocation carries: what
//! a demoted moderator did in a channel before and after, an Admin removal
//! recorded in every channel, and a role loss its author could not see
//! completed by a `manage_channels` holder's next send -- and, for plan slice
//! S38, the ownership transfer: its refusals, the new owner appointing an
//! Admin where the old one cannot, three devices converging on the owner
//! whatever order they admit the chain of transfers in, and a lagging
//! moderator's kick of the new owner, which has no effect anywhere.
//!
//! Every test moves data between accounts with
//! [`super::ScopedRoomUseCases::import_operations`], exactly like most of
//! `denial_tests.rs`, so every admission step is explicit and two operations
//! are made concurrent by withholding each side's scope from the other until
//! both are authored; no session runs, so every test authors against small
//! constants. `TestAccount` and the fixtures are trimmed copies of
//! `denial_tests.rs`' and `projection_tests.rs`' own, per their doc comments
//! about copying rather than sharing helpers across sibling test modules.

use std::{collections::BTreeSet, sync::Arc};

use hub_core::{
    channel_object::derive_channel_object_commitment_digest,
    channel_publication::decode_scoped_channel_publication,
    ids::{AccountId, ChannelKeyEpochId, RoomChannelId, RoomId, RoomOperationId},
    room_channel::RoomChannelName,
    room_operation::RoomOperationKind,
    room_permissions::RoomPermissions,
    room_scope::RoomScopeIdBody,
    room_scoped_control::{
        RoomChannelAccessGrantee, RoomChannelAccessMode, RoomIconId, RoomRoleColor,
    },
};
use hub_crypto::{DeviceKeyBundle, VaultPassword};
use hub_room::{GovernanceState, ScopedRejectReason};
use hub_store::LocalIdentity;

use crate::{HubApp, InitialVaultProtector, StateInvalidationScope, UnlockedLocalDevice};

use super::{
    ScopedAdmissionReport, ScopedChannelNeighbors, ScopedMessageContent, ScopedMessagePageRequest,
    ScopedRoleLook, ScopedRoleSummary, ScopedRoomError, ScopedSpaceMember, ScopedSpaceSummary,
    authoring,
    denial::LOSS_BATCH_LIMIT,
    governance,
    registry::{ScopedAdmissionPath, ScopedLiveAdmission, ScopedLiveOperation},
};

/// One locally created account plus its data directory, closed over its own
/// `HubApp`: `projection_tests.rs`' own, trimmed.
struct TestAccount {
    _dir: tempfile::TempDir,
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
            _dir: dir,
            app,
            identity,
            unlocked,
            password: password.to_owned(),
        }
    }

    fn device(&self) -> &DeviceKeyBundle {
        self.unlocked.signing_device()
    }

    /// The account's root, unlocked with its password: the ceremony an
    /// ownership offer or acceptance asks for (ADR 0063 F7).
    fn root(&self) -> hub_crypto::RootVaultSession {
        self.app
            .store()
            .vault()
            .unlock_root_password(
                hub_store::VaultKey::new(self.account_id(), hub_crypto::VaultRecordKind::Root),
                &VaultPassword::new(&self.password),
                1_000,
            )
            .expect("unlock the account root")
    }

    fn account_id(&self) -> AccountId {
        self.identity.account_id()
    }
}

/// Imports `from`'s whole `scope` into `to`, with the channel object of
/// every message in it, and requires nothing to be rejected. Copied from
/// `denial_tests.rs`.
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

/// Imports `from`'s whole Space scope into `to`.
fn import_space(from: &TestAccount, to: &TestAccount, room_id: RoomId) {
    import_scope(from, to, room_id, authoring::space_scope(room_id));
}

/// `owner` offers the Space to `heir`, which accepts on its own device
/// (ADR 0063), and both hold the handover. Returns the acceptance.
fn hand_over(owner: &TestAccount, heir: &TestAccount, room_id: RoomId, at: u64) -> RoomOperationId {
    let offer = owner
        .app
        .scoped_rooms()
        .offer_ownership(
            owner.device(),
            owner.root().root(),
            room_id,
            heir.account_id(),
            at,
        )
        .expect("the owner offers the Space");
    import_space(owner, heir, room_id);
    let acceptance = heir
        .app
        .scoped_rooms()
        .accept_ownership(heir.device(), heir.root().root(), room_id, offer, at + 5)
        .expect("the heir accepts the Space");
    import_space(heir, owner, room_id);
    acceptance
}

/// Creates a Space and its channel `general` as `owner`, then admits every
/// account in `members` as a member holding access to that channel, and
/// finally imports the owner's Space and channel scopes into every member.
/// Every pair registers the other's account authority first. `denial_tests.rs`'
/// own fixture, on this file's synchronous accounts. Consumes
/// `base_ms ..= base_ms + 20 + 40 * members.len()`.
fn room_with_members(
    owner: &TestAccount,
    members: &[&TestAccount],
    base_ms: u64,
) -> (RoomId, RoomChannelId) {
    let owner_rooms = owner.app.scoped_rooms();
    let room_id = owner_rooms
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
    let channel_id = owner_rooms
        .create_channel(owner.device(), room_id, "general", base_ms + 10)
        .expect("create channel");

    let mut step_ms = base_ms + 20;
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
        let report = owner_rooms
            .import_operations(room_id, vec![acceptance.clone()], Vec::new())
            .expect("owner imports the acceptance");
        assert!(
            report.admitted.contains(&acceptance.unsigned.operation_id),
            "{report:?}"
        );
        owner_rooms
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
    // The channel's keys ride the owner's lane (ADR 0055 plan slice S46a).
    let owner_lane = lane_of(owner, room_id, channel_id, owner.account_id());
    for member in members {
        import_space(owner, member, room_id);
        import_scope(
            owner,
            member,
            room_id,
            authoring::channel_scope(room_id, channel_id),
        );
        import_scope(owner, member, room_id, owner_lane);
    }
    (room_id, channel_id)
}

/// Creates private channel `name` as `owner` (ADR 0055 plan slice S34d),
/// grants it to every one of `members` and imports it into each. Consumes
/// `at_ms ..= at_ms + 10`.
fn channel_for(
    owner: &TestAccount,
    members: &[&TestAccount],
    room_id: RoomId,
    name: &str,
    at_ms: u64,
) -> RoomChannelId {
    let owner_rooms = owner.app.scoped_rooms();
    let channel_id = owner_rooms
        .create_channel_with_access(owner.device(), room_id, name, &[], at_ms)
        .expect("create a private channel");
    let state = space_state(owner, room_id);
    for member in members {
        let account_id = member.account_id();
        let membership = state.membership(account_id).expect("a current member");
        owner_rooms
            .grant_channel_access(
                owner.device(),
                room_id,
                channel_id,
                RoomChannelAccessGrantee::Member {
                    account_id,
                    membership_operation_id: membership,
                },
                RoomChannelAccessMode::READ_WRITE,
                at_ms + 10,
            )
            .expect("grant channel access");
    }
    let owner_lane = lane_of(owner, room_id, channel_id, owner.account_id());
    for member in members {
        import_scope(
            owner,
            member,
            room_id,
            authoring::channel_scope(room_id, channel_id),
        );
        import_scope(owner, member, room_id, owner_lane);
    }
    channel_id
}

fn space_state(account: &TestAccount, room_id: RoomId) -> Arc<GovernanceState> {
    governance::state(&account.app, room_id).expect("read the Space's governance")
}

fn space_operation_count(account: &TestAccount, room_id: RoomId) -> usize {
    authoring::fetch_scope_operations(account.app.store(), authoring::space_scope(room_id))
        .expect("read the Space scope")
        .len()
}

fn channel_operation_count(
    account: &TestAccount,
    room_id: RoomId,
    channel_id: RoomChannelId,
) -> usize {
    authoring::fetch_scope_operations(
        account.app.store(),
        authoring::channel_scope(room_id, channel_id),
    )
    .expect("read the channel scope")
    .len()
}

/// `subject`'s writer lane in `channel_id`, under the membership
/// incarnation `account` sees it write under there (ADR 0055 plan slice
/// S34b).
fn lane_of(
    account: &TestAccount,
    room_id: RoomId,
    channel_id: RoomChannelId,
    subject: AccountId,
) -> RoomScopeIdBody {
    let membership = space_state(account, room_id)
        .channel_lane_basis(channel_id, subject)
        .expect("the subject holds channel access");
    authoring::writer_scope(room_id, channel_id, subject, membership)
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

/// `channel_id`'s current key epoch, as `account` sees it.
fn current_epoch(
    account: &TestAccount,
    room_id: RoomId,
    channel_id: RoomChannelId,
) -> Option<ChannelKeyEpochId> {
    account
        .app
        .scoped_rooms()
        .channel_current_epoch_id(room_id, channel_id)
        .expect("read the channel's current epoch")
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

/// `account`'s own summary of `room_id`'s Space.
fn summary_of(account: &TestAccount, room_id: RoomId) -> ScopedSpaceSummary {
    account
        .app
        .scoped_rooms()
        .list_spaces()
        .expect("list the Spaces")
        .into_iter()
        .find(|summary| summary.room_id == room_id)
        .expect("the Space is listed")
}

/// `subject` as `account`'s member list of `room_id` shows it.
fn member_of(account: &TestAccount, room_id: RoomId, subject: AccountId) -> ScopedSpaceMember {
    account
        .app
        .scoped_rooms()
        .space_members(room_id)
        .expect("list the Space's members")
        .into_iter()
        .find(|member| member.account_id == subject)
        .expect("the subject is listed")
}

fn roles_of(account: &TestAccount, room_id: RoomId) -> Vec<ScopedRoleSummary> {
    GovernanceState::take_member_visits_for_test();
    let roles = account
        .app
        .scoped_rooms()
        .space_roles(room_id)
        .expect("list the Space's roles");
    assert_eq!(
        GovernanceState::take_member_visits_for_test(),
        0,
        "Roles must not walk the roster"
    );
    roles
}

fn role_name(name: &str) -> RoomChannelName {
    RoomChannelName::new(name.to_owned()).expect("a valid role name")
}

/// Whether `result` is a refusal with the reducer's own `reason`.
fn is_rejected<T>(result: Result<T, ScopedRoomError>, reason: ScopedRejectReason) -> bool {
    matches!(result, Err(ScopedRoomError::Rejected(actual)) if actual == reason)
}

/// Whether `result` refuses `account_id` as no member of the Space.
fn is_not_member<T>(result: Result<T, ScopedRoomError>, account_id: AccountId) -> bool {
    matches!(
        result,
        Err(ScopedRoomError::NotSpaceMember { account_id: refused, .. }) if refused == account_id
    )
}

/// Whether `result` refuses `role_id` as no role that stands.
fn is_role_not_found<T>(result: Result<T, ScopedRoomError>, role_id: RoomOperationId) -> bool {
    matches!(
        result,
        Err(ScopedRoomError::RoleNotFound { role_id: refused, .. }) if refused == role_id
    )
}

/// Defines `Managers` -- `manage_roles` and `kick` -- as `owner`, assigns it
/// to `manager` and imports the Space scope into every one of `members`.
/// Returns the role's id. Consumes `at_ms ..= at_ms + 10`.
fn make_manager(
    owner: &TestAccount,
    manager: &TestAccount,
    members: &[&TestAccount],
    room_id: RoomId,
    at_ms: u64,
) -> RoomOperationId {
    let owner_rooms = owner.app.scoped_rooms();
    let managers = owner_rooms
        .define_role(
            owner.device(),
            room_id,
            "Managers",
            RoomPermissions::MANAGE_ROLES.union(RoomPermissions::KICK),
            Default::default(),
            at_ms,
        )
        .expect("define the managers' role");
    owner_rooms
        .assign_role(
            owner.device(),
            room_id,
            managers,
            manager.account_id(),
            at_ms + 10,
        )
        .expect("assign it to the manager");
    for member in members {
        import_space(owner, member, room_id);
    }
    managers
}

/// Defines `Moderators` -- `kick` alone -- as `owner`, assigns it to
/// `moderator` and imports the Space scope into it: a moderator without
/// `manage_channels`. Consumes `at_ms ..= at_ms + 10`.
fn make_moderator(owner: &TestAccount, moderator: &TestAccount, room_id: RoomId, at_ms: u64) {
    let owner_rooms = owner.app.scoped_rooms();
    let moderators = owner_rooms
        .define_role(
            owner.device(),
            room_id,
            "Moderators",
            RoomPermissions::KICK,
            Default::default(),
            at_ms,
        )
        .expect("define the moderators' role");
    owner_rooms
        .assign_role(
            owner.device(),
            room_id,
            moderators,
            moderator.account_id(),
            at_ms + 10,
        )
        .expect("assign it to the moderator");
    import_space(owner, moderator, room_id);
}

/// The owner defines, updates and deletes roles, and every member lists the
/// ones that stand in the order they were defined, with their current names
/// and masks and how many members hold each.
#[test]
fn roles_are_defined_updated_deleted_and_listed_in_definition_order() {
    let owner = TestAccount::create("s33b-list-owner");
    let bob = TestAccount::create("s33b-list-bob");
    let bob_account = bob.account_id();
    let (room_id, _) = room_with_members(&owner, &[&bob], 1_000);
    let owner_rooms = owner.app.scoped_rooms();
    let device = owner.device();
    let kick = RoomPermissions::KICK;
    let invite = RoomPermissions::INVITE;
    let kick_and_ban = kick.union(RoomPermissions::BAN);
    assert!(roles_of(&owner, room_id).is_empty());

    let helpers = owner_rooms
        .define_role(device, room_id, "Helpers", kick, Default::default(), 2_000)
        .expect("define helpers");
    let greeters = owner_rooms
        .define_role(
            device,
            room_id,
            "Greeters",
            invite,
            Default::default(),
            2_010,
        )
        .expect("define greeters");
    let scribes = owner_rooms
        .define_role(
            device,
            room_id,
            "Scribes",
            RoomPermissions::NONE,
            Default::default(),
            2_020,
        )
        .expect("define scribes");
    owner_rooms
        .assign_role(device, room_id, greeters, bob_account, 2_030)
        .expect("assign greeters to bob");
    assert_eq!(
        roles_of(&owner, room_id),
        vec![
            ScopedRoleSummary {
                role_id: helpers,
                name: role_name("Helpers"),
                permissions: kick,
                color: None,
                badge: None,
                hoist: false,
                member_count: 0,
            },
            ScopedRoleSummary {
                role_id: greeters,
                name: role_name("Greeters"),
                permissions: invite,
                color: None,
                badge: None,
                hoist: false,
                member_count: 1,
            },
            ScopedRoleSummary {
                role_id: scribes,
                name: role_name("Scribes"),
                permissions: RoomPermissions::NONE,
                color: None,
                badge: None,
                hoist: false,
                member_count: 0,
            },
        ]
    );

    let update = owner_rooms
        .update_role(
            device,
            room_id,
            helpers,
            "Moderators",
            kick_and_ban,
            Default::default(),
            2_040,
        )
        .expect("update helpers");
    assert_ne!(update, helpers, "an update is its own operation");
    owner_rooms
        .delete_role(device, room_id, greeters, 2_050)
        .expect("delete greeters");
    let listed = vec![
        ScopedRoleSummary {
            role_id: helpers,
            name: role_name("Moderators"),
            permissions: kick_and_ban,
            color: None,
            badge: None,
            hoist: false,
            member_count: 0,
        },
        ScopedRoleSummary {
            role_id: scribes,
            name: role_name("Scribes"),
            permissions: RoomPermissions::NONE,
            color: None,
            badge: None,
            hoist: false,
            member_count: 0,
        },
    ];
    assert_eq!(roles_of(&owner, room_id), listed);

    import_space(&owner, &bob, room_id);
    assert_eq!(roles_of(&bob, room_id), listed);
    assert!(member_of(&bob, room_id, bob_account).role_ids.is_empty());
}

/// Test round 1, T10: a role's look -- colour, badge and hoist -- is what
/// its definition or latest update states, and an update stating none of it
/// clears it; every member's device lists the same.
#[test]
fn a_role_look_is_defined_updated_and_cleared() {
    let owner = TestAccount::create("t10-look-owner");
    let bob = TestAccount::create("t10-look-bob");
    let (room_id, _) = room_with_members(&owner, &[&bob], 1_000);
    let owner_rooms = owner.app.scoped_rooms();
    let device = owner.device();
    let kick = RoomPermissions::KICK;
    let styled = ScopedRoleLook {
        color: Some(RoomRoleColor::new(0x3498DB).expect("a colour")),
        badge: Some(RoomIconId::new("crossed-swords".to_owned()).expect("an icon id")),
        hoist: true,
    };
    let look_of = |account: &TestAccount| {
        let role = roles_of(account, room_id)
            .pop()
            .expect("the role is listed");
        ScopedRoleLook {
            color: role.color,
            badge: role.badge,
            hoist: role.hoist,
        }
    };

    let role_id = owner_rooms
        .define_role(device, room_id, "Guards", kick, styled.clone(), 2_000)
        .expect("define a styled role");
    assert_eq!(look_of(&owner), styled);
    import_space(&owner, &bob, room_id);
    assert_eq!(look_of(&bob), styled);

    let recoloured = ScopedRoleLook {
        color: Some(RoomRoleColor::new(0xE74C3C).expect("a colour")),
        hoist: false,
        ..styled.clone()
    };
    owner_rooms
        .update_role(
            device,
            room_id,
            role_id,
            "Guards",
            kick,
            recoloured.clone(),
            2_010,
        )
        .expect("recolour the role");
    assert_eq!(look_of(&owner), recoloured);

    owner_rooms
        .update_role(
            device,
            room_id,
            role_id,
            "Guards",
            kick,
            ScopedRoleLook::default(),
            2_020,
        )
        .expect("clear the look");
    assert_eq!(look_of(&owner), ScopedRoleLook::default());
    import_space(&owner, &bob, room_id);
    assert_eq!(look_of(&bob), ScopedRoleLook::default());
}

/// Test round 1, T10: a member's roles are listed in the Space's role order,
/// the order `space_roles` lists them in -- by definition, the first defined
/// highest -- whatever their ids, so the first is its top role; the roles
/// list carries each role's hoist, from which the member list groups a
/// member under its first hoisted role.
#[test]
fn a_members_roles_are_listed_in_role_order_with_the_hoisted_one_found() {
    let owner = TestAccount::create("t10-order-owner");
    let bob = TestAccount::create("t10-order-bob");
    let bob_account = bob.account_id();
    let (room_id, _) = room_with_members(&owner, &[&bob], 1_000);
    let owner_rooms = owner.app.scoped_rooms();
    let device = owner.device();
    let hoisted = ScopedRoleLook {
        hoist: true,
        ..ScopedRoleLook::default()
    };
    let mut defined = Vec::new();
    for (index, name) in ["First", "Second", "Third", "Fourth"]
        .into_iter()
        .enumerate()
    {
        let look = if index == 2 {
            hoisted.clone()
        } else {
            ScopedRoleLook::default()
        };
        let at_ms = 2_000 + 10 * u64::try_from(index).expect("an index");
        let role_id = owner_rooms
            .define_role(device, room_id, name, RoomPermissions::NONE, look, at_ms)
            .expect("define the role");
        defined.push(role_id);
    }
    // Assigned in reverse, so neither the assignment order nor the ids'
    // order gives the listed one.
    for (offset, role_id) in defined.iter().rev().enumerate() {
        let at_ms = 2_100 + 10 * u64::try_from(offset).expect("an offset");
        owner_rooms
            .assign_role(device, room_id, *role_id, bob_account, at_ms)
            .expect("assign the role to bob");
    }

    let roles = roles_of(&owner, room_id);
    let listed: Vec<RoomOperationId> = roles.iter().map(|role| role.role_id).collect();
    assert_eq!(listed, defined);
    let member = member_of(&owner, room_id, bob_account);
    assert_eq!(member.role_ids, defined);
    let hoisted_role = member.role_ids.iter().find(|role_id| {
        roles
            .iter()
            .any(|role| role.role_id == **role_id && role.hoist)
    });
    assert_eq!(hoisted_role, Some(&defined[2]));

    // Another member's device lists them in the same order.
    import_space(&owner, &bob, room_id);
    assert_eq!(member_of(&bob, room_id, bob_account).role_ids, defined);

    // A deleted role leaves the order, and the rest keep theirs.
    owner_rooms
        .delete_role(device, room_id, defined[0], 2_200)
        .expect("delete the first role");
    assert_eq!(
        member_of(&owner, room_id, bob_account).role_ids,
        defined[1..].to_vec()
    );
}

/// An assignment gives its subject the role's bits beside the Space's
/// default mask -- in the subject's own Space summary and in every member
/// list -- and an unassignment takes them back. Each wakes the author's
/// Space list and Space queries, and the subject's Space list once its
/// device admits it; each is refused when it would change nothing.
#[test]
fn summary_permissions_follow_an_assignment_and_an_unassignment() {
    let owner = TestAccount::create("s33b-assign-owner");
    let bob = TestAccount::create("s33b-assign-bob");
    let bob_account = bob.account_id();
    let (room_id, _) = room_with_members(&owner, &[&bob], 1_000);
    let owner_rooms = owner.app.scoped_rooms();
    let device = owner.device();
    let default = authoring::DEFAULT_MEMBER_PERMISSIONS;
    let owner_summary = summary_of(&owner, room_id);
    assert_eq!(owner_summary.permissions, RoomPermissions::ALL_ASSIGNABLE);
    assert!(!owner_summary.is_admin);
    assert_eq!(summary_of(&bob, room_id).permissions, default);

    let kickers = owner_rooms
        .define_role(
            device,
            room_id,
            "Kickers",
            RoomPermissions::KICK,
            Default::default(),
            2_000,
        )
        .expect("define kickers");
    let mut owner_invalidations = owner.app.subscribe_state_invalidations();
    let assignment = owner_rooms
        .assign_role(device, room_id, kickers, bob_account, 2_010)
        .expect("assign kickers to bob");
    let published = owner_invalidations
        .try_recv()
        .expect("the assignment's invalidation");
    assert_eq!(
        published.scopes.as_ref(),
        &[
            StateInvalidationScope::SpaceList,
            StateInvalidationScope::Space { room_id },
            // ADR 0063: the role read carries the open ownership offers, so every role write wakes it.
            StateInvalidationScope::SpaceRoles { room_id },
        ]
    );
    let owner_state = space_state(&owner, room_id);
    assert_eq!(
        owner_state.role_assignments(bob_account, kickers),
        BTreeSet::from([assignment])
    );
    let bob_seen_by_owner = member_of(&owner, room_id, bob_account);
    assert_eq!(bob_seen_by_owner.role_ids, vec![kickers]);
    assert!(!bob_seen_by_owner.is_admin);

    let mut bob_invalidations = bob.app.subscribe_state_invalidations();
    import_space(&owner, &bob, room_id);
    assert_eq!(
        bob_invalidations.try_recv().unwrap().scopes.as_ref(),
        &[StateInvalidationScope::SpaceReports { room_id }]
    );
    let bob_published = bob_invalidations
        .try_recv()
        .expect("the admitted assignment's invalidation");
    assert_eq!(
        bob_published.scopes.as_ref(),
        &[
            StateInvalidationScope::SpaceList,
            StateInvalidationScope::SpaceDashboard { room_id }
        ]
    );
    assert_eq!(
        summary_of(&bob, room_id).permissions,
        default.union(RoomPermissions::KICK)
    );
    assert!(matches!(
        owner_rooms.assign_role(device, room_id, kickers, bob_account, 2_020),
        Err(ScopedRoomError::RoleAlreadyAssigned { account_id, .. }) if account_id == bob_account
    ));

    let removals = owner_rooms
        .unassign_role(device, room_id, kickers, bob_account, 2_030)
        .expect("unassign kickers from bob");
    assert_eq!(removals.len(), 1);
    assert!(member_of(&owner, room_id, bob_account).role_ids.is_empty());
    import_space(&owner, &bob, room_id);
    assert_eq!(summary_of(&bob, room_id).permissions, default);
    assert!(matches!(
        owner_rooms.unassign_role(device, room_id, kickers, bob_account, 2_040),
        Err(ScopedRoomError::RoleNotAssigned { account_id, .. }) if account_id == bob_account
    ));
}

/// Design 3.2: a regular Space's default member mask lets a plain member use
/// the soundboard, while managing its sounds stays a role or owner grant.
#[test]
fn a_regular_space_member_gets_use_soundboard_by_default() {
    let owner = TestAccount::create("snd-default-owner");
    let bob = TestAccount::create("snd-default-bob");
    let (room_id, _) = room_with_members(&owner, &[&bob], 1_000);
    let permissions = summary_of(&bob, room_id).permissions;
    assert!(permissions.contains(RoomPermissions::USE_SOUNDBOARD));
    assert!(!permissions.contains(RoomPermissions::MANAGE_SOUNDS));
}

#[test]
fn role_changes_preserve_space_list_in_addition_to_report_access_events() {
    let owner = TestAccount::create("report-scope-owner");
    let bob = TestAccount::create("report-scope-bob");
    let (room_id, _) = room_with_members(&owner, &[&bob], 1000);
    let rooms = owner.app.scoped_rooms();
    let device = owner.device();
    let peer = bob.account_id();
    let mut assigned = Vec::new();
    let mut events = bob.app.subscribe_state_invalidations();
    let cases = [
        ("Channels", RoomPermissions::MANAGE_CHANNELS, false),
        ("Kickers", RoomPermissions::KICK, true),
    ];
    for (index, (name, mask, gains_access)) in cases.into_iter().enumerate() {
        let at = 2000 + index as u64 * 10;
        let role = rooms
            .define_role(device, room_id, name, mask, Default::default(), at)
            .unwrap();
        rooms
            .assign_role(device, room_id, role, peer, at + 1)
            .unwrap();
        assigned.push(role);
        import_space(&owner, &bob, room_id);
        let actual: Vec<_> = std::iter::from_fn(|| events.try_recv().ok())
            .map(|event| event.scopes.as_ref().to_vec())
            .collect();
        let mut expected = vec![
            vec![
                StateInvalidationScope::SpaceList,
                StateInvalidationScope::SpaceDashboard { room_id },
            ],
            // B4: a role record publishes its part beside the whole Space (S1).
            vec![
                StateInvalidationScope::Space { room_id },
                StateInvalidationScope::SpaceRoles { room_id },
            ],
        ];
        if gains_access {
            expected.insert(0, vec![StateInvalidationScope::SpaceReports { room_id }]);
        }
        assert_eq!(actual, expected);
    }
    rooms
        .unassign_role(device, room_id, assigned[0], peer, 2030)
        .unwrap();
    import_space(&owner, &bob, room_id);
    let actual: Vec<_> = std::iter::from_fn(|| events.try_recv().ok())
        .map(|event| event.scopes.as_ref().to_vec())
        .collect();
    assert_eq!(
        actual,
        vec![
            vec![
                StateInvalidationScope::SpaceList,
                StateInvalidationScope::SpaceDashboard { room_id }
            ],
            vec![
                StateInvalidationScope::Space { room_id },
                StateInvalidationScope::SpaceRoles { room_id }
            ]
        ]
    );
}

/// Only the owner appoints a system Admin -- every assignable bit, in its
/// own summary and in every member list -- and removes one: each is refused
/// when it would change nothing, the owner is never appointed, and any other
/// member is refused both.
#[test]
fn only_the_owner_appoints_and_removes_an_admin() {
    let owner = TestAccount::create("s33b-admin-owner");
    let bob = TestAccount::create("s33b-admin-bob");
    let carol = TestAccount::create("s33b-admin-carol");
    let owner_account = owner.account_id();
    let bob_account = bob.account_id();
    let (room_id, _) = room_with_members(&owner, &[&bob, &carol], 1_000);
    let owner_rooms = owner.app.scoped_rooms();
    let carol_rooms = carol.app.scoped_rooms();
    let device = owner.device();
    let owner_only = ScopedRejectReason::AdminPermissionDenied;
    assert!(is_rejected(
        carol_rooms.appoint_admin(carol.device(), room_id, bob_account, 2_000),
        owner_only
    ));

    let appointment = owner_rooms
        .appoint_admin(device, room_id, bob_account, 2_010)
        .expect("appoint bob");
    let owner_state = space_state(&owner, room_id);
    assert_eq!(
        owner_state.admin_appointments(bob_account),
        BTreeSet::from([appointment])
    );
    assert!(member_of(&owner, room_id, bob_account).is_admin);
    assert!(!member_of(&owner, room_id, owner_account).is_admin);
    import_space(&owner, &bob, room_id);
    let bob_summary = summary_of(&bob, room_id);
    assert!(bob_summary.is_admin);
    assert_eq!(bob_summary.permissions, RoomPermissions::ALL_ASSIGNABLE);
    assert!(matches!(
        owner_rooms.appoint_admin(device, room_id, bob_account, 2_020),
        Err(ScopedRoomError::AlreadyAdmin { account_id, .. }) if account_id == bob_account
    ));
    assert!(is_rejected(
        owner_rooms.appoint_admin(device, room_id, owner_account, 2_030),
        ScopedRejectReason::PrivilegedSubject
    ));
    import_space(&owner, &carol, room_id);
    assert!(is_rejected(
        carol_rooms.remove_admin(carol.device(), room_id, bob_account, 2_040),
        owner_only
    ));

    let removals = owner_rooms
        .remove_admin(device, room_id, bob_account, 2_050)
        .expect("remove bob's appointment");
    assert_eq!(removals.len(), 1);
    assert!(!member_of(&owner, room_id, bob_account).is_admin);
    import_space(&owner, &bob, room_id);
    let bob_summary = summary_of(&bob, room_id);
    assert!(!bob_summary.is_admin);
    assert_eq!(
        bob_summary.permissions,
        authoring::DEFAULT_MEMBER_PERMISSIONS
    );
    assert!(matches!(
        owner_rooms.remove_admin(device, room_id, bob_account, 2_060),
        Err(ScopedRoomError::NotAdmin { account_id, .. }) if account_id == bob_account
    ));
}

/// Every refusal of a role or Admin use case is typed and decided before
/// anything is signed: nothing reaches the Space scope. A role that does
/// not stand -- unknown or deleted -- a subject that is no member, and a
/// member without `manage_roles` are refused; so is every use case on a
/// device whose own account left.
#[test]
fn role_refusals_are_typed_and_author_nothing() {
    let owner = TestAccount::create("s33b-refuse-owner");
    let bob = TestAccount::create("s33b-refuse-bob");
    let owner_account = owner.account_id();
    let bob_account = bob.account_id();
    let stranger = AccountId::from_bytes([0x5a; 32]);
    let unknown_role = RoomOperationId::from_bytes([0xab; 32]);
    let (room_id, _) = room_with_members(&owner, &[&bob], 1_000);
    let owner_rooms = owner.app.scoped_rooms();
    let bob_rooms = bob.app.scoped_rooms();
    let owner_device = owner.device();
    let bob_device = bob.device();
    let kick = RoomPermissions::KICK;
    let kickers = owner_rooms
        .define_role(
            owner_device,
            room_id,
            "Kickers",
            kick,
            Default::default(),
            2_000,
        )
        .expect("define kickers");
    let deleted = owner_rooms
        .define_role(
            owner_device,
            room_id,
            "Gone",
            kick,
            Default::default(),
            2_010,
        )
        .expect("define a role to delete");
    owner_rooms
        .delete_role(owner_device, room_id, deleted, 2_020)
        .expect("delete it");
    import_space(&owner, &bob, room_id);
    let owner_before = space_operation_count(&owner, room_id);
    let bob_before = space_operation_count(&bob, room_id);

    for role_id in [unknown_role, deleted] {
        assert!(is_role_not_found(
            owner_rooms.update_role(
                owner_device,
                room_id,
                role_id,
                "Renamed",
                kick,
                Default::default(),
                3_000,
            ),
            role_id
        ));
        assert!(is_role_not_found(
            owner_rooms.delete_role(owner_device, room_id, role_id, 3_010),
            role_id
        ));
        assert!(is_role_not_found(
            owner_rooms.assign_role(owner_device, room_id, role_id, bob_account, 3_020),
            role_id
        ));
        assert!(is_role_not_found(
            owner_rooms.unassign_role(owner_device, room_id, role_id, bob_account, 3_030),
            role_id
        ));
    }
    assert!(is_not_member(
        owner_rooms.assign_role(owner_device, room_id, kickers, stranger, 3_040),
        stranger
    ));
    assert!(is_not_member(
        owner_rooms.unassign_role(owner_device, room_id, kickers, stranger, 3_050),
        stranger
    ));
    assert!(is_not_member(
        owner_rooms.appoint_admin(owner_device, room_id, stranger, 3_060),
        stranger
    ));
    assert!(is_not_member(
        owner_rooms.remove_admin(owner_device, room_id, stranger, 3_070),
        stranger
    ));

    let denied = ScopedRejectReason::RolePermissionDenied;
    assert!(is_rejected(
        bob_rooms.define_role(
            bob_device,
            room_id,
            "Mine",
            RoomPermissions::NONE,
            Default::default(),
            3_100,
        ),
        denied
    ));
    assert!(is_rejected(
        bob_rooms.update_role(
            bob_device,
            room_id,
            kickers,
            "Kickers",
            kick,
            Default::default(),
            3_110,
        ),
        denied
    ));
    assert!(is_rejected(
        bob_rooms.delete_role(bob_device, room_id, kickers, 3_120),
        denied
    ));
    assert!(is_rejected(
        bob_rooms.assign_role(bob_device, room_id, kickers, owner_account, 3_130),
        denied
    ));
    assert!(is_rejected(
        bob_rooms.unassign_role(bob_device, room_id, kickers, bob_account, 3_140),
        denied
    ));
    let owner_only = ScopedRejectReason::AdminPermissionDenied;
    assert!(is_rejected(
        bob_rooms.appoint_admin(bob_device, room_id, bob_account, 3_150),
        owner_only
    ));
    assert!(is_rejected(
        bob_rooms.remove_admin(bob_device, room_id, bob_account, 3_160),
        owner_only
    ));
    assert_eq!(space_operation_count(&owner, room_id), owner_before);
    assert_eq!(space_operation_count(&bob, room_id), bob_before);

    bob_rooms
        .leave_space(bob_device, room_id, 3_200)
        .expect("bob leaves");
    assert!(is_not_member(
        bob_rooms.define_role(
            bob_device,
            room_id,
            "Mine",
            RoomPermissions::NONE,
            Default::default(),
            3_210,
        ),
        bob_account
    ));
    assert!(is_not_member(
        bob_rooms.remove_admin(bob_device, room_id, owner_account, 3_220),
        bob_account
    ));
}

/// Escalation is refused before anything is signed (ADR 0055 owner decision
/// 30): a manager whose role gives it `manage_roles` and `kick` defines and
/// hands out roles within those bits and renames its own role. It can
/// self-assign or update a held role within its current bits, but cannot
/// grant a bit it lacks, touch the owner or change an Admin's roles.
#[test]
fn escalation_is_refused_before_signing() {
    let owner = TestAccount::create("s33b-escalate-owner");
    let manager = TestAccount::create("s33b-escalate-manager");
    let bob = TestAccount::create("s33b-escalate-bob");
    let owner_account = owner.account_id();
    let manager_account = manager.account_id();
    let bob_account = bob.account_id();
    let (room_id, _) = room_with_members(&owner, &[&manager, &bob], 1_000);
    let owner_rooms = owner.app.scoped_rooms();
    let manager_rooms = manager.app.scoped_rooms();
    let owner_device = owner.device();
    let device = manager.device();
    let kick = RoomPermissions::KICK;
    let ban = RoomPermissions::BAN;
    let banners = owner_rooms
        .define_role(
            owner_device,
            room_id,
            "Banners",
            ban,
            Default::default(),
            2_000,
        )
        .expect("define banners");
    let managers = make_manager(&owner, &manager, &[&manager], room_id, 2_010);
    let manager_bits = RoomPermissions::MANAGE_ROLES.union(kick);

    let kick_crew = manager_rooms
        .define_role(
            device,
            room_id,
            "Kick crew",
            kick,
            Default::default(),
            2_100,
        )
        .expect("the manager defines a role within its bits");
    manager_rooms
        .update_role(
            device,
            room_id,
            managers,
            "Leads",
            manager_bits,
            Default::default(),
            2_110,
        )
        .expect("the manager renames its own role, adding no bit");
    manager_rooms
        .assign_role(device, room_id, kick_crew, bob_account, 2_120)
        .expect("the manager hands out a role within its bits");
    let raised = manager_bits.union(RoomPermissions::VIEW_CHANNEL);
    manager_rooms
        .update_role(
            device,
            room_id,
            managers,
            "Leads",
            raised,
            Default::default(),
            2_130,
        )
        .expect("the manager adds a default bit it already holds to its own role");
    manager_rooms
        .assign_role(device, room_id, kick_crew, manager_account, 2_140)
        .expect("self assignment within the current held bits is allowed");
    let before = space_operation_count(&manager, room_id);

    let exceeds = ScopedRejectReason::RoleGrantExceedsAuthor;
    let kick_and_ban = kick.union(ban);
    assert!(is_rejected(
        manager_rooms.define_role(
            device,
            room_id,
            "Bouncers",
            kick_and_ban,
            Default::default(),
            2_200,
        ),
        exceeds
    ));
    assert!(is_rejected(
        manager_rooms.update_role(
            device,
            room_id,
            kick_crew,
            "Crew",
            kick_and_ban,
            Default::default(),
            2_210,
        ),
        exceeds
    ));
    assert!(is_rejected(
        manager_rooms.assign_role(device, room_id, banners, bob_account, 2_220),
        exceeds
    ));
    assert!(is_rejected(
        manager_rooms.update_role(
            device,
            room_id,
            managers,
            "Leads",
            raised.union(ban),
            Default::default(),
            2_230,
        ),
        exceeds
    ));
    assert!(is_rejected(
        manager_rooms.assign_role(device, room_id, banners, manager_account, 2_240),
        exceeds
    ));
    let privileged = ScopedRejectReason::PrivilegedSubject;
    assert!(is_rejected(
        manager_rooms.assign_role(device, room_id, kick_crew, owner_account, 2_250),
        privileged
    ));
    assert_eq!(space_operation_count(&manager, room_id), before);

    let kickers = owner_rooms
        .define_role(
            owner_device,
            room_id,
            "Kickers",
            kick,
            Default::default(),
            2_300,
        )
        .expect("define kickers");
    import_space(&manager, &owner, room_id);
    owner_rooms
        .appoint_admin(owner_device, room_id, bob_account, 2_310)
        .expect("appoint bob");
    import_space(&owner, &manager, room_id);
    let before = space_operation_count(&manager, room_id);
    assert!(is_rejected(
        manager_rooms.assign_role(device, room_id, kickers, bob_account, 2_400),
        privileged
    ));
    assert!(is_rejected(
        manager_rooms.unassign_role(device, room_id, kick_crew, bob_account, 2_410),
        privileged
    ));
    assert!(is_rejected(
        manager_rooms.kick_member(device, room_id, bob_account, 2_420),
        privileged
    ));
    assert_eq!(space_operation_count(&manager, room_id), before);

    owner_rooms
        .unassign_role(owner_device, room_id, kick_crew, bob_account, 2_500)
        .expect("the owner clears an Admin's role");
    assert!(member_of(&owner, room_id, bob_account).role_ids.is_empty());
}

#[test]
fn owner_and_admin_roles_survive_admin_demotion_in_app_queries() {
    let owner = TestAccount::create("t54-owner-roles");
    let admin = TestAccount::create("t54-admin-roles");
    let (room_id, _) = room_with_members(&owner, &[&admin], 1_000);
    let rooms = owner.app.scoped_rooms();
    let role = rooms
        .define_role(
            owner.device(),
            room_id,
            "Crew",
            RoomPermissions::KICK,
            Default::default(),
            2_000,
        )
        .unwrap();
    rooms
        .assign_role(owner.device(), room_id, role, owner.account_id(), 2_010)
        .expect("owner may hold a role");
    rooms
        .appoint_admin(owner.device(), room_id, admin.account_id(), 2_020)
        .unwrap();
    rooms
        .assign_role(owner.device(), room_id, role, admin.account_id(), 2_030)
        .expect("Admin may hold a role");
    assert_eq!(
        member_of(&owner, room_id, owner.account_id()).role_ids,
        vec![role]
    );
    assert_eq!(
        member_of(&owner, room_id, admin.account_id()).role_ids,
        vec![role]
    );
    assert_eq!(
        roles_of(&owner, room_id)
            .iter()
            .find(|summary| summary.role_id == role)
            .unwrap()
            .member_count,
        2
    );
    rooms
        .remove_admin(owner.device(), room_id, admin.account_id(), 2_040)
        .unwrap();
    let member = member_of(&owner, room_id, admin.account_id());
    assert!(!member.is_admin);
    assert_eq!(member.role_ids, vec![role]);
    import_space(&owner, &admin, room_id);
    assert_eq!(
        summary_of(&admin, room_id).permissions,
        authoring::DEFAULT_MEMBER_PERMISSIONS.union(RoomPermissions::KICK)
    );
    assert_eq!(
        member_of(&admin, room_id, admin.account_id()).role_ids,
        vec![role]
    );
}

#[test]
fn a_role_unassignment_without_an_owner_read_survives_reopen_and_owner_transfer() {
    use hub_core::room_scoped_governance::{SpaceField, SubjectKey, decode_governance_record};

    let owner = TestAccount::create("t54-reopen-owner");
    let manager = TestAccount::create("t54-reopen-manager");
    let target = TestAccount::create("t54-reopen-target");
    let (room_id, _) = room_with_members(&owner, &[&manager, &target], 1_000);
    for peer in [&manager, &target] {
        let authority = peer
            .app
            .scoped_rooms()
            .local_account_authority(room_id)
            .unwrap();
        owner
            .app
            .scoped_rooms()
            .persist_peer_account_authority(&authority)
            .unwrap();
    }
    make_manager(&owner, &manager, &[&manager], room_id, 2_000);
    let role = owner
        .app
        .scoped_rooms()
        .define_role(
            owner.device(),
            room_id,
            "Badge",
            // Hostile audit GV-2: a bit the manager holds, so it may remove the role.
            RoomPermissions::KICK,
            Default::default(),
            2_020,
        )
        .unwrap();
    owner
        .app
        .scoped_rooms()
        .assign_role(owner.device(), room_id, role, target.account_id(), 2_030)
        .unwrap();
    import_space(&owner, &manager, room_id);
    let removed = manager
        .app
        .scoped_rooms()
        .unassign_role(manager.device(), room_id, role, target.account_id(), 2_040)
        .unwrap()[0];
    let scope = authoring::space_scope(room_id);
    let saved = authoring::find_scope_operation(manager.app.store(), scope, removed)
        .unwrap()
        .unwrap();
    let record = decode_governance_record(&saved).unwrap();
    assert!(
        record
            .header
            .reads
            .as_slice()
            .iter()
            .all(|read| read.subject != SubjectKey::SpaceField(SpaceField::Owner))
    );
    import_space(&manager, &owner, room_id);
    assert!(
        member_of(&owner, room_id, target.account_id())
            .role_ids
            .is_empty()
    );
    let reassigned = owner
        .app
        .scoped_rooms()
        .assign_role(owner.device(), room_id, role, target.account_id(), 2_050)
        .unwrap();
    hand_over(&owner, &target, room_id, 2_060);
    let TestAccount {
        _dir: directory,
        app,
        unlocked,
        identity,
        ..
    } = owner;
    drop(unlocked);
    drop(app);
    let reopened =
        Arc::new(HubApp::open(Some(directory.path())).expect("the signed header opens as stored"));
    assert_eq!(
        reopened
            .store()
            .local_identity()
            .unwrap()
            .unwrap()
            .account_id(),
        identity.account_id()
    );
    let loaded = authoring::find_scope_operation(reopened.store(), scope, removed)
        .unwrap()
        .unwrap();
    assert_eq!(loaded, saved, "the stored signed operation is unchanged");
    let state = governance::state(&reopened, room_id).unwrap();
    assert_eq!(state.owner_account_id(), Some(target.account_id()));
    assert_eq!(
        state.role_assignments(target.account_id(), role),
        BTreeSet::from([reassigned])
    );
    let operations = authoring::fetch_scope_operations(reopened.store(), scope).unwrap();
    let report = manager
        .app
        .scoped_rooms()
        .import_operations(room_id, operations, Vec::new())
        .unwrap();
    assert!(report.rejected.is_empty());
    let before = space_operation_count(&manager, room_id);
    assert!(is_rejected(
        manager.app.scoped_rooms().unassign_role(
            manager.device(),
            room_id,
            role,
            target.account_id(),
            2_070
        ),
        ScopedRejectReason::PrivilegedSubject
    ));
    assert_eq!(space_operation_count(&manager, room_id), before);
}

#[test]
fn app_role_subject_hierarchy_uses_classes_not_a_full_permission_mask() {
    let owner = TestAccount::create("t54-hierarchy-owner");
    let admin = TestAccount::create("t54-hierarchy-admin");
    let other_admin = TestAccount::create("t54-hierarchy-other-admin");
    let manager = TestAccount::create("t54-hierarchy-full-manager");
    let (room_id, _) = room_with_members(&owner, &[&admin, &other_admin, &manager], 1_000);
    let rooms = owner.app.scoped_rooms();
    rooms
        .appoint_admin(owner.device(), room_id, admin.account_id(), 2_000)
        .unwrap();
    rooms
        .appoint_admin(owner.device(), room_id, other_admin.account_id(), 2_010)
        .unwrap();
    let badge = rooms
        .define_role(
            owner.device(),
            room_id,
            "Badge",
            RoomPermissions::KICK,
            Default::default(),
            2_020,
        )
        .unwrap();
    let all = rooms
        .define_role(
            owner.device(),
            room_id,
            "All regular bits",
            RoomPermissions::ALL_ASSIGNABLE,
            Default::default(),
            2_030,
        )
        .unwrap();
    rooms
        .assign_role(owner.device(), room_id, all, manager.account_id(), 2_040)
        .unwrap();
    rooms
        .assign_role(owner.device(), room_id, badge, owner.account_id(), 2_050)
        .unwrap();
    rooms
        .assign_role(
            owner.device(),
            room_id,
            badge,
            other_admin.account_id(),
            2_060,
        )
        .unwrap();
    let second = rooms
        .define_role(
            owner.device(),
            room_id,
            "Second badge",
            RoomPermissions::BAN,
            Default::default(),
            2_070,
        )
        .unwrap();
    for target in [&admin, &other_admin, &manager] {
        import_space(&owner, target, room_id);
    }
    assert!(!member_of(&manager, room_id, manager.account_id()).is_admin);
    assert_eq!(
        summary_of(&manager, room_id).permissions,
        RoomPermissions::ALL_ASSIGNABLE
    );
    let manager_rooms = manager.app.scoped_rooms();
    let before = space_operation_count(&manager, room_id);
    for subject in [
        owner.account_id(),
        admin.account_id(),
        other_admin.account_id(),
    ] {
        assert!(is_rejected(
            manager_rooms.assign_role(manager.device(), room_id, second, subject, 2_080),
            ScopedRejectReason::PrivilegedSubject
        ));
        assert!(is_rejected(
            manager_rooms.unassign_role(manager.device(), room_id, badge, subject, 2_090),
            ScopedRejectReason::PrivilegedSubject
        ));
    }
    assert_eq!(space_operation_count(&manager, room_id), before);
    let admin_rooms = admin.app.scoped_rooms();
    admin_rooms
        .assign_role(admin.device(), room_id, badge, admin.account_id(), 2_100)
        .expect("Admin self assignment within held bits");
    admin_rooms
        .assign_role(
            admin.device(),
            room_id,
            second,
            other_admin.account_id(),
            2_110,
        )
        .expect("an Admin can edit another Admin's roles");
    admin_rooms
        .unassign_role(
            admin.device(),
            room_id,
            badge,
            other_admin.account_id(),
            2_120,
        )
        .expect("an Admin can remove another Admin's role");
    let before = space_operation_count(&admin, room_id);
    assert!(is_rejected(
        admin_rooms.assign_role(admin.device(), room_id, second, owner.account_id(), 2_130),
        ScopedRejectReason::PrivilegedSubject
    ));
    assert!(is_rejected(
        admin_rooms.unassign_role(admin.device(), room_id, badge, owner.account_id(), 2_140),
        ScopedRejectReason::PrivilegedSubject
    ));
    assert_eq!(space_operation_count(&admin, room_id), before);
    assert_eq!(
        member_of(&admin, room_id, owner.account_id()).role_ids,
        vec![badge]
    );
    assert_eq!(
        member_of(&admin, room_id, other_admin.account_id()).role_ids,
        vec![second]
    );
}

/// A moderator whose role gives it `kick` alone kicks a member (ADR 0055
/// plan slice S33b): its batch records the kick in every channel it can
/// see, so the kicked member's earlier messages stay shown there, with
/// their author -- on the moderator's own device and on the owner's once it
/// has the kick and its records. The moderator rotates no key; the owner's
/// next send does, adding no record of its own.
#[test]
fn a_moderator_with_kick_alone_keeps_the_kicked_members_messages_in_every_channel() {
    let owner = TestAccount::create("s33b-moderator-owner");
    let moderator = TestAccount::create("s33b-moderator-mod");
    let bob = TestAccount::create("s33b-moderator-bob");
    let bob_account = bob.account_id();
    let (room_id, general) = room_with_members(&owner, &[&moderator, &bob], 1_000);
    let random = channel_for(&owner, &[&moderator, &bob], room_id, "random", 1_200);
    make_moderator(&owner, &moderator, room_id, 1_300);

    send(&bob, room_id, general, "hi general", 2_000);
    send(&bob, room_id, random, "hi random", 2_010);
    let channels = [(general, "hi general"), (random, "hi random")];
    for (channel_id, _) in channels {
        let lane = lane_of(&bob, room_id, channel_id, bob_account);
        import_scope(&bob, &moderator, room_id, lane);
        import_scope(&bob, &owner, room_id, lane);
    }
    let general_epoch = current_epoch(&moderator, room_id, general);

    moderator
        .app
        .scoped_rooms()
        .kick_member(moderator.device(), room_id, bob_account, 3_000)
        .expect("the moderator kicks bob");
    assert!(!space_state(&moderator, room_id).is_member(bob_account));
    for (channel_id, text) in channels {
        assert_eq!(
            channel_contents(&moderator, room_id, channel_id),
            vec![available(text)]
        );
    }
    assert_eq!(
        current_epoch(&moderator, room_id, general),
        general_epoch,
        "a moderator without manage_channels rotates nothing"
    );

    import_space(&moderator, &owner, room_id);
    for (channel_id, text) in channels {
        import_scope(
            &moderator,
            &owner,
            room_id,
            authoring::channel_scope(room_id, channel_id),
        );
        assert_eq!(
            channel_contents(&owner, room_id, channel_id),
            vec![available(text)]
        );
    }
    send(&owner, room_id, general, "after", 3_100);
    assert_ne!(
        current_epoch(&owner, room_id, general),
        general_epoch,
        "the owner's send rotates the key bob held"
    );
    assert_eq!(
        channel_contents(&owner, room_id, general),
        vec![available("hi general"), available("after")]
    );
}

/// An assignment and an unassignment of the same role race (ADR 0055 owner
/// decision 30): the owner assigns a role to bob and takes it away again
/// while the manager, who has seen neither, assigns it to bob too. Removal
/// beats the concurrent addition, so on every device, whatever it admitted
/// first, the manager's assignment has no effect and bob holds no role.
#[test]
fn a_racing_assignment_and_unassignment_converge_without_the_assignment() {
    let owner = TestAccount::create("s33b-race-owner");
    let manager = TestAccount::create("s33b-race-manager");
    let bob = TestAccount::create("s33b-race-bob");
    let bob_account = bob.account_id();
    let (room_id, _) = room_with_members(&owner, &[&manager, &bob], 1_000);
    let owner_rooms = owner.app.scoped_rooms();
    let device = owner.device();
    let helpers = owner_rooms
        .define_role(
            device,
            room_id,
            "Helpers",
            RoomPermissions::KICK,
            Default::default(),
            1_200,
        )
        .expect("define helpers");
    make_manager(&owner, &manager, &[&manager, &bob], room_id, 1_210);

    owner_rooms
        .assign_role(device, room_id, helpers, bob_account, 2_000)
        .expect("the owner assigns helpers to bob");
    owner_rooms
        .unassign_role(device, room_id, helpers, bob_account, 2_010)
        .expect("the owner takes it away again");
    let concurrent = manager
        .app
        .scoped_rooms()
        .assign_role(manager.device(), room_id, helpers, bob_account, 2_005)
        .expect("the manager, having seen neither, assigns helpers to bob");
    assert_eq!(
        space_state(&manager, room_id).member_roles(bob_account),
        BTreeSet::from([helpers])
    );

    import_space(&manager, &owner, room_id);
    import_space(&owner, &manager, room_id);
    import_space(&manager, &bob, room_id);
    import_space(&owner, &bob, room_id);
    for account in [&owner, &manager, &bob] {
        let state = space_state(account, room_id);
        assert!(state.member_roles(bob_account).is_empty());
        assert!(state.role_assignments(bob_account, helpers).is_empty());
        assert_eq!(
            state.ineffective_reason(concurrent),
            Some(ScopedRejectReason::ConcurrentRemoval)
        );
        assert_eq!(
            state.permission_of(bob_account),
            Some(authoring::DEFAULT_MEMBER_PERMISSIONS)
        );
    }
    assert_eq!(
        summary_of(&bob, room_id).permissions,
        authoring::DEFAULT_MEMBER_PERMISSIONS
    );
}

/// Two concurrent assignments of one role to bob both stand, and taking the
/// role away names each of them, one unassignment chained after the other
/// in one batch; every device then agrees bob holds no role.
#[test]
fn unassigning_a_role_names_every_assignment_in_force_in_one_batch() {
    let owner = TestAccount::create("s33b-batch-owner");
    let manager = TestAccount::create("s33b-batch-manager");
    let bob = TestAccount::create("s33b-batch-bob");
    let bob_account = bob.account_id();
    let (room_id, _) = room_with_members(&owner, &[&manager, &bob], 1_000);
    let owner_rooms = owner.app.scoped_rooms();
    let device = owner.device();
    let helpers = owner_rooms
        .define_role(
            device,
            room_id,
            "Helpers",
            RoomPermissions::KICK,
            Default::default(),
            1_200,
        )
        .expect("define helpers");
    make_manager(&owner, &manager, &[&manager], room_id, 1_210);

    let first = owner_rooms
        .assign_role(device, room_id, helpers, bob_account, 2_000)
        .expect("the owner assigns helpers to bob");
    let second = manager
        .app
        .scoped_rooms()
        .assign_role(manager.device(), room_id, helpers, bob_account, 2_000)
        .expect("the manager, concurrently, assigns helpers to bob too");
    import_space(&manager, &owner, room_id);
    let owner_state = space_state(&owner, room_id);
    assert_eq!(
        owner_state.role_assignments(bob_account, helpers),
        BTreeSet::from([first, second])
    );

    let removals = owner_rooms
        .unassign_role(device, room_id, helpers, bob_account, 2_100)
        .expect("the owner takes helpers from bob");
    assert_eq!(removals.len(), 2);
    let space = authoring::space_scope(room_id);
    let chained = authoring::find_scope_operation(owner.app.store(), space, removals[1])
        .expect("read the Space scope")
        .expect("the second unassignment is stored");
    assert_eq!(
        chained.unsigned.id_body.previous_operation_id,
        Some(removals[0]),
        "the second unassignment follows the first"
    );
    import_space(&owner, &manager, room_id);
    import_space(&owner, &bob, room_id);
    for account in [&owner, &manager, &bob] {
        let state = space_state(account, room_id);
        assert!(state.member_roles(bob_account).is_empty());
        for removal in &removals {
            assert!(state.is_effective(*removal));
        }
    }
}

// ADR 0055 plan slice S34a: every role and Admin loss reaches a channel
// through a record there -- since P-SPACE-AUTHZ slice AZ1, every one taking a
// bit a channel judges or access a role grant gives.

/// Defines role `name` giving `permissions` as `owner`, assigns it to
/// `holder` and imports the Space scope into every one of `members`. Returns
/// the role's id. Consumes `at_ms ..= at_ms + 10`.
fn make_role_holder(
    owner: &TestAccount,
    holder: &TestAccount,
    members: &[&TestAccount],
    room_id: RoomId,
    name: &str,
    permissions: RoomPermissions,
    at_ms: u64,
) -> RoomOperationId {
    let owner_rooms = owner.app.scoped_rooms();
    let role_id = owner_rooms
        .define_role(
            owner.device(),
            room_id,
            name,
            permissions,
            Default::default(),
            at_ms,
        )
        .expect("define the role");
    owner_rooms
        .assign_role(
            owner.device(),
            room_id,
            role_id,
            holder.account_id(),
            at_ms + 10,
        )
        .expect("assign it to its holder");
    for member in members {
        import_space(owner, member, room_id);
    }
    role_id
}

/// No neighbour on either side: a move lands its channel first in the
/// category it names.
const NO_NEIGHBORS: ScopedChannelNeighbors = ScopedChannelNeighbors {
    after: None,
    before: None,
};

/// P-SPACE-AUTHZ: removing an Admin is one record and states nothing in any
/// channel, whether the Admin holds a chain there or not; no channel waits on
/// it, and the Admin's message, which needs nothing the removal took, stays
/// shown.
#[test]
fn removing_an_admin_writes_no_channel_record() {
    let owner = TestAccount::create("s34a-admin-owner");
    let bob = TestAccount::create("s34a-admin-bob");
    let carol = TestAccount::create("s34a-admin-carol");
    let bob_account = bob.account_id();
    let (room_id, general) = room_with_members(&owner, &[&bob, &carol], 1_000);
    let owner_rooms = owner.app.scoped_rooms();
    owner_rooms
        .appoint_admin(owner.device(), room_id, bob_account, 1_400)
        .expect("appoint bob");
    send(&bob, room_id, general, "hello", 2_000);
    import_scope(
        &bob,
        &owner,
        room_id,
        lane_of(&bob, room_id, general, bob_account),
    );
    let channel_operations = channel_operation_count(&owner, room_id, general);

    let removal = owner_rooms
        .remove_admin(owner.device(), room_id, bob_account, 3_000)
        .expect("remove bob's appointment")[0];
    let state = space_state(&owner, room_id);
    assert!(state.is_effective(removal));
    assert_eq!(
        channel_operation_count(&owner, room_id, general),
        channel_operations
    );
    assert_eq!(
        channel_contents(&owner, room_id, general),
        vec![available("hello")]
    );
}

/// P-SPACE-AUTHZ slice AZ1: a role loss that takes only bits no channel
/// judges -- kick, ban, unban, invite, role and Space management -- from a
/// role no access grant names writes no record in any channel, though its
/// holder holds a chain there: a reduction and then the role's deletion are
/// each the revocation alone, and the holder's message stays shown.
#[test]
fn a_loss_of_bits_no_channel_judges_writes_no_channel_record() {
    let owner = TestAccount::create("az1-space-owner");
    let bob = TestAccount::create("az1-space-bob");
    let bob_account = bob.account_id();
    let (room_id, general) = room_with_members(&owner, &[&bob], 1_000);
    let space_bits = RoomPermissions::KICK
        .union(RoomPermissions::BAN)
        .union(RoomPermissions::UNBAN)
        .union(RoomPermissions::INVITE)
        .union(RoomPermissions::MANAGE_ROLES)
        .union(RoomPermissions::MANAGE_SPACE);
    let moderators = make_role_holder(
        &owner,
        &bob,
        &[&bob],
        room_id,
        "Moderators",
        space_bits,
        1_200,
    );
    send(&bob, room_id, general, "hello", 2_000);
    import_scope(
        &bob,
        &owner,
        room_id,
        lane_of(&bob, room_id, general, bob_account),
    );
    let channel_operations = channel_operation_count(&owner, room_id, general);

    let owner_rooms = owner.app.scoped_rooms();
    let reduction = owner_rooms
        .update_role(
            owner.device(),
            room_id,
            moderators,
            "Moderators",
            RoomPermissions::KICK,
            Default::default(),
            3_000,
        )
        .expect("the owner drops every bit but kick");
    let deletion = owner_rooms
        .delete_role(owner.device(), room_id, moderators, 3_100)
        .expect("the owner deletes the role");

    let state = space_state(&owner, room_id);
    for loss in [reduction, deletion] {
        assert!(state.is_effective(loss));
    }
    assert_eq!(
        channel_operation_count(&owner, room_id, general),
        channel_operations,
        "neither batch wrote anything in the channel"
    );
    assert_eq!(
        channel_contents(&owner, room_id, general),
        vec![available("hello")]
    );
}

/// P-SPACE-AUTHZ: a reduction that drops a bit a channel judges -- here
/// `manage_channels` -- is one record too: it states nothing where its
/// holder holds a chain, and no channel waits on it.
#[test]
fn a_reduction_of_a_bit_a_channel_judges_writes_no_record_either() {
    let owner = TestAccount::create("az1-channel-owner");
    let bob = TestAccount::create("az1-channel-bob");
    let (room_id, general) = room_with_members(&owner, &[&bob], 1_000);
    let crew = make_role_holder(
        &owner,
        &bob,
        &[&bob],
        room_id,
        "Channel crew",
        RoomPermissions::MANAGE_CHANNELS.union(RoomPermissions::BAN),
        1_200,
    );
    let channel_operations = channel_operation_count(&owner, room_id, general);

    let reduction = owner
        .app
        .scoped_rooms()
        .update_role(
            owner.device(),
            room_id,
            crew,
            "Channel crew",
            RoomPermissions::NONE,
            Default::default(),
            3_000,
        )
        .expect("the owner drops both bits");
    let state = space_state(&owner, room_id);
    assert!(state.is_effective(reduction));
    assert_eq!(
        channel_operation_count(&owner, room_id, general),
        channel_operations
    );
}

/// P-SPACE-AUTHZ decision D5: a loss batch past its bound -- here a test
/// bound of two operations, against a kick and its record in the two
/// channels bob wrote in -- is refused with a typed error before anything is
/// committed: bob stays a member and no scope gains an operation. With the
/// bound lifted the same kick commits with its records.
#[test]
fn a_loss_batch_past_its_bound_is_refused_and_writes_nothing() {
    let owner = TestAccount::create("az1-bound-owner");
    let bob = TestAccount::create("az1-bound-bob");
    let bob_account = bob.account_id();
    let (room_id, general) = room_with_members(&owner, &[&bob], 1_000);
    let random = channel_for(&owner, &[&bob], room_id, "random", 1_100);
    for (channel_id, text, at_ms) in [(general, "one", 1_200), (random, "two", 1_300)] {
        send(&bob, room_id, channel_id, text, at_ms);
        import_scope(
            &bob,
            &owner,
            room_id,
            lane_of(&bob, room_id, channel_id, bob_account),
        );
    }
    let space_operations = space_operation_count(&owner, room_id);
    let general_operations = channel_operation_count(&owner, room_id, general);
    let random_operations = channel_operation_count(&owner, room_id, random);
    let kick = |at_ms: u64| {
        owner
            .app
            .scoped_rooms()
            .kick_member(owner.device(), room_id, bob_account, at_ms)
    };

    LOSS_BATCH_LIMIT.with(|limit| limit.set(Some(0)));
    let refused = kick(3_000);
    LOSS_BATCH_LIMIT.with(|limit| limit.set(None));
    assert!(
        matches!(
            refused,
            Err(ScopedRoomError::LossBatchTooLarge { room_id: refused_room, limit: 0 })
                if refused_room == room_id
        ),
        "{refused:?}"
    );
    assert_eq!(space_operation_count(&owner, room_id), space_operations);
    assert_eq!(
        channel_operation_count(&owner, room_id, general),
        general_operations
    );
    assert_eq!(
        channel_operation_count(&owner, room_id, random),
        random_operations
    );
    assert!(space_state(&owner, room_id).is_member(bob_account));

    let kick = kick(3_100).expect("within the bound the kick commits");
    let state = space_state(&owner, room_id);
    assert!(state.is_effective(kick));
}

/// P-SPACE-AUTHZ: a role loss whose author cannot see a channel leaves
/// nothing there to complete: the manager never had access to `staff`, and
/// the owner's device judges bob's earlier move of `staff`, which needed the
/// role's bit, by its anchor at once -- it stands, with no record to wait
/// for.
#[test]
fn a_role_loss_leaves_nothing_to_complete_in_a_channel_its_author_cannot_see() {
    let owner = TestAccount::create("s34a-complete-owner");
    let manager = TestAccount::create("s34a-complete-manager");
    let bob = TestAccount::create("s34a-complete-bob");
    let bob_account = bob.account_id();
    let (room_id, _) = room_with_members(&owner, &[&manager, &bob], 1_000);
    let staff = channel_for(&owner, &[&bob], room_id, "staff", 1_200);
    make_manager(&owner, &manager, &[&manager], room_id, 1_300);
    // Hostile audit GV-2: the manager holds the crew role's bit, so it may
    // take the role; it still has no access to `staff`.
    make_role_holder(
        &owner,
        &manager,
        &[&manager],
        room_id,
        "Channel leads",
        RoomPermissions::MANAGE_CHANNELS,
        1_320,
    );
    let crew = make_role_holder(
        &owner,
        &bob,
        &[&manager, &bob],
        room_id,
        "Channel crew",
        RoomPermissions::MANAGE_CHANNELS,
        1_400,
    );
    let staff_scope = authoring::channel_scope(room_id, staff);

    let placed = bob
        .app
        .scoped_rooms()
        .move_channel(bob.device(), room_id, staff, None, NO_NEIGHBORS, 2_000)
        .expect("bob places staff with his role's bit");
    import_scope(&bob, &owner, room_id, staff_scope);
    assert!(space_state(&owner, room_id).is_effective(placed));

    let unassignment = manager
        .app
        .scoped_rooms()
        .unassign_role(manager.device(), room_id, crew, bob_account, 3_000)
        .expect("the manager takes the crew role from bob")[0];
    import_space(&manager, &owner, room_id);
    let owner_state = space_state(&owner, room_id);
    assert!(owner_state.is_effective(unassignment));
    assert!(
        space_state(&owner, room_id).is_effective(placed),
        "a pre-loss move keeps the bit it had"
    );
    // The manager cannot read `staff`, but its loss still blocks the stale
    // device's later move there under the time judge.
    let stale = bob
        .app
        .scoped_rooms()
        .move_channel(bob.device(), room_id, staff, None, NO_NEIGHBORS, 400_000)
        .expect("the stale device signs a later move");
    import_scope(&bob, &owner, room_id, staff_scope);
    assert!(
        !space_state(&owner, room_id).is_effective(stale),
        "the loss refuses the later move in the unread channel"
    );
}

/// Whether `account` holds `transfer` with effect and `new_owner` as the
/// Space's owner, in its governance and in its member list.
#[track_caller]
fn assert_owned_by(
    account: &TestAccount,
    room_id: RoomId,
    transfer: RoomOperationId,
    new_owner: AccountId,
) {
    let state = space_state(account, room_id);
    assert!(state.is_effective(transfer));
    assert_eq!(state.owner_account_id(), Some(new_owner));
    assert!(member_of(account, room_id, new_owner).is_owner);
}

/// ADR 0055 plan slice S38: the owner hands the Space to bob. Refused before
/// anything is signed are a transfer to the owner itself, to an account that
/// is no member, and one by a member. The transfer seals the private channel
/// `quiet` to bob and states nothing in channels (P-SPACE-AUTHZ); bob
/// then owns the Space on every device, reads and writes `quiet`, and
/// appoints carol an Admin, while the old owner, a member with the default
/// mask now, may neither appoint nor remove an Admin, transfer again, nor
/// kick bob.
#[test]
fn a_transfer_hands_the_space_on_and_only_the_new_owner_appoints_admins() {
    let owner = TestAccount::create("s38-transfer-owner");
    let bob = TestAccount::create("s38-transfer-bob");
    let carol = TestAccount::create("s38-transfer-carol");
    let owner_account = owner.account_id();
    let bob_account = bob.account_id();
    let carol_account = carol.account_id();
    let stranger = AccountId::from_bytes([0x5a; 32]);
    let (room_id, _) = room_with_members(&owner, &[&bob, &carol], 1_000);
    let quiet = channel_for(&owner, &[&carol], room_id, "quiet", 1_200);
    let owner_rooms = owner.app.scoped_rooms();
    let owner_device = owner.device();
    let not_owner = ScopedRejectReason::OwnershipOfferNotOwner;
    import_space(&owner, &carol, room_id);
    let before = space_operation_count(&owner, room_id);
    assert!(is_rejected(
        owner_rooms.offer_ownership(
            owner_device,
            owner.root().root(),
            room_id,
            owner_account,
            2_000
        ),
        ScopedRejectReason::InvalidOwnershipOfferContext
    ));
    assert!(is_not_member(
        owner_rooms.offer_ownership(owner_device, owner.root().root(), room_id, stranger, 2_010),
        stranger
    ));
    assert!(is_rejected(
        carol.app.scoped_rooms().offer_ownership(
            carol.device(),
            carol.root().root(),
            room_id,
            bob_account,
            2_020
        ),
        not_owner
    ));
    assert_eq!(space_operation_count(&owner, room_id), before);

    let transfer = hand_over(&owner, &bob, room_id, 2_100);
    assert_owned_by(&owner, room_id, transfer, bob_account);
    assert!(!member_of(&owner, room_id, owner_account).is_owner);
    let owner_summary = summary_of(&owner, room_id);
    assert!(!owner_summary.is_owner);
    assert_eq!(owner_summary.owner_account_id, Some(bob_account));
    assert_eq!(
        owner_summary.permissions,
        authoring::DEFAULT_MEMBER_PERMISSIONS
    );

    import_space(&owner, &bob, room_id);
    import_scope(
        &owner,
        &bob,
        room_id,
        authoring::channel_scope(room_id, quiet),
    );
    // The keys the transfer sealed ahead of itself ride the old owner's
    // lane of quiet (ADR 0055 plan slice S46a), kept since their anchor
    // predates the transfer (P-SPACE-AUTHZ).
    let old_owner = space_state(&owner, room_id)
        .membership(owner_account)
        .expect("the old owner stays a member");
    import_scope(
        &owner,
        &bob,
        room_id,
        authoring::writer_scope(room_id, quiet, owner_account, old_owner),
    );
    assert_owned_by(&bob, room_id, transfer, bob_account);
    let bob_summary = summary_of(&bob, room_id);
    assert!(bob_summary.is_owner);
    assert_eq!(bob_summary.permissions, RoomPermissions::ALL_ASSIGNABLE);
    send(&bob, room_id, quiet, "the new owner reads quiet", 3_000);
    assert_eq!(
        channel_contents(&bob, room_id, quiet),
        vec![available("the new owner reads quiet")]
    );

    import_space(&owner, &carol, room_id);
    bob.app
        .scoped_rooms()
        .appoint_admin(bob.device(), room_id, carol_account, 3_100)
        .expect("the new owner appoints carol");
    import_space(&bob, &owner, room_id);
    assert!(member_of(&owner, room_id, carol_account).is_admin);
    let before = space_operation_count(&owner, room_id);
    let owner_only = ScopedRejectReason::AdminPermissionDenied;
    assert!(is_rejected(
        owner_rooms.appoint_admin(owner_device, room_id, carol_account, 3_200),
        owner_only
    ));
    assert!(is_rejected(
        owner_rooms.remove_admin(owner_device, room_id, carol_account, 3_210),
        owner_only
    ));
    assert!(is_rejected(
        owner_rooms.offer_ownership(
            owner_device,
            owner.root().root(),
            room_id,
            carol_account,
            3_220
        ),
        not_owner
    ));
    assert!(is_rejected(
        owner_rooms.kick_member(owner_device, room_id, bob_account, 3_230),
        ScopedRejectReason::OwnerCannotBeDenied
    ));
    assert_eq!(space_operation_count(&owner, room_id), before);
}

/// ADR 0055 plan slice S38: the Space goes from its owner to bob and on to
/// carol. carol's device admits bob's whole Space scope in reverse order,
/// the owner's bob's scope as it stands: every device ends with both
/// transfers in effect and carol owning the Space.
#[test]
fn every_device_converges_on_the_owner_a_chain_of_transfers_ends_with() {
    let owner = TestAccount::create("s38-converge-owner");
    let bob = TestAccount::create("s38-converge-bob");
    let carol = TestAccount::create("s38-converge-carol");
    let owner_account = owner.account_id();
    let bob_account = bob.account_id();
    let carol_account = carol.account_id();
    let (room_id, _) = room_with_members(&owner, &[&bob, &carol], 1_000);
    let first = hand_over(&owner, &bob, room_id, 2_000);
    import_space(&owner, &carol, room_id);
    let second = hand_over(&bob, &carol, room_id, 2_100);

    let mut operations =
        authoring::fetch_scope_operations(bob.app.store(), authoring::space_scope(room_id))
            .expect("read bob's Space scope");
    operations.reverse();
    let report = carol
        .app
        .scoped_rooms()
        .import_operations(room_id, operations, Vec::new())
        .expect("carol imports bob's Space scope");
    assert!(report.rejected.is_empty(), "{report:?}");
    import_space(&bob, &owner, room_id);
    for account in [&owner, &bob, &carol] {
        assert_owned_by(account, room_id, first, carol_account);
        assert_owned_by(account, room_id, second, carol_account);
        for former in [owner_account, bob_account] {
            assert!(!member_of(account, room_id, former).is_owner);
        }
    }
}

/// ADR 0055 plan slice S38, end to end: carol, a moderator whose role gives
/// it `kick`, has not seen the owner hand the Space to bob and kicks bob.
/// Her own device takes the kick at first; once the devices exchange their
/// Space scopes, every one of them holds it without effect -- it meets the
/// new owner -- and bob stays a member and the owner.
#[test]
fn a_lagging_moderators_kick_of_the_new_owner_has_no_effect() {
    let owner = TestAccount::create("s38-lagging-owner");
    let bob = TestAccount::create("s38-lagging-bob");
    let carol = TestAccount::create("s38-lagging-carol");
    let bob_account = bob.account_id();
    let (room_id, _) = room_with_members(&owner, &[&bob, &carol], 1_000);
    make_moderator(&owner, &carol, room_id, 1_300);
    let bob_membership = space_state(&owner, room_id)
        .membership(bob_account)
        .expect("bob is a member");
    let transfer = hand_over(&owner, &bob, room_id, 2_000);
    let kick = carol
        .app
        .scoped_rooms()
        .kick_member(carol.device(), room_id, bob_account, 2_100)
        .expect("carol, not having seen the transfer, kicks bob");
    assert!(space_state(&carol, room_id).is_effective(kick));

    import_space(&carol, &owner, room_id);
    import_space(&owner, &carol, room_id);
    import_space(&owner, &bob, room_id);
    for account in [&owner, &bob, &carol] {
        let state = space_state(account, room_id);
        assert_eq!(
            state.ineffective_reason(kick),
            Some(ScopedRejectReason::OwnerCannotBeDenied)
        );
        assert_eq!(state.membership(bob_account), Some(bob_membership));
        assert_owned_by(account, room_id, transfer, bob_account);
    }
}

/// ADR 0063, end to end: the owner offers the Space to bob -- appointing
/// him an Admin, which seals him the private channel `quiet` -- while bob,
/// not having seen the offer, leaves. Bob cannot accept as a former member;
/// the owner stays owner and bob is out. The owner's next send in `quiet`
/// rotates away from him, and the owner offers the Space to carol instead,
/// which closes the first offer in the same batch; carol accepts.
#[test]
fn an_heir_that_left_never_takes_the_space() {
    let owner = TestAccount::create("s38-race-owner");
    let bob = TestAccount::create("s38-race-bob");
    let carol = TestAccount::create("s38-race-carol");
    let owner_account = owner.account_id();
    let bob_account = bob.account_id();
    let carol_account = carol.account_id();
    let (room_id, _) = room_with_members(&owner, &[&bob, &carol], 1_000);
    let quiet = channel_for(&owner, &[&carol], room_id, "quiet", 1_200);
    let owner_rooms = owner.app.scoped_rooms();
    let offer = owner_rooms
        .offer_ownership(
            owner.device(),
            owner.root().root(),
            room_id,
            bob_account,
            2_000,
        )
        .expect("the owner offers the Space to bob");
    let leave = bob
        .app
        .scoped_rooms()
        .leave_space(bob.device(), room_id, 2_100)
        .expect("bob, not having seen the offer, leaves");

    import_space(&bob, &owner, room_id);
    import_space(&owner, &bob, room_id);
    import_space(&owner, &carol, room_id);
    for account in [&owner, &bob, &carol] {
        let state = space_state(account, room_id);
        assert!(state.is_effective(offer));
        assert!(state.is_effective(leave));
        assert_eq!(state.owner_account_id(), Some(owner_account));
        assert!(!state.is_member(bob_account));
    }
    assert!(
        bob.app
            .scoped_rooms()
            .accept_ownership(bob.device(), bob.root().root(), room_id, offer, 2_200)
            .is_err()
    );
    assert!(member_of(&owner, room_id, owner_account).is_owner);
    assert!(summary_of(&owner, room_id).is_owner);

    let before = current_epoch(&owner, room_id, quiet);
    send(&owner, room_id, quiet, "after bob left", 2_500);
    assert_ne!(current_epoch(&owner, room_id, quiet), before);

    let again = hand_over(&owner, &carol, room_id, 3_000);
    assert_owned_by(&owner, room_id, again, carol_account);
    assert_owned_by(&carol, room_id, again, carol_account);
    assert!(space_state(&owner, room_id).ownership_offers().is_empty());
}

/// ADR 0063: the roles read lists one open offer from each side's view --
/// the owner's as `by_me`, the heir's as `mine` -- and drops it once the heir
/// accepts or either side closes it. The offer stores no signing time, so
/// the summary states none.
#[test]
fn the_roles_read_lists_open_ownership_offers_until_they_close() {
    let owner = TestAccount::create("ownership-offers-owner");
    let bob = TestAccount::create("ownership-offers-bob");
    let bob_account = bob.account_id();
    let (room_id, _) = room_with_members(&owner, &[&bob], 1_000);
    let owner_rooms = owner.app.scoped_rooms();
    let bob_rooms = bob.app.scoped_rooms();

    assert!(
        owner_rooms
            .space_ownership_offers(room_id)
            .unwrap()
            .is_empty()
    );
    let offer = owner_rooms
        .offer_ownership(
            owner.device(),
            owner.root().root(),
            room_id,
            bob_account,
            2_000,
        )
        .expect("the owner offers the Space");
    let owner_offers = owner_rooms.space_ownership_offers(room_id).unwrap();
    assert_eq!(
        owner_offers,
        vec![hub_app::ScopedOwnershipOfferSummary {
            offer_id: offer,
            heir_account_id: bob_account,
            mine: false,
            by_me: true,
        }]
    );
    import_space(&owner, &bob, room_id);
    let bob_offers = bob_rooms.space_ownership_offers(room_id).unwrap();
    assert_eq!(
        bob_offers,
        vec![hub_app::ScopedOwnershipOfferSummary {
            offer_id: offer,
            heir_account_id: bob_account,
            mine: true,
            by_me: false,
        }]
    );

    // Declining closes it for both sides.
    let closed = bob_rooms
        .close_ownership_offer(bob.device(), bob.root().root(), room_id, offer, 2_100)
        .expect("the heir declines");
    assert_ne!(closed, offer);
    assert!(
        bob_rooms
            .space_ownership_offers(room_id)
            .unwrap()
            .is_empty()
    );
    import_space(&bob, &owner, room_id);
    assert!(
        owner_rooms
            .space_ownership_offers(room_id)
            .unwrap()
            .is_empty()
    );

    // An acceptance takes the offer off the list too.
    let transfer = hand_over(&owner, &bob, room_id, 3_000);
    assert!(
        owner_rooms
            .space_ownership_offers(room_id)
            .unwrap()
            .is_empty()
    );
    assert!(
        bob_rooms
            .space_ownership_offers(room_id)
            .unwrap()
            .is_empty()
    );
    assert_owned_by(&owner, room_id, transfer, bob_account);
}

/// Review scoped-room-rest (HIGH): a manager's sync to a category commits as
/// a loss batch, so a line epoch inside the ten-minute window owes the
/// channel's rotation instead of waiting for an unrelated send.
#[test]
fn a_manager_sync_to_a_category_owes_its_channel_rotation() {
    use hub_core::room_permission_controls::RoomPermissionOverrideTarget;
    let owner = TestAccount::create("61-sync-owed-owner");
    let carol = TestAccount::create("61-sync-owed-carol");
    let (room_id, general) = room_with_members(&owner, &[&carol], 1_000);
    send(&owner, room_id, general, "before", 1_050);
    let rooms = owner.app.scoped_rooms();
    let category = rooms
        .create_category(owner.device(), room_id, "quiet", 1_100)
        .expect("create a category");
    rooms
        .set_category_permission_override(
            owner.device(),
            room_id,
            category,
            RoomPermissionOverrideTarget::Everyone,
            RoomPermissions::NONE,
            RoomPermissions::ADD_REACTIONS,
            1_200,
        )
        .expect("deny reactions in the category");
    rooms
        .move_channel(
            owner.device(),
            room_id,
            general,
            Some(category),
            ScopedChannelNeighbors {
                after: None,
                before: None,
            },
            1_300,
        )
        .expect("move the channel into the category");
    rooms
        .sync_channel_permissions(owner.device(), room_id, general, 1_400)
        .expect("sync the channel to the category");
    let line = space_state(&owner, room_id)
        .channel_line(general)
        .expect("the channel's line");
    let due = owner
        .app
        .store()
        .room_scoped_owed_rotations_due(room_id, u64::MAX)
        .expect("read the owed rotations");
    assert!(
        due.iter().any(|(held, _)| *held == line),
        "the sync owes the channel's rotation: {due:?}"
    );
}

/// Review scoped-room-rest (HIGH): a non-manager's sync records the category
/// loss it applies in the channel, and a manager's watcher is asked to sweep
/// that channel for anything the sync could not state.
#[test]
fn a_non_managers_sync_records_the_category_loss_and_asks_for_a_sweep() {
    use super::sweep::{SweptChannels, sweep_trigger};
    use hub_core::room_permission_controls::RoomPermissionOverrideTarget;
    let owner = TestAccount::create("61-sync-loss-owner");
    let moderator = TestAccount::create("61-sync-loss-mod");
    let carol = TestAccount::create("61-sync-loss-carol");
    let (room_id, general) = room_with_members(&owner, &[&moderator, &carol], 1_000);
    let rooms = owner.app.scoped_rooms();
    let managers = rooms
        .define_role(
            owner.device(),
            room_id,
            "Managers",
            RoomPermissions::MANAGE_ROLES.union(RoomPermissions::ADD_REACTIONS),
            ScopedRoleLook::default(),
            1_200,
        )
        .expect("define the managers' role");
    rooms
        .assign_role(
            owner.device(),
            room_id,
            managers,
            moderator.account_id(),
            1_210,
        )
        .expect("give the moderator manage_roles");
    let category = rooms
        .create_category(owner.device(), room_id, "quiet", 1_220)
        .expect("create a category");
    let category_loss = rooms
        .set_category_permission_override(
            owner.device(),
            room_id,
            category,
            RoomPermissionOverrideTarget::Everyone,
            RoomPermissions::NONE,
            RoomPermissions::ADD_REACTIONS,
            1_230,
        )
        .expect("deny reactions in the category");
    rooms
        .move_channel(
            owner.device(),
            room_id,
            general,
            Some(category),
            ScopedChannelNeighbors {
                after: None,
                before: None,
            },
            1_240,
        )
        .expect("move the channel into the category");
    import_space(&owner, &moderator, room_id);
    import_scope(
        &owner,
        &moderator,
        room_id,
        authoring::channel_scope(room_id, general),
    );
    let sync = moderator
        .app
        .scoped_rooms()
        .sync_channel_permissions(moderator.device(), room_id, general, 1_300)
        .expect("the moderator syncs the channel");
    assert_eq!(
        space_state(&moderator, room_id)
            .channel_permissions(carol.account_id(), general)
            .map(|mask| mask.contains(RoomPermissions::ADD_REACTIONS)),
        Some(false),
        "the sync applies the category's deny"
    );

    let operation = authoring::fetch_scope_operations(
        moderator.app.store(),
        authoring::channel_scope(room_id, general),
    )
    .expect("read the moderator's channel scope")
    .into_iter()
    .find(|operation| operation.unsigned.operation_id == sync)
    .expect("the moderator holds its sync");
    let admission = ScopedLiveAdmission {
        operations: vec![ScopedLiveOperation {
            operation,
            path: ScopedAdmissionPath::Pulled,
        }],
        origin: None,
    };
    let (target, _, _) = sweep_trigger(&admission).expect("a sync asks for a sweep");
    assert_eq!(
        target.channels,
        SweptChannels::Only(BTreeSet::from([general]))
    );
    assert_eq!(
        target.losses, None,
        "a sync lets the sweep record every unrecorded loss in its channel"
    );

    let other = rooms
        .create_channel(owner.device(), room_id, "other", 1_350)
        .expect("create another channel");
    let channel_loss = rooms
        .set_channel_permission_override(
            owner.device(),
            room_id,
            other,
            RoomPermissionOverrideTarget::Everyone,
            RoomPermissions::NONE,
            RoomPermissions::ADD_REACTIONS,
            1_360,
        )
        .expect("deny reactions in the other channel");
    let operation = authoring::fetch_scope_operations(
        owner.app.store(),
        authoring::channel_scope(room_id, other),
    )
    .expect("read the other channel's scope")
    .into_iter()
    .find(|operation| operation.unsigned.operation_id == channel_loss)
    .expect("the owner holds its channel override");
    let admission = ScopedLiveAdmission {
        operations: vec![ScopedLiveOperation {
            operation,
            path: ScopedAdmissionPath::Pulled,
        }],
        origin: None,
    };
    let (target, _, _) =
        sweep_trigger(&admission).expect("a channel override reduction asks for a sweep");
    assert_eq!(
        target.channels,
        SweptChannels::Only(BTreeSet::from([other]))
    );
    assert_eq!(target.losses, Some(BTreeSet::from([channel_loss])));

    let operation =
        authoring::fetch_scope_operations(owner.app.store(), authoring::space_scope(room_id))
            .expect("read the owner's Space scope")
            .into_iter()
            .find(|operation| operation.unsigned.operation_id == category_loss)
            .expect("the owner holds its category override");
    let admission = ScopedLiveAdmission {
        operations: vec![ScopedLiveOperation {
            operation,
            path: ScopedAdmissionPath::Pulled,
        }],
        origin: None,
    };
    let (target, _, _) =
        sweep_trigger(&admission).expect("a category override reduction asks for a sweep");
    assert_eq!(target.channels, SweptChannels::Every);
    assert_eq!(target.losses, Some(BTreeSet::from([category_loss])));
}

/// Opus M2: an offer whose own title signature is refused appoints nobody;
/// the heir's Admin appointment and its keys commit only with the offer.
#[test]
fn a_refused_offer_does_not_appoint_the_heir() {
    let owner = TestAccount::create("m2-offer-owner");
    let heir = TestAccount::create("m2-offer-heir");
    let (room_id, _) = room_with_members(&owner, &[&heir], 1_000);
    let heir_root = heir.root();
    let refused = owner.app.scoped_rooms().offer_ownership(
        owner.device(),
        heir_root.root(),
        room_id,
        heir.account_id(),
        2_000,
    );
    assert!(
        refused.is_err(),
        "the owner cannot sign with the heir's root"
    );
    let state = space_state(&owner, room_id);
    assert!(
        !state.is_admin(heir.account_id()),
        "a refused offer must not leave the heir an Admin"
    );
    assert!(state.ownership_offers().is_empty());
}

/// ADR 0066: a channel synced to a category after a category reduction cuts
/// only from the sync, so content written while the channel still kept its own
/// permissive layer survives.
#[test]
fn a_sync_after_a_category_reduction_keeps_the_pre_sync_prefix() {
    use hub_core::room_permission_controls::RoomPermissionOverrideTarget;
    let owner = TestAccount::create("66-sync-prefix-owner");
    let bob = TestAccount::create("66-sync-prefix-bob");
    let (room, channel) = room_with_members(&owner, &[&bob], 1_000);
    let rooms = owner.app.scoped_rooms();
    let category = rooms
        .create_category(owner.device(), room, "quiet", 1_100)
        .unwrap();
    rooms
        .move_channel(
            owner.device(),
            room,
            channel,
            Some(category),
            NO_NEIGHBORS,
            1_110,
        )
        .unwrap();
    rooms
        .set_category_permission_override(
            owner.device(),
            room,
            category,
            RoomPermissionOverrideTarget::Everyone,
            RoomPermissions::NONE,
            RoomPermissions::ADD_REACTIONS,
            1_200,
        )
        .unwrap();
    let pre_sync = bob
        .app
        .scoped_rooms()
        .send_text(bob.device(), room, channel, "pre sync", 1_300)
        .unwrap();
    let bob_lane = lane_of(&bob, room, channel, bob.account_id());
    import_scope(&bob, &owner, room, bob_lane);
    super::test_support::finish_deferred_index(&owner.app, room);
    rooms
        .sync_channel_permissions(owner.device(), room, channel, 1_400)
        .unwrap();
    super::test_support::finish_deferred_index(&owner.app, room);
    assert_eq!(
        channel_contents(&owner, room, channel),
        vec![available("pre sync")],
        "the sync commits the prefix it observed"
    );
    assert!(
        authoring::find_scope_operation(owner.app.store(), bob_lane, pre_sync.operation_id)
            .unwrap()
            .is_some()
    );
}

/// Latest-state model: a post signed past the loss window is refused on
/// every member, whether the loss or the post arrives first, while a post
/// signed before the loss stays visible.
#[test]
fn a_latest_state_loss_refuses_the_post_in_every_arrival_order() {
    let owner = TestAccount::create("latest-order-owner");
    let bob = TestAccount::create("latest-order-bob");
    let reader = TestAccount::create("latest-order-reader");
    let bob_account = bob.account_id();
    let (room_id, general) = room_with_members(&owner, &[&bob, &reader], 1_000);
    let before = {
        let rooms = bob.app.scoped_rooms();
        rooms
            .ensure_writer_lane(bob.device(), room_id, general, 1_500)
            .unwrap();
        rooms
            .send_text(bob.device(), room_id, general, "before the loss", 1_501)
            .unwrap()
    };
    import_scope(
        &bob,
        &owner,
        room_id,
        lane_of(&bob, room_id, general, bob_account),
    );
    import_scope(
        &bob,
        &reader,
        room_id,
        lane_of(&bob, room_id, general, bob_account),
    );
    owner
        .app
        .scoped_rooms()
        .kick_member(owner.device(), room_id, bob_account, 2_000)
        .expect("kick bob");
    let after = bob
        .app
        .scoped_rooms()
        .send_text(bob.device(), room_id, general, "after the loss", 400_000)
        .unwrap();
    let lane = lane_of(&bob, room_id, general, bob_account);
    // Owner already holds the loss and now receives the post; the reader
    // receives the post first and the loss second.
    import_scope(&bob, &owner, room_id, lane);
    import_scope(&bob, &reader, room_id, lane);
    import_space(&owner, &reader, room_id);
    for (holder, text) in [(&owner, "owner"), (&reader, "reader")] {
        assert_eq!(
            super::index::current_standing(&holder.app, room_id, after.operation_id).unwrap(),
            Some(super::index::ContentStanding::NoEffect(
                super::ScopedRejectReason::AfterDenialCutoff
            )),
            "{text} kept the post-loss message"
        );
        assert_eq!(
            super::index::current_standing(&holder.app, room_id, before.operation_id).unwrap(),
            Some(super::index::ContentStanding::Effective),
            "{text} lost the pre-loss message"
        );
    }
}

// ---- ADR 0066: the latest-state loss model, end to end ----------------

/// `operation_id`'s standing in `holder`'s content index, once its deferred
/// permission work and pending buffer are done.
fn standing_of(
    holder: &TestAccount,
    room_id: RoomId,
    operation_id: RoomOperationId,
) -> Option<super::index::ContentStanding> {
    super::test_support::finish_deferred_index(&holder.app, room_id);
    super::index::current_standing(&holder.app, room_id, operation_id).expect("read the standing")
}

const EFFECTIVE: Option<super::index::ContentStanding> =
    Some(super::index::ContentStanding::Effective);

/// Whether a standing is a refusal after a loss.
fn refused(standing: Option<super::index::ContentStanding>) -> bool {
    matches!(
        standing,
        Some(super::index::ContentStanding::NoEffect(
            ScopedRejectReason::AfterDenialCutoff
                | ScopedRejectReason::PermissionRevoked
                | ScopedRejectReason::MessageDeletePermissionDenied
                | ScopedRejectReason::ChannelAccessRevoked
                | ScopedRejectReason::ChannelAccessDenied
        ))
    )
}

/// The message creates `author`'s lane `lane` holds, in signing order.
fn creates_of(author: &TestAccount, lane: RoomScopeIdBody) -> Vec<RoomOperationId> {
    let mut creates: Vec<_> = authoring::fetch_scope_operations(author.app.store(), lane)
        .unwrap()
        .into_iter()
        .filter(|operation| operation.unsigned.id_body.operation_kind == RoomOperationKind::MESSAGE)
        .collect();
    creates.sort_by_key(|operation| operation.unsigned.id_body.author_seq);
    creates
        .into_iter()
        .map(|operation| operation.unsigned.operation_id)
        .collect()
}

/// How many tombstones with effect name `create` in `holder`'s index.
fn tombstones(holder: &TestAccount, room_id: RoomId, create: RoomOperationId) -> Option<u32> {
    super::test_support::finish_deferred_index(&holder.app, room_id);
    super::index::stored_aggregate(holder.app.store(), create)
        .unwrap()
        .map(|(_, tombstones)| tombstones)
}

/// Every honest member reaches the same verdict on the same operations
/// whatever the arrival order, and its index equals a rebuild from what it
/// stores.
#[track_caller]
fn assert_same_everywhere(
    holders: &[&TestAccount],
    room_id: RoomId,
    operations: &[RoomOperationId],
    context: &str,
) {
    let first: Vec<_> = operations
        .iter()
        .map(|operation| standing_of(holders[0], room_id, *operation))
        .collect();
    for holder in &holders[1..] {
        let here: Vec<_> = operations
            .iter()
            .map(|operation| standing_of(holder, room_id, *operation))
            .collect();
        assert_eq!(here, first, "{context}: arrival order changed a verdict");
    }
    for holder in holders {
        assert_eq!(
            super::index::index_rows(holder.app.store()).unwrap(),
            super::index::rebuild(&holder.app, room_id).unwrap(),
            "{context}: the incremental index differs from a rebuild"
        );
    }
}

/// A kick, a ban and a demotion each refuse what the subject's stale device
/// signs after the loss's window on every member, whether the loss or the
/// content arrives first, while what it signed before -- delivered late --
/// stays.
#[test]
fn every_loss_kind_refuses_the_later_use_in_every_arrival_order() {
    for kind in ["kick", "ban", "demotion"] {
        let owner = TestAccount::create(&format!("ls-{kind}-owner"));
        let bob = TestAccount::create(&format!("ls-{kind}-bob"));
        let early = TestAccount::create(&format!("ls-{kind}-early"));
        let late = TestAccount::create(&format!("ls-{kind}-late"));
        let bob_account = bob.account_id();
        let (room_id, general) = room_with_members(&owner, &[&bob, &early, &late], 1_000);
        send(&owner, room_id, general, "first target", 1_300);
        send(&owner, room_id, general, "second target", 1_310);
        let owner_lane = lane_of(&owner, room_id, general, owner.account_id());
        for member in [&bob, &early, &late] {
            import_scope(&owner, member, room_id, owner_lane);
        }
        let targets = creates_of(&owner, owner_lane);
        let (first_target, second_target) = (targets[0], targets[1]);
        let role = (kind == "demotion").then(|| {
            make_role_holder(
                &owner,
                &bob,
                &[&bob, &early, &late],
                room_id,
                "Moderators",
                RoomPermissions::DELETE_OTHERS_MESSAGES,
                1_400,
            )
        });
        let rooms = bob.app.scoped_rooms();
        rooms
            .ensure_writer_lane(bob.device(), room_id, general, 1_500)
            .unwrap();
        let before = rooms
            .send_text(bob.device(), room_id, general, "before", 1_501)
            .unwrap()
            .operation_id;
        let pre_delete = role.map(|_| {
            rooms
                .delete_message(bob.device(), room_id, general, first_target, 1_600)
                .expect("a pre-loss moderator delete")
        });
        // The loss, by an owner who has not seen bob's lane.
        let loss_at = 2_000;
        match (kind, role) {
            ("kick", _) => {
                owner
                    .app
                    .scoped_rooms()
                    .kick_member(owner.device(), room_id, bob_account, loss_at)
                    .expect("kick bob");
            }
            ("ban", _) => {
                owner
                    .app
                    .scoped_rooms()
                    .ban_member(owner.device(), room_id, bob_account, None, loss_at)
                    .expect("ban bob");
            }
            (_, Some(role)) => {
                owner
                    .app
                    .scoped_rooms()
                    .unassign_role(owner.device(), room_id, role, bob_account, loss_at)
                    .expect("demote bob");
            }
            _ => unreachable!(),
        }
        // The stale device goes on past the window.
        let after = rooms
            .send_text(bob.device(), room_id, general, "after", 400_000)
            .unwrap()
            .operation_id;
        let post_delete = role.map(|_| {
            rooms
                .delete_message(bob.device(), room_id, general, second_target, 400_100)
                .expect("a stale moderator delete")
        });
        let lane = lane_of(&bob, room_id, general, bob_account);
        // `owner` holds the loss first; `early` takes bob's lane first and
        // the loss after; `late` takes the loss first, then the lane.
        import_scope(&bob, &owner, room_id, lane);
        import_scope(&bob, &early, room_id, lane);
        import_space(&owner, &early, room_id);
        import_space(&owner, &late, room_id);
        import_scope(&bob, &late, room_id, lane);
        for holder in [&owner, &early, &late] {
            assert_eq!(standing_of(holder, room_id, before), EFFECTIVE, "{kind}");
            if role.is_none() {
                assert!(
                    refused(standing_of(holder, room_id, after)),
                    "{kind}: the post after the loss stands: {:?}",
                    standing_of(holder, room_id, after)
                );
            } else {
                assert_eq!(
                    standing_of(holder, room_id, after),
                    EFFECTIVE,
                    "{kind}: a demotion takes the role's bits alone"
                );
            }
            // A tombstone always stands in its own lane; what it deletes of
            // another member's is what the loss decides.
            if pre_delete.is_some() {
                assert_eq!(tombstones(holder, room_id, first_target), Some(1), "{kind}");
                assert_eq!(
                    tombstones(holder, room_id, second_target),
                    Some(0),
                    "{kind}: the later delete hides honest history"
                );
            }
        }
        let mut judged = vec![before, after];
        judged.extend(pre_delete);
        judged.extend(post_delete);
        assert_same_everywhere(&[&owner, &early, &late], room_id, &judged, kind);
    }
}

/// ADR 0066, open item 3: a mask restore -- the Everyone mask, a role's
/// mask, a channel override -- is a new grant of the bits it gives back, so
/// what a stale device signed in the gap between the reduction and the
/// restore stays refused, while what it signed before the reduction and
/// after the restore stands. Every member agrees whether it receives bob's
/// records before the governance, between the reduction and the restore, or
/// after both. Posts judge the Everyone and role masks in the content index;
/// pins (`pin_messages`, a channel-overridable bit) judge an override in the
/// channel's governance.
#[test]
fn a_mask_restore_starts_a_new_interval_in_every_arrival_order() {
    use hub_core::room_permission_controls::RoomPermissionOverrideTarget as Target;
    for kind in ["everyone", "role", "override"] {
        let owner = TestAccount::create(&format!("restore-{kind}-owner"));
        let bob = TestAccount::create(&format!("restore-{kind}-bob"));
        let early = TestAccount::create(&format!("restore-{kind}-early"));
        let mid = TestAccount::create(&format!("restore-{kind}-mid"));
        let late = TestAccount::create(&format!("restore-{kind}-late"));
        let bob_account = bob.account_id();
        let members = [&bob, &early, &mid, &late];
        let (room_id, general) = room_with_members(&owner, &members, 1_000);
        let owner_rooms = owner.app.scoped_rooms();
        let mask = hub_room::GovernanceView::default_mask(&*space_state(&owner, room_id));
        assert!(mask.contains(RoomPermissions::SEND_MESSAGE));
        let channel_scope = authoring::channel_scope(room_id, general);
        let bit = if kind == "override" {
            RoomPermissions::PIN_MESSAGES
        } else {
            RoomPermissions::SEND_MESSAGE
        };
        // The role kind sends only through a role; the override kind pins
        // only through the override's allow.
        let speakers = (kind == "role").then(|| {
            owner_rooms
                .set_everyone_permissions(owner.device(), room_id, mask.difference(bit), 1_100)
                .expect("everyone loses send_message");
            make_role_holder(&owner, &bob, &members, room_id, "Speakers", bit, 1_200)
        });
        let change = |given: bool, at: u64| {
            let given = if given { bit } else { RoomPermissions::NONE };
            match kind {
                "everyone" => owner_rooms
                    .set_everyone_permissions(
                        owner.device(),
                        room_id,
                        mask.difference(bit).union(given),
                        at,
                    )
                    .map(|_| ()),
                "role" => owner_rooms
                    .update_role(
                        owner.device(),
                        room_id,
                        speakers.expect("the role kind has its role"),
                        "Speakers",
                        given,
                        Default::default(),
                        at,
                    )
                    .map(|_| ()),
                _ => owner_rooms
                    .set_channel_permission_override(
                        owner.device(),
                        room_id,
                        general,
                        Target::Everyone,
                        given,
                        RoomPermissions::NONE,
                        at,
                    )
                    .map(|_| ()),
            }
            .expect("change the mask")
        };
        let targets: Vec<_> = (0..3_u64)
            .map(|index| {
                owner_rooms
                    .send_text(owner.device(), room_id, general, "target", 1_300 + index)
                    .expect("the owner writes a target")
                    .message_id
            })
            .collect();
        if kind == "override" {
            change(true, 1_400);
        }
        let owner_lane = lane_of(&owner, room_id, general, owner.account_id());
        for member in members {
            import_space(&owner, member, room_id);
            import_scope(&owner, member, room_id, channel_scope);
            import_scope(&owner, member, room_id, owner_lane);
        }
        let rooms = bob.app.scoped_rooms();
        rooms
            .ensure_writer_lane(bob.device(), room_id, general, 1_500)
            .unwrap();
        // Bob lists the targets once his decrypt worker has run.
        super::test_support::finish_deferred_index(&bob.app, room_id);
        while !rooms
            .run_decrypt_chunk(bob.device(), room_id)
            .expect("run a worker transaction")
            .emptied
        {}
        let act = |index: usize, at: u64| {
            if kind == "override" {
                rooms
                    .pin_message(bob.device(), room_id, general, targets[index], at)
                    .expect("bob pins")
            } else {
                rooms
                    .send_text(bob.device(), room_id, general, "post", at)
                    .expect("bob posts")
                    .operation_id
            }
        };
        let before = act(0, 1_501);
        let gap = act(1, 400_000);
        let after = act(2, 2_000_000);
        let bobs = if kind == "override" {
            channel_scope
        } else {
            lane_of(&bob, room_id, general, bob_account)
        };
        let take_bobs = |member: &TestAccount| import_scope(&bob, member, room_id, bobs);
        let import_governance = |member: &TestAccount| {
            import_space(&owner, member, room_id);
            import_scope(&owner, member, room_id, channel_scope);
        };
        // `early` takes bob's records before any of it; `mid` takes the
        // reduction, then bob's records, then the restore; `late` takes both
        // before bob's records; the owner holds both and takes them last.
        take_bobs(&early);
        change(false, 2_000);
        import_governance(&mid);
        take_bobs(&mid);
        change(true, 1_000_000);
        for member in [&early, &mid, &late] {
            import_governance(member);
        }
        take_bobs(&late);
        take_bobs(&owner);
        for holder in [&owner, &early, &mid, &late] {
            if kind == "override" {
                let state = space_state(holder, room_id);
                assert!(state.is_effective(before), "{kind}: the pin before");
                assert!(!state.is_effective(gap), "{kind}: the gap pin stands");
                assert!(state.is_effective(after), "{kind}: the pin after");
                continue;
            }
            assert_eq!(standing_of(holder, room_id, before), EFFECTIVE, "{kind}");
            assert!(
                refused(standing_of(holder, room_id, gap)),
                "{kind}: the gap post stands: {:?}",
                standing_of(holder, room_id, gap)
            );
            assert_eq!(
                standing_of(holder, room_id, after),
                EFFECTIVE,
                "{kind}: the restore does not reach the later post"
            );
        }
        if kind != "override" {
            assert_same_everywhere(
                &[&owner, &early, &mid, &late],
                room_id,
                &[before, gap, after],
                kind,
            );
        }
    }
}

/// Review G1(a): a demoted moderator's stale device dates a tombstone before
/// its demotion to delete a message written after it. A tombstone is never
/// dated before the message it deletes, so every member refuses it, in every
/// arrival order, and the message stays.
#[test]
fn a_late_tombstone_dated_before_its_target_is_refused_in_every_arrival_order() {
    let owner = TestAccount::create("late-tomb-owner");
    let bob = TestAccount::create("late-tomb-bob");
    let early = TestAccount::create("late-tomb-early");
    let late = TestAccount::create("late-tomb-late");
    let bob_account = bob.account_id();
    let (room_id, general) = room_with_members(&owner, &[&bob, &early, &late], 1_000);
    let role = make_role_holder(
        &owner,
        &bob,
        &[&bob, &early, &late],
        room_id,
        "Moderators",
        RoomPermissions::DELETE_OTHERS_MESSAGES,
        1_400,
    );
    owner
        .app
        .scoped_rooms()
        .unassign_role(owner.device(), room_id, role, bob_account, 2_000)
        .expect("demote bob");
    // Written long after the demotion; bob's stale device never saw it.
    send(&owner, room_id, general, "after the demotion", 600_000);
    let owner_lane = lane_of(&owner, room_id, general, owner.account_id());
    import_scope(&owner, &bob, room_id, owner_lane);
    let target = creates_of(&owner, owner_lane)[0];
    let rooms = bob.app.scoped_rooms();
    rooms
        .ensure_writer_lane(bob.device(), room_id, general, 1_500)
        .unwrap();
    super::test_support::finish_deferred_index(&bob.app, room_id);
    while !rooms
        .run_decrypt_chunk(bob.device(), room_id)
        .expect("run a worker transaction")
        .emptied
    {}
    // A modified client: it signs what an honest device refuses.
    super::test_support::SKIP_AUTHORING_CHECK.with(|skip| skip.set(true));
    let tombstone = rooms
        .delete_message(bob.device(), room_id, general, target, 1_900)
        .expect("the stale device signs a backdated delete");
    super::test_support::SKIP_AUTHORING_CHECK.with(|skip| skip.set(false));
    let lane = lane_of(&bob, room_id, general, bob_account);
    // `owner` holds everything and takes the lane last; `early` takes the
    // lane before the governance; `late` the governance first.
    import_scope(&bob, &early, room_id, lane);
    import_space(&owner, &early, room_id);
    import_scope(&owner, &early, room_id, owner_lane);
    import_space(&owner, &late, room_id);
    import_scope(&owner, &late, room_id, owner_lane);
    import_scope(&bob, &late, room_id, lane);
    import_scope(&bob, &owner, room_id, lane);
    for holder in [&owner, &early, &late] {
        assert_eq!(
            tombstones(holder, room_id, target),
            Some(0),
            "the backdated delete took effect"
        );
    }
    assert_same_everywhere(
        &[&owner, &early, &late],
        room_id,
        &[target, tombstone],
        "late tombstone",
    );
}

/// ADR 0066: a post the kicked member's stale device dates before the kick,
/// inside the window, stands -- but a device that first receives it after it
/// already holds the kick marks it "arrived after removal". A post a device
/// received before the kick carries no note there. Presentational only:
/// both stand on every member.
#[test]
fn a_post_first_received_after_the_kick_is_marked_arrived_after_removal() {
    let owner = TestAccount::create("arrived-owner");
    let bob = TestAccount::create("arrived-bob");
    let early = TestAccount::create("arrived-early");
    let bob_account = bob.account_id();
    let (room_id, general) = room_with_members(&owner, &[&bob, &early], 1_000);
    let rooms = bob.app.scoped_rooms();
    rooms
        .ensure_writer_lane(bob.device(), room_id, general, 1_500)
        .unwrap();
    let honest = rooms
        .send_text(bob.device(), room_id, general, "seen before", 1_501)
        .unwrap()
        .operation_id;
    let lane = lane_of(&bob, room_id, general, bob_account);
    import_scope(&bob, &early, room_id, lane);
    owner
        .app
        .scoped_rooms()
        .kick_member(owner.device(), room_id, bob_account, 2_000)
        .expect("kick bob");
    let late = rooms
        .send_text(bob.device(), room_id, general, "dated before", 1_950)
        .unwrap()
        .operation_id;
    import_space(&owner, &early, room_id);
    import_scope(&bob, &early, room_id, lane);
    import_scope(&bob, &owner, room_id, lane);
    let notes = |holder: &TestAccount| -> Vec<(RoomOperationId, bool)> {
        super::test_support::finish_deferred_index(&holder.app, room_id);
        holder
            .app
            .scoped_rooms()
            .messages(
                holder.device(),
                room_id,
                general,
                ScopedMessagePageRequest {
                    before: None,
                    limit: 50,
                },
            )
            .expect("read the page")
            .messages
            .into_iter()
            .map(|view| (view.create_operation_id, view.arrived_after_removal))
            .collect()
    };
    // `early` held the honest post before the kick; the owner first received
    // both after it, so both carry the note there.
    let shown = notes(&early);
    assert!(shown.contains(&(late, true)), "{shown:?}");
    assert!(shown.contains(&(honest, false)), "{shown:?}");
    let shown = notes(&owner);
    assert!(shown.contains(&(late, true)), "{shown:?}");
    assert!(shown.contains(&(honest, true)), "{shown:?}");
}

/// ADR 0066 key custody: a kicked Admin's stale device grants an accomplice
/// a private channel and backdates the grant to before the kick. The grant
/// keeps its effect, but the owner, who held the kick first, marks it as
/// arrived after removal, shows the note in its moderation log and serves
/// the accomplice no key of the channel's epoch. A grant the owner held
/// before the kick is served as usual.
#[test]
fn a_backdated_grant_after_the_kick_is_marked_and_serves_no_key() {
    let owner = TestAccount::create("custody-owner");
    let bob = TestAccount::create("custody-bob");
    let accomplice = TestAccount::create("custody-accomplice");
    let bob_account = bob.account_id();
    let accomplice_account = accomplice.account_id();
    let (room_id, _) = room_with_members(&owner, &[&bob, &accomplice], 1_000);
    let owner_rooms = owner.app.scoped_rooms();
    owner_rooms
        .appoint_admin(owner.device(), room_id, bob_account, 1_200)
        .expect("appoint bob");
    import_space(&owner, &bob, room_id);
    let secret = channel_for(&owner, &[&bob], room_id, "secret", 1_300);
    let club = channel_for(&owner, &[&bob], room_id, "club", 1_320);
    let membership = space_state(&bob, room_id)
        .membership(accomplice_account)
        .expect("the accomplice is a member");
    let grantee = RoomChannelAccessGrantee::Member {
        account_id: accomplice_account,
        membership_operation_id: membership,
    };
    let bob_rooms = bob.app.scoped_rooms();
    let honest = bob_rooms
        .grant_channel_access(
            bob.device(),
            room_id,
            club,
            grantee,
            RoomChannelAccessMode::READ_WRITE,
            1_400,
        )
        .expect("bob grants the club before the kick");
    import_scope(
        &bob,
        &owner,
        room_id,
        authoring::channel_scope(room_id, club),
    );
    owner_rooms
        .kick_member(owner.device(), room_id, bob_account, 2_000)
        .expect("kick bob");
    let backdated = bob_rooms
        .grant_channel_access(
            bob.device(),
            room_id,
            secret,
            grantee,
            RoomChannelAccessMode::READ_WRITE,
            1_950,
        )
        .expect("bob's stale device grants the secret channel");
    import_scope(
        &bob,
        &owner,
        room_id,
        authoring::channel_scope(room_id, secret),
    );
    let state = space_state(&owner, room_id);
    assert!(
        state.channel_access(accomplice_account, secret).is_some(),
        "the backdated grant keeps its effect"
    );
    let store = owner.app.store();
    let marks = governance::marks(&owner.app, room_id).unwrap();
    assert!(marks.contains(&backdated));
    assert!(!marks.contains(&honest));
    assert!(!governance::served_reader(
        &marks,
        &state,
        secret,
        accomplice_account
    ));
    assert!(governance::served_reader(
        &marks,
        &state,
        club,
        accomplice_account
    ));
    // Cost: the owed readers of a channel read the marks once, whatever the
    // number of readers, and judge each with no store read.
    governance::take_mark_reads_for_test();
    let owed = super::epoch_rotation::unsealed_readers_with_bundles(&owner.app, &state, secret)
        .expect("read the secret channel's owed readers");
    assert_eq!(governance::take_mark_reads_for_test(), 1);
    assert!(
        owed.iter()
            .all(|(account, _)| *account != accomplice_account),
        "{owed:?}"
    );
    // The owner's next send refreshes the channel's keys and seals the
    // accomplice nothing.
    owner_rooms
        .ensure_writer_lane(owner.device(), room_id, secret, 2_100)
        .unwrap();
    owner_rooms
        .send_text(owner.device(), room_id, secret, "after the kick", 2_101)
        .unwrap();
    let state = space_state(&owner, room_id);
    let epoch = state
        .channel_key_epoch(secret)
        .expect("the secret channel's epoch");
    let holders = super::index::counted_key_holders(store, &state, epoch.epoch_id).unwrap();
    assert!(
        holders
            .iter()
            .all(|(account, _, _)| *account != accomplice_account),
        "{holders:?}"
    );
    // The owner's moderation log carries the note on the backdated grant
    // alone.
    let rows = owner_rooms
        .moderation_log(room_id, None)
        .expect("read the moderation log")
        .rows;
    let note = |id: RoomOperationId| {
        rows.iter()
            .find(|row| row.operation_id == id)
            .map(|row| row.arrived_after_removal)
    };
    assert_eq!(note(backdated), Some(true));
    assert_eq!(note(honest), Some(false));
    // A governance built again from its stored rows keeps the note.
    governance::reload(&owner.app, room_id);
    assert!(
        governance::marks(&owner.app, room_id)
            .unwrap()
            .contains(&backdated)
    );
}

/// ADR 0066 key custody: a device that began holding the Space after an
/// Admin's kick -- a new member or a new device -- catches up on the Admin's
/// history, so nothing of it is marked there: its old post carries no note
/// and its honest grant is served. The narrow residual: a
/// grant the kicked Admin signs afterwards and backdates, reaching only that
/// new device through its catch-up, is accepted unmarked too -- every device
/// that held the Space before the kick still marks it.
#[test]
fn a_device_holding_the_space_since_after_a_kick_marks_none_of_its_history() {
    let owner = TestAccount::create("since-owner");
    let bob = TestAccount::create("since-bob");
    let alice = TestAccount::create("since-alice");
    let late = TestAccount::create("since-late");
    let bob_account = bob.account_id();
    let alice_account = alice.account_id();
    // `late` began holding the Space when its clock read 3_000, after the
    // kick below: everything before is history it catches up on.
    governance::set_admission_clock(&late.app, 3_000);
    let (room_id, general) = room_with_members(&owner, &[&bob, &alice, &late], 1_000);
    let owner_rooms = owner.app.scoped_rooms();
    owner_rooms
        .appoint_admin(owner.device(), room_id, bob_account, 1_200)
        .expect("appoint bob");
    import_space(&owner, &bob, room_id);
    let secret = channel_for(&owner, &[&bob], room_id, "secret", 1_300);
    let club = channel_for(&owner, &[&bob], room_id, "club", 1_320);
    let alice_membership = space_state(&bob, room_id)
        .membership(alice_account)
        .expect("alice is a member");
    let grantee = RoomChannelAccessGrantee::Member {
        account_id: alice_account,
        membership_operation_id: alice_membership,
    };
    let bob_rooms = bob.app.scoped_rooms();
    bob_rooms
        .ensure_writer_lane(bob.device(), room_id, general, 1_400)
        .unwrap();
    let old_post = bob_rooms
        .send_text(bob.device(), room_id, general, "before the kick", 1_401)
        .unwrap()
        .operation_id;
    let honest = bob_rooms
        .grant_channel_access(
            bob.device(),
            room_id,
            club,
            grantee,
            RoomChannelAccessMode::READ_WRITE,
            1_450,
        )
        .expect("bob grants the club before the kick");
    let bob_lane = lane_of(&bob, room_id, general, bob_account);
    import_scope(&bob, &owner, room_id, bob_lane);
    import_scope(
        &bob,
        &owner,
        room_id,
        authoring::channel_scope(room_id, club),
    );
    owner_rooms
        .kick_member(owner.device(), room_id, bob_account, 2_000)
        .expect("kick bob");
    let backdated = bob_rooms
        .grant_channel_access(
            bob.device(),
            room_id,
            secret,
            grantee,
            RoomChannelAccessMode::READ_WRITE,
            1_950,
        )
        .expect("bob's stale device grants the secret channel");
    import_scope(
        &bob,
        &owner,
        room_id,
        authoring::channel_scope(room_id, secret),
    );

    // `late`, whose clock reads 3_000 when it first stored the Space, catches
    // up on all of it after the kick.
    import_space(&owner, &late, room_id);
    for channel in [general, secret, club] {
        import_scope(
            &owner,
            &late,
            room_id,
            authoring::channel_scope(room_id, channel),
        );
    }
    import_scope(&owner, &late, room_id, bob_lane);

    let state = space_state(&late, room_id);
    let marks = governance::marks(&late.app, room_id).unwrap();
    assert!(
        !marks.contains(&honest),
        "an honest old grant stays unmarked"
    );
    assert!(governance::served_reader(
        &marks,
        &state,
        club,
        alice_account
    ));
    // The residual: the backdated grant reached `late` only through its
    // catch-up, so `late` does not mark it; the owner, who held the kick
    // first, does.
    assert!(!marks.contains(&backdated));
    assert!(
        governance::marks(&owner.app, room_id)
            .unwrap()
            .contains(&backdated)
    );
    super::test_support::finish_deferred_index(&late.app, room_id);
    let shown: Vec<(RoomOperationId, bool)> = late
        .app
        .scoped_rooms()
        .messages(
            late.device(),
            room_id,
            general,
            ScopedMessagePageRequest {
                before: None,
                limit: 50,
            },
        )
        .expect("read the page")
        .messages
        .into_iter()
        .map(|view| (view.create_operation_id, view.arrived_after_removal))
        .collect();
    assert!(shown.contains(&(old_post, false)), "{shown:?}");
}

/// ADR 0066 section 7: the owner voids a kick it regrets. The kicked
/// member's membership and what its stale device posted after the kick
/// stand again, whether a member holds the void before or after the post.
#[test]
fn the_owners_void_restores_a_kicked_members_posts_in_every_arrival_order() {
    let owner = TestAccount::create("void-owner");
    let bob = TestAccount::create("void-bob");
    let early = TestAccount::create("void-early");
    let late = TestAccount::create("void-late");
    let bob_account = bob.account_id();
    let (room_id, general) = room_with_members(&owner, &[&bob, &early, &late], 1_000);
    let rooms = bob.app.scoped_rooms();
    rooms
        .ensure_writer_lane(bob.device(), room_id, general, 1_500)
        .unwrap();
    let kick = owner
        .app
        .scoped_rooms()
        .kick_member(owner.device(), room_id, bob_account, 2_000)
        .expect("kick bob");
    let after = rooms
        .send_text(bob.device(), room_id, general, "after the kick", 400_000)
        .unwrap()
        .operation_id;
    let lane = lane_of(&bob, room_id, general, bob_account);
    // `early` takes the kick and the post before the void.
    import_space(&owner, &early, room_id);
    import_scope(&bob, &early, room_id, lane);
    assert!(refused(standing_of(&early, room_id, after)));
    assert!(matches!(
        bob.app
            .scoped_rooms()
            .void_loss(bob.device(), room_id, kick, 500_000),
        Err(ScopedRoomError::Rejected(
            ScopedRejectReason::LossVoidNotOwner
        )) | Err(ScopedRoomError::NotSpaceMember { .. })
    ));
    owner
        .app
        .scoped_rooms()
        .void_loss(owner.device(), room_id, kick, 500_000)
        .expect("the owner voids the kick");
    import_space(&owner, &early, room_id);
    import_space(&owner, &late, room_id);
    import_scope(&bob, &late, room_id, lane);
    import_scope(&bob, &owner, room_id, lane);
    for holder in [&owner, &early, &late] {
        assert!(space_state(holder, room_id).is_member(bob_account));
        assert_eq!(
            standing_of(holder, room_id, after),
            EFFECTIVE,
            "the void did not restore"
        );
    }
    assert_same_everywhere(&[&owner, &early, &late], room_id, &[after], "void");
}

/// A loss takes only the bits it took: after an Everyone reduction that
/// drops `attach_files`, a member's later text post still stands.
#[test]
fn a_partial_loss_refuses_only_what_needs_the_lost_bits() {
    let owner = TestAccount::create("ls-partial-owner");
    let bob = TestAccount::create("ls-partial-bob");
    let reader = TestAccount::create("ls-partial-reader");
    let bob_account = bob.account_id();
    let (room_id, general) = room_with_members(&owner, &[&bob, &reader], 1_000);
    let mask = hub_room::GovernanceView::default_mask(&*space_state(&owner, room_id));
    assert!(mask.contains(RoomPermissions::ATTACH_FILES));
    owner
        .app
        .scoped_rooms()
        .set_everyone_permissions(
            owner.device(),
            room_id,
            mask.difference(RoomPermissions::ATTACH_FILES),
            2_000,
        )
        .expect("drop attach_files from everyone");
    let rooms = bob.app.scoped_rooms();
    rooms
        .ensure_writer_lane(bob.device(), room_id, general, 1_500)
        .unwrap();
    let later = rooms
        .send_text(bob.device(), room_id, general, "text after", 400_000)
        .unwrap()
        .operation_id;
    let lane = lane_of(&bob, room_id, general, bob_account);
    import_scope(&bob, &reader, room_id, lane);
    import_space(&owner, &reader, room_id);
    import_scope(&bob, &owner, room_id, lane);
    for holder in [&owner, &reader] {
        assert_eq!(standing_of(holder, room_id, later), EFFECTIVE);
    }
    assert_same_everywhere(&[&owner, &reader], room_id, &[later], "partial");
}

/// A chain that signs an earlier time after a later one cannot move back
/// across a loss: once a position of it lies past the window, every later
/// position does, on every member and in every order. A position merely
/// backdated inside the window is the accepted cost.
#[test]
fn a_backdated_post_after_a_late_one_stays_refused() {
    let owner = TestAccount::create("ls-backdate-owner");
    let bob = TestAccount::create("ls-backdate-bob");
    let reader = TestAccount::create("ls-backdate-reader");
    let bob_account = bob.account_id();
    let (room_id, general) = room_with_members(&owner, &[&bob, &reader], 1_000);
    let rooms = bob.app.scoped_rooms();
    rooms
        .ensure_writer_lane(bob.device(), room_id, general, 1_500)
        .unwrap();
    owner
        .app
        .scoped_rooms()
        .kick_member(owner.device(), room_id, bob_account, 2_000)
        .expect("kick bob");
    // Inside the window: kept, as the model accepts.
    let inside = rooms
        .send_text(bob.device(), room_id, general, "inside", 3_000)
        .unwrap()
        .operation_id;
    let late = rooms
        .send_text(bob.device(), room_id, general, "late", 500_000)
        .unwrap()
        .operation_id;
    super::pacing::MODIFIED_CLIENT.with(|modified| modified.set(true));
    let backdated = rooms
        .send_text(bob.device(), room_id, general, "backdated", 3_500)
        .unwrap()
        .operation_id;
    super::pacing::MODIFIED_CLIENT.with(|modified| modified.set(false));
    let lane = lane_of(&bob, room_id, general, bob_account);
    import_scope(&bob, &reader, room_id, lane);
    import_space(&owner, &reader, room_id);
    import_scope(&bob, &owner, room_id, lane);
    for holder in [&owner, &reader] {
        assert_eq!(standing_of(holder, room_id, inside), EFFECTIVE);
        assert!(refused(standing_of(holder, room_id, late)));
        assert_ne!(
            standing_of(holder, room_id, backdated),
            EFFECTIVE,
            "a backdated position after a late one stands"
        );
    }
    assert_same_everywhere(
        &[&owner, &reader],
        room_id,
        &[inside, late, backdated],
        "backdated",
    );
}

/// A role removed and given again: the stale delete signed in the gap stays
/// refused, the delete after the re-grant stands, on every member.
#[test]
fn a_regrant_allows_a_later_use_but_never_the_gap() {
    let owner = TestAccount::create("ls-regrant-owner");
    let bob = TestAccount::create("ls-regrant-bob");
    let reader = TestAccount::create("ls-regrant-reader");
    let bob_account = bob.account_id();
    let (room_id, general) = room_with_members(&owner, &[&bob, &reader], 1_000);
    send(&reader, room_id, general, "gap target", 1_300);
    send(&reader, room_id, general, "later target", 1_310);
    let reader_lane = lane_of(&reader, room_id, general, reader.account_id());
    import_scope(&reader, &bob, room_id, reader_lane);
    import_scope(&reader, &owner, room_id, reader_lane);
    let targets = creates_of(&reader, reader_lane);
    let role = make_role_holder(
        &owner,
        &bob,
        &[&bob, &reader],
        room_id,
        "Moderators",
        RoomPermissions::DELETE_OTHERS_MESSAGES,
        1_400,
    );
    owner
        .app
        .scoped_rooms()
        .unassign_role(owner.device(), room_id, role, bob_account, 2_000)
        .expect("demote bob");
    let rooms = bob.app.scoped_rooms();
    rooms
        .ensure_writer_lane(bob.device(), room_id, general, 1_500)
        .unwrap();
    let gap = rooms
        .delete_message(bob.device(), room_id, general, targets[0], 400_000)
        .expect("the stale device deletes in the gap");
    owner
        .app
        .scoped_rooms()
        .assign_role(owner.device(), room_id, role, bob_account, 800_000)
        .expect("give bob the role again");
    import_space(&owner, &bob, room_id);
    let regranted = rooms
        .delete_message(bob.device(), room_id, general, targets[1], 900_000)
        .expect("bob deletes again under the new grant");
    let lane = lane_of(&bob, room_id, general, bob_account);
    import_scope(&bob, &reader, room_id, lane);
    import_space(&owner, &reader, room_id);
    import_scope(&bob, &owner, room_id, lane);
    for holder in [&owner, &reader] {
        assert_eq!(
            tombstones(holder, room_id, targets[0]),
            Some(0),
            "the gap target stays"
        );
        assert_eq!(
            tombstones(holder, room_id, targets[1]),
            Some(1),
            "the later delete lands"
        );
    }
    assert_same_everywhere(&[&owner, &reader], room_id, &[gap, regranted], "regrant");
}

/// A private channel reached through a role: a manager who cannot read the
/// channel removes the role, and the subject's stale post there after the
/// window is refused on every reader, its earlier post kept.
#[test]
fn an_access_loss_by_a_non_reader_blocks_the_subject_in_a_private_channel() {
    let owner = TestAccount::create("ls-private-owner");
    let manager = TestAccount::create("ls-private-manager");
    let bob = TestAccount::create("ls-private-bob");
    let reader = TestAccount::create("ls-private-reader");
    let bob_account = bob.account_id();
    let (room_id, _general) = room_with_members(&owner, &[&manager, &bob, &reader], 1_000);
    let staff = channel_for(&owner, &[&reader], room_id, "staff", 1_200);
    make_manager(&owner, &manager, &[&manager], room_id, 1_300);
    let crew = make_role_holder(
        &owner,
        &bob,
        &[&manager, &bob, &reader],
        room_id,
        "Crew",
        RoomPermissions::NONE,
        1_400,
    );
    owner
        .app
        .scoped_rooms()
        .grant_channel_access(
            owner.device(),
            room_id,
            staff,
            RoomChannelAccessGrantee::Role { role_id: crew },
            RoomChannelAccessMode::READ_WRITE,
            1_500,
        )
        .expect("grant staff to the crew");
    let staff_scope = authoring::channel_scope(room_id, staff);
    let owner_lane = lane_of(&owner, room_id, staff, owner.account_id());
    for member in [&manager, &bob, &reader] {
        import_space(&owner, member, room_id);
    }
    for member in [&bob, &reader] {
        import_scope(&owner, member, room_id, staff_scope);
        import_scope(&owner, member, room_id, owner_lane);
    }
    assert!(
        space_state(&manager, room_id)
            .channel_lane_basis(staff, manager.account_id())
            .is_none(),
        "the manager cannot read staff"
    );
    let rooms = bob.app.scoped_rooms();
    rooms
        .ensure_writer_lane(bob.device(), room_id, staff, 1_600)
        .unwrap();
    let before = rooms
        .send_text(bob.device(), room_id, staff, "before", 1_601)
        .unwrap()
        .operation_id;
    manager
        .app
        .scoped_rooms()
        .unassign_role(manager.device(), room_id, crew, bob_account, 2_000)
        .expect("the manager removes the crew role");
    let after = rooms
        .send_text(bob.device(), room_id, staff, "after", 400_000)
        .unwrap()
        .operation_id;
    let lane = lane_of(&bob, room_id, staff, bob_account);
    import_scope(&bob, &reader, room_id, lane);
    import_space(&manager, &reader, room_id);
    import_space(&manager, &owner, room_id);
    import_scope(&bob, &owner, room_id, lane);
    for holder in [&owner, &reader] {
        assert_eq!(standing_of(holder, room_id, before), EFFECTIVE);
        assert!(
            refused(standing_of(holder, room_id, after)),
            "the post after the access loss stands: {:?}",
            standing_of(holder, room_id, after)
        );
    }
    assert_same_everywhere(&[&owner, &reader], room_id, &[before, after], "private");
}

/// What a manager's clock can and cannot do to honest history (ADR 0066):
/// a kick is never dated more than the future-dated slack before the
/// governance it names (ADR 0062 R4, `governance_step`; the evaluator refuses a
/// forged one as `ClockBeforeParent`), so everything the subject wrote
/// before that governance stays shown; what a loss refuses is never deleted
/// -- it stays stored, signed and judgeable.
#[test]
fn a_manager_cannot_backdate_a_loss_over_honest_history() {
    let owner = TestAccount::create("ls-hide-owner");
    let moderator = TestAccount::create("ls-hide-moderator");
    let bob = TestAccount::create("ls-hide-bob");
    let bob_account = bob.account_id();
    let (room_id, general) = room_with_members(&owner, &[&moderator, &bob], 10_001_000);
    send(&bob, room_id, general, "honest", 10_001_150);
    make_moderator(&owner, &moderator, room_id, 10_001_200);
    let later = bob
        .app
        .scoped_rooms()
        .send_text(bob.device(), room_id, general, "later", 10_400_000)
        .unwrap()
        .operation_id;
    let lane = lane_of(&bob, room_id, general, bob_account);
    import_scope(&bob, &owner, room_id, lane);
    import_scope(&bob, &moderator, room_id, lane);
    let honest: Vec<RoomOperationId> = creates_of(&bob, lane)
        .into_iter()
        .filter(|create| *create != later)
        .collect();
    // The moderator's clock claims the distant past.
    let kick = moderator
        .app
        .scoped_rooms()
        .kick_member(moderator.device(), room_id, bob_account, 10)
        .expect("the moderator kicks bob");
    let kicked_at = space_state(&moderator, room_id)
        .created_at(kick)
        .expect("the kick's time");
    assert!(
        kicked_at + hub_room::FUTURE_DATED_MS >= 10_001_210,
        "the kick is dated before the governance it names: {kicked_at}"
    );
    import_space(&moderator, &owner, room_id);
    for holder in [&owner, &moderator] {
        for message in &honest {
            assert_eq!(standing_of(holder, room_id, *message), EFFECTIVE);
        }
        assert!(refused(standing_of(holder, room_id, later)));
        for message in honest.iter().chain([&later]) {
            assert!(
                authoring::find_scope_operation(holder.app.store(), lane, *message)
                    .unwrap()
                    .is_some(),
                "history was deleted"
            );
        }
    }
}

/// O(1) per event: a kick's judgment reads the same number of lane rows
/// whether the subject wrote little or much.
#[test]
fn a_loss_costs_the_same_on_a_long_history() {
    let mut reads = Vec::new();
    for posts in [8_u64, 64] {
        let owner = TestAccount::create(&format!("ls-cost-owner-{posts}"));
        let bob = TestAccount::create(&format!("ls-cost-bob-{posts}"));
        let third = TestAccount::create(&format!("ls-cost-third-{posts}"));
        let bob_account = bob.account_id();
        let (room_id, general) = room_with_members(&owner, &[&bob, &third], 1_000);
        let rooms = bob.app.scoped_rooms();
        rooms
            .ensure_writer_lane(bob.device(), room_id, general, 1_500)
            .unwrap();
        for index in 0..posts {
            rooms
                .send_text(
                    bob.device(),
                    room_id,
                    general,
                    &format!("post {index}"),
                    100_000 + index * 60_000,
                )
                .unwrap();
        }
        import_scope(
            &bob,
            &third,
            room_id,
            lane_of(&bob, room_id, general, bob_account),
        );
        owner
            .app
            .scoped_rooms()
            .kick_member(owner.device(), room_id, bob_account, 100_000_000)
            .expect("kick bob");
        let knobs = third.app.scoped_room_runtime.index_knobs();
        knobs.take_lane_rows();
        import_space(&owner, &third, room_id);
        reads.push(knobs.take_lane_rows());
    }
    assert!(
        reads[1] <= reads[0] + 16,
        "a loss read more lane rows on the longer history: {reads:?}"
    );
}
