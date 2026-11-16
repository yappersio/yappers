//! The sync status: one content-free read, allowed while the app is locked.
use tauri::State;

use crate::commands::CommandError;
use crate::state::{DesktopState, SyncStatusResponse};

#[tauri::command]
pub async fn sync_status(
    state: State<'_, DesktopState>,
) -> Result<SyncStatusResponse, CommandError> {
    state.sync_status().await.map_err(Into::into)
}
