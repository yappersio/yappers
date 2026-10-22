//! In-process tests for the Space mirror's gate: who may mirror a Space (its
//! owner, an Admin, a holder of MANAGE_SPACE or MIRROR_SPACE), the local
//! switch [`super::ScopedRoomUseCases::is_mirrored`] keyed on that standing,
//! a chosen mirror revoked when the standing goes (a role change, a kick,
//! leaving) and noted once for the desktop, and the presence mirror hint
//! counted -- for the member badge, the attachment holder order and the
//! session ranking -- only from members who may mirror now.
//!
//! Data moves between accounts with
//! [`super::ScopedRoomUseCases::import_operations`], as in `roles_tests.rs`;
//! no session runs, so governance is authored against small constants. The
//! presence states are handed to the book as a session would hand over
//! validated ones, created at the wall clock the readers judge them by.
//! `TestAccount` and the fixtures are trimmed copies of `roles_tests.rs`' own,
//! per the sibling modules' habit of copying rather than sharing helpers.

use std::{collections::BTreeSet, sync::Arc};

use hub_core::{
    ids::{AccountId, DeviceId, RoomId, RoomOperationId},
    presence_state::{
        PresenceFlags, PresenceIncarnation, PresenceStateExt, PresenceStateUnsigned,
        SignedPresenceState,
    },
    room_permissions::RoomPermissions,
    wire::{Ed25519Signature, WireVersion},
};
use hub_crypto::{DeviceKeyBundle, VaultPassword};
use hub_store::LocalIdentity;

use crate::{HubApp, InitialVaultProtector, UnlockedLocalDevice};

use super::{authoring, governance, voice_presence::presence_now_ms};

/// One locally created account plus its data directory, closed over its own
/// `HubApp`: `roles_tests.rs`' own, trimmed.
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

/// Imports `from`'s whole Space scope into `to`, and requires nothing to be
/// rejected.
fn import_space(from: &TestAccount, to: &TestAccount, room_id: RoomId) {
    let operations =
        authoring::fetch_scope_operations(from.app.store(), authoring::space_scope(room_id))
            .expect("read the Space scope");
    let report = to
        .app
        .scoped_rooms()
        .import_operations(room_id, operations, Vec::new())
        .expect("import the Space scope");
    assert!(report.rejected.is_empty(), "import rejected: {report:?}");
}

/// Creates a Space as `owner` and admits every one of `members`, then imports
/// the owner's Space scope into each. Consumes
/// `base_ms ..= base_ms + 30 * members.len()`.
fn space_with_members(owner: &TestAccount, members: &[&TestAccount], base_ms: u64) -> RoomId {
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
    let mut step_ms = base_ms + 10;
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
        step_ms += 30;
    }
    for member in members {
        import_space(owner, member, room_id);
    }
    room_id
}

