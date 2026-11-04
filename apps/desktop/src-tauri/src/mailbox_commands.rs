//! Explicit mailbox catalog settings and bounded service probes. Changes invalidate the
//! app snapshot after the account runtime reconciles its configured sources.

use crate::state::mailbox_settings::MailboxCatalogSource;
use tauri::{AppHandle, State};

use crate::commands::{CommandError, emit_revision};
use crate::state::{DesktopState, MailboxSetting, MailboxSettingsResponse, MailboxTestResponse};

#[tauri::command]
pub async fn check_mailbox_change(
    settings: MailboxSetting,
    state: State<'_, DesktopState>,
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
    state: State<'_, DesktopState>,
) -> Result<MailboxSettingsResponse, CommandError> {
    let result = state
        .confirm_mailbox_change(settings, confirmation, language)
        .await;
    emit_revision(&app, state.revision());
    result.map_err(Into::into)
}

#[tauri::command]
pub async fn mailbox_settings(
    state: State<'_, DesktopState>,
) -> Result<MailboxSettingsResponse, CommandError> {
    state.require_app_unlocked()?;
    state.mailbox_settings().await.map_err(Into::into)
}

#[tauri::command]
pub async fn set_mailbox_settings(
    settings: MailboxSetting,
    app: AppHandle,
    state: State<'_, DesktopState>,
) -> Result<MailboxSettingsResponse, CommandError> {
    let result = state.set_mailbox_settings(settings).await;
    emit_revision(&app, state.revision());
    result.map_err(Into::into)
}

/// Returns a bounded probe outcome after the app-lock gate.
#[tauri::command]
pub async fn test_mailbox(
    source: MailboxCatalogSource,
    state: State<'_, DesktopState>,
) -> Result<MailboxTestResponse, CommandError> {
    state.require_app_unlocked()?;
    Ok(state.test_mailbox(source).await)
}
