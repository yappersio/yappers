//! Host commands for the recovery job, the Settings > Storage list and its deletion.

use tauri::{AppHandle, Manager as _};

use crate::account_host::Active;
use crate::state::DesktopState;
use crate::state::salvage::{OldDataDto, SalvageCommandError, SalvageStatusDto};

/// The journal, or the source the move left behind.
#[tauri::command]
pub fn salvage_status(state: Active) -> SalvageStatusDto {
    state.salvage_status()
}

/// Scans the old folder off the UI thread and writes the journal.
#[tauri::command]
pub async fn salvage_scan(app: AppHandle) -> Result<SalvageStatusDto, SalvageCommandError> {
    tauri::async_runtime::spawn_blocking(move || {
        crate::account_host::required(app.app_handle()).salvage_scan()
    })
    .await
    .map_err(|_| SalvageCommandError::new("salvage_scan_failed"))?
}

/// Starts or resumes the selected categories; progress is read with `salvage_status`.
#[tauri::command]
pub fn salvage_import(
    app: AppHandle,
    categories: Vec<String>,
    password: Option<String>,
) -> Result<SalvageStatusDto, SalvageCommandError> {
    let state = crate::account_host::required(app.app_handle());
    DesktopState::start_salvage_import(app.clone(), &state, categories, password)
}

/// Leaves the job and the old folder in place.
#[tauri::command]
pub fn salvage_skip(state: Active) -> Result<SalvageStatusDto, SalvageCommandError> {
    state.salvage_skip()
}

/// Every moved-aside folder beside this data folder.
#[tauri::command]
pub fn list_old_data(state: Active) -> Vec<OldDataDto> {
    state.list_old_data()
}

/// Deletes one moved-aside folder after destroying its keys first.
#[tauri::command]
pub async fn delete_old_data(app: AppHandle, path: String) -> Result<(), SalvageCommandError> {
    let state = crate::account_host::required(app.app_handle());
    state.delete_old_data(&path).await
}
