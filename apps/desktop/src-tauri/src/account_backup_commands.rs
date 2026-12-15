//! Account backup (P-ACCOUNT-BACKUP) commands that need no file dialog. Each forwards to its
//! `DesktopState` method; see `state/account_state_import.rs` and
//! `state/account_backup_buddies.rs`.
use tauri::AppHandle;

use crate::account_host::Active;
use crate::state::{
    account_backup_buddies::{AccountBackupStatusResponse, SetBackupBuddiesResponse},
    account_state_export::{AccountExportCommandError, AccountExportInput},
    account_state_import::{BackupImportResponse, BackupImportSource},
};

fn now_ms() -> Result<u64, AccountExportCommandError> {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|elapsed| elapsed.as_millis() as u64)
        .map_err(|_| AccountExportCommandError {
            code: "backup_status_unavailable",
        })
}

/// Resumes the import a restart interrupted, from the journaled file.
#[tauri::command]
pub async fn resume_account_backup_import(
    account_id: String,
    root_password: Option<String>,
    replacement_id: Option<String>,
    app: AppHandle,
    state: Active,
) -> Result<BackupImportResponse, AccountExportCommandError> {
    let password = root_password.map(zeroize::Zeroizing::new);
    let prepared = state.prepare_account_backup_action(account_id).await?;
    let source = replacement_id.map_or(BackupImportSource::Pending, BackupImportSource::Replace);
    let result = state.import_backup(prepared, source, password).await;
    crate::commands::emit_revision(&app, &state, state.revision());
    result
}

/// The webview stored the imported preference documents: the import ends.
#[tauri::command]
pub async fn finish_account_backup_import(
    account_id: String,
    ciphertext_hash: String,
    finish_id: Option<String>,
    discard_incomplete: Option<bool>,
    state: Active,
) -> Result<(), AccountExportCommandError> {
    match finish_id {
        Some(id) => {
            state
                .finish_settings_import(
                    account_id,
                    ciphertext_hash,
                    id,
                    discard_incomplete.unwrap_or(false),
                )
                .await
        }
        None if discard_incomplete.is_none() => {
            state
                .finish_backup_import(account_id, ciphertext_hash)
                .await
        }
        None => Err(AccountExportCommandError {
            code: "account_import_invalid",
        }),
    }
}

#[tauri::command]
pub async fn account_backup_status(
    state: Active,
) -> Result<AccountBackupStatusResponse, AccountExportCommandError> {
    state.account_backup_status(now_ms()?)
}

/// Trusts or stops trusting friends with this account's backup, under the unlocked root. The
/// answer carries the status and what the change did, so the UI can say when nothing changed.
#[tauri::command]
pub async fn set_backup_buddies(
    account_id: String,
    peer_account_ids: Vec<String>,
    trusted: bool,
    root_password: Option<String>,
    state: Active,
) -> Result<SetBackupBuddiesResponse, AccountExportCommandError> {
    let password = root_password.map(zeroize::Zeroizing::new);
    let outcome = state
        .set_desktop_backup_buddies(account_id, peer_account_ids, trusted, password)
        .await?;
    let status = state.account_backup_status(now_ms()?)?;
    Ok(SetBackupBuddiesResponse::new(status, outcome))
}

/// Seals a fresh account backup under the unlocked root for the backup buddies, without a
/// file. The webview sends its captured preferences, exactly as for an export.
#[tauri::command]
pub async fn back_up_to_buddies(
    input: AccountExportInput,
    root_password: Option<String>,
    state: Active,
) -> Result<AccountBackupStatusResponse, AccountExportCommandError> {
    let password = root_password.map(zeroize::Zeroizing::new);
    let prepared = state.prepare_desktop_account_export(input).await?;
    state
        .save_desktop_account_export(prepared, None, password)
        .await?;
    state.account_backup_status(now_ms()?)
}

/// Keeps the webview's latest settings documents for the backups made without it.
#[tauri::command]
pub async fn persist_backup_preferences(
    input: AccountExportInput,
    state: Active,
) -> Result<(), AccountExportCommandError> {
    state.persist_backup_preferences(input).await
}

/// Turns "Protect my trusted friends: keep and send backups" on or off. Turning it off does
/// not change trust; the webview revokes the trusted friends first, after asking.
#[tauri::command]
pub async fn set_backup_friends_enabled(
    enabled: bool,
    state: Active,
) -> Result<AccountBackupStatusResponse, AccountExportCommandError> {
    state.set_backup_friends_enabled(enabled).await?;
    state.account_backup_status(now_ms()?)
}
