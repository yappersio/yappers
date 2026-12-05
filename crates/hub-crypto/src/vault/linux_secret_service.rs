use std::collections::HashMap;

use data_encoding::HEXLOWER;
use secret_service::{EncryptionType, SecretService};
use zeroize::Zeroizing;

use super::VaultError;
use super::dek_cache::{CachedDekStore, KeychainItems, KeystoreFailure, retry_transient};

const APPLICATION_ATTRIBUTE: &str = "application";
const APPLICATION_VALUE: &str = "io.yappers.app";
const SCHEMA_ATTRIBUTE: &str = "hub-vault-schema";
const SCHEMA_VALUE: &str = "1";
const LOCATOR_ATTRIBUTE: &str = "hub-vault-credential";
const ITEM_LABEL: &str = "Yappers vault key";

#[allow(async_fn_in_trait)]
pub(super) trait LinuxDekStore {
    async fn store(&self, locator: [u8; 16], dek: &[u8; 32]) -> Result<(), VaultError>;
    async fn load(&self, locator: [u8; 16]) -> Result<Zeroizing<[u8; 32]>, VaultError>;
    async fn load_optional(
        &self,
        locator: [u8; 16],
    ) -> Result<Option<Zeroizing<[u8; 32]>>, VaultError>;
    async fn delete(&self, locator: [u8; 16]) -> Result<(), VaultError>;
}

impl<K: KeychainItems> LinuxDekStore for CachedDekStore<K> {
    async fn store(&self, locator: [u8; 16], dek: &[u8; 32]) -> Result<(), VaultError> {
        self.store_cached(locator, dek).await
    }

    async fn load(&self, locator: [u8; 16]) -> Result<Zeroizing<[u8; 32]>, VaultError> {
        self.load_cached(locator)
            .await?
            .ok_or(VaultError::UnlockFailed)
    }

    async fn load_optional(
        &self,
        locator: [u8; 16],
    ) -> Result<Option<Zeroizing<[u8; 32]>>, VaultError> {
        self.load_cached(locator).await
    }

    async fn delete(&self, locator: [u8; 16]) -> Result<(), VaultError> {
        self.delete_cached(locator).await
    }
}

/// The process's Secret Service DEKs: each item is read once, then served from memory, so a
/// busy keyring daemon no longer fails every later read (swarm 2026-12-05: 7 of 89 rounds).
pub(super) static SYSTEM_LINUX_DEK_STORE: CachedDekStore<SecretServiceItems> =
    CachedDekStore::new(SecretServiceItems);

pub(super) struct SecretServiceItems;

/// A Secret Service session; a daemon that does not answer is tried again briefly.
async fn connect() -> Result<SecretService<'static>, VaultError> {
    retry_transient(|| async {
        SecretService::connect(EncryptionType::Dh)
            .await
            .map_err(|_| KeystoreFailure::Transient(VaultError::ProtectorUnavailable))
    })
    .await
}

impl KeychainItems for SecretServiceItems {
    async fn add(&self, locator: [u8; 16], dek: Zeroizing<[u8; 32]>) -> Result<(), VaultError> {
        let service = connect().await?;
        let locator = encode_locator(locator);
        let attributes = attributes(&locator);
        let existing = service
            .search_items(attributes.clone())
            .await
            .map_err(|_| VaultError::ProtectionFailed)?;
        if !existing.unlocked.is_empty() || !existing.locked.is_empty() {
            return Err(VaultError::ProtectionFailed);
        }
        let collection = service
            .get_default_collection()
            .await
            .map_err(|_| VaultError::ProtectorUnavailable)?;
        if collection
            .is_locked()
            .await
            .map_err(|_| VaultError::ProtectorUnavailable)?
        {
            collection
                .unlock()
                .await
                .map_err(|_| VaultError::ProtectorUnavailable)?;
        }
        collection
            .ensure_unlocked()
            .await
            .map_err(|_| VaultError::ProtectorUnavailable)?;
        let encoded = Zeroizing::new(HEXLOWER.encode(dek.as_slice()));
        collection
            .create_item(
                ITEM_LABEL,
                attributes,
                encoded.as_bytes(),
                false,
                "text/plain",
            )
            .await
            .map_err(|_| VaultError::ProtectionFailed)?;
        Ok(())
    }

