//! The sync status: one content-free read, allowed while the app is locked.
use crate::account_host::Active;
use crate::command_error::CommandError;
use crate::state::SyncStatusResponse;

#[tauri::command]
pub async fn sync_status(state: Active) -> Result<SyncStatusResponse, CommandError> {
    state.sync_status().await.map_err(Into::into)
}
