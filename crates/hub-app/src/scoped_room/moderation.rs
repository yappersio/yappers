//! The local account's standing over a Space's membership (ADR 0055 plan
//! slice S36a): what [`ScopedRoomUseCases::space_moderation`] reports, so a
//! member list offers exactly the kicks, bans, unbans and leave the `denial`
//! use cases would accept, read from the same Space fold they decide their
//! refusals from. Nothing here authors anything.
//!
//! # Bans
//!
//! [`ScopedSpaceState::effective_bans`] answers one account's effective bans
//! but enumerates no banned accounts, and a ban need not name a member --
//! [`ScopedRoomUseCases::ban_member`] bans an account that never joined -- so
//! the candidates are read from the Space scope's own admitted operations:
//! every one the fold holds as a ban with effect
//! ([`ScopedSpaceState::denial`]). Each candidate is then asked of the fold,
//! which leaves out every ban an unban has observed. Only an account that may
//! unban is shown them -- they are listed to be lifted -- so nobody else pays
//! for the scan.

use std::collections::BTreeSet;

use hub_core::{
    ids::{AccountId, RoomId, RoomOperationId},
    room_permissions::RoomPermissions,
    room_scope::RoomScopeIdBody,
    room_scoped_control::RoomScopedDenialKind,
};
use hub_room::ScopedSpaceState;
use hub_store::Store;

use super::{ScopedProjectionError, ScopedRoomError, ScopedRoomUseCases, authoring};

/// What the local account may do about one Space's membership (ADR 0055
/// plan slice S36a), read from its current permission mask: `can_kick`,
/// `can_ban` and `can_unban` are its own `kick`, `ban` and `unban` bits (the
/// owner holds every bit), and every member but the owner may leave. `bans`
/// lists the Space's effective bans, in ascending account order, only for an
/// account that may lift them; it is empty for everyone else.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ScopedSpaceModeration {
    pub can_kick: bool,
    pub can_ban: bool,
    pub can_unban: bool,
    pub can_leave: bool,
    pub bans: Vec<ScopedSpaceBan>,
}

/// One banned account and every effective ban of it, in ascending operation
/// id order: exactly the bans [`ScopedRoomUseCases::unban_member`] observes
/// when it lifts them.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ScopedSpaceBan {
    pub account_id: AccountId,
    pub ban_operation_ids: Vec<RoomOperationId>,
}

impl ScopedRoomUseCases {
    /// `room_id`'s [`ScopedSpaceModeration`] for the local account, which must
    /// currently be a Space member: otherwise the same typed refusal
    /// [`Self::space_members`] gives ([`ScopedRoomError::NotSpaceMember`]),
    /// which is also what a member reads once it has left or its removal has
    /// arrived.
    pub fn space_moderation(
        &self,
        room_id: RoomId,
    ) -> Result<ScopedSpaceModeration, ScopedProjectionError> {
        let local_account_id = self.local_account_id()?;
        let space_scope = authoring::space_scope(room_id);
        let state = authoring::fetch_state(&self.app, room_id, &[space_scope])?;
        // `None` exactly when the local account is no current member.
        let Some(held) = state.permission_of(local_account_id) else {
            return Err(ScopedRoomError::NotSpaceMember {
                room_id,
                account_id: local_account_id,
            }
            .into());
        };
        let can_unban = held.contains(RoomPermissions::UNBAN);
        let bans = if can_unban {
            effective_bans(self.app.store(), &state, space_scope)?
        } else {
            Vec::new()
        };
        Ok(ScopedSpaceModeration {
            can_kick: held.contains(RoomPermissions::KICK),
            can_ban: held.contains(RoomPermissions::BAN),
            can_unban,
            can_leave: state.owner_account_id() != Some(local_account_id),
            bans,
        })
    }
}