    /// A read changes nothing, so the whole read is tried again while the service does not
    /// answer; a missing, duplicated or refused (prompt dismissed) item is final.
    async fn read(&self, locator: [u8; 16]) -> Result<Option<Zeroizing<Vec<u8>>>, VaultError> {
        let locator = encode_locator(locator);
        retry_transient(|| async {
            let service = SecretService::connect(EncryptionType::Dh)
                .await
                .map_err(|_| KeystoreFailure::Transient(VaultError::ProtectorUnavailable))?;
            let search = service
                .search_items(attributes(&locator))
                .await
                .map_err(|_| KeystoreFailure::Transient(VaultError::ProtectorUnavailable))?;
            if search.unlocked.is_empty() && search.locked.is_empty() {
                return Ok(None);
            }
            if search.unlocked.len() + search.locked.len() != 1 {
                return Err(KeystoreFailure::Final(VaultError::UnlockFailed));
            }
            if !search.locked.is_empty() {
                let locked = search.locked.iter().collect::<Vec<_>>();
                service
                    .unlock_all(&locked)
                    .await
                    .map_err(|_| KeystoreFailure::Final(VaultError::UnlockFailed))?;
            }
            let mut items = search.unlocked;
            items.extend(search.locked);
            let secret = Zeroizing::new(
                items
                    .remove(0)
                    .get_secret()
                    .await
                    .map_err(|_| KeystoreFailure::Transient(VaultError::UnlockFailed))?,
            );
            let dek = decode_dek(&secret).map_err(KeystoreFailure::Final)?;
            Ok(Some(Zeroizing::new(dek.to_vec())))
        })
        .await
    }

    async fn delete(&self, locator: [u8; 16]) -> Result<(), VaultError> {
        let service = connect().await?;
        let locator = encode_locator(locator);
        let search = service
            .search_items(attributes(&locator))
            .await
            .map_err(|_| VaultError::ProtectionFailed)?;
        if search.unlocked.is_empty() && search.locked.is_empty() {
            return Ok(());
        }
        if search.unlocked.len() + search.locked.len() != 1 {
            return Err(VaultError::ProtectionFailed);
        }
        if !search.locked.is_empty() {
            let locked = search.locked.iter().collect::<Vec<_>>();
            service
                .unlock_all(&locked)
                .await
                .map_err(|_| VaultError::ProtectionFailed)?;
        }
        let mut items = search.unlocked;
        items.extend(search.locked);
        items
            .remove(0)
            .delete()
            .await
            .map_err(|_| VaultError::ProtectionFailed)
    }
}

fn encode_locator(locator: [u8; 16]) -> String {
    HEXLOWER.encode(&locator)
}

fn attributes(locator: &str) -> HashMap<&str, &str> {
    HashMap::from([
        (APPLICATION_ATTRIBUTE, APPLICATION_VALUE),
        (SCHEMA_ATTRIBUTE, SCHEMA_VALUE),
        (LOCATOR_ATTRIBUTE, locator),
    ])
}

fn decode_dek(secret: &[u8]) -> Result<Zeroizing<[u8; 32]>, VaultError> {
    if secret.len() != 64
        || !secret
            .iter()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(byte))
    {
        return Err(VaultError::UnlockFailed);
    }
    let decoded = Zeroizing::new(
        HEXLOWER
            .decode(secret)
            .map_err(|_| VaultError::UnlockFailed)?,
    );
    let bytes: [u8; 32] = decoded
        .as_slice()
        .try_into()
        .map_err(|_| VaultError::UnlockFailed)?;
    Ok(Zeroizing::new(bytes))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn locator_is_exact_lowercase_hex() {
        assert_eq!(
            encode_locator([0xab; 16]),
            "abababababababababababababababab"
        );
    }

    #[test]
    fn dek_decode_rejects_noncanonical_values() {
        let valid = "ab".repeat(32);
        assert_eq!(*decode_dek(valid.as_bytes()).unwrap(), [0xab; 32]);
        for invalid in [
            "ab".repeat(31),
            "AB".repeat(32),
            format!("{} ", "ab".repeat(32)),
            "gg".repeat(32),
        ] {
            assert_eq!(
                decode_dek(invalid.as_bytes()),
                Err(VaultError::UnlockFailed)
            );
        }
    }
}
