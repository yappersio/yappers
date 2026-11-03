//! Scoped-room desktop commands for a channel's access list (ADR 0055 plan
//! slice S36c): beside `scoped_role_commands.rs` rather than folding into
//! that file. Each forwards straight to its `DesktopState` method; see
//! `state/scoped_channel_access.rs` for the guards, DTOs, grantee and mode
//! names and error mapping.

use tauri::State;

use crate::commands::CommandError;
use crate::state::{
    DesktopState, ScopedChannelAccessResponse, ScopedChannelGranteeInput, ScopedOperationResponse,
};

#[tauri::command]
pub async fn scoped_channel_access(
    space_id: String,
    channel_id: String,
    state: State<'_, DesktopState>,
) -> Result<ScopedChannelAccessResponse, CommandError> {
    state
        .scoped_channel_access(space_id, channel_id)
        .await
        .map_err(Into::into)
}

#[tauri::command]
pub async fn scoped_grant_channel_access(
    space_id: String,
    channel_id: String,
    grantee: ScopedChannelGranteeInput,
    mode: String,
    history: Option<String>,
    state: State<'_, DesktopState>,
) -> Result<ScopedOperationResponse, CommandError> {
    state
        .scoped_grant_channel_access(space_id, channel_id, grantee, mode, history)
        .await
        .map_err(Into::into)
}

#[tauri::command]
pub async fn scoped_revoke_channel_access(
    space_id: String,
    channel_id: String,
    grant_id: String,
    state: State<'_, DesktopState>,
) -> Result<ScopedOperationResponse, CommandError> {
    state
        .scoped_revoke_channel_access(space_id, channel_id, grant_id)
        .await
        .map_err(Into::into)
}

#[tauri::command]
pub async fn scoped_replace_channel_access(
    space_id: String,
    channel_id: String,
    grant_id: String,
    mode: String,
    history: Option<String>,
    state: State<'_, DesktopState>,
) -> Result<ScopedOperationResponse, CommandError> {
    state
        .scoped_replace_channel_access(space_id, channel_id, grant_id, mode, history)
        .await
        .map_err(Into::into)
}
