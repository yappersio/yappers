//! Scoped-room desktop commands for kick, ban, unban and leave, and the
//! local account's standing to use them (ADR 0055 plan slice S36a): beside
//! `scoped_commands.rs`'s own S7b1a member list rather than folding into
//! that file. Each forwards straight to its `DesktopState` method; see
//! `state/scoped_moderation.rs` for the guards, DTOs and error mapping.

use tauri::State;

use crate::commands::CommandError;
use crate::state::{DesktopState, ScopedOperationResponse, ScopedSpaceModerationResponse};

#[tauri::command]
pub async fn scoped_moderation_log(
    space_id: String,
    cursor: Option<String>,
    state: State<'_, DesktopState>,
) -> Result<crate::state::ScopedModerationLogResponse, CommandError> {
    state
        .scoped_moderation_log(space_id, cursor)
        .await
        .map_err(Into::into)
}

#[tauri::command]
pub async fn scoped_kick_member(
    space_id: String,
    account_id: String,
    state: State<'_, DesktopState>,
) -> Result<ScopedOperationResponse, CommandError> {
    state
        .scoped_kick_member(space_id, account_id)
        .await
        .map_err(Into::into)
}

#[tauri::command]
pub async fn scoped_ban_member(
    space_id: String,
    account_id: String,
    state: State<'_, DesktopState>,
) -> Result<ScopedOperationResponse, CommandError> {
    state
        .scoped_ban_member(space_id, account_id)
        .await
        .map_err(Into::into)
}

#[tauri::command]
pub async fn scoped_unban_member(
    space_id: String,
    account_id: String,
    state: State<'_, DesktopState>,
) -> Result<ScopedOperationResponse, CommandError> {
    state
        .scoped_unban_member(space_id, account_id)
        .await
        .map_err(Into::into)
}

#[tauri::command]
pub async fn scoped_leave_space(
    space_id: String,
    state: State<'_, DesktopState>,
) -> Result<ScopedOperationResponse, CommandError> {
    state.scoped_leave_space(space_id).await.map_err(Into::into)
}

#[tauri::command]
pub async fn scoped_space_moderation(
    space_id: String,
    state: State<'_, DesktopState>,
) -> Result<ScopedSpaceModerationResponse, CommandError> {
    state
        .scoped_space_moderation(space_id)
        .await
        .map_err(Into::into)
}
