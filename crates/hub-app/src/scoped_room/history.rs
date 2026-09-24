//! The Space's history policy for new members (ADR 0055 plan slice S35):
//! [`ScopedRoomUseCases::set_history_policy`] authors a
//! `SPACE_HISTORY_POLICY_SET`, and [`ScopedRoomUseCases::history_policy`]
//! reads the policy in force. A join reads the policy in its own acceptance's
//! causal past and a private channel grant carries its own
//! (`hub_room::ScopedSpaceState::channel_history`); the keys that follow are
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

use super::{ScopedRoomError, ScopedRoomUseCases, authoring, denial, require_admit};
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
        let state = authoring::fetch_state(&self.app, room_id, &[space])?;
        authoring::require_space_member(&state, room_id, account_id)?;

        let action = RoomSpaceHistoryPolicySetAction {
            version: WireVersion::new(),
            history,
        };
        let control = RoomScopedControlAction::space_history_policy_set(&action)?;
        let signed = denial::sign_next_governance(
            self.app.store(),
            device,
            space,
            &local_authority,
            &control,
            &[],
            now_ms,
        )?;
        let operation_id = signed.unsigned.operation_id;
        require_admit(&state, &signed)?;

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
    /// S35; [`hub_room::ScopedSpaceState::history_policy`]). Requires the
    /// local account to currently be a Space member, the standing
    /// [`Self::join_policy`] requires ([`ScopedRoomError::NotSpaceMember`]).
    pub fn history_policy(
        &self,
        room_id: RoomId,
    ) -> Result<RoomHistoryEntitlement, ScopedRoomError> {
        let local_account_id = self.local_account_id()?;
        let space = authoring::space_scope(room_id);
        let state = authoring::fetch_state(&self.app, room_id, &[space])?;
        if !state.is_member(local_account_id) {
            return Err(ScopedRoomError::NotSpaceMember {
                room_id,
                account_id: local_account_id,
            });
        }
        Ok(state.history_policy())
    }
}
