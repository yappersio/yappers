//! Scoped-room desktop commands for Space roles and the system Admin class
//! (ADR 0055 plan slice S36b), and the Space's ownership transfer (plan slice
//! S38): beside `scoped_moderation_commands.rs` rather than folding into that
//! file. Each forwards straight to its `DesktopState`
//! method; see `state/scoped_roles.rs` for the guards, DTOs, permission names
//! and error mapping.

use tauri::State;

use crate::commands::CommandError;
use crate::state::{
    DesktopState, ScopedDefineRoleResponse, ScopedOperationResponse, ScopedOperationsResponse,
    ScopedSpaceRolesResponse,
};

#[tauri::command]
pub async fn scoped_space_roles(
    space_id: String,
    state: State<'_, DesktopState>,
) -> Result<ScopedSpaceRolesResponse, CommandError> {
    state.scoped_space_roles(space_id).await.map_err(Into::into)
}

#[tauri::command]
pub async fn scoped_define_role(
    space_id: String,
    name: String,
    permissions: Vec<String>,
    color: Option<u32>,
    badge: Option<String>,
    hoist: bool,
    state: State<'_, DesktopState>,
) -> Result<ScopedDefineRoleResponse, CommandError> {
    state
        .scoped_define_role(space_id, name, permissions, color, badge, hoist)
        .await
        .map_err(Into::into)
}

#[allow(clippy::too_many_arguments)]
#[tauri::command]
pub async fn scoped_update_role(
    space_id: String,
    role_id: String,
    name: String,
    permissions: Vec<String>,
    color: Option<u32>,
    badge: Option<String>,
    hoist: bool,
    state: State<'_, DesktopState>,
) -> Result<ScopedOperationResponse, CommandError> {
    state
        .scoped_update_role(space_id, role_id, name, permissions, color, badge, hoist)
        .await
        .map_err(Into::into)
}

#[tauri::command]
pub async fn scoped_delete_role(
    space_id: String,
    role_id: String,
    state: State<'_, DesktopState>,
) -> Result<ScopedOperationResponse, CommandError> {
    state
        .scoped_delete_role(space_id, role_id)
        .await
        .map_err(Into::into)
}

#[tauri::command]
pub async fn scoped_assign_role(
    space_id: String,
    role_id: String,
    account_id: String,
    state: State<'_, DesktopState>,
) -> Result<ScopedOperationResponse, CommandError> {
    state
        .scoped_assign_role(space_id, role_id, account_id)
        .await
        .map_err(Into::into)
}

#[tauri::command]
pub async fn scoped_unassign_role(
    space_id: String,
    role_id: String,
    account_id: String,
    state: State<'_, DesktopState>,
) -> Result<ScopedOperationsResponse, CommandError> {
    state
        .scoped_unassign_role(space_id, role_id, account_id)
        .await
        .map_err(Into::into)
}

#[tauri::command]
pub async fn scoped_appoint_admin(
    space_id: String,
    account_id: String,
    state: State<'_, DesktopState>,
) -> Result<ScopedOperationResponse, CommandError> {
    state
        .scoped_appoint_admin(space_id, account_id)
        .await
        .map_err(Into::into)
}

#[tauri::command]
pub async fn scoped_remove_admin(
    space_id: String,
    account_id: String,
    state: State<'_, DesktopState>,
) -> Result<ScopedOperationsResponse, CommandError> {
    state
        .scoped_remove_admin(space_id, account_id)
        .await
        .map_err(Into::into)
}

#[tauri::command]
pub async fn scoped_cut_member_use(
    space_id: String,
    account_id: String,
    state: State<'_, DesktopState>,
) -> Result<ScopedOperationsResponse, CommandError> {
    state
        .scoped_cut_member_use(space_id, account_id)
        .await
        .map_err(Into::into)
}

/// ADR 0063: the owner offers the Space; `root_password` unlocks the
/// account root that signs the offer.
#[tauri::command]
pub async fn scoped_offer_ownership(
    space_id: String,
    account_id: String,
    root_password: Option<String>,
    state: State<'_, DesktopState>,
) -> Result<ScopedOperationResponse, CommandError> {
    state
        .scoped_offer_ownership(space_id, account_id, root_password)
        .await
        .map_err(Into::into)
}

/// ADR 0063: the heir accepts an open offer, signed by its account root.
#[tauri::command]
pub async fn scoped_accept_ownership(
    space_id: String,
    offer_id: String,
    root_password: Option<String>,
    state: State<'_, DesktopState>,
) -> Result<ScopedOperationResponse, CommandError> {
    state
        .scoped_accept_ownership(space_id, offer_id, root_password)
        .await
        .map_err(Into::into)
}

/// ADR 0063: withdraws, declines or steps back from an offer, signed by the
/// account root that `root_password` unlocks.
#[tauri::command]
pub async fn scoped_close_ownership_offer(
    space_id: String,
    offer_id: String,
    root_password: Option<String>,
    state: State<'_, DesktopState>,
) -> Result<ScopedOperationResponse, CommandError> {
    state
        .scoped_close_ownership_offer(space_id, offer_id, root_password)
        .await
        .map_err(Into::into)
}
