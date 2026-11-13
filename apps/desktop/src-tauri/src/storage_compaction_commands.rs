//! Settings > Storage's compaction controls (P-7; see
//! `state/storage_compaction.rs`). The request only sets a flag: the next
//! start runs the compaction behind the "optimising storage" phase.

use tauri::State;

use crate::commands::CommandError;
use crate::state::{DesktopState, StorageCompactionResponse};

/// Answers at any time: it needs no ready account and changes nothing.
#[tauri::command]
pub async fn storage_compaction_status(
    state: State<'_, DesktopState>,
) -> Result<StorageCompactionResponse, CommandError> {
    state.storage_compaction_status().await.map_err(Into::into)
}

/// Sets the next start's compaction flag; returns nothing.
#[tauri::command]
pub async fn request_storage_compaction(
    state: State<'_, DesktopState>,
) -> Result<(), CommandError> {
    state.request_storage_compaction().await.map_err(Into::into)
}
