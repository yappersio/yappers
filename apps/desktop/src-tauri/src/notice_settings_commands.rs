//! The page saves the active account's notice policy and language for its light runtime.

use serde::Deserialize;

use crate::account_host::Active;
use crate::command_error::CommandError;
use crate::state::notice_settings::{self, NoticeLanguage, NoticePolicy};

/// The policy the notification settings imply: direct-message notices on or off, whether content
/// shows, and the chats muted right now.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AccountNoticePolicyInput {
    policy: NoticePolicy,
    show_content: bool,
    #[serde(default)]
    muted_until: std::collections::BTreeMap<String, u64>,
}

/// Saves what the account's notification settings allow its light runtime to raise.
#[tauri::command]
pub fn set_account_notice_policy(
    state: Active,
    policy: AccountNoticePolicyInput,
) -> Result<(), CommandError> {
    let directory = state.app().store().data_dir().to_path_buf();
    notice_settings::update(&directory, |settings| {
        settings.policy = policy.policy;
        settings.show_content = policy.show_content;
        settings.muted_until = policy.muted_until;
    })
    .map_err(|error| {
        tracing::warn!(%error, "the account notice policy could not be saved");
        CommandError::from_code("account_notice_settings_write_failed")
    })
}

/// Saves the language the account's light notices use; `null` follows the system language.
#[tauri::command]
pub fn set_account_notice_language(
    state: Active,
    language: Option<NoticeLanguage>,
) -> Result<(), CommandError> {
    let directory = state.app().store().data_dir().to_path_buf();
    notice_settings::update(&directory, |settings| {
        settings.language = language;
    })
    .map_err(|error| {
        tracing::warn!(%error, "the account notice language could not be saved");
        CommandError::from_code("account_notice_settings_write_failed")
    })
}
