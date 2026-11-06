//! Current channel and category permission projection for backend consumers
//! and the UI (ADR 0061: a channel synced with its category reads the
//! category's overrides by reference).
use super::{ScopedRoomError, ScopedRoomUseCases, authoring, channel_settings, governance};
use hub_core::{
    ids::{AccountId, RoomCategoryId, RoomChannelId, RoomId},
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
    /// The overrides that apply: the category's while `synced`.
    pub overrides: Vec<ScopedChannelPermissionOverride>,
    /// Whether the channel follows the live category it sits in.
    pub synced: bool,
    /// The live (not deleted) category the channel sits in.
    pub category_id: Option<RoomCategoryId>,
    /// The category whose overrides apply, wherever the channel sits: it
    /// may be another one, or a deleted one, until the channel is synced
    /// again or keeps its own.
    pub source: Option<ScopedPermissionSource>,
}
/// ADR 0061: the category a channel follows, as its settings show it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ScopedPermissionSource {
    pub category_id: RoomCategoryId,
    pub name: String,
    pub archived: bool,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ScopedCategoryPermissions {
    pub account_id: AccountId,
    /// The local account's Space-wide permissions.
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
        let category_id = state
            .channel_placement(channel_id)
            .and_then(|placement| placement.category_id)
            .filter(|category| {
                state
                    .category(*category)
                    .is_some_and(|category| !category.archived)
            });
        let source_id = state.channel_permission_source(channel_id);
        let synced = category_id.is_some() && source_id == category_id;
        let source = source_id.and_then(|category_id| {
            state
                .category(category_id)
                .map(|category| ScopedPermissionSource {
                    category_id,
                    name: category.name.as_str().to_owned(),
                    archived: category.archived,
                })
        });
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
            synced,
            category_id,
            source,
        })
    }

    /// ADR 0061: a category's overrides, which every channel synced with it
    /// follows. Needs a Space member; the category must exist.
    pub fn current_category_permissions(
        &self,
        room_id: RoomId,
        category_id: RoomCategoryId,
    ) -> Result<ScopedCategoryPermissions, ScopedRoomError> {
        use hub_room::GovernanceView;
        let account_id = self.local_account_authority(room_id)?.account_id();
        let state = governance::state(&self.app, room_id)?;
        authoring::require_space_member(&state, room_id, account_id)?;
        if state
            .category(category_id)
            .is_none_or(|category| category.archived)
        {
            return Err(ScopedRoomError::Rejected(
                hub_room::ScopedRejectReason::UnknownCategory,
            ));
        }
        Ok(ScopedCategoryPermissions {
            account_id,
            permissions: state
                .permission_of(account_id)
                .unwrap_or(RoomPermissions::NONE),
            everyone: state.everyone_permissions().standing,
            overrides: state
                .category_permission_overrides(category_id)
                .map(|(target, allow, deny)| ScopedChannelPermissionOverride {
                    target,
                    allow,
                    deny,
                })
                .collect(),
        })
    }
}
