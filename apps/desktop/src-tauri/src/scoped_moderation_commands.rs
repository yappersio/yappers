//! Scoped-room desktop commands for kick, ban, unban and leave, and the
//! local account's standing to use them (ADR 0055 plan slice S36a): beside
//! `scoped_commands.rs`'s own S7b1a member list rather than folding into
//! that file. Each forwards straight to its `DesktopState` method; see
//! `state/scoped_moderation.rs` for the guards, DTOs and error mapping.

use crate::account_host::Active;
use crate::command_error::CommandError;
use crate::state::{
    ScopedOperationResponse, ScopedOperationsResponse, ScopedPrunePreviewResponse,
    ScopedPurgePreviewResponse, ScopedSendPacingResponse, ScopedSpaceModerationResponse,
};

#[tauri::command]
pub async fn scoped_moderation_log(
    space_id: String,
    cursor: Option<String>,
    state: Active,
) -> Result<crate::state::ScopedModerationLogResponse, CommandError> {
    state
        .scoped_moderation_log(space_id, cursor)
        .await
        .map_err(Into::into)
}

#[tauri::command]
pub async fn scoped_void_loss(
    space_id: String,
    loss_operation_id: String,
    state: Active,
) -> Result<ScopedOperationResponse, CommandError> {
    state
        .scoped_void_loss(space_id, loss_operation_id)
        .await
        .map_err(Into::into)
}

#[tauri::command]
pub async fn scoped_time_out_member(
    space_id: String,
    account_id: String,
    duration_ms: Option<u64>,
    state: Active,
) -> Result<ScopedOperationResponse, CommandError> {
    state
        .scoped_time_out_member(space_id, account_id, duration_ms)
        .await
        .map_err(Into::into)
}

#[tauri::command]
pub async fn scoped_set_join_guard(
    space_id: String,
    lockdown: bool,
    max_joins: u32,
    per_minutes: u32,
    state: Active,
) -> Result<ScopedOperationResponse, CommandError> {
    state
        .scoped_set_join_guard(space_id, lockdown, max_joins, per_minutes)
        .await
        .map_err(Into::into)
}

#[tauri::command]
pub async fn scoped_mass_deny(
    space_id: String,
    action: String,
    account_ids: Vec<String>,
    state: Active,
) -> Result<crate::state::ScopedMassDenialResponse, CommandError> {
    state
        .scoped_mass_deny(space_id, action, account_ids)
        .await
        .map_err(Into::into)
}

#[tauri::command]
pub async fn scoped_recent_joins(
    space_id: String,
    minutes: u32,
    state: Active,
) -> Result<crate::state::ScopedRecentJoinsResponse, CommandError> {
    state
        .scoped_recent_joins(space_id, minutes)
        .await
        .map_err(Into::into)
}

#[tauri::command]
pub async fn scoped_kick_member(
    space_id: String,
    account_id: String,
    state: Active,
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
    purge: Option<String>,
    state: Active,
) -> Result<ScopedOperationResponse, CommandError> {
    state
        .scoped_ban_member(space_id, account_id, purge)
        .await
        .map_err(Into::into)
}

#[tauri::command]
pub async fn scoped_purge_member(
    space_id: String,
    account_id: String,
    window: String,
    state: Active,
) -> Result<ScopedOperationResponse, CommandError> {
    state
        .scoped_purge_member(space_id, account_id, window)
        .await
        .map_err(Into::into)
}

#[tauri::command]
pub async fn scoped_purge_preview(
    space_id: String,
    account_id: String,
    window: String,
    state: Active,
) -> Result<ScopedPurgePreviewResponse, CommandError> {
    state
        .scoped_purge_preview(space_id, account_id, window)
        .await
        .map_err(Into::into)
}

#[tauri::command]
pub async fn scoped_prune_content(
    space_id: String,
    channel_ids: Option<Vec<String>>,
    before_ms: u64,
    keep_pinned: bool,
    state: Active,
) -> Result<ScopedOperationsResponse, CommandError> {
    state
        .scoped_prune_content(space_id, channel_ids, before_ms, keep_pinned)
        .await
        .map_err(Into::into)
}

#[tauri::command]
pub async fn scoped_prune_preview(
    space_id: String,
    channel_ids: Option<Vec<String>>,
    before_ms: u64,
    keep_pinned: bool,
    state: Active,
) -> Result<ScopedPrunePreviewResponse, CommandError> {
    state
        .scoped_prune_preview(space_id, channel_ids, before_ms, keep_pinned)
        .await
        .map_err(Into::into)
}

#[tauri::command]
pub async fn scoped_set_slow_mode(
    space_id: String,
    channel_id: String,
    seconds: u32,
    state: Active,
) -> Result<ScopedOperationResponse, CommandError> {
    state
        .scoped_set_slow_mode(space_id, channel_id, seconds)
        .await
        .map_err(Into::into)
}

#[tauri::command]
pub async fn scoped_set_new_member_wait(
    space_id: String,
    minutes: u32,
    state: Active,
) -> Result<ScopedOperationResponse, CommandError> {
    state
        .scoped_set_new_member_wait(space_id, minutes)
        .await
        .map_err(Into::into)
}

#[tauri::command]
pub async fn scoped_send_pacing(
    space_id: String,
    channel_id: String,
    state: Active,
) -> Result<ScopedSendPacingResponse, CommandError> {
    state
        .scoped_send_pacing(space_id, channel_id)
        .await
        .map_err(Into::into)
}

#[tauri::command]
pub async fn scoped_unban_member(
    space_id: String,
    account_id: String,
    state: Active,
) -> Result<ScopedOperationResponse, CommandError> {
    state
        .scoped_unban_member(space_id, account_id)
        .await
        .map_err(Into::into)
}

#[tauri::command]
pub async fn scoped_leave_space(
    space_id: String,
    state: Active,
) -> Result<ScopedOperationResponse, CommandError> {
    state.scoped_leave_space(space_id).await.map_err(Into::into)
}

/// #93: the Space's bans, for the bans page of Space settings only.
#[tauri::command]
pub async fn scoped_space_bans(
    space_id: String,
    state: Active,
) -> Result<crate::state::ScopedSpaceBansResponse, CommandError> {
    state.scoped_space_bans(space_id).await.map_err(Into::into)
}

#[tauri::command]
pub async fn scoped_space_moderation(
    space_id: String,
    state: Active,
) -> Result<ScopedSpaceModerationResponse, CommandError> {
    state
        .scoped_space_moderation(space_id)
        .await
        .map_err(Into::into)
}
