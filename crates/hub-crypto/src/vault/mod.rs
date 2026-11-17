//! Versioned encrypted records for root and daily device secrets.
//!
//! Persistence is owned by `hub-store`; this module owns record validation,
//! protection, unlock throttling state, and secret lifetimes.

mod android_keystore;
#[cfg(any(test, target_os = "macos", target_os = "ios"))]
mod macos_keychain;
#[cfg(any(target_os = "macos", target_os = "ios"))]
pub use macos_keychain::purge_system_dek_cache;
/// Other platforms keep no system DEK cache.
#[cfg(not(any(target_os = "macos", target_os = "ios")))]
pub async fn purge_system_dek_cache() {}
mod mailbox;
mod operations;
mod password;
mod payload;
mod record;
mod recovery;
mod types;
mod verifier;

#[cfg(target_os = "linux")]
mod linux_secret_service;

#[cfg(test)]
mod android_tests;
#[cfg(test)]
mod tests;

#[cfg(test)]
mod password_tests;

#[cfg(windows)]
mod dpapi;

#[cfg(not(windows))]
mod dpapi {
    use zeroize::Zeroizing;

    use super::VaultError;

    pub(super) fn protect(_: &[u8], _: &[u8]) -> Result<Vec<u8>, VaultError> {
        Err(VaultError::ProtectorUnavailable)
    }

    pub(super) fn unprotect(_: &[u8], _: &[u8]) -> Result<Zeroizing<Vec<u8>>, VaultError> {
        Err(VaultError::ProtectorUnavailable)
    }
}

pub use android_keystore::{
    AndroidDekStore, AndroidWrappedDek, android_keystore_alias, install_android_dek_store,
};
pub use operations::{PendingPlatformVaultRecord, PreparedPlatformVaultRecord};
#[cfg(feature = "internal-test-hooks")]
pub use operations::{platform_discard_calls_for_test, reset_platform_discard_calls_for_test};
#[cfg(feature = "internal-test-hooks")]
pub use payload::{reset_vault_open_counts_for_test, vault_open_counts_for_test};
pub use record::{VaultProtectorKind, VaultRecord, VaultRecordKind};
pub use recovery::DeviceRecoveryMaterial;
pub use types::{
    DeviceVaultSession, OpenedDeviceVaultBinding, PasswordKdfParams, RootVaultSession,
    UnlockThrottle, VaultCapabilities, VaultError, VaultPassword, vault_capabilities,
};
pub use verifier::{MAX_PASSWORD_VERIFIER_BYTES, PasswordVerifier};
mod user_presence;
pub use user_presence::{UserPresence, user_presence};
