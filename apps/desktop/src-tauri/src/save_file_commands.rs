//! Commands that write a file the user picks (test round 1): Settings > About's "Save logs" (T26)
//! and the recovery words' "Save" (J). Each opens the native save dialog itself, as
//! `scoped_export_attachment` opens the folder picker, and writes what it was given, so the
//! webview never touches the file system. `Ok(None)` means the user cancelled the dialog.
//!
//! One save dialog at a time: a second call while one is open is refused (`save_file_busy`), so a
//! double click or a stale window never stacks two.
//!
//! Android has no dialog plugin and no file path for a picked document: its twins in
//! `save_file_commands_android.rs` stage the file in the app's cache, and the system picker
//! (`AndroidFileEngine.kt`) copies it out or in. The dialog code above them is not built there.

use std::{
    fmt::Write as _,
    fs::{File, OpenOptions},
    io::Write as _,
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
};

use hub_crypto::AccountMnemonic;
use serde::Serialize;
#[cfg(not(any(target_os = "android", target_os = "ios")))]
use std::sync::atomic::AtomicBool;
#[cfg(not(any(target_os = "android", target_os = "ios")))]
use tauri::AppHandle;
use zeroize::Zeroizing;

// Android saves its logs through `android_logs.rs`; the logs file here is the desktop's.
#[cfg(not(any(target_os = "android", target_os = "ios")))]
use crate::{
    log_capture::{self, time_range, LOG_FILES_MAX_BYTES},
    log_redaction::redact_secrets,
};

/// The longest diagnostics report `save_logs` takes: the report is about 10 KiB, and it is the
/// webview's, so it is bounded.
#[cfg(not(any(target_os = "android", target_os = "ios")))]
const MAX_DIAGNOSTICS_BYTES: usize = 64 * 1024;
/// The longest header (the localized warning) and the longest phrase `save_recovery_words` takes.
const MAX_HEADER_BYTES: usize = 2 * 1024;
const MAX_WORDS_BYTES: usize = 1024;
/// The largest Space template file Save as template writes.
const MAX_SPACE_TEMPLATE_BYTES: usize = 1024 * 1024;
/// The header of a recovery words file whose caller sent none.
const DEFAULT_HEADER: &str = "Yappers recovery words. Keep this file safe and never share it: \
                              anyone who has these words can take over your account.";
const RECOVERY_FILE_NAME: &str = "yappers-recovery-words.txt";
/// The name an account backup export suggests, and the extension it carries.
const ACCOUNT_BACKUP_FILE_NAME: &str = "yappers-account-backup.yabk";
#[cfg(not(any(target_os = "android", target_os = "ios")))]
const ACCOUNT_BACKUP_EXTENSION: &str = "yabk";

/// Why a file was not saved.
// `Busy` and `DiagnosticsTooLarge` come only from the desktop's dialog and logs paths.
#[cfg_attr(any(target_os = "android", target_os = "ios"), allow(dead_code))]
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub(crate) enum SaveFileError {
    #[error("the save dialog is not available")]
    Unavailable,
    #[error("another save dialog is open")]
    Busy,
    #[error("the diagnostics report is too large")]
    DiagnosticsTooLarge,
    #[error("the recovery words are not a valid phrase")]
    InvalidRecoveryWords,
    #[error("the Space template is too large")]
    SpaceTemplateTooLarge,
    #[error("the sticker pack is too large")]
    StickerPackTooLarge,
    #[error("the file could not be written")]
    WriteFailed,
}

impl SaveFileError {
    /// The desktop's stable error code.
    pub(crate) const fn code(self) -> &'static str {
        match self {
            Self::Unavailable => "save_file_unavailable",
            Self::Busy => "save_file_busy",
            Self::DiagnosticsTooLarge => "save_logs_diagnostics_too_large",
            Self::InvalidRecoveryWords => "recovery_words_invalid",
            Self::SpaceTemplateTooLarge => "space_template_too_large",
            Self::StickerPackTooLarge => "sticker_pack_too_large",
            Self::WriteFailed => "save_file_write_failed",
        }
    }
}

/// A refusal, in the `{ code }` shape every command's error takes.
#[derive(Debug, Serialize)]
pub struct SaveFileCommandError {
    code: &'static str,
}

