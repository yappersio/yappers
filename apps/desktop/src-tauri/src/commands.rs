use serde::Serialize;
use tauri::State;

use crate::state::{AppSnapshot, CreatedAccountResponse, DesktopState, DesktopStateError};

#[derive(Debug, Serialize)]
pub struct CommandError {
    code: &'static str,
}

impl From<DesktopStateError> for CommandError {
    fn from(error: DesktopStateError) -> Self {
        let code = match error {
            DesktopStateError::StateUnavailable => "state_unavailable",
            DesktopStateError::AccountExists => "account_exists",
            DesktopStateError::InvalidSeedPhrase => "invalid_seed_phrase",
            DesktopStateError::SeedInputTooLong => "seed_input_too_long",
            DesktopStateError::BackupUnavailable => "backup_unavailable",
            DesktopStateError::AccountInitialization => "account_initialization_failed",
        };
        Self { code }
    }
}

#[tauri::command]
pub fn get_app_snapshot(state: State<'_, DesktopState>) -> Result<AppSnapshot, CommandError> {
    state.snapshot().map_err(Into::into)
}

#[tauri::command]
pub fn create_account(
    state: State<'_, DesktopState>,
) -> Result<CreatedAccountResponse, CommandError> {
    state.create_account().map_err(Into::into)
}

#[tauri::command]
pub fn import_account(
    words: String,
    state: State<'_, DesktopState>,
) -> Result<AppSnapshot, CommandError> {
    state.import_account(words).map_err(Into::into)
}
