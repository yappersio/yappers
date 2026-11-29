//! Settings > Privacy > Lock on the phone: the biometric unlock and whether an incoming call asks
//! for the phone's unlock (`hub_app::biometric_unlock`, `hub_app::lock_settings`). Every change
//! takes the app password. On Android the biometric check and the platform key are native
//! (`AndroidBiometricEngine.kt`, reached through `android_background.rs`); the data key moves only
//! between Rust and that native side, never through the webview. Elsewhere there is no biometric
//! unlock and these answer `biometric_unavailable`.

use serde::{Deserialize, Serialize};
use tauri::AppHandle;

use crate::account_host::Active;
use crate::command_error::CommandError;
use crate::state::AppLockStatusResponse;

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LockSettingsStatus {
    /// The phone has strong biometrics enrolled.
    biometric_available: bool,
    /// The biometric unlock is turned on (and its wrap matches this vault).
    biometric_enabled: bool,
    /// The lock screen may offer it now.
    biometric_offered: bool,
    /// An incoming call on the lock screen asks for the phone's unlock first.
    calls_require_unlock: bool,
}

/// The words the native biometric prompt shows, in the reader's language.
#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BiometricPromptCopy {
    pub(crate) title: String,
    pub(crate) use_password: String,
}

fn unavailable() -> CommandError {
    CommandError::from_code("biometric_unavailable")
}

/// Deletes this account's biometric platform key (Android Keystore, iOS Keychain). Setting,
/// changing or removing the app password re-seals the vault and turns the biometric unlock off
/// (`hub_app::app_password`): the wrap the key opened is gone, so the key goes too. Nothing here
/// on a platform without a biometric unlock.
pub(crate) fn forget_platform_key(state: &crate::state::DesktopState) {
    if let Ok(alias) = native::alias(state) {
        native::delete(alias);
    }
}

#[tauri::command]
pub async fn lock_settings_status(state: Active) -> Result<LockSettingsStatus, CommandError> {
    let offer = state.biometric_offer().map_err(CommandError::from)?;
    Ok(LockSettingsStatus {
        biometric_available: native::available(),
        biometric_enabled: offer != hub_app::BiometricOffer::Off,
        biometric_offered: offer == hub_app::BiometricOffer::Offered,
        calls_require_unlock: state.lock_calls_require_unlock(),
    })
}

#[tauri::command]
pub async fn set_lock_calls_require_unlock(
    enabled: bool,
    password: String,
    state: Active,
) -> Result<(), CommandError> {
    state
        .set_lock_calls_require_unlock(enabled, password)
        .await
        .map_err(CommandError::from)?;
    native::mirror_calls_require_unlock(enabled);
    Ok(())
}

/// Turns the biometric unlock on: the app password, then one biometric check to wrap the key.
#[tauri::command]
pub async fn biometric_unlock_enable(
    password: String,
    copy: BiometricPromptCopy,
    state: Active,
) -> Result<(), CommandError> {
    if !native::available() {
        return Err(unavailable());
    }
    let (dek, aad) = state
        .begin_biometric_unlock(password)
        .await
        .map_err(CommandError::from)?;
    let alias = native::alias(&state)?;
    let wrap = native::wrap(alias.clone(), aad, dek, copy).await?;
    if let Err(error) = state.finish_biometric_unlock(wrap) {
        native::delete(alias);
        return Err(CommandError::from(error));
    }
    Ok(())
}

#[tauri::command]
pub async fn biometric_unlock_disable(password: String, state: Active) -> Result<(), CommandError> {
    state
        .disable_biometric_unlock(password)
        .await
        .map_err(CommandError::from)?;
    if let Ok(alias) = native::alias(&state) {
        native::delete(alias);
    }
    Ok(())
}

/// Unlocks the app with a fingerprint or face, while the unlock is offered.
#[tauri::command]
pub async fn app_unlock_biometric(
    copy: BiometricPromptCopy,
    app: AppHandle,
    state: Active,
) -> Result<AppLockStatusResponse, CommandError> {
    let Some(material) = state.biometric_material().map_err(CommandError::from)? else {
        return Err(CommandError::from_code("app_password_current_required"));
    };
    let alias = native::alias(&state)?;
    let dek = match native::unwrap(alias.clone(), material, copy).await {
        native::Unwrapped::Key { key, failures } => {
            state.record_biometric_failures(failures);
            key
        }
        native::Unwrapped::Refused { failures, code } => {
            state.record_biometric_failures(failures);
            if code == "biometric_invalidated" {
                state.forget_biometric_unlock();
                native::delete(alias);
            }
            return Err(CommandError::from_code(code));
        }
    };
    match state
        .app_unlock_biometric(dek)
        .await
        .map_err(CommandError::from)?
    {
        crate::state::AppUnlock::Unlocked {
            status,
            keys_opened,
        } => {
            crate::app_lock_commands::emit_status(&app, &state, status);
            crate::deadhand_commands::emit_deadhand_status(&app);
            if keys_opened {
                crate::spawn_network_start(app, state.runtime());
            }
            Ok(status)
        }
        crate::state::AppUnlock::Duress => Err(CommandError::from_code("app_unlock_failed")),
    }
}

#[cfg(target_os = "android")]
mod native {
    pub(super) use crate::android_background::{
        Unwrapped, biometric_available as available, biometric_delete as delete,
        biometric_unwrap as unwrap, biometric_wrap as wrap, mirror_calls_require_unlock,
    };

    /// The platform key's name: one per account on this device.
    pub(super) fn alias(
        state: &crate::state::DesktopState,
    ) -> Result<String, crate::command_error::CommandError> {
        state
            .event_account_id()
            .map(|account| {
                format!(
                    "hub.vault.biometric.v1.{}",
                    crate::state::encode_id(account.as_bytes())
                )
            })
            .ok_or_else(|| crate::command_error::CommandError::from_code("app_lock_no_account"))
    }
}

#[cfg(target_os = "ios")]
use crate::ios_biometric as native;

#[cfg(not(any(target_os = "android", target_os = "ios")))]
mod native {
    use zeroize::Zeroizing;

    use super::{BiometricPromptCopy, unavailable};
    use crate::command_error::CommandError;

    // The same shape as Android's; no biometric key is ever released here.
    #[allow(dead_code)]
    pub(super) enum Unwrapped {
        Key {
            key: Zeroizing<[u8; 32]>,
            failures: u8,
        },
        Refused {
            failures: u8,
            code: &'static str,
        },
    }

    pub(super) fn available() -> bool {
        false
    }
    pub(super) fn mirror_calls_require_unlock(_: bool) {}
    pub(super) fn alias(_: &crate::state::DesktopState) -> Result<String, CommandError> {
        Err(unavailable())
    }
    pub(super) fn delete(_: String) {}
    pub(super) async fn wrap(
        _: String,
        _: [u8; 32],
        _: Zeroizing<[u8; 32]>,
        _: BiometricPromptCopy,
    ) -> Result<hub_app::BiometricWrap, CommandError> {
        Err(unavailable())
    }
    pub(super) async fn unwrap(
        _: String,
        _: hub_app::BiometricMaterial,
        _: BiometricPromptCopy,
    ) -> Unwrapped {
        Unwrapped::Refused {
            failures: 0,
            code: "biometric_unavailable",
        }
    }
}
