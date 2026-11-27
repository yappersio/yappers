//! The local account's standing over a Space's membership (ADR 0055 plan
//! slice S36a): what [`ScopedRoomUseCases::space_moderation`] reports, so a
//! member list offers exactly the kicks, bans, unbans and leave the `denial`
//! use cases would accept, read from the same governance they decide their
//! refusals from. Nothing here authors anything.
//!
//! # Bans
//!
//! A ban need not name a member -- [`ScopedRoomUseCases::ban_member`] bans
//! an account that never joined -- so the banned accounts are the
//! governance's own list ([`GovernanceState::banned_accounts`]), each with
//! its effective bans ([`GovernanceState::effective_bans`]), every ban an
//! unban has observed left out. Only an account that may unban is shown
//! them: they are listed to be lifted.

use hub_core::{
    ids::{AccountId, RoomId, RoomOperationId},
    room_permissions::RoomPermissions,
};
use hub_room::GovernanceState;

use super::{ScopedProjectionError, ScopedRoomError, ScopedRoomUseCases, governance};

/// What the local account may do about one Space's membership (ADR 0055
/// plan slice S36a), read from its current permission mask: `can_kick`,
/// `can_ban` and `can_unban` are its own `kick`, `ban` and `unban` bits (the
/// owner holds every bit), and every member but the owner may leave. The
/// bans themselves are read on their own page only ([`ScopedRoomUseCases::
/// space_bans`], #93), never with the member list.
///
/// P-MODERATION-SCALE: `can_purge` is its `delete_others_messages` bit,
/// `can_prune` that and `manage_channels`, and `can_set_new_member_wait`
/// its `manage_space` bit; `new_member_wait_minutes` is the Space's current
/// new-member posting wait, 0 for off.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ScopedSpaceModeration {
    pub can_kick: bool,
    pub can_ban: bool,
    pub can_unban: bool,
    pub can_leave: bool,
    pub can_purge: bool,
    pub can_prune: bool,
    pub can_set_new_member_wait: bool,
    pub new_member_wait_minutes: u32,
    /// Moderation pack: whether the local account may put members in
    /// timeout (`moderate_members`) and set the join guard (`manage_space`).
    pub can_time_out: bool,
    pub can_set_join_guard: bool,
    /// The Space's current join guard.
    pub join_guard: super::ScopedJoinGuard,
    /// Every current member in timeout now, with when it ends, by account.
    pub timed_out: Vec<(AccountId, u64)>,
}

/// One banned account and every effective ban of it, in ascending operation
/// id order: exactly the bans [`ScopedRoomUseCases::unban_member`] observes
/// when it lifts them.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ScopedSpaceBan {
    pub account_id: AccountId,
    pub ban_operation_ids: Vec<RoomOperationId>,
    /// #93: when the earliest of them was signed, and by whom.
    pub banned_at_ms: Option<u64>,
    pub banned_by: Option<AccountId>,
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
        let state = governance::state(&self.app, room_id)?;
        // `None` exactly when the local account is no current member.
        let Some(held) = state.permission_of(local_account_id) else {
            return Err(ScopedRoomError::NotSpaceMember {
                room_id,
                account_id: local_account_id,
            }
            .into());
        };
        let can_unban = held.contains(RoomPermissions::UNBAN);
        let can_purge = held.contains(RoomPermissions::DELETE_OTHERS_MESSAGES);
        Ok(ScopedSpaceModeration {
            can_kick: held.contains(RoomPermissions::KICK),
            can_ban: held.contains(RoomPermissions::BAN),
            can_unban,
            can_leave: state.owner_account_id() != Some(local_account_id),
            can_purge,
            can_prune: can_purge && held.contains(RoomPermissions::MANAGE_CHANNELS),
            can_set_new_member_wait: held.contains(RoomPermissions::MANAGE_SPACE),
            new_member_wait_minutes: state.moderation().new_member_wait_minutes(),
            can_time_out: held.contains(RoomPermissions::MODERATE_MEMBERS),
            can_set_join_guard: held.contains(RoomPermissions::MANAGE_SPACE),
            join_guard: self.join_guard(room_id)?,
            timed_out: self.timed_out_members(
                room_id,
                hub_core::time::unix_now_ms().map_err(|_| ScopedRoomError::ClockUnavailable)?,
            )?,
        })
    }

    /// #93: the Space's effective bans, by banned account in ascending
    /// order, for the bans page of Space settings. Needs `ban` or `unban`
    /// ([`ScopedRoomError::Rejected`] with `UnbanPermissionDenied`) and
    /// membership. One row per banned account; nothing per member.
    pub fn space_bans(
        &self,
        room_id: RoomId,
    ) -> Result<Vec<ScopedSpaceBan>, ScopedProjectionError> {
        let local_account_id = self.local_account_id()?;
        let state = governance::state(&self.app, room_id)?;
        let Some(held) = state.permission_of(local_account_id) else {
            return Err(ScopedRoomError::NotSpaceMember {
                room_id,
                account_id: local_account_id,
            }
            .into());
        };
        if !held.contains(RoomPermissions::UNBAN) && !held.contains(RoomPermissions::BAN) {
            return Err(ScopedRoomError::Rejected(
                hub_room::ScopedRejectReason::UnbanPermissionDenied,
            )
            .into());
        }
        Ok(effective_bans(&state))
    }
}

