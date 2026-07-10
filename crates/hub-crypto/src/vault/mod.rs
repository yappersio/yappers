//! Versioned encrypted records for root and daily device secrets.
//!
//! Persistence is owned by `hub-store`; this module owns record validation,
//! protection, unlock throttling state, and secret lifetimes.

mod operations;
mod password;
mod payload;
mod record;
mod types;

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

pub use record::{VaultProtectorKindV1, VaultRecordKindV1, VaultRecordV1};
pub use types::{
    DeviceVaultSession, PasswordKdfParamsV1, RootVaultSession, UnlockThrottleV1, VaultCapabilities,
    VaultError, VaultPassword, vault_capabilities,
};
