//! The phone's "Lock" settings that are not the app password itself: whether an incoming call
//! must be unlocked to be answered on the lock screen, and turning the biometric unlock off.
//!
//! Every change needs the **app password** (a biometric unlock never counts), checked as an
//! unlock is, under the vault's own throttle: a wrong or backed-off entry changes nothing. Without
//! an app password there is nothing to authorize with, and these settings stay at their defaults
//! until one is set. The settings are device-local, one small file beside the vault; a missing or
//! broken file reads as the defaults (calls ask for the phone's unlock).

use std::path::{Path, PathBuf};

use hub_crypto::VaultPassword;
use serde::{Deserialize, Serialize};

use crate::{HubApp, app_password::AppPasswordError};

const SETTINGS_FILE: &str = "lock-settings.v1";
const SETTINGS_VERSION: u16 = 1;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct LockSettings {
    /// The layout this file uses. A newer value reads as the default, which keeps calls locked.
    #[serde(default = "settings_version")]
    pub(crate) version: u16,
    /// An incoming call on the lock screen asks for the phone's unlock before it is answered.
    pub(crate) calls_require_unlock: bool,
}

const fn settings_version() -> u16 {
    SETTINGS_VERSION
}

impl Default for LockSettings {
    fn default() -> Self {
        Self {
            version: SETTINGS_VERSION,
            calls_require_unlock: true,
        }
    }
}

fn settings_path(data_dir: &Path) -> PathBuf {
    data_dir.join(SETTINGS_FILE)
}

fn decode_settings(bytes: &[u8]) -> Option<LockSettings> {
    if bytes.len() > 64 {
        return None;
    }
    postcard::from_bytes(bytes).ok()
}

pub(crate) fn read_settings(data_dir: &Path) -> LockSettings {
    let Some(settings) = std::fs::read(settings_path(data_dir))
        .ok()
        .and_then(|bytes| decode_settings(&bytes))
    else {
        return LockSettings::default();
    };
    // A newer layout is good data this build does not read. The default keeps calls locked.
    if settings.version > SETTINGS_VERSION {
        return LockSettings::default();
    }
    if settings.version != SETTINGS_VERSION {
        return LockSettings::default();
    }
    settings
}

fn write_settings(data_dir: &Path, settings: LockSettings) -> std::io::Result<()> {
    let path = settings_path(data_dir);
    if let Ok(bytes) = std::fs::read(&path)
        && let Some(existing) = decode_settings(&bytes)
        && existing.version > SETTINGS_VERSION
    {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "lock settings were written by a newer app",
        ));
    }
    let bytes = postcard::to_allocvec(&settings).map_err(std::io::Error::other)?;
    let staged = path.with_extension("tmp");
    std::fs::write(&staged, bytes)?;
    std::fs::rename(&staged, &path)
}

impl HubApp {
    /// Whether an incoming call on the lock screen asks for the phone's unlock first.
    #[must_use]
    pub fn lock_calls_require_unlock(&self) -> bool {
        read_settings(self.store().data_dir()).calls_require_unlock
    }

    /// Checks the app password for a lock-settings change: only the app password counts (the
    /// duress password is a wrong one here), under the vault's throttle. Opens nothing.
    pub async fn authorize_lock_change(
        &self,
        password: VaultPassword,
        now_ms: u64,
    ) -> Result<(), AppPasswordError> {
        let identity = self.app_password_identity()?;
        if !self.app_password_status()?.password_set() {
            return Err(AppPasswordError::NotSet);
        }
        self.unlock_with_app_password(identity, password, now_ms)
            .await?
            .lock();
        Ok(())
    }

    /// Changes whether incoming calls ask for the phone's unlock, with the app password.
    pub async fn set_lock_calls_require_unlock(
        &self,
        enabled: bool,
        password: VaultPassword,
        now_ms: u64,
    ) -> Result<(), AppPasswordError> {
        let _operation = self.app_password.operations.lock().await;
        self.authorize_lock_change(password, now_ms).await?;
        let mut settings = read_settings(self.store().data_dir());
        settings.calls_require_unlock = enabled;
        write_settings(self.store().data_dir(), settings)
            .map_err(|_| AppPasswordError::KeystoreFailed)
    }

    /// Turns the biometric unlock off, with the app password.
    pub async fn disable_biometric_unlock_with_password(
        &self,
        password: VaultPassword,
        now_ms: u64,
    ) -> Result<(), AppPasswordError> {
        let _operation = self.app_password.operations.lock().await;
        self.authorize_lock_change(password, now_ms).await?;
        self.disable_biometric_unlock();
        Ok(())
    }
}
