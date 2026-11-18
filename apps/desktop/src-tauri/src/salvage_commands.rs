//! Host commands for the recovery job, the Settings > Storage list and its deletion.

use tauri::{AppHandle, Manager};

use crate::account_host::Active;
use crate::state::DesktopState;
use crate::state::salvage::{OldDataDto, SalvageCommandError, SalvageStatusDto};

/// The journal, or the source the move left behind. Reads without an account
/// too: the startup error screen shows it before any store opens.
#[tauri::command]
pub async fn salvage_status(app: AppHandle) -> SalvageStatusDto {
    if let Some(state) = crate::account_host::current(&app) {
        return state.salvage_status();
    }
    let directory = app
        .try_state::<crate::startup_recovery::DesktopStartup>()
        .and_then(|startup| startup.data_dir())
        .or_else(|| {
            hub_store::DataDir::resolve(None)
                .ok()
                .map(|directory| directory.path().to_path_buf())
        })
        .unwrap_or_default();
    crate::state::salvage::salvage_status_in(&directory)
}

/// Scans the old folder off the UI thread and writes the journal.
#[tauri::command]
pub async fn salvage_scan(state: Active) -> Result<SalvageStatusDto, SalvageCommandError> {
    tauri::async_runtime::spawn_blocking(move || state.salvage_scan())
        .await
        .map_err(|_| SalvageCommandError::new("salvage_scan_failed"))?
}

/// Starts or resumes the selected categories; progress is read with `salvage_status`.
#[tauri::command]
pub fn salvage_import(
    app: AppHandle,
    state: Active,
    categories: Vec<String>,
    password: Option<String>,
) -> Result<SalvageStatusDto, SalvageCommandError> {
    DesktopState::start_salvage_import(
        app.clone(),
        state.state(),
        state.runtime(),
        categories,
        password,
    )
}

/// Leaves the job and the old folder in place.
#[tauri::command]
pub fn salvage_skip(state: Active) -> Result<SalvageStatusDto, SalvageCommandError> {
    state.salvage_skip()
}

/// Every moved-aside folder beside this data folder.
#[tauri::command]
pub async fn list_old_data(state: Active) -> Vec<OldDataDto> {
    state.list_old_data()
}

/// Deletes one moved-aside folder after destroying its keys first.
#[tauri::command]
pub async fn delete_old_data(state: Active, path: String) -> Result<(), SalvageCommandError> {
    state.delete_old_data(&path).await
}
