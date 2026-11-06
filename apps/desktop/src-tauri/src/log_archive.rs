//! A bounded, redacted snapshot. Only fixed log names and typed app facts enter the ZIP.

use std::io::{self, Cursor, Seek, Write};

use serde::{Deserialize, Serialize};
use zip::{CompressionMethod, ZipWriter, write::SimpleFileOptions};

/// The longest diagnostics report [`diagnostics_archive`] takes: the report is about 10 KiB, and
/// it is the webview's, so it is bounded.
const MAX_REPORT_BYTES: usize = 64 * 1024;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LogExportInput {
    look: LogLook,
    locale: LogLocale,
}

#[derive(Deserialize)]
#[serde(rename_all = "kebab-case")]
enum LogLook {
    SkyLight,
    SkyDark,
    NightDark,
    LensLight,
    LensDark,
    HorizonDark,
    PixelLight,
    PixelDark,
    RelayDark,
    TerminalDark,
}

#[derive(Deserialize)]
#[serde(rename_all = "lowercase")]
enum LogLocale {
    En,
    Tr,
}

impl LogExportInput {
    fn about(&self) -> String {
        let look = match self.look {
            LogLook::SkyLight => "sky-light",
            LogLook::SkyDark => "sky-dark",
            LogLook::NightDark => "night-dark",
            LogLook::LensLight => "lens-light",
            LogLook::LensDark => "lens-dark",
            LogLook::HorizonDark => "horizon-dark",
            LogLook::PixelLight => "pixel-light",
            LogLook::PixelDark => "pixel-dark",
            LogLook::RelayDark => "relay-dark",
            LogLook::TerminalDark => "terminal-dark",
        };
        let locale = match self.locale {
            LogLocale::En => "en",
            LogLocale::Tr => "tr",
        };
        format!(
            "App version: {}\nBuild hash: {}\nOS: {}\nLook: {look}\nLocale: {locale}\n",
            env!("CARGO_PKG_VERSION"),
            env!("HUB_DESKTOP_BUILD_SOURCE_SHA"),
            std::env::consts::OS,
        )
    }
}

/// Writes the archive: `about.txt`, the diagnostics `report` when there is one, then the logs,
/// every text redacted.
pub(crate) fn write_archive<W: Write + Seek>(
    writer: W,
    input: &LogExportInput,
    logs: &[(String, String)],
    report: Option<&str>,
) -> io::Result<()> {
    let mut zip = ZipWriter::new(writer);
    let options = SimpleFileOptions::default()
        .compression_method(CompressionMethod::Stored)
        .unix_permissions(0o600);
    zip.start_file("about.txt", options)?;
    zip.write_all(input.about().as_bytes())?;
    if let Some(report) = report {
        zip.start_file("diagnostics.txt", options)?;
        zip.write_all(crate::log_redaction::redact_secrets(report).as_bytes())?;
    }
    for (name, text) in logs {
        zip.start_file(name, options)?;
        // Redact again at export, including files left by older app versions.
        zip.write_all(crate::log_redaction::redact_secrets(text).as_bytes())?;
    }
    zip.finish()?.flush()
}

/// A refusal of [`diagnostics_archive`], in the `{ code }` shape every command's error takes.
#[derive(Debug, Serialize)]
pub struct DiagnosticsArchiveError {
    code: &'static str,
}

impl DiagnosticsArchiveError {
    const fn new(code: &'static str) -> Self {
        Self { code }
    }
}

/// The diagnostics `report` and the recent logs as one redacted ZIP, as raw bytes for the composer
/// to attach to the open chat (the hidden `/send-diags`, test 0.0.1 #68): nothing is written to
/// disk and no dialog opens. The webview receives an `ArrayBuffer`.
#[tauri::command]
pub async fn diagnostics_archive(
    input: LogExportInput,
    report: String,
) -> Result<tauri::ipc::Response, DiagnosticsArchiveError> {
    if report.len() > MAX_REPORT_BYTES {
        return Err(DiagnosticsArchiveError::new(
            "save_logs_diagnostics_too_large",
        ));
    }
    let archive = tokio::task::spawn_blocking(move || {
        let logs = crate::log_capture::export_snapshot()?;
        let mut bytes = Cursor::new(Vec::new());
        write_archive(&mut bytes, &input, &logs, Some(&report))?;
        Ok::<_, io::Error>(bytes.into_inner())
    })
    .await;
    match archive {
        Ok(Ok(bytes)) => Ok(tauri::ipc::Response::new(bytes)),
        _ => Err(DiagnosticsArchiveError::new("save_file_write_failed")),
    }
}

#[cfg(test)]
#[path = "log_archive_tests.rs"]
mod tests;
