use serde::Serialize;
use tauri::State;

use crate::state::{AppSnapshot, DesktopState};

#[derive(Debug, Serialize)]
pub struct CommandError {
    code: &'static str,
}

#[tauri::command]
pub fn get_app_snapshot(state: State<'_, DesktopState>) -> Result<AppSnapshot, CommandError> {
    state.snapshot().map_err(|_| CommandError {
        code: "store_unavailable",
    })
}
