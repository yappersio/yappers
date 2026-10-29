//! The account's mailbox choice as Tauri commands (plan slice M07i, owner
//! decision 58). Each command forwards to its `DesktopState` method; see
//! `state/mailbox_settings.rs` for the choice, the operator's mailbox, the
//! DTOs and how a change applies. A change may restart the account network,
//! so `set_mailbox_settings` invalidates the app snapshot whatever its
//! outcome, as the content settings do.

use crate::state::mailbox_settings::MailboxCatalogSource;
use tauri::{AppHandle, State};

use crate::commands::{CommandError, emit_revision};
use crate::state::{DesktopState, MailboxSetting, MailboxSettingsResponse, MailboxTestResponse};

#[tauri::command]
pub async fn mailbox_settings(
    state: State<'_, DesktopState>,
) -> Result<MailboxSettingsResponse, CommandError> {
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

/// Answers with the test's outcome, a refused route included; never fails
/// (test round 1, T39).
#[tauri::command]
pub async fn test_mailbox(
    source: MailboxCatalogSource,
    state: State<'_, DesktopState>,
) -> Result<MailboxTestResponse, CommandError> {
    Ok(state.test_mailbox(source).await)
}