/// Every effective ban `state`, the room's governance, holds, by banned
/// account in ascending order: see the module doc's "Bans".
fn effective_bans(state: &GovernanceState) -> Vec<ScopedSpaceBan> {
    state
        .banned_accounts()
        .map(|account_id| {
            let ban_operation_ids: Vec<RoomOperationId> =
                state.effective_bans(account_id).collect();
            let first = ban_operation_ids
                .iter()
                .filter_map(|id| state.created_at(*id).map(|at| (at, *id)))
                .min();
            ScopedSpaceBan {
                account_id,
                banned_at_ms: first.map(|(at, _)| at),
                banned_by: first
                    .and_then(|(_, id)| state.denial(id))
                    .map(|denial| denial.issuer_account_id),
                ban_operation_ids,
            }
        })
        .collect()
}

/// ADR 0060's signed freshness window, shared by filter and pacing rules.
pub(super) fn anchor_is_fresh(created: u64, anchored: u64) -> bool {
    let skew = hub_core::limits::ALLOWED_CLOCK_SKEW_MS;
    created <= anchored.saturating_add(super::ANCHOR_REFRESH_MS + skew)
        && anchored <= created.saturating_add(skew)
}

pub(super) fn omitted_rule_is_stale(created: u64, rule: u64) -> bool {
    rule.saturating_add(super::ANCHOR_REFRESH_MS + hub_core::limits::ALLOWED_CLOCK_SKEW_MS)
        < created
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use hub_crypto::{DeviceKeyBundle, VaultPassword};
    use hub_store::LocalIdentity;

    use super::{super::authoring, *};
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
                can_purge: true,
                can_prune: true,
                can_set_new_member_wait: true,
                new_member_wait_minutes: 0,
                can_time_out: true,
                can_set_join_guard: true,
                join_guard: super::super::ScopedJoinGuard::default(),
                timed_out: Vec::new(),
            }
        );
        assert_eq!(
            member.moderation(room_id),
            ScopedSpaceModeration {
                can_kick: false,
                can_ban: false,
                can_unban: false,
                can_leave: true,
                can_purge: false,
                can_prune: false,
                can_set_new_member_wait: false,
                new_member_wait_minutes: 0,
                can_time_out: false,
                can_set_join_guard: false,
                join_guard: super::super::ScopedJoinGuard::default(),
                timed_out: Vec::new(),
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
            .ban_member(owner.device(), room_id, member_account, None, 2_000)
            .expect("owner bans the member");
        let stranger_ban = use_cases
            .ban_member(owner.device(), room_id, stranger, None, 2_010)
            .expect("owner bans an account that never joined");
        let owner_account = owner.account_id();
        let stranger_bans = ScopedSpaceBan {
            account_id: stranger,
            ban_operation_ids: vec![stranger_ban],
            banned_at_ms: Some(2_010),
            banned_by: Some(owner_account),
        };
        let mut expected = vec![
            ScopedSpaceBan {
                account_id: member_account,
                ban_operation_ids: vec![member_ban],
                banned_at_ms: Some(2_000),
                banned_by: Some(owner_account),
            },
            stranger_bans.clone(),
        ];
        expected.sort_by_key(|ban| ban.account_id);
        assert_eq!(use_cases.space_bans(room_id).unwrap(), expected);

        use_cases
            .unban_member(owner.device(), room_id, member_account, 2_020)
            .expect("owner unbans the member");
        assert_eq!(use_cases.space_bans(room_id).unwrap(), vec![stranger_bans]);
    }

    /// A member without `unban` is shown no bans, even one its own governance
    /// holds.
    #[test]
    fn a_member_who_may_not_unban_is_shown_no_bans() {
        let owner = TestAccount::create("s36a-owner-3");
        let member = TestAccount::create("s36a-member-3");
        let stranger = AccountId::from_bytes([0x5a; 32]);
        let room_id = space_with_member(&owner, &member, 1_000);
        owner
            .app
            .scoped_rooms()
            .ban_member(owner.device(), room_id, stranger, None, 2_000)
            .expect("owner bans an account that never joined");
        import_space_scope(&owner, &member, room_id);

        let member_state =
            governance::state(&member.app, room_id).expect("read the member's governance");
        assert!(member_state.is_banned(stranger));
        let moderation = member.moderation(room_id);
        assert!(!moderation.can_unban);
        assert!(member.app.scoped_rooms().space_bans(room_id).is_err());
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
