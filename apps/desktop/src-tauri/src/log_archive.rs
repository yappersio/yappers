//! A bounded, redacted snapshot. Only fixed log names and typed app facts enter the ZIP.

use std::io::{self, Seek, Write};

use serde::Deserialize;
use zip::{CompressionMethod, ZipWriter, write::SimpleFileOptions};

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

pub(crate) fn write_archive<W: Write + Seek>(
    writer: W,
    input: &LogExportInput,
    logs: &[(String, String)],
) -> io::Result<()> {
    let mut zip = ZipWriter::new(writer);
    let options = SimpleFileOptions::default()
        .compression_method(CompressionMethod::Stored)
        .unix_permissions(0o600);
    zip.start_file("about.txt", options)?;
    zip.write_all(input.about().as_bytes())?;
    for (name, text) in logs {
        zip.start_file(name, options)?;
        // Redact again at export, including files left by older app versions.
        zip.write_all(crate::log_redaction::redact_secrets(text).as_bytes())?;
    }
    zip.finish()?.flush()
}

#[cfg(test)]
#[path = "log_archive_tests.rs"]
mod tests;
