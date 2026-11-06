//! Scoped-room desktop commands for a channel's permission overrides (7f):
//! beside `scoped_channel_access_commands.rs` rather than folding into that
//! file. Each forwards straight to its `DesktopState` method; see
//! `state/scoped_channel_permissions.rs` for the guards, DTOs, target and
//! permission names and error mapping.

use tauri::State;

use crate::commands::CommandError;
use crate::state::{
    DesktopState, ScopedCategoryPermissionsResponse, ScopedChannelPermissionsResponse,
    ScopedOperationResponse, ScopedPermissionTargetInput,
};

#[tauri::command]
pub async fn scoped_channel_permissions(
    space_id: String,
    channel_id: String,
    state: State<'_, DesktopState>,
) -> Result<ScopedChannelPermissionsResponse, CommandError> {
    state
        .scoped_channel_permissions(space_id, channel_id)
        .await
        .map_err(Into::into)
}

#[tauri::command]
pub async fn scoped_set_channel_permission_override(
    space_id: String,
    channel_id: String,
    target: ScopedPermissionTargetInput,
    allow: Vec<String>,
    deny: Vec<String>,
    state: State<'_, DesktopState>,
) -> Result<ScopedOperationResponse, CommandError> {
    state
        .scoped_set_channel_permission_override(space_id, channel_id, target, allow, deny)
        .await
        .map_err(Into::into)
}

/// ADR 0061: a category's permission overrides.
#[tauri::command]
pub async fn scoped_category_permissions(
    space_id: String,
    category_id: String,
    state: State<'_, DesktopState>,
) -> Result<ScopedCategoryPermissionsResponse, CommandError> {
    state
        .scoped_category_permissions(space_id, category_id)
        .await
        .map_err(Into::into)
}

#[tauri::command]
pub async fn scoped_set_category_permission_override(
    space_id: String,
    category_id: String,
    target: ScopedPermissionTargetInput,
    allow: Vec<String>,
    deny: Vec<String>,
    state: State<'_, DesktopState>,
) -> Result<ScopedOperationResponse, CommandError> {
    state
        .scoped_set_category_permission_override(space_id, category_id, target, allow, deny)
        .await
        .map_err(Into::into)
}

#[tauri::command]
pub async fn scoped_sync_channel_permissions(
    space_id: String,
    channel_id: String,
    state: State<'_, DesktopState>,
) -> Result<ScopedOperationResponse, CommandError> {
    state
        .scoped_sync_channel_permissions(space_id, channel_id)
        .await
        .map_err(Into::into)
}

#[tauri::command]
pub async fn scoped_keep_own_channel_permissions(
    space_id: String,
    channel_id: String,
    state: State<'_, DesktopState>,
) -> Result<ScopedOperationResponse, CommandError> {
    state
        .scoped_keep_own_channel_permissions(space_id, channel_id)
        .await
        .map_err(Into::into)
}
