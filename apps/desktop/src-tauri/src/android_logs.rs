//! "Save logs" on Android (#58). The desktop's `save_file_commands::save_logs` writes to a path
//! a save dialog picked; Android has no dialog plugin and no file path for a document pick. So the
//! same command here writes the report and the recent log, secrets cut out, to a fresh private
//! folder of the export cache (`received_file_safety::mobile_export_destination`), and the
//! webview hands that file to the system share sheet (`files.share` in `AndroidFileEngine.kt`).
//! The answer has the desktop's shape: `{ destination }`, or a refusal `{ code }`.

use std::{fs::OpenOptions, io::Write as _, path::Path};

use serde::Serialize;
use tauri::AppHandle;

use crate::{log_capture, log_redaction::redact_secrets};

/// The longest diagnostics report taken, as on the desktop: the report is the webview's.
const MAX_DIAGNOSTICS_BYTES: usize = 64 * 1024;

#[derive(Debug, Serialize)]
pub struct SaveLogsError {
    code: &'static str,
}

const fn refused(code: &'static str) -> SaveLogsError {
    SaveLogsError { code }
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct StagedLogs {
    destination: String,
}

/// Stage the same ZIP as desktop; the existing native bridge presents the share sheet.
#[tauri::command]
pub async fn export_logs(
    input: crate::log_archive::LogExportInput,
    app: AppHandle,
) -> Result<StagedLogs, SaveLogsError> {
    let folder = crate::received_file_safety::mobile_export_destination(&app)
        .map_err(|_| refused("save_file_unavailable"))?;
    tokio::task::spawn_blocking(move || {
        let seconds = hub_core::time::unix_now_ms_saturating() / 1_000;
        let path = folder.join(format!("yappers-logs-{seconds}.zip"));
        let logs = log_capture::export_snapshot().map_err(|_| refused("save_file_write_failed"))?;
        crate::save_file_commands::write_private_file_with(&path, |file| {
            crate::log_archive::write_archive(&mut *file, &input, &logs, None)?;
            file.sync_all()
        })
        .map_err(|_| refused("save_file_write_failed"))?;
        Ok(StagedLogs {
            destination: path.to_string_lossy().into_owned(),
        })
    })
    .await
    .map_err(|_| refused("save_file_write_failed"))?
}

/// Stages the diagnostics report and the recent log for the share sheet (see the module doc).
#[tauri::command]
pub async fn save_logs(diagnostics: String, app: AppHandle) -> Result<StagedLogs, SaveLogsError> {
    if diagnostics.len() > MAX_DIAGNOSTICS_BYTES {
        return Err(refused("save_logs_diagnostics_too_large"));
    }
    let folder = crate::received_file_safety::mobile_export_destination(&app).map_err(|error| {
        tracing::warn!(?error, "the logs export folder is unavailable");
        refused("save_file_unavailable")
    })?;
    tokio::task::spawn_blocking(move || {
        let seconds = hub_core::time::unix_now_ms_saturating() / 1_000;
        let path = folder.join(format!("yappers-logs-{seconds}.txt"));
        let history = exported_history()?;
        let text = logs_file(&diagnostics, &history, seconds);
        write_new_private(&path, &text).map_err(|error| {
            tracing::warn!(%error, "the logs file could not be written");
            refused("save_file_write_failed")
        })?;
        Ok(StagedLogs {
            destination: path.to_string_lossy().into_owned(),
        })
    })
    .await
    .map_err(|_| refused("save_file_write_failed"))?
}

/// The memory ring starts empty after a crash. Include the same oldest-first decrypted snapshot
/// as the ZIP exports, with this and the previous rotated log files, each named with its time
/// range.
fn exported_history() -> Result<String, SaveLogsError> {
    let logs = log_capture::export_snapshot().map_err(|_| refused("save_file_write_failed"))?;
    let mut history = String::new();
    for (name, contents) in logs {
        if contents.is_empty() {
            continue;
        }
        match log_capture::time_range(&contents) {
            Some((first, last)) => {
                history.push_str(&format!("\n--- {name} ({first} .. {last}) ---\n"));
            }
            None => history.push_str(&format!("\n--- {name} (time range unknown) ---\n")),
        }
        history.push_str(&contents);
        if !contents.ends_with('\n') {
            history.push('\n');
        }
    }
    Ok(history)
}

/// The report first, then the recent log, all of it through [`redact_secrets`].
fn logs_file(diagnostics: &str, logs: &str, saved_at_seconds: u64) -> String {
    let logs = if logs.is_empty() {
        "  (nothing was logged)\n"
    } else {
        logs
    };
    redact_secrets(&format!(
        "{}\n\nLog\n  saved at unix time {saved_at_seconds}\n  cut out: keys, tokens, passwords and \
         links are removed from this file; message text and recovery words are never logged\n\n{logs}",
        diagnostics.trim_end()
    ))
}

/// A new file only this app can read; never an existing one.
fn write_new_private(path: &Path, text: &str) -> std::io::Result<()> {
    use std::os::unix::fs::OpenOptionsExt as _;
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(path)?;
    file.write_all(text.as_bytes())?;
    file.sync_all()
}
