//! Installer and Settings share one per-user Run value. No autostart plugin.
use serde::Serialize;

#[derive(Debug, Serialize)]
pub(crate) struct StartupSettingError {
    code: &'static str,
}

fn failed(error: impl std::fmt::Display) -> StartupSettingError {
    tracing::warn!(%error, "Windows startup setting could not be accessed");
    StartupSettingError {
        code: "startup_setting_unavailable",
    }
}

#[cfg(windows)]
mod registry {
    use std::os::windows::ffi::OsStrExt;
    use windows::{
        Win32::{
            Foundation::ERROR_FILE_NOT_FOUND,
            System::Registry::{
                HKEY_CURRENT_USER, REG_SZ, RRF_RT_REG_SZ, RegDeleteKeyValueW, RegGetValueW,
                RegSetKeyValueW,
            },
        },
        core::w,
    };

    const RUN: windows::core::PCWSTR = w!("Software\\Microsoft\\Windows\\CurrentVersion\\Run");
    const NAME: windows::core::PCWSTR = w!("Yappers");

    fn command() -> std::io::Result<Vec<u16>> {
        let path = std::env::current_exe()?;
        let mut text = vec![b'"' as u16];
        text.extend(path.as_os_str().encode_wide());
        text.extend([b'"' as u16, 0]);
        Ok(text)
    }

    pub(super) fn enabled() -> Result<bool, super::StartupSettingError> {
        let mut buffer = vec![0u16; 32_768];
        let mut bytes = (buffer.len() * 2) as u32;
        // Registry API writes at most `bytes` into this live, aligned UTF-16 buffer.
        let status = unsafe {
            RegGetValueW(
                HKEY_CURRENT_USER,
                RUN,
                NAME,
                RRF_RT_REG_SZ,
                None,
                Some(buffer.as_mut_ptr().cast()),
                Some(&mut bytes),
            )
        };
        if status == ERROR_FILE_NOT_FOUND {
            return Ok(false);
        }
        status.ok().map_err(super::failed)?;
        buffer.truncate((bytes as usize) / 2);
        Ok(buffer == command().map_err(super::failed)?)
    }

    pub(super) fn set(enabled: bool) -> Result<bool, super::StartupSettingError> {
        let status = if enabled {
            let text = command().map_err(super::failed)?;
            // RegSetKeyValue creates the Run subkey if needed; size includes the terminator.
            unsafe {
                RegSetKeyValueW(
                    HKEY_CURRENT_USER,
                    RUN,
                    NAME,
                    REG_SZ.0,
                    Some(text.as_ptr().cast()),
                    (text.len() * 2) as u32,
                )
            }
        } else {
            unsafe { RegDeleteKeyValueW(HKEY_CURRENT_USER, RUN, NAME) }
        };
        if !enabled && status == ERROR_FILE_NOT_FOUND {
            return Ok(false);
        }
        status.ok().map_err(super::failed)?;
        self::enabled()
    }
}

/// Runs before Tauri, single-instance locking, data migration or the splash. NSIS's
/// existing RunAsUser helper uses this to write the interactive user's key after UAC.
pub(crate) fn handle_installer_switch() -> bool {
    #[cfg(windows)]
    for argument in std::env::args_os().skip(1) {
        let enabled = if argument == "--configure-startup=on" {
            true
        } else if argument == "--configure-startup=off" {
            false
        } else {
            continue;
        };
        if let Err(error) = registry::set(enabled) {
            eprintln!("{}", error.code);
        }
        return true;
    }
    false
}

#[tauri::command]
pub(crate) fn get_start_with_windows() -> Result<Option<bool>, StartupSettingError> {
    #[cfg(windows)]
    {
        registry::enabled().map(Some)
    }
    #[cfg(not(windows))]
    {
        Ok(None)
    }
}

#[tauri::command]
pub(crate) fn set_start_with_windows(enabled: bool) -> Result<bool, StartupSettingError> {
    #[cfg(windows)]
    {
        registry::set(enabled)
    }
    #[cfg(not(windows))]
    {
        let _ = enabled;
        Err(failed("unsupported platform"))
    }
}
