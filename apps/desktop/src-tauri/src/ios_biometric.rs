//! iOS Keychain's biometric access control is the gate; this is never a WebView callback.
use crate::{
    command_error::CommandError, lock_settings_commands::BiometricPromptCopy, state::DesktopState,
};
use std::{
    ffi::{CString, c_char},
    sync::OnceLock,
};
use zeroize::Zeroizing;

type Native = unsafe extern "C" fn(
    i32,
    *const c_char,
    *const c_char,
    *const c_char,
    *const u8,
    *mut u8,
) -> i32;
static NATIVE: OnceLock<Native> = OnceLock::new();
#[unsafe(no_mangle)]
pub extern "C" fn hub_ios_register_biometric(hook: Native) {
    let _ = NATIVE.set(hook);
}

fn invoke(
    operation: i32,
    alias: &str,
    copy: &BiometricPromptCopy,
    input: &[u8],
    output: &mut [u8],
) -> i32 {
    let Some(hook) = NATIVE.get() else {
        return 1;
    };
    let (Ok(alias), Ok(title), Ok(fallback)) = (
        CString::new(alias),
        CString::new(copy.title.as_str()),
        CString::new(copy.use_password.as_str()),
    ) else {
        return 1;
    };
    // All callers supply fixed sizes for the operation; Swift never retains pointers.
    unsafe {
        hook(
            operation,
            alias.as_ptr(),
            title.as_ptr(),
            fallback.as_ptr(),
            input.as_ptr(),
            output.as_mut_ptr(),
        )
    }
}
fn empty_copy() -> BiometricPromptCopy {
    BiometricPromptCopy {
        title: String::new(),
        use_password: String::new(),
    }
}
pub(crate) fn available() -> bool {
    invoke(0, "", &empty_copy(), &[], &mut []) == 0
}
pub(crate) fn alias(state: &DesktopState) -> Result<String, CommandError> {
    state
        .event_account_id()
        .map(|account| {
            format!(
                "hub.vault.biometric.v1.{}",
                crate::state::encode_id(account.as_bytes())
            )
        })
        .ok_or_else(|| CommandError::from_code("app_lock_no_account"))
}
pub(crate) fn delete(alias: String) {
    invoke(3, &alias, &empty_copy(), &[], &mut []);
}
pub(crate) fn forget(state: &DesktopState) {
    if let Ok(alias) = alias(state) {
        delete(alias);
    }
}
// CallKit reads Rust's setting when each action is requested, so no second copy is needed.
pub(crate) fn mirror_calls_require_unlock(_: bool) {}
fn refusal(status: i32) -> (u8, &'static str) {
    match status {
        2 => (0, "biometric_cancelled"),
        3 => (0, "biometric_invalidated"),
        4 => (1, "biometric_failed"),
        5 => (5, "biometric_lockout"),
        _ => (0, "biometric_unavailable"),
    }
}
pub(crate) async fn wrap(
    alias: String,
    aad: [u8; 32],
    dek: Zeroizing<[u8; 32]>,
    copy: BiometricPromptCopy,
) -> Result<hub_app::BiometricWrap, CommandError> {
    tauri::async_runtime::spawn_blocking(move || {
        let mut input = Zeroizing::new([0u8; 64]);
        input[..32].copy_from_slice(&aad);
        input[32..].copy_from_slice(dek.as_ref());
        let mut output = Zeroizing::new([0u8; 60]);
        let status = invoke(1, &alias, &copy, input.as_ref(), output.as_mut());
        if status != 0 {
            return Err(CommandError::from_code(refusal(status).1));
        }
        let mut nonce = [0; 12];
        nonce.copy_from_slice(&output[..12]);
        Ok(hub_app::BiometricWrap {
            nonce,
            ciphertext: output[12..].to_vec(),
        })
    })
    .await
    .map_err(|_| CommandError::from_code("biometric_unavailable"))?
}
pub(crate) enum Unwrapped {
    Key {
        key: Zeroizing<[u8; 32]>,
        failures: u8,
    },
    Refused {
        failures: u8,
        code: &'static str,
    },
}
pub(crate) async fn unwrap(
    alias: String,
    material: hub_app::BiometricMaterial,
    copy: BiometricPromptCopy,
) -> Unwrapped {
    tauri::async_runtime::spawn_blocking(move || {
        if material.wrap.ciphertext.len() != 48 {
            return Unwrapped::Refused {
                failures: 0,
                code: "biometric_invalidated",
            };
        }
        let mut input = Zeroizing::new([0u8; 92]);
        input[..32].copy_from_slice(&material.aad);
        input[32..44].copy_from_slice(&material.wrap.nonce);
        input[44..].copy_from_slice(&material.wrap.ciphertext);
        let mut key = Zeroizing::new([0u8; 32]);
        let status = invoke(2, &alias, &copy, input.as_ref(), key.as_mut());
        if status == 0 {
            Unwrapped::Key { key, failures: 0 }
        } else {
            let (failures, code) = refusal(status);
            Unwrapped::Refused { failures, code }
        }
    })
    .await
    .unwrap_or(Unwrapped::Refused {
        failures: 0,
        code: "biometric_unavailable",
    })
}
