//! The account's mailbox choice as Tauri commands (plan slice M07i, owner
//! decision 58). Each command forwards to its `DesktopState` method; see
//! `state/mailbox_settings.rs` for the choice, the operator's mailbox, the
//! DTO and how a change applies. A change may restart the account network,
//! so `set_mailbox_settings` invalidates the app snapshot whatever its
//! outcome, as the content settings do.

use tauri::{AppHandle, State};

use crate::commands::{CommandError, emit_revision};
use crate::state::{DesktopState, MailboxSetting, MailboxSettingsResponse};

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
