//! Current channel permission projection for backend consumers and later UI.
use super::{ScopedRoomError, ScopedRoomUseCases, authoring, channel_settings, governance};
use hub_core::{
    ids::{AccountId, RoomChannelId, RoomId},
    room_permission_controls::RoomPermissionOverrideTarget,
    room_permissions::RoomPermissions,
};
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ScopedChannelPermissionOverride {
    pub target: RoomPermissionOverrideTarget,
    pub allow: RoomPermissions,
    pub deny: RoomPermissions,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ScopedChannelPermissions {
    pub account_id: AccountId,
    pub permissions: RoomPermissions,
    pub everyone: RoomPermissions,
    pub overrides: Vec<ScopedChannelPermissionOverride>,
}
impl ScopedRoomUseCases {
    pub fn current_channel_permissions(
        &self,
        room_id: RoomId,
        channel_id: RoomChannelId,
    ) -> Result<ScopedChannelPermissions, ScopedRoomError> {
        use hub_room::GovernanceView;
        let account_id = self.local_account_authority(room_id)?.account_id();
        let state = governance::state(&self.app, room_id)?;
        authoring::require_space_member(&state, room_id, account_id)?;
        channel_settings::require_live_channel(&state, channel_id)?;
        if state.channel_lane_basis(channel_id, account_id).is_none() {
            return Err(ScopedRoomError::NoChannelAccess {
                room_id,
                channel_id,
                account_id,
            });
        }
        let permissions = state.channel_permissions(account_id, channel_id).ok_or(
            ScopedRoomError::NoChannelAccess {
                room_id,
                channel_id,
                account_id,
            },
        )?;
        Ok(ScopedChannelPermissions {
            account_id,
            permissions,
            everyone: state.everyone_permissions().standing,
            overrides: state
                .permission_overrides(channel_id)
                .map(|(target, allow, deny)| ScopedChannelPermissionOverride {
                    target,
                    allow,
                    deny,
                })
                .collect(),
        })
    }
}
