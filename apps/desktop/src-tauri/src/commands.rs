use serde::Serialize;
use tauri::{AppHandle, Emitter, State};

use crate::state::{AppSnapshot, CreatedAccountResponse, DesktopState, DesktopStateError};

#[derive(Debug, Serialize)]
pub struct CommandError {
    code: &'static str,
}

const STATE_CHANGED_EVENT: &str = "app-state-changed";

#[derive(Clone, Copy, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct StateChangedEvent {
    revision: u64,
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
            DesktopStateError::AccountProjection => "account_projection_failed",
            DesktopStateError::ClockUnavailable => "clock_unavailable",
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
    app: AppHandle,
    state: State<'_, DesktopState>,
) -> Result<CreatedAccountResponse, CommandError> {
    let response = state.create_account().map_err(CommandError::from)?;
    emit_revision(&app, response.revision());
    Ok(response)
}

#[tauri::command]
pub fn import_account(
    words: String,
    app: AppHandle,
    state: State<'_, DesktopState>,
) -> Result<AppSnapshot, CommandError> {
    let snapshot = state.import_account(words).map_err(CommandError::from)?;
    emit_revision(&app, snapshot.revision());
    Ok(snapshot)
}

fn emit_revision(app: &AppHandle, revision: u64) {
    let _ = app.emit(STATE_CHANGED_EVENT, StateChangedEvent { revision });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn state_event_contains_revision_only() {
        let encoded = serde_json::to_value(StateChangedEvent { revision: 9 }).unwrap();
        assert_eq!(encoded, serde_json::json!({ "revision": 9 }));
    }

    #[test]
    fn main_capability_allows_only_event_subscription() {
        let capability: serde_json::Value =
            serde_json::from_str(include_str!("../capabilities/main.json")).unwrap();
        assert_eq!(
            capability["permissions"],
            serde_json::json!(["core:event:allow-listen", "core:event:allow-unlisten"])
        );
    }
}
