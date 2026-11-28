use crate::account_host::Active;
use crate::{
    command_error::CommandError,
    commands::emit_revision,
    state::{ConnectionPrivacy, ConnectionPrivacyResponse},
};
use tauri::AppHandle;

#[tauri::command]
pub async fn connection_privacy_get(
    state: Active,
) -> Result<ConnectionPrivacyResponse, CommandError> {
    Ok(state.connection_privacy_get())
}

#[tauri::command]
pub async fn connection_privacy_set(
    choice: ConnectionPrivacy,
    app: AppHandle,
    state: Active,
) -> Result<ConnectionPrivacyResponse, CommandError> {
    let result = state.connection_privacy_set(choice).await;
    emit_revision(&app, &state, state.revision());
    result.map_err(Into::into)
}