/// Every effective ban `state` -- the fold of `space_scope` -- holds, by
/// banned account in ascending order: see the module doc's "Bans".
fn effective_bans(
    store: &Store,
    state: &ScopedSpaceState,
    space_scope: RoomScopeIdBody,
) -> Result<Vec<ScopedSpaceBan>, ScopedRoomError> {
    let banned: BTreeSet<AccountId> = authoring::fetch_scope_operations(store, space_scope)?
        .iter()
        .filter_map(|operation| state.denial(operation.unsigned.operation_id))
        .filter(|denial| denial.kind == RoomScopedDenialKind::ACCOUNT_BANNED)
        .map(|denial| denial.subject_account_id)
        .collect();
    Ok(banned
        .into_iter()
        .filter_map(|account_id| {
            let ban_operation_ids: Vec<RoomOperationId> =
                state.effective_bans(account_id).collect();
            (!ban_operation_ids.is_empty()).then_some(ScopedSpaceBan {
                account_id,
                ban_operation_ids,
            })
        })
        .collect())
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use hub_crypto::{DeviceKeyBundle, VaultPassword};
    use hub_store::LocalIdentity;

    use super::*;
    use crate::{HubApp, InitialVaultProtector, UnlockedLocalDevice};

    /// One locally created account plus its data directory, closed over its
    /// own `HubApp`: `projection_tests`' own fixture, copied rather than
    /// shared like every sibling test module's.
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

        fn moderation(&self, room_id: RoomId) -> ScopedSpaceModeration {
            self.app
                .scoped_rooms()
                .space_moderation(room_id)
                .expect("read the Space's moderation")
        }
    }

    /// Imports `from`'s whole Space scope into `to` and requires nothing to be
    /// rejected.
    fn import_space_scope(from: &TestAccount, to: &TestAccount, room_id: RoomId) {
        let operations =
            authoring::fetch_scope_operations(from.app.store(), authoring::space_scope(room_id))
                .expect("read the source Space scope");
        let report = to
            .app
            .scoped_rooms()
            .import_operations(room_id, operations, Vec::new())
            .expect("import the Space scope");
        assert!(report.rejected.is_empty(), "import rejected: {report:?}");
    }

    /// Creates a Space as `owner` and admits `member`'s accepted invite, the
    /// sequence `projection_tests`' own `setup_space_membership` runs, with no
    /// channel. Consumes `base_ms ..= base_ms + 30`.
    fn space_with_member(owner: &TestAccount, member: &TestAccount, base_ms: u64) -> RoomId {
        let owner_rooms = owner.app.scoped_rooms();
        let member_rooms = member.app.scoped_rooms();
        let room_id = owner_rooms
            .create_space(owner.device(), "Space", base_ms)
            .expect("create space")
            .room_id;
        let owner_authority = owner_rooms
            .local_account_authority(room_id)
            .expect("owner local authority");
        let member_authority = member_rooms
            .local_account_authority(room_id)
            .expect("member local authority");
        member_rooms.register_account_authority(owner_authority);
        owner_rooms.register_account_authority(member_authority);

        let ticket = owner_rooms
            .invite(owner.device(), room_id, member.account_id(), base_ms + 10)
            .expect("invite member");
        import_space_scope(owner, member, room_id);
        let request = member_rooms
            .request_join(member.device(), &ticket, base_ms + 20)
            .expect("build join request");
        let acceptance = member_rooms
            .accept_join(member.device(), &ticket, request, base_ms + 30)
            .expect("member accepts the invite");
        let report = owner_rooms
            .import_operations(room_id, vec![acceptance.clone()], Vec::new())
            .expect("owner imports the acceptance");
        assert!(
            report.admitted.contains(&acceptance.unsigned.operation_id),
            "{report:?}"
        );
        room_id
    }

    /// The owner holds every bit and may not leave; a member holds none of
    /// `kick`, `ban` and `unban` and may leave. Neither is shown a ban while
    /// none is in force.
    #[test]
    fn owner_moderates_and_a_member_may_only_leave() {
        let owner = TestAccount::create("s36a-owner-1");
        let member = TestAccount::create("s36a-member-1");
        let room_id = space_with_member(&owner, &member, 1_000);

        assert_eq!(
            owner.moderation(room_id),
            ScopedSpaceModeration {
                can_kick: true,
                can_ban: true,
                can_unban: true,
                can_leave: false,
                bans: Vec::new(),
            }
        );
        assert_eq!(
            member.moderation(room_id),
            ScopedSpaceModeration {
                can_kick: false,
                can_ban: false,
                can_unban: false,
                can_leave: true,
                bans: Vec::new(),
            }
        );
    }

    /// An unbanner is shown every effective ban by account -- a member's and
    /// an account's that never joined alike -- until an unban lifts it.
    #[test]
    fn an_unbanner_sees_each_effective_ban_until_it_is_lifted() {
        let owner = TestAccount::create("s36a-owner-2");
        let member = TestAccount::create("s36a-member-2");
        let member_account = member.account_id();
        let stranger = AccountId::from_bytes([0x5a; 32]);
        let room_id = space_with_member(&owner, &member, 1_000);
        let use_cases = owner.app.scoped_rooms();

        let member_ban = use_cases
            .ban_member(owner.device(), room_id, member_account, 2_000)
            .expect("owner bans the member");
        let stranger_ban = use_cases
            .ban_member(owner.device(), room_id, stranger, 2_010)
            .expect("owner bans an account that never joined");
        let stranger_bans = ScopedSpaceBan {
            account_id: stranger,
            ban_operation_ids: vec![stranger_ban],
        };
        let mut expected = vec![
            ScopedSpaceBan {
                account_id: member_account,
                ban_operation_ids: vec![member_ban],
            },
            stranger_bans.clone(),
        ];
        expected.sort_by_key(|ban| ban.account_id);
        assert_eq!(owner.moderation(room_id).bans, expected);

        use_cases
            .unban_member(owner.device(), room_id, member_account, 2_020)
            .expect("owner unbans the member");
        assert_eq!(owner.moderation(room_id).bans, vec![stranger_bans]);
    }

    /// A member without `unban` is shown no bans, even one its own fold holds.
    #[test]
    fn a_member_who_may_not_unban_is_shown_no_bans() {
        let owner = TestAccount::create("s36a-owner-3");
        let member = TestAccount::create("s36a-member-3");
        let stranger = AccountId::from_bytes([0x5a; 32]);
        let room_id = space_with_member(&owner, &member, 1_000);
        owner
            .app
            .scoped_rooms()
            .ban_member(owner.device(), room_id, stranger, 2_000)
            .expect("owner bans an account that never joined");
        import_space_scope(&owner, &member, room_id);

        let member_state =
            authoring::fetch_state(&member.app, room_id, &[authoring::space_scope(room_id)])
                .expect("fold the member's Space scope");
        assert!(member_state.is_banned(stranger));
        let moderation = member.moderation(room_id);
        assert!(!moderation.can_unban);
        assert!(moderation.bans.is_empty());
    }

    /// Only a current member may read it: an account holding no membership of
    /// the Space, and one that has left it, are both refused as no member.
    #[test]
    fn a_non_member_cannot_read_space_moderation() {
        let owner = TestAccount::create("s36a-owner-4");
        let member = TestAccount::create("s36a-member-4");
        let owner_account = owner.account_id();
        let member_account = member.account_id();
        let room_id = space_with_member(&owner, &member, 1_000);

        let unknown_room = RoomId::from_bytes([0x11; 32]);
        assert!(matches!(
            owner.app.scoped_rooms().space_moderation(unknown_room),
            Err(ScopedProjectionError::Room(ScopedRoomError::NotSpaceMember {
                account_id,
                ..
            })) if account_id == owner_account
        ));

        member
            .app
            .scoped_rooms()
            .leave_space(member.device(), room_id, 2_000)
            .expect("member leaves");
        assert!(matches!(
            member.app.scoped_rooms().space_moderation(room_id),
            Err(ScopedProjectionError::Room(ScopedRoomError::NotSpaceMember {
                account_id,
                ..
            })) if account_id == member_account
        ));
    }
}
