//! #182: DM-history share commands. Each forwards to `DesktopState`; the state file owns the
//! rows, the grant signature and the local policy.

use tauri::State;

use crate::commands::CommandError;
use crate::state::{
    DesktopState, DmHistoryShareIncoming, DmHistoryShareOutgoing, DmHistoryShareStateResponse,
};

#[tauri::command]
pub async fn dm_history_share_state(
    peer_account_id: String,
    state: State<'_, DesktopState>,
) -> Result<DmHistoryShareStateResponse, CommandError> {
    state
        .dm_history_share_state(peer_account_id)
        .await
        .map_err(Into::into)
}

#[tauri::command]
pub async fn dm_history_share_ask(
    peer_account_id: String,
    days: u32,
    state: State<'_, DesktopState>,
) -> Result<DmHistoryShareOutgoing, CommandError> {
    state
        .dm_history_share_ask(peer_account_id, days)
        .await
        .map_err(Into::into)
}

#[tauri::command]
pub async fn dm_history_share_cancel(
    peer_account_id: String,
    state: State<'_, DesktopState>,
) -> Result<(), CommandError> {
    state
        .dm_history_share_cancel(peer_account_id)
        .await
        .map_err(Into::into)
}

#[tauri::command]
pub async fn dm_history_share_pending(
    state: State<'_, DesktopState>,
) -> Result<Vec<DmHistoryShareIncoming>, CommandError> {
    state.dm_history_share_pending().await.map_err(Into::into)
}

#[tauri::command]
pub async fn dm_history_share_approve(
    peer_account_id: String,
    request_id: String,
    state: State<'_, DesktopState>,
) -> Result<DmHistoryShareIncoming, CommandError> {
    state
        .dm_history_share_approve(peer_account_id, request_id)
        .await
        .map_err(Into::into)
}

#[tauri::command]
pub async fn dm_history_share_decline(
    peer_account_id: String,
    request_id: String,
    state: State<'_, DesktopState>,
) -> Result<(), CommandError> {
    state
        .dm_history_share_decline(peer_account_id, request_id)
        .await
        .map_err(Into::into)
}

#[tauri::command]
pub async fn dm_history_share_stop(
    peer_account_id: String,
    state: State<'_, DesktopState>,
) -> Result<DmHistoryShareIncoming, CommandError> {
    state
        .dm_history_share_stop(peer_account_id)
        .await
        .map_err(Into::into)
}
