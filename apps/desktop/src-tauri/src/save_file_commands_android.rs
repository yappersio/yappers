//! The Android twins of the file commands (same names, same answers). A save stages the file in
//! a fresh private folder of the export cache (`mobile_export_destination`) and answers its path;
//! the webview has already opened the system "save to" picker, and the native engine copies the
//! staged file into the picked document and deletes it. An open takes the path of the copy the
//! native engine made of the document the user picked (`<cache>/mobile-imports/<hex>/<name>`),
//! accepts no other path, and deletes the copy once read. A crash in between leaves nothing
//! behind for long: every start clears both folders (`AndroidFileEngine.kt`).

use std::{io::Write as _, path::PathBuf};

use tauri::AppHandle;
use zeroize::Zeroizing;

use super::{
    ACCOUNT_BACKUP_FILE_NAME, MAX_STICKER_PACK_BYTES, RECOVERY_FILE_NAME, SaveFileCommandError,
    SaveFileError, SavedAccountBackup, SavedFile, recovery_words_file, sticker_pack_file_name,
    write_private_file, write_private_file_with,
};
use crate::received_file_safety::{
    mobile_backup_export_destination, mobile_export_destination, mobile_import_file,
    remove_mobile_import,
};
use crate::state::{
    account_state_export::AccountExportCommandError as E, account_state_import::BackupImportSource,
};

fn staged(app: &AppHandle, name: &str) -> Result<PathBuf, SaveFileError> {
    // The backup is ciphertext and may not sit inside the data folder it backs up; the
    // recovery words stay in the internal cache.
    let folder = if name == ACCOUNT_BACKUP_FILE_NAME {
        mobile_backup_export_destination(app)
    } else {
        mobile_export_destination(app)
    };
    folder.map(|folder| folder.join(name)).map_err(|error| {
        tracing::warn!(?error, "the export folder is unavailable");
        SaveFileError::Unavailable
    })
}

fn opened(app: &AppHandle, path: &str) -> Result<PathBuf, E> {
    mobile_import_file(app, path).ok_or(E {
        code: "account_import_invalid",
    })
}

/// Stages the recovery words file (the phrase is checked first, as on the desktop).
#[tauri::command]
pub async fn save_recovery_words(
    words: String,
    header: String,
    app: AppHandle,
) -> Result<Option<SavedFile>, SaveFileCommandError> {
    let words = Zeroizing::new(words);
    let text = recovery_words_file(&header, &words)?;
    drop(words);
    let path = staged(&app, RECOVERY_FILE_NAME)?;
    tokio::task::spawn_blocking(move || {
        write_private_file(&path, &text)?;
        Ok::<_, SaveFileError>(Some(SavedFile::at(&path)))
    })
    .await
    .map_err(|_| SaveFileError::WriteFailed)?
    .map_err(Into::into)
}

/// Stages a Space template JSON file for the system save picker.
#[tauri::command]
pub async fn save_space_template(
    content: String,
    filter_name: String,
    app: AppHandle,
) -> Result<Option<SavedFile>, SaveFileCommandError> {
    let _ = filter_name;
    if content.is_empty() || content.len() > 1024 * 1024 {
        return Err(SaveFileError::SpaceTemplateTooLarge.into());
    }
    let path = staged(&app, "space-template.json")?;
    tokio::task::spawn_blocking(move || {
        write_private_file(&path, &content)?;
        Ok::<_, SaveFileError>(Some(SavedFile::at(&path)))
    })
    .await
    .map_err(|_| SaveFileError::WriteFailed)?
    .map_err(Into::into)
}

/// Stages a sticker pack zip (the sticker pack maker's file) for the system save picker. The
/// bytes arrive as one base64 string beside the pack id, never a JSON number array.
#[tauri::command]
pub async fn save_sticker_pack(
    request: tauri::ipc::Request<'_>,
    app: AppHandle,
) -> Result<Option<SavedFile>, SaveFileCommandError> {
    let tauri::ipc::InvokeBody::Json(value) = request.body() else {
        return Err(SaveFileError::Unavailable.into());
    };
    let bytes = crate::commands::json_body_bytes(value, "data", MAX_STICKER_PACK_BYTES)
        .ok_or(SaveFileError::StickerPackTooLarge)?;
    if bytes.is_empty() || bytes.len() > MAX_STICKER_PACK_BYTES {
        return Err(SaveFileError::StickerPackTooLarge.into());
    }
    let pack_id = value
        .get("packId")
        .and_then(serde_json::Value::as_str)
        .unwrap_or_default();
    let path = staged(&app, &sticker_pack_file_name(pack_id))?;
    tokio::task::spawn_blocking(move || {
        write_private_file_with(&path, |file| {
            file.write_all(&bytes).and_then(|()| file.sync_all())
        })?;
        Ok::<_, SaveFileError>(Some(SavedFile::at(&path)))
    })
    .await
    .map_err(|_| SaveFileError::WriteFailed)?
    .map_err(Into::into)
}

/// Stages the account backup file; `durable` is the staged write's, the copy is the picker's.
#[tauri::command]
pub async fn export_account_backup(
    input: crate::state::account_state_export::AccountExportInput,
    root_password: Option<String>,
    app: AppHandle,
    state: crate::account_host::Active,
) -> Result<Option<SavedAccountBackup>, E> {
    let password = root_password.map(Zeroizing::new);
    let prepared = state.prepare_desktop_account_export(input).await?;
    let path = staged(&app, ACCOUNT_BACKUP_FILE_NAME).map_err(|_| E {
        code: "save_file_unavailable",
    })?;
    let Some(outcome) = state
        .save_desktop_account_export(prepared, Some(&path), password)
        .await?
    else {
        return Err(E {
            code: "account_export_write_failed",
        });
    };
    Ok(Some(SavedAccountBackup {
        destination: path.to_string_lossy().into_owned(),
        durable: outcome == hub_app::AccountStateExportSaveOutcome::Saved,
    }))
}

/// Imports the backup the user opened; the copy is deleted whatever the outcome.
#[tauri::command]
pub async fn import_account_backup(
    account_id: String,
    root_password: Option<String>,
    path: String,
    app: AppHandle,
    state: crate::account_host::Active,
) -> Result<Option<crate::state::account_state_import::BackupImportResponse>, E> {
    let file = opened(&app, &path)?;
    let password = root_password.map(Zeroizing::new);
    let result = match state.prepare_account_backup_action(account_id).await {
        Ok(prepared) => {
            state
                .import_backup(prepared, BackupImportSource::File(&file), password)
                .await
        }
        Err(error) => Err(error),
    };
    remove_mobile_import(&file);
    crate::commands::emit_revision(&app, &state, state.revision());
    result.map(Some)
}

/// During a restore: stages the backup the user opened; the copy is deleted once read.
#[tauri::command]
pub async fn stage_restore_account_backup(
    app: AppHandle,
    state: crate::account_host::Active,
    account_id: String,
    path: String,
) -> Result<Option<crate::state::restore_backup_selection::RestoreBackupStageResponse>, E> {
    let file = opened(&app, &path)?;
    let result = match state.prepare_restore_backup(account_id).await {
        Ok(binding) => state.stage_restore_backup(binding, &file).await,
        Err(error) => Err(error),
    };
    remove_mobile_import(&file);
    result.map(Some)
}
