//! A bounded, redacted snapshot. Only fixed log names and typed app facts enter the ZIP.

use std::{
    collections::HashMap,
    io::{self, Cursor, Seek, Write},
};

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

#[derive(Deserialize, Clone, Copy)]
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
        let (app_version, build_hash, os, look_label, locale_label) = match self.locale {
            LogLocale::En => ("App version", "Build hash", "OS", "Look", "Locale"),
            LogLocale::Tr => (
                "Uygulama sürümü",
                "Derleme karması",
                "İşletim sistemi",
                "Görünüm",
                "Dil",
            ),
        };
        format!(
            "{app_version}: {}\n{build_hash}: {}\n{os}: {}\n{look_label}: {look}\n{locale_label}: {}\n",
            env!("CARGO_PKG_VERSION"),
            env!("HUB_DESKTOP_BUILD_SOURCE_SHA"),
            std::env::consts::OS,
            self.locale.tag(),
        )
    }
}

impl LogLocale {
    const fn tag(self) -> &'static str {
        match self {
            Self::En => "en",
            Self::Tr => "tr",
        }
    }
}

/// Replaces each 8-hex contact id in one export with a stable pseudonym
/// (PRIV-4): the same id reads the same across the report and every log file
/// of that ZIP, and a different export uses different names, so two zips
/// cannot be joined by an id. Conversion is after redaction, where a longer
/// id has already become its 8-hex prefix.
#[derive(Default)]
struct ContactPseudonyms {
    names: HashMap<String, String>,
}

impl ContactPseudonyms {
    fn apply(&mut self, text: &str) -> String {
        let bytes = text.as_bytes();
        let mut out = String::with_capacity(text.len());
        let mut copied = 0;
        let mut at = 0;
        while at < bytes.len() {
            let starts = at == 0 || !is_hex_id_byte(bytes[at - 1]);
            if starts && bytes[at].is_ascii_hexdigit() {
                let len = run_len(bytes, at, |byte| byte.is_ascii_hexdigit());
                let ends = bytes
                    .get(at + len)
                    .is_none_or(|byte| !is_hex_id_byte(*byte));
                if len == 8 && ends {
                    let id = text.get(at..at + len).unwrap_or("");
                    let next = self.names.len() + 1;
                    let name = self
                        .names
                        .entry(id.to_owned())
                        .or_insert_with(|| format!("[id:{next}]"));
                    out.push_str(text.get(copied..at).unwrap_or(""));
                    out.push_str(name);
                    copied = at + len;
                    at = copied;
                    continue;
                }
                at += len.max(1);
                continue;
            }
            at += 1;
        }
        out.push_str(text.get(copied..).unwrap_or(""));
        out
    }
}

fn is_hex_id_byte(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-')
}

fn run_len(bytes: &[u8], from: usize, keep: fn(u8) -> bool) -> usize {
    bytes.get(from..).map_or(0, |rest| {
        rest.iter().take_while(|&&byte| keep(byte)).count()
    })
}

/// Writes the archive: `about.txt`, the diagnostics `report` when there is one, then the logs,
/// every text redacted and its contact ids pseudonymized for this export.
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
    let mut pseudonyms = ContactPseudonyms::default();
    if let Some(report) = report {
        zip.start_file("diagnostics.txt", options)?;
        let text = pseudonyms.apply(&crate::log_redaction::redact_secrets(report));
        zip.write_all(text.as_bytes())?;
    }
    for (name, text) in logs {
        zip.start_file(name, options)?;
        // Redact again at export, including files left by older app versions.
        let text = pseudonyms.apply(&crate::log_redaction::redact_secrets(text));
        zip.write_all(text.as_bytes())?;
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
