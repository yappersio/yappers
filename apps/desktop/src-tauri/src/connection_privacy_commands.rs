use crate::{
    commands::{CommandError, emit_revision},
    state::{ConnectionPrivacy, ConnectionPrivacyResponse, DesktopState},
};
use tauri::{AppHandle, State};

#[tauri::command]
pub async fn connection_privacy_get(
    state: State<'_, DesktopState>,
) -> Result<ConnectionPrivacyResponse, CommandError> {
    Ok(state.connection_privacy_get())
}

#[tauri::command]
pub async fn connection_privacy_set(
    choice: ConnectionPrivacy,
    app: AppHandle,
    state: State<'_, DesktopState>,
) -> Result<ConnectionPrivacyResponse, CommandError> {
    let result = state.connection_privacy_set(choice).await;
    emit_revision(&app, state.revision());
    result.map_err(Into::into)
}