impl From<SaveFileError> for SaveFileCommandError {
    fn from(error: SaveFileError) -> Self {
        Self { code: error.code() }
    }
}

/// The file that was written.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SavedFile {
    /// Where it is: the path the user picked.
    destination: String,
}

impl SavedFile {
    fn at(path: &Path) -> Self {
        Self {
            destination: path.to_string_lossy().into_owned(),
        }
    }
}

// -- One dialog at a time --

#[cfg(not(any(target_os = "android", target_os = "ios")))]
static DIALOG_OPEN: AtomicBool = AtomicBool::new(false);

/// Held from the dialog's opening to the file's last byte.
#[cfg(not(any(target_os = "android", target_os = "ios")))]
struct DialogGuard;

#[cfg(not(any(target_os = "android", target_os = "ios")))]
impl DialogGuard {
    fn take() -> Result<Self, SaveFileError> {
        DIALOG_OPEN
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .map(|_| Self)
            .map_err(|_| SaveFileError::Busy)
    }
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
impl Drop for DialogGuard {
    fn drop(&mut self) {
        DIALOG_OPEN.store(false, Ordering::Release);
    }
}

// -- Time --

#[cfg(not(any(target_os = "android", target_os = "ios")))]
use crate::utc::Utc;

fn unix_seconds() -> u64 {
    hub_core::time::unix_now_ms_saturating() / 1_000
}

// -- What is written --

#[cfg(not(any(target_os = "android", target_os = "ios")))]
fn logs_file_name(seconds: u64) -> String {
    format!("yappers-logs-{}.txt", Utc::of(seconds).file_stamp())
}

/// The report `save_logs` was given is the webview's, so it is bounded before it is used.
#[cfg(not(any(target_os = "android", target_os = "ios")))]
fn check_diagnostics(diagnostics: &str) -> Result<(), SaveFileError> {
    if diagnostics.len() > MAX_DIAGNOSTICS_BYTES {
        return Err(SaveFileError::DiagnosticsTooLarge);
    }
    Ok(())
}

/// The logs file: the diagnostics report first, then this session's log and the previous
/// sessions' rotated files oldest first, each with its file name and time range. The newest files
/// are kept first within [`LOG_FILES_MAX_BYTES`]. Everything goes through [`redact_secrets`] (the
/// report is made of fields that carry no secret and the log of lines that carry none either; the
/// pass catches a slip of either).
#[cfg(not(any(target_os = "android", target_os = "ios")))]
fn compose_logs_file(diagnostics: &str, logs: &[(String, String)], saved_at: u64) -> String {
    let log_bytes: usize = logs.iter().map(|(_, text)| text.len()).sum();
    let mut file = String::with_capacity(diagnostics.len() + log_bytes + 512);
    file.push_str(diagnostics.trim_end());
    file.push_str("\n\nLog\n");
    // Writing to a String cannot fail.
    let _ = writeln!(file, "  saved at {}", Utc::of(saved_at).iso());
    let _ = writeln!(
        file,
        "  kept: warnings from every part of Yappers and notes from Yappers's own code, newest last, at \
         most {} MiB across this and the previous log files",
        LOG_FILES_MAX_BYTES / (1024 * 1024)
    );
    file.push_str(
        "  cut out: keys, tokens, passwords and links are removed from this file; message text and \
         recovery words are never logged\n",
    );
    let mut kept = Vec::new();
    let mut used = 0_usize;
    for entry in logs.iter().rev() {
        let (_, text) = entry;
        if text.is_empty() {
            continue;
        }
        if used.saturating_add(text.len()) > LOG_FILES_MAX_BYTES {
            break;
        }
        used += text.len();
        kept.push(entry);
    }
    kept.reverse();
    if kept.is_empty() {
        file.push_str("\n  (nothing was logged)\n");
    } else {
        for (name, text) in kept {
            let _ = write!(file, "\n--- {name}");
            match time_range(text) {
                Some((first, last)) => {
                    let _ = writeln!(file, " ({first} .. {last}) ---");
                }
                None => file.push_str(" (time range unknown) ---\n"),
            }
            file.push_str(text);
            if !text.ends_with('\n') {
                file.push('\n');
            }
        }
    }
    redact_secrets(&file)
}

/// The recovery words file: `header` (the localized warning) and the words, numbered. The phrase
/// must be a valid one (12 or 24 words of the recovery list): a file that is meant to save an
/// account never holds anything else.
fn recovery_words_file(header: &str, words: &str) -> Result<Zeroizing<String>, SaveFileError> {
    if header.len() > MAX_HEADER_BYTES || words.len() > MAX_WORDS_BYTES {
        return Err(SaveFileError::InvalidRecoveryWords);
    }
    let phrase = Zeroizing::new(words.split_whitespace().collect::<Vec<_>>().join(" "));
    AccountMnemonic::import(&phrase).map_err(|_| SaveFileError::InvalidRecoveryWords)?;
    let header = if header.trim().is_empty() {
        DEFAULT_HEADER
    } else {
        header.trim_end()
    };
    let mut file = Zeroizing::new(String::with_capacity(header.len() + 2 * phrase.len() + 64));
    file.push_str(header);
    file.push_str("\n\n");
    for (index, word) in phrase.split(' ').enumerate() {
        // Writing to a String cannot fail.
        let _ = writeln!(file, "{:>2}. {word}", index + 1);
    }
    Ok(file)
}

/// Stages a complete, synced file beside the destination, then replaces it atomically.
/// A failed write leaves the previous export intact. Unix replacement inherits the
/// staging file's private mode even when the old destination was readable by others.
fn write_private_file(path: &Path, text: &str) -> Result<(), SaveFileError> {
    write_private_file_with(path, |file| {
        file.write_all(text.as_bytes())
            .and_then(|()| file.sync_all())
    })
}

static NEXT_EXPORT: AtomicU64 = AtomicU64::new(0);

struct PendingExport(PathBuf);

impl Drop for PendingExport {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

pub(crate) fn write_private_file_with(
    path: &Path,
    write: impl FnOnce(&mut File) -> std::io::Result<()>,
) -> Result<(), SaveFileError> {
    let parent = path
        .parent()
        .filter(|path| !path.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;

        options.mode(0o600);
    }
    for _ in 0..32 {
        let nonce = NEXT_EXPORT.fetch_add(1, Ordering::Relaxed);
        let staged_path = parent.join(format!(
            ".hub-export-{}-{}-{nonce}.tmp",
            std::process::id(),
            unix_seconds()
        ));
        let mut file = match options.open(&staged_path) {
            Ok(file) => file,
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
                // This candidate belongs to another writer; do not remove it.
                continue;
            }
            Err(_) => return Err(SaveFileError::WriteFailed),
        };
        let staged = PendingExport(staged_path);
        let written = write(&mut file);
        drop(file);
        written.map_err(|_| SaveFileError::WriteFailed)?;
        // rename replaces an existing file on Unix and Windows without a
        // delete-first window. On Windows the staging handle must be closed.
        return std::fs::rename(&staged.0, path).map_err(|_| SaveFileError::WriteFailed);
    }
    Err(SaveFileError::WriteFailed)
}

// -- The dialog --

/// Opens the native save dialog on `file_name`; the path the user picked, or `None` when they
/// cancelled.
#[cfg(not(any(target_os = "android", target_os = "ios")))]
async fn pick_destination(
    app: AppHandle,
    file_name: String,
    filter_name: String,
) -> Result<Option<PathBuf>, SaveFileError> {
    use tauri_plugin_dialog::DialogExt;

    let picked = tokio::task::spawn_blocking(move || {
        let (filter, extension) = if file_name.ends_with(".zip") {
            (filter_name.as_str(), "zip")
        } else if file_name.ends_with(".json") {
            (filter_name.as_str(), "json")
        } else {
            (filter_name.as_str(), "txt")
        };
        app.dialog()
            .file()
            .set_file_name(file_name)
            .add_filter(filter, &[extension])
            .blocking_save_file()
    })
    .await
    .map_err(|_| SaveFileError::Unavailable)?;
    match picked {
        None => Ok(None),
        Some(path) => path
            .into_path()
            .map(Some)
            .map_err(|_| SaveFileError::Unavailable),
    }
}

// -- The commands --

/// Export only recent logs and bounded app facts through the native save dialog.
#[cfg(not(any(target_os = "android", target_os = "ios")))]
#[tauri::command]
pub async fn export_logs(
    input: crate::log_archive::LogExportInput,
    filter_name: String,
    app: AppHandle,
) -> Result<Option<SavedFile>, SaveFileCommandError> {
    let _dialog = DialogGuard::take()?;
    let name = format!("yappers-logs-{}.zip", Utc::of(unix_seconds()).file_stamp());
    let Some(path) = pick_destination(app, name, filter_name).await? else {
        return Ok(None);
    };
    tokio::task::spawn_blocking(move || {
        let logs = log_capture::export_snapshot().map_err(|_| SaveFileError::WriteFailed)?;
        write_private_file_with(&path, |file| {
            crate::log_archive::write_archive(&mut *file, &input, &logs, None)?;
            file.sync_all()
        })?;
        Ok(Some(SavedFile::at(&path)))
    })
    .await
    .map_err(|_| SaveFileError::WriteFailed)?
}

/// Saves the diagnostics report (`diagnostics`, plain text made in the webview from typed fields)
/// and the current and rotated logs, secrets cut out, to a file the user picks.
#[cfg(not(any(target_os = "android", target_os = "ios")))]
#[tauri::command]
pub async fn save_logs(
    diagnostics: String,
    filter_name: String,
    app: AppHandle,
) -> Result<Option<SavedFile>, SaveFileCommandError> {
    save_logs_to_picked_file(diagnostics, filter_name, app)
        .await
        .map_err(Into::into)
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
async fn save_logs_to_picked_file(
    diagnostics: String,
    filter_name: String,
    app: AppHandle,
) -> Result<Option<SavedFile>, SaveFileError> {
    check_diagnostics(&diagnostics)?;
    let _dialog = DialogGuard::take()?;
    let Some(path) = pick_destination(app, logs_file_name(unix_seconds()), filter_name).await?
    else {
        return Ok(None);
    };
    // The log is read after the pick, so the file holds what happened while the dialog was open.
    tokio::task::spawn_blocking(move || {
        let logs = log_capture::export_snapshot().map_err(|_| SaveFileError::WriteFailed)?;
        let text = compose_logs_file(&diagnostics, &logs, unix_seconds());
        write_private_file(&path, &text)?;
        Ok::<_, SaveFileError>(Some(SavedFile::at(&path)))
    })
    .await
    .map_err(|_| SaveFileError::WriteFailed)?
}

/// Saves a Space template JSON file the user picked. The content is bounded before the dialog
/// opens; the file is UTF-8 and carries no secrets.
#[cfg(not(any(target_os = "android", target_os = "ios")))]
#[tauri::command]
pub async fn save_space_template(
    content: String,
    filter_name: String,
    app: AppHandle,
) -> Result<Option<SavedFile>, SaveFileCommandError> {
    if content.is_empty() || content.len() > MAX_SPACE_TEMPLATE_BYTES {
        return Err(SaveFileError::SpaceTemplateTooLarge.into());
    }
    let _dialog = DialogGuard::take()?;
    let Some(path) = pick_destination(app, "space-template.json".to_owned(), filter_name).await?
    else {
        return Ok(None);
    };
    tokio::task::spawn_blocking(move || {
        write_private_file(&path, &content)?;
        Ok::<_, SaveFileError>(Some(SavedFile::at(&path)))
    })
    .await
    .map_err(|_| SaveFileError::WriteFailed)?
    .map_err(Into::into)
}

/// The largest sticker pack zip saved: the zip the pack import reads at most.
const MAX_STICKER_PACK_BYTES: usize = crate::sticker_pack_file::PACK_ARCHIVE_MAX_BYTES;
/// The request header that names the pack (its id; the file is `<id>.zip`).
pub(crate) const STICKER_PACK_ID_HEADER: &str = "x-yappers-pack-id";

/// A pack id's file name: letters, digits and -, at most 48, with a fallback for an empty id.
fn sticker_pack_file_name(id: &str) -> String {
    let id: String = id
        .chars()
        .filter(|char| char.is_ascii_alphanumeric() || *char == '-')
        .take(48)
        .collect();
    format!(
        "{}.zip",
        if id.is_empty() {
            "sticker-pack"
        } else {
            id.as_str()
        }
    )
}

/// Saves a sticker pack zip (the request's raw body, written by the sticker pack maker) to a file
/// the user picks, named after the pack id the `x-yappers-pack-id` header carries. The size is
/// checked before the dialog opens.
#[cfg(not(any(target_os = "android", target_os = "ios")))]
#[tauri::command]
pub async fn save_sticker_pack(
    request: tauri::ipc::Request<'_>,
    app: AppHandle,
) -> Result<Option<SavedFile>, SaveFileCommandError> {
    let tauri::ipc::InvokeBody::Raw(bytes) = request.body() else {
        return Err(SaveFileError::Unavailable.into());
    };
    if bytes.is_empty() || bytes.len() > MAX_STICKER_PACK_BYTES {
        return Err(SaveFileError::StickerPackTooLarge.into());
    }
    let header = |name: &str| {
        request
            .headers()
            .get(name)
            .and_then(|value| value.to_str().ok())
            .unwrap_or_default()
            .to_owned()
    };
    let file_name = sticker_pack_file_name(&header(STICKER_PACK_ID_HEADER));
    let bytes = bytes.clone();
    let _dialog = DialogGuard::take()?;
    let Some(path) = pick_destination(app, file_name, "ZIP".to_owned()).await? else {
        return Ok(None);
    };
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

/// Saves the recovery `words` under `header` (the localized warning) to a file the user picks. The
/// phrase is checked before the dialog opens, and never leaves this process except in that file.
#[cfg(not(any(target_os = "android", target_os = "ios")))]
#[tauri::command]
pub async fn save_recovery_words(
    words: String,
    header: String,
    filter_name: String,
    app: AppHandle,
) -> Result<Option<SavedFile>, SaveFileCommandError> {
    save_words_to_picked_file(Zeroizing::new(words), header, filter_name, app)
        .await
        .map_err(Into::into)
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
async fn save_words_to_picked_file(
    words: Zeroizing<String>,
    header: String,
    filter_name: String,
    app: AppHandle,
) -> Result<Option<SavedFile>, SaveFileError> {
    let text = recovery_words_file(&header, &words)?;
    drop(words);
    let _dialog = DialogGuard::take()?;
    let Some(path) = pick_destination(app, RECOVERY_FILE_NAME.to_owned(), filter_name).await?
    else {
        return Ok(None);
    };
    tokio::task::spawn_blocking(move || {
        write_private_file(&path, &text)?;
        Ok::<_, SaveFileError>(Some(SavedFile::at(&path)))
    })
    .await
    .map_err(|_| SaveFileError::WriteFailed)?
}

#[cfg(test)]
#[path = "save_file_commands_tests.rs"]
mod tests;

#[cfg(any(target_os = "android", target_os = "ios"))]
#[path = "save_file_commands_android.rs"]
pub mod android;

/// Only the native dialog supplies a destination. Webview sends bounded typed
/// preferences, never plaintext account carry, root material or a filesystem path.
///
/// A runtime-e2e build also accepts a destination queued by the harness
/// (`runtime_e2e_set_backup_path`): the regression run imports and exports real files without
/// a native dialog. A product build compiles the queued path out.
#[cfg(not(any(target_os = "android", target_os = "ios")))]
fn injected_backup_path() -> Option<PathBuf> {
    #[cfg(feature = "runtime-e2e")]
    {
        crate::runtime_e2e::take_backup_path()
    }
    #[cfg(not(feature = "runtime-e2e"))]
    {
        None
    }
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
#[tauri::command]
pub async fn export_account_backup(
    input: crate::state::account_state_export::AccountExportInput,
    root_password: Option<String>,
    filter_name: String,
    app: AppHandle,
    state: crate::account_host::Active,
) -> Result<Option<SavedAccountBackup>, crate::state::account_state_export::AccountExportCommandError>
{
    use crate::state::account_state_export::AccountExportCommandError as E;
    use tauri_plugin_dialog::DialogExt;
    let password = root_password.map(Zeroizing::new);
    let prepared = state.prepare_desktop_account_export(input).await?;
    let picked = if let Some(path) = injected_backup_path() {
        Some(path)
    } else {
        let _dialog = DialogGuard::take().map_err(|_| E {
            code: "save_file_busy",
        })?;
        tokio::task::spawn_blocking(move || {
            app.dialog()
                .file()
                .set_file_name(ACCOUNT_BACKUP_FILE_NAME)
                .add_filter(filter_name, &[ACCOUNT_BACKUP_EXTENSION])
                .blocking_save_file()
        })
        .await
        .map_err(|_| E {
            code: "save_file_unavailable",
        })?
        .map(|picked| picked.into_path().map_err(|_| ()))
        .transpose()
        .map_err(|()| E {
            code: "save_file_unavailable",
        })?
    };
    let Some(path) = picked else {
        return Ok(None);
    };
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
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SavedAccountBackup {
    destination: String,
    durable: bool,
}

/// Imports a backup file the native dialog picks (see `state/account_state_import.rs`). The
/// webview sends no path; only bounded counts and its own preference documents come back.
#[cfg(not(any(target_os = "android", target_os = "ios")))]
#[tauri::command]
pub async fn import_account_backup(
    account_id: String,
    root_password: Option<String>,
    filter_name: String,
    app: AppHandle,
    state: crate::account_host::Active,
) -> Result<
    Option<crate::state::account_state_import::BackupImportResponse>,
    crate::state::account_state_export::AccountExportCommandError,
> {
    use crate::state::account_state_export::AccountExportCommandError as E;
    use tauri_plugin_dialog::DialogExt;
    let password = root_password.map(Zeroizing::new);
    let prepared = state.prepare_account_backup_action(account_id).await?;
    let picked = if let Some(path) = injected_backup_path() {
        Some(path)
    } else {
        let dialog_app = app.clone();
        let _dialog = DialogGuard::take().map_err(|_| E {
            code: "save_file_busy",
        })?;
        tokio::task::spawn_blocking(move || {
            dialog_app
                .dialog()
                .file()
                .add_filter(filter_name, &[ACCOUNT_BACKUP_EXTENSION])
                .blocking_pick_file()
        })
        .await
        .map_err(|_| E {
            code: "save_file_unavailable",
        })?
        .map(|picked| picked.into_path().map_err(|_| ()))
        .transpose()
        .map_err(|()| E {
            code: "save_file_unavailable",
        })?
    };
    let Some(path) = picked else {
        return Ok(None);
    };
    let result = state
        .import_backup(
            prepared,
            crate::state::account_state_import::BackupImportSource::File(&path),
            password,
        )
        .await;
    crate::commands::emit_revision(&app, &state, state.revision());
    result.map(Some)
}

/// During a restore: picks a file, retaining the newest verified copy by default. An older
/// choice returns a bounded confirmation token; no backup bytes or paths enter the webview.
#[cfg(not(any(target_os = "android", target_os = "ios")))]
#[tauri::command]
pub async fn stage_restore_account_backup(
    app: AppHandle,
    state: crate::account_host::Active,
    account_id: String,
    filter_name: String,
) -> Result<
    Option<crate::state::restore_backup_selection::RestoreBackupStageResponse>,
    crate::state::account_state_export::AccountExportCommandError,
> {
    use crate::state::account_state_export::AccountExportCommandError as E;
    use tauri_plugin_dialog::DialogExt;
    let binding = state.prepare_restore_backup(account_id).await?;
    let picked = if let Some(path) = injected_backup_path() {
        Some(path)
    } else {
        let _dialog = DialogGuard::take().map_err(|_| E {
            code: "save_file_busy",
        })?;
        tokio::task::spawn_blocking(move || {
            app.dialog()
                .file()
                .add_filter(filter_name, &[ACCOUNT_BACKUP_EXTENSION])
                .blocking_pick_file()
        })
        .await
        .map_err(|_| E {
            code: "save_file_unavailable",
        })?
        .map(|picked| picked.into_path().map_err(|_| ()))
        .transpose()
        .map_err(|()| E {
            code: "save_file_unavailable",
        })?
    };
    let Some(path) = picked else {
        return Ok(None);
    };
    state.stage_restore_backup(binding, &path).await.map(Some)
}

#[tauri::command]
pub async fn resolve_restore_account_backup_selection(
    state: crate::account_host::Active,
    selection_id: String,
    use_older: bool,
) -> Result<Option<String>, crate::state::account_state_export::AccountExportCommandError> {
    state
        .resolve_restore_backup_selection(selection_id, use_older)
        .await
}
