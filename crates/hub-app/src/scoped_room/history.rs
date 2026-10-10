//! The Space's history policy for new members (ADR 0055 plan slice S35):
//! [`ScopedRoomUseCases::set_history_policy`] authors a
//! `SPACE_HISTORY_POLICY_SET`, and [`ScopedRoomUseCases::history_policy`]
//! reads the policy in force. A join reads the policy in its own acceptance's
//! causal past and a private channel grant carries its own
//! (`hub_room::GovernanceState::channel_history`); the keys that follow are
//! sealed by `super::epoch_rotation`'s callers, and what a member is shown
//! of a channel is `super::projection`'s.

use std::{collections::BTreeMap, sync::PoisonError};

use hub_core::{
    ids::{RoomId, RoomOperationId},
    room_permissions::RoomHistoryEntitlement,
    room_scoped_control::{RoomScopedControlAction, RoomSpaceHistoryPolicySetAction},
    wire::WireVersion,
};
use hub_crypto::DeviceKeyBundle;

use super::{ScopedRoomError, ScopedRoomUseCases, authoring, governance};
use crate::StateInvalidationScope;

impl ScopedRoomUseCases {
    /// Sets the history a member who joins the Space from now on reads
    /// (`SPACE_HISTORY_POLICY_SET`, ADR 0055 plan slice S35): every
    /// channel's retained history (`ALL_RETAINED`, what a Space reads as
    /// until its first setting) or only what follows its join
    /// (`FROM_GRANT`). One signed Space-governance operation, like
    /// [`Self::set_join_policy`]; a member already joined keeps what its join
    /// gave it, and a private channel's grant says for itself
    /// ([`Self::grant_channel_access_with_history`]). Refused before
    /// anything is signed, as a typed [`ScopedRoomError`]: a device whose
    /// account is no member ([`ScopedRoomError::NotSpaceMember`]), and an
    /// account without `manage_space` ([`ScopedRoomError::Rejected`] with
    /// `SpaceHistoryPolicyPermissionDenied`, the reducer's own reason).
    /// Returns the setting's operation id.
    pub fn set_history_policy(
        &self,
        device: &DeviceKeyBundle,
        room_id: RoomId,
        history: RoomHistoryEntitlement,
        now_ms: u64,
    ) -> Result<RoomOperationId, ScopedRoomError> {
        let owner = self.room_owner(room_id)?;
        let _guard = owner.lock().unwrap_or_else(PoisonError::into_inner);

        let local_authority = self.local_account_authority(room_id)?;
        let account_id = local_authority.account_id();
        let space = authoring::space_scope(room_id);
        let state = governance::state(&self.app, room_id)?;
        authoring::require_space_member(&state, room_id, account_id)?;

        let action = RoomSpaceHistoryPolicySetAction {
            version: WireVersion::new(),
            history,
            ext: Default::default(),
        };
        let control = RoomScopedControlAction::space_history_policy_set(&action)?;
        let signed = governance::sign(
            &self.app,
            device,
            space,
            &local_authority,
            &control,
            &[],
            now_ms,
        )?;
        let operation_id = signed.unsigned.operation_id;

        let mut authorities = BTreeMap::new();
        authorities.insert((room_id, account_id), local_authority);
        // Space-wide governance, the one-scope invalidation the join policy
        // and every other Space setting give.
        self.commit_one(
            room_id,
            signed,
            Vec::new(),
            &authorities,
            vec![StateInvalidationScope::Space { room_id }],
        )?;
        Ok(operation_id)
    }

    /// The history a member joining the Space now reads (ADR 0055 plan slice
    /// S35; [`hub_room::GovernanceState::history_policy`]). Requires the
    /// local account to currently be a Space member, the standing
    /// [`Self::join_policy`] requires ([`ScopedRoomError::NotSpaceMember`]).
    pub fn history_policy(
        &self,
        room_id: RoomId,
    ) -> Result<RoomHistoryEntitlement, ScopedRoomError> {
        let local_account_id = self.local_account_id()?;
        let state = governance::state(&self.app, room_id)?;
        if !state.is_member(local_account_id) {
            return Err(ScopedRoomError::NotSpaceMember {
                room_id,
                account_id: local_account_id,
            });
        }
        Ok(state.history_policy())
    }
}

impl ScopedRoomUseCases {
    /// Local fetch preference only; an existing Space without a row is All.
    pub fn device_history_window(
        &self,
        room_id: RoomId,
    ) -> Result<hub_store::RoomScopedHistoryWindow, ScopedRoomError> {
        let account = self.local_account_id()?;
        let state = governance::state(&self.app, room_id)?;
        if !state.is_member(account) {
            return Err(ScopedRoomError::NotSpaceMember {
                room_id,
                account_id: account,
            });
        }
        Ok(self.app.store().room_scoped_history_window(room_id)?)
    }
    /// The history window this device joins `room_id` with (P-RANGED-HISTORY:
    /// last 7 days, last 30 days or all), stored before the join so the
    /// Space's first sync already holds its channels from the window. A local
    /// fetch preference like [`Self::set_device_history_window`], which needs
    /// no membership yet; a join that fails leaves it for the next join of
    /// the Space, which chooses again.
    pub fn choose_join_history_window(
        &self,
        room_id: RoomId,
        choice: hub_store::RoomScopedHistoryChoice,
        now_ms: u64,
    ) -> Result<hub_store::RoomScopedHistoryWindow, ScopedRoomError> {
        let window = hub_store::RoomScopedHistoryWindow::at(choice, now_ms);
        self.app
            .store()
            .put_room_scoped_history_window(room_id, window)?;
        self.app
            .scoped_room_runtime
            .history_backfill()
            .cancel(room_id);
        Ok(window)
    }
    /// Explicit selection never changes authority/floors and never sends
    /// a join request. FROM_GRANT entitlement remains a stricter fetch gate.
    pub fn set_device_history_window(
        &self,
        room_id: RoomId,
        choice: hub_store::RoomScopedHistoryChoice,
        now_ms: u64,
    ) -> Result<hub_store::RoomScopedHistoryWindow, ScopedRoomError> {
        let _ = self.device_history_window(room_id)?;
        let window = hub_store::RoomScopedHistoryWindow::at(choice, now_ms);
        self.app
            .store()
            .put_room_scoped_history_window(room_id, window)?;
        self.app
            .scoped_room_runtime
            .history_backfill()
            .cancel(room_id);
        Ok(window)
    }
}