/// Defines a role holding `permissions` alone as `owner`, assigns it to
/// `holder` and imports the Space scope into every one of `readers`. Returns
/// the role's id. Consumes `at_ms ..= at_ms + 10`.
fn give_role(
    owner: &TestAccount,
    holder: &TestAccount,
    readers: &[&TestAccount],
    room_id: RoomId,
    permissions: RoomPermissions,
    at_ms: u64,
) -> RoomOperationId {
    let owner_rooms = owner.app.scoped_rooms();
    let role_id = owner_rooms
        .define_role(
            owner.device(),
            room_id,
            "Keepers",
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
        .expect("assign the role");
    for reader in readers {
        import_space(owner, reader, room_id);
    }
    role_id
}

/// A state of `account`'s device `device` offering itself as `room_id`'s
/// mirror, created now, as validation passed it: the book never checks a
/// signature itself.
fn mirror_hint(room_id: RoomId, account: AccountId, device: u8) -> SignedPresenceState {
    SignedPresenceState {
        version: WireVersion::new(),
        unsigned: PresenceStateUnsigned {
            version: WireVersion::new(),
            room_id,
            account_id: account,
            device_id: DeviceId::from_bytes([device; DeviceId::BYTE_LEN]),
            device_generation: 1,
            incarnation: PresenceIncarnation::from_bytes([device; 16]),
            sequence: 1,
            flags: PresenceFlags::NONE,
            created_at_ms: presence_now_ms().expect("the wall clock"),
            ext: PresenceStateExt {
                mirror: Some(()),
                ..PresenceStateExt::default()
            },
        },
        device_signature: Ed25519Signature::from_bytes([1; 64]),
    }
}

/// Hands `reader`'s presence book mirror hints from every one of `senders`.
fn hear_mirror_hints(reader: &TestAccount, room_id: RoomId, senders: &[&TestAccount]) {
    let states = senders
        .iter()
        .enumerate()
        .map(|(index, sender)| mirror_hint(room_id, sender.account_id(), index as u8 + 1))
        .collect();
    reader
        .app
        .scoped_room_runtime
        .space_presence()
        .admit_validated(room_id, states, presence_now_ms().expect("the wall clock"));
}

/// Whether `reader`'s member list badges `account` as a mirror, and shows it
/// online.
fn badge_of(reader: &TestAccount, room_id: RoomId, account: AccountId) -> (bool, bool) {
    let row = reader
        .app
        .scoped_rooms()
        .space_presence(room_id)
        .expect("read the Space's presence")
        .into_iter()
        .find(|row| row.account_id == account)
        .expect("a listed member");
    (row.mirror, row.online)
}

/// The owner, an Admin and the holders of MANAGE_SPACE or MIRROR_SPACE may
/// mirror a Space; a member with neither, and an outsider, may not -- as
/// every device's governance resolves it, and as each device's own use case
/// answers for itself.
#[test]
fn may_mirror_follows_ownership_admins_manage_space_and_mirror_space() {
    let owner = TestAccount::create("gate-owner");
    let keeper = TestAccount::create("gate-keeper");
    let manager = TestAccount::create("gate-manager");
    let admin = TestAccount::create("gate-admin");
    let plain = TestAccount::create("gate-plain");
    let outsider = TestAccount::create("gate-outsider");
    let members = [&keeper, &manager, &admin, &plain];
    let room_id = space_with_members(&owner, &members, 1_000);
    give_role(
        &owner,
        &keeper,
        &members,
        room_id,
        RoomPermissions::MIRROR_SPACE,
        1_200,
    );
    give_role(
        &owner,
        &manager,
        &members,
        room_id,
        RoomPermissions::MANAGE_SPACE,
        1_300,
    );
    owner
        .app
        .scoped_rooms()
        .appoint_admin(owner.device(), room_id, admin.account_id(), 1_400)
        .expect("appoint the Admin");
    for member in members {
        import_space(&owner, member, room_id);
    }

    for reader in [&owner, &keeper, &plain] {
        let state = governance::state(&reader.app, room_id).expect("read the governance");
        assert!(state.may_mirror(owner.account_id()), "the owner");
        assert!(state.may_mirror(keeper.account_id()), "MIRROR_SPACE");
        assert!(state.may_mirror(manager.account_id()), "MANAGE_SPACE");
        assert!(state.may_mirror(admin.account_id()), "an Admin");
        assert!(!state.may_mirror(plain.account_id()), "a plain member");
        assert!(!state.may_mirror(outsider.account_id()), "no member");
    }
    for (account, may) in [
        (&owner, true),
        (&keeper, true),
        (&manager, true),
        (&admin, true),
        (&plain, false),
    ] {
        assert_eq!(
            account
                .app
                .scoped_rooms()
                .may_mirror(room_id)
                .expect("read the standing"),
            may
        );
    }
}

/// A plain member's mirror choice never turns its switch on: the Space is
/// left out and noted as revoked, so the desktop drops the stale consent.
#[test]
fn choosing_a_mirror_without_the_standing_leaves_the_switch_off() {
    let owner = TestAccount::create("refuse-owner");
    let plain = TestAccount::create("refuse-plain");
    let room_id = space_with_members(&owner, &[&plain], 1_000);
    let rooms = plain.app.scoped_rooms();
    let revocations = rooms.subscribe_mirror_revocations();

    rooms.set_mirrored_spaces(BTreeSet::from([room_id]));
    assert!(!rooms.is_mirrored(room_id));
    assert!(rooms.mirrored_spaces().is_empty());
    assert!(revocations.has_changed().expect("the watch is open"));
    assert_eq!(rooms.take_mirror_revocations(), BTreeSet::from([room_id]));

    let owner_rooms = owner.app.scoped_rooms();
    owner_rooms.set_mirrored_spaces(BTreeSet::from([room_id]));
    assert!(owner_rooms.is_mirrored(room_id));
    assert_eq!(owner_rooms.mirrored_spaces(), BTreeSet::from([room_id]));
    assert!(owner_rooms.take_mirror_revocations().is_empty());
}

/// A member whose role stops allowing it loses its mirror as the change
/// lands: the switch goes off, the revocation is noted once, and the role
/// coming back turns nothing on again.
#[test]
fn losing_the_role_turns_the_mirror_off_and_notes_it_once() {
    let owner = TestAccount::create("revoke-owner");
    let keeper = TestAccount::create("revoke-keeper");
    let room_id = space_with_members(&owner, &[&keeper], 1_000);
    let role_id = give_role(
        &owner,
        &keeper,
        &[&keeper],
        room_id,
        RoomPermissions::MIRROR_SPACE,
        1_100,
    );
    let rooms = keeper.app.scoped_rooms();
    rooms.set_mirrored_spaces(BTreeSet::from([room_id]));
    assert!(rooms.is_mirrored(room_id));
    assert!(rooms.take_mirror_revocations().is_empty());
    let mut revocations = rooms.subscribe_mirror_revocations();
    revocations.borrow_and_update();

    owner
        .app
        .scoped_rooms()
        .unassign_role(owner.device(), room_id, role_id, keeper.account_id(), 1_200)
        .expect("take the role back");
    import_space(&owner, &keeper, room_id);
    assert!(!rooms.is_mirrored(room_id));
    assert!(rooms.mirrored_spaces().is_empty());
    assert!(revocations.has_changed().expect("the watch is open"));
    assert_eq!(rooms.take_mirror_revocations(), BTreeSet::from([room_id]));
    assert!(rooms.take_mirror_revocations().is_empty(), "noted once");

    owner
        .app
        .scoped_rooms()
        .assign_role(owner.device(), room_id, role_id, keeper.account_id(), 1_300)
        .expect("give the role again");
    import_space(&owner, &keeper, room_id);
    assert!(rooms.may_mirror(room_id).expect("read the standing"));
    assert!(!rooms.is_mirrored(room_id), "regaining it turns nothing on");
    assert!(rooms.take_mirror_revocations().is_empty());
}

/// A mirror that leaves the Space, or is kicked from it, is revoked the same
/// way.
#[test]
fn leaving_or_being_kicked_revokes_the_mirror() {
    let owner = TestAccount::create("depart-owner");
    let leaver = TestAccount::create("depart-leaver");
    let kicked = TestAccount::create("depart-kicked");
    let room_id = space_with_members(&owner, &[&leaver, &kicked], 1_000);
    give_role(
        &owner,
        &leaver,
        &[&leaver, &kicked],
        room_id,
        RoomPermissions::MIRROR_SPACE,
        1_200,
    );
    give_role(
        &owner,
        &kicked,
        &[&leaver, &kicked],
        room_id,
        RoomPermissions::MANAGE_SPACE,
        1_300,
    );

    let leaver_rooms = leaver.app.scoped_rooms();
    leaver_rooms.set_mirrored_spaces(BTreeSet::from([room_id]));
    assert!(leaver_rooms.is_mirrored(room_id));
    leaver_rooms
        .leave_space(leaver.device(), room_id, 1_400)
        .expect("leave the Space");
    assert!(!leaver_rooms.is_mirrored(room_id));
    assert_eq!(
        leaver_rooms.take_mirror_revocations(),
        BTreeSet::from([room_id])
    );

    let kicked_rooms = kicked.app.scoped_rooms();
    kicked_rooms.set_mirrored_spaces(BTreeSet::from([room_id]));
    assert!(kicked_rooms.is_mirrored(room_id));
    owner
        .app
        .scoped_rooms()
        .kick_member(owner.device(), room_id, kicked.account_id(), 1_500)
        .expect("kick the mirror");
    let operations =
        authoring::fetch_scope_operations(owner.app.store(), authoring::space_scope(room_id))
            .expect("read the Space scope");
    kicked_rooms
        .import_operations(room_id, operations, Vec::new())
        .expect("the kick reaches the kicked device");
    assert!(!kicked_rooms.is_mirrored(room_id));
    assert_eq!(
        kicked_rooms.take_mirror_revocations(),
        BTreeSet::from([room_id])
    );
}

/// The mirror hint counts only from a member who may mirror under the
/// current governance: the member badge, the holder order's mirrors
/// (`mirrored_peers`) and the session ranking's (`mirrored_among`) all leave
/// a plain member's hint out and keep a permitted mirror's, and follow a role
/// change at once.
#[test]
fn the_mirror_hint_counts_only_from_members_who_may_mirror() {
    let owner = TestAccount::create("hint-owner");
    let keeper = TestAccount::create("hint-keeper");
    let plain = TestAccount::create("hint-plain");
    let quiet = TestAccount::create("hint-quiet");
    let room_id = space_with_members(&owner, &[&keeper, &plain, &quiet], 1_000);
    let role_id = give_role(
        &owner,
        &keeper,
        &[&keeper],
        room_id,
        RoomPermissions::MIRROR_SPACE,
        1_200,
    );
    hear_mirror_hints(&owner, room_id, &[&keeper, &plain]);
    let rooms = owner.app.scoped_rooms();
    let asked = BTreeSet::from([keeper.account_id(), plain.account_id(), quiet.account_id()]);

    assert_eq!(
        rooms.mirrored_peers(room_id),
        BTreeSet::from([keeper.account_id()]),
        "the holder order prefers the permitted mirror alone"
    );
    assert_eq!(
        rooms.mirrored_among(room_id, &asked),
        BTreeSet::from([keeper.account_id()]),
        "the session ranking prefers the permitted mirror alone"
    );
    assert_eq!(badge_of(&owner, room_id, keeper.account_id()), (true, true));
    assert_eq!(
        badge_of(&owner, room_id, plain.account_id()),
        (false, true),
        "online, but no badge without the standing"
    );
    assert_eq!(
        badge_of(&owner, room_id, quiet.account_id()),
        (false, false)
    );

    // The standing moves to the plain member: the hints follow at once.
    owner
        .app
        .scoped_rooms()
        .unassign_role(owner.device(), room_id, role_id, keeper.account_id(), 1_300)
        .expect("take the role back");
    give_role(
        &owner,
        &plain,
        &[],
        room_id,
        RoomPermissions::MIRROR_SPACE,
        1_400,
    );
    assert_eq!(
        rooms.mirrored_peers(room_id),
        BTreeSet::from([plain.account_id()])
    );
    assert_eq!(
        rooms.mirrored_among(room_id, &asked),
        BTreeSet::from([plain.account_id()])
    );
    assert_eq!(
        badge_of(&owner, room_id, keeper.account_id()),
        (false, true)
    );
    assert_eq!(badge_of(&owner, room_id, plain.account_id()), (true, true));
}
