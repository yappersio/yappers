//! Injected native Android Keystore boundary. Only a 32-byte DEK crosses it.
use std::sync::{Arc, OnceLock};

use zeroize::Zeroizing;

use super::VaultError;

/// AES-256-GCM output, including the 16-byte authentication tag.
#[derive(Clone)]
pub struct AndroidWrappedDek {
    pub nonce: [u8; 12],
    pub ciphertext: [u8; 48],
}

/// Native implementations must create a fresh, non-exportable key per locator,
/// reject existing aliases on wrap, authenticate AAD on unwrap, and never
/// recreate a missing or invalidated key on unwrap. Delete is idempotent.
/// Failed wrap must delete only a newly-created alias; a rejected collision
/// must leave the existing key intact.
/// Errors must contain no key material or native exception details.
pub trait AndroidDekStore: Send + Sync {
    /// True for native JNI implementations; simple test stores can remain inline.
    fn requires_blocking(&self) -> bool {
        false
    }
    fn wrap(
        &self,
        locator: [u8; 32],
        dek: &[u8; 32],
        aad: &[u8],
    ) -> Result<AndroidWrappedDek, VaultError>;
    fn unwrap(
        &self,
        locator: [u8; 32],
        wrapped: &AndroidWrappedDek,
        aad: &[u8],
    ) -> Result<Zeroizing<[u8; 32]>, VaultError>;
    fn delete(&self, locator: [u8; 32]) -> Result<(), VaultError>;
    /// Whether the alias exists. A failed native query is an error, never `false`:
    /// cleanup treats only a definitely absent alias as already discarded.
    fn contains(&self, locator: [u8; 32]) -> Result<bool, VaultError>;
}

static STORE: OnceLock<Arc<dyn AndroidDekStore>> = OnceLock::new();

#[must_use]
pub fn android_keystore_alias(locator: [u8; 32]) -> String {
    format!(
        "hub.vault.android.v1.{}",
        data_encoding::HEXLOWER.encode(&locator)
    )
}

/// Install once during application setup, before opening any vault.
pub fn install_android_dek_store(store: Arc<dyn AndroidDekStore>) -> Result<(), VaultError> {
    STORE.set(store).map_err(|_| VaultError::ProtectionFailed)
}

#[cfg(any(test, target_os = "android"))]
pub(super) fn system_store() -> Result<Arc<dyn AndroidDekStore>, VaultError> {
    STORE.get().cloned().ok_or(VaultError::ProtectorUnavailable)
}

/// Deletes an unpublished prepare's new alias. A journaled record may outlive it;
/// discarding that record later finds the alias absent and counts it as clean.
pub(super) struct PreparedAlias {
    pub store: Arc<dyn AndroidDekStore>,
    pub locator: [u8; 32],
    pub published: bool,
}

impl Drop for PreparedAlias {
    fn drop(&mut self) {
        if !self.published {
            #[cfg(any(test, target_os = "android"))]
            if self.store.requires_blocking()
                && let Ok(runtime) = tokio::runtime::Handle::try_current()
            {
                let store = self.store.clone();
                let locator = self.locator;
                runtime.spawn_blocking(move || {
                    let _ = store.delete(locator);
                });
                return;
            }
            let _ = self.store.delete(self.locator);
        }
    }
}

#[cfg(any(test, target_os = "android"))]
pub(super) async fn blocking<T: Send + 'static>(
    store: Arc<dyn AndroidDekStore>,
    operation: impl FnOnce(Arc<dyn AndroidDekStore>) -> Result<T, VaultError> + Send + 'static,
) -> Result<T, VaultError> {
    if store.requires_blocking() {
        tokio::task::spawn_blocking(move || operation(store))
            .await
            .map_err(|_| VaultError::ProtectorUnavailable)?
    } else {
        operation(store)
    }
}

pub(super) fn wrap_aad(
    version: u16,
    kind: super::VaultRecordKind,
    account: hub_core::ids::AccountId,
    locator: [u8; 32],
) -> Vec<u8> {
    let mut aad = b"hub.android-keystore-dek.v1".to_vec();
    aad.extend_from_slice(&version.to_le_bytes());
    aad.push(match kind {
        super::VaultRecordKind::Root => 0,
        super::VaultRecordKind::Device => 1,
        super::VaultRecordKind::DataKey => 2,
    });
    aad.extend_from_slice(account.as_bytes());
    aad.extend_from_slice(&locator);
    aad
}
