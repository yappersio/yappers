//! Explicit mailbox catalog settings and bounded service probes. Changes invalidate the
//! app snapshot after the account runtime reconciles its configured sources.

use crate::account_host::Active;
use crate::state::mailbox_settings::MailboxCatalogSource;
use tauri::AppHandle;

use crate::command_error::CommandError;
use crate::commands::emit_revision;
use crate::state::{MailboxSetting, MailboxSettingsResponse, MailboxTestResponse};

#[tauri::command]
pub async fn check_mailbox_change(
    settings: MailboxSetting,
    state: Active,
) -> Result<Vec<hub_app::mailbox::switching::MailboxCheckReport>, CommandError> {
    state
        .check_mailbox_change(settings)
        .await
        .map_err(Into::into)
}

#[tauri::command]
pub async fn confirm_mailbox_change(
    settings: MailboxSetting,
    confirmation: String,
    language: String,
    app: AppHandle,
    state: Active,
) -> Result<MailboxSettingsResponse, CommandError> {
    let result = state
        .confirm_mailbox_change(settings, confirmation, language)
        .await;
    emit_revision(&app, &state, state.revision());
    result.map_err(Into::into)
}

#[tauri::command]
pub async fn mailbox_settings(state: Active) -> Result<MailboxSettingsResponse, CommandError> {
    state.require_app_unlocked()?;
    state.mailbox_settings().await.map_err(Into::into)
}

#[tauri::command]
pub async fn set_mailbox_settings(
    settings: MailboxSetting,
    app: AppHandle,
    state: Active,
) -> Result<MailboxSettingsResponse, CommandError> {
    let result = state.set_mailbox_settings(settings).await;
    emit_revision(&app, &state, state.revision());
    result.map_err(Into::into)
}

/// Returns a bounded probe outcome after the app-lock gate.
#[tauri::command]
pub async fn test_mailbox(
    source: MailboxCatalogSource,
    state: Active,
) -> Result<MailboxTestResponse, CommandError> {
    state.require_app_unlocked()?;
    Ok(state.test_mailbox(source).await)
}
