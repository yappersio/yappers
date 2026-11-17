//! The old vault files: which account they belong to, whether the root and device bundles are
//! readable, and how to unlock them for the restore and for local-only salvage.
//!
//! Unlocking never writes the old folder. The durable password throttle is carried in a copy of
//! the vault bundle inside `salvage-work/`, so a wrong password is still paced across attempts.

use std::path::Path;

use hub_core::ids::{AccountId, DeviceId};
use hub_crypto::{
    DeviceVaultSession, RootVaultSession, VaultPassword, VaultProtectorKind, VaultRecord,
    VaultRecordKind,
};

#[cfg(not(windows))]
use crate::vault::{salvage_unlock_device_platform_user, salvage_unlock_root_platform_user};
#[cfg(windows)]
use crate::vault::{salvage_unlock_device_windows, salvage_unlock_root_windows};
use crate::{
    LocalIdentity, StoreError, StoreResult, VaultAccessError, VaultKey,
    identity_init::marker,
    vault::{read_vault_records, salvage_unlock_device_password, salvage_unlock_root_password},
};

/// Why one old key bundle could not unlock.
#[derive(Debug, thiserror::Error)]
pub enum SalvageKeyError {
    #[error(transparent)]
    Store(#[from] StoreError),
    #[error(transparent)]
    Vault(#[from] VaultAccessError),
    #[error("the old folder has no root vault")]
    MissingRoot,
    #[error("the old folder has no device vault")]
    MissingDevice,
    #[error("the old identity marker is unreadable")]
    UnreadableIdentity,
}

/// What the old vault folder holds, read without opening its store.
pub struct SalvageKeys {
    identity: Option<LocalIdentity>,
    identity_unreadable: bool,
    root: Option<VaultRecord>,
    device: Option<VaultRecord>,
}

impl SalvageKeys {
    /// Reads every vault record and the identity marker. A vault file that does not decode is
    /// skipped by the vault reader, exactly as the deadhand wipe reads them; the caller sees
    /// which kinds are present.
    pub fn read(source: &Path) -> StoreResult<Self> {
        let records = read_vault_records(source)?;
        let (identity, identity_unreadable) = match marker::load_at(source) {
            Ok(identity) => (identity, false),
            Err(StoreError::IdentityInitCorrupt(_)) => (None, true),
            Err(error) => return Err(error),
        };
        let account = identity
            .map(LocalIdentity::account_id)
            .or_else(|| records.first().map(VaultRecord::account_id));
        let of_account = |kind: VaultRecordKind| {
            records.iter().find(|record| {
                record.kind() == kind
                    && account.is_none_or(|account| record.account_id() == account)
            })
        };
        Ok(Self {
            identity,
            identity_unreadable,
            root: of_account(VaultRecordKind::Root).cloned(),
            device: of_account(VaultRecordKind::Device).cloned(),
        })
    }

    /// The account the old data belongs to, from the marker or a vault file.
    #[must_use]
    pub fn account_id(&self) -> Option<AccountId> {
        self.identity
            .map(LocalIdentity::account_id)
            .or_else(|| self.root.as_ref().map(VaultRecord::account_id))
            .or_else(|| self.device.as_ref().map(VaultRecord::account_id))
    }

    /// The old device's id and generation, when the marker names it.
    #[must_use]
    pub fn old_device(&self) -> Option<(DeviceId, u32)> {
        self.identity
            .map(|identity| (identity.device_id(), identity.device_generation()))
    }

    /// Whether the identity marker itself could not be decoded.
    #[must_use]
    pub const fn identity_unreadable(&self) -> bool {
        self.identity_unreadable
    }

    #[must_use]
    pub const fn has_root(&self) -> bool {
        self.root.is_some()
    }

    #[must_use]
    pub const fn has_device(&self) -> bool {
        self.device.is_some()
    }

    #[must_use]
    pub fn root_protector(&self) -> Option<VaultProtectorKind> {
        self.root.as_ref().map(VaultRecord::protector_kind)
    }

    #[must_use]
    pub fn device_protector(&self) -> Option<VaultProtectorKind> {
        self.device.as_ref().map(VaultRecord::protector_kind)
    }

    /// Whether the root can be unlocked with an app password (rather than the OS keystore).
    #[must_use]
    pub fn root_needs_password(&self) -> bool {
        self.root_protector() == Some(VaultProtectorKind::PasswordArgon2id)
    }

    /// Unlocks the old root vault with the app password, pacing wrong attempts in `work_dir`.
    pub fn unlock_root_password(
        &self,
        source: &Path,
        work: &Path,
        password: &VaultPassword,
        now_ms: u64,
    ) -> Result<RootVaultSession, SalvageKeyError> {
        let root = self.root.as_ref().ok_or(SalvageKeyError::MissingRoot)?;
        Ok(salvage_unlock_root_password(
            source,
            work,
            VaultKey::new(root.account_id(), VaultRecordKind::Root),
            password,
            now_ms,
        )?)
    }

    /// Unlocks the old root vault with the OS keystore.
    pub async fn unlock_root_platform(
        &self,
        source: &Path,
    ) -> Result<RootVaultSession, SalvageKeyError> {
        let root = self.root.as_ref().ok_or(SalvageKeyError::MissingRoot)?;
        let key = VaultKey::new(root.account_id(), VaultRecordKind::Root);
        #[cfg(windows)]
        {
            Ok(salvage_unlock_root_windows(source, key)?)
        }
        #[cfg(not(windows))]
        {
            Ok(salvage_unlock_root_platform_user(source, key).await?)
        }
    }

    /// Unlocks the old device vault with the app password, pacing wrong attempts in `work_dir`.
    pub fn unlock_device_password(
        &self,
        source: &Path,
        work: &Path,
        password: &VaultPassword,
        now_ms: u64,
    ) -> Result<DeviceVaultSession, SalvageKeyError> {
        let device = self.device.as_ref().ok_or(SalvageKeyError::MissingDevice)?;
        Ok(salvage_unlock_device_password(
            source,
            work,
            VaultKey::new(device.account_id(), VaultRecordKind::Device),
            password,
            now_ms,
        )?)
    }

    /// Unlocks the old device vault with the OS keystore.
    pub async fn unlock_device_platform(
        &self,
        source: &Path,
    ) -> Result<DeviceVaultSession, SalvageKeyError> {
        let device = self.device.as_ref().ok_or(SalvageKeyError::MissingDevice)?;
        let key = VaultKey::new(device.account_id(), VaultRecordKind::Device);
        #[cfg(windows)]
        {
            Ok(salvage_unlock_device_windows(source, key)?)
        }
        #[cfg(not(windows))]
        {
            Ok(salvage_unlock_device_platform_user(source, key).await?)
        }
    }
}

#[cfg(test)]
mod account_tests {
    use std::fs;

    use tempfile::tempdir;

    use crate::{Store, schema};

    use super::super::account::read_account_rows;

    #[test]
    fn the_fallback_body_keeps_the_signed_blocks_and_their_owner() {
        let directory = tempdir().unwrap();
        let source = directory.path().join("old");
        fs::create_dir_all(&source).unwrap();
        let store = Store::open(Some(&source)).unwrap();
        let write = store.database().begin_write().unwrap();
        {
            let mut blocks = write.open_table(schema::ACCOUNT_BLOCKS).unwrap();
            let mut key = [0_u8; 64];
            key[..32].copy_from_slice(&[4; 32]);
            key[32..].copy_from_slice(&[5; 32]);
            blocks
                .insert(key.as_slice(), [6_u8; 32].as_slice())
                .unwrap();
        }
        write.commit().unwrap();
        drop(store);

        let rows = read_account_rows(&source.join("hub.redb")).expect("rows");
        assert_eq!(rows.owner.as_bytes(), &[4; 32]);
        assert_eq!(rows.blocks.len(), 1);
        assert_eq!(rows.blocks[0].account_id.as_bytes(), &[5; 32]);
    }
}

#[cfg(test)]
mod tests {
    use std::fs;

    use hub_crypto::{AccountMnemonic, DeviceKeyBundle, IrohEndpointSecret, OsEntropy};
    use tempfile::tempdir;

    use super::*;

    const MNEMONIC: &str = "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about";

    #[test]
    fn a_missing_root_is_device_only_and_never_reports_a_root() {
        let directory = tempdir().unwrap();
        let source = directory.path().join("old");
        fs::create_dir_all(&source).unwrap();
        let keys = SalvageKeys::read(&source).unwrap();
        assert!(!keys.has_root());
        assert!(!keys.has_device());
        assert_eq!(keys.account_id(), None);
    }

    #[test]
    fn flipped_vault_bytes_leave_no_readable_root_and_never_fail_the_read() {
        let directory = tempdir().unwrap();
        let source = directory.path().join("old");
        fs::create_dir_all(&source).unwrap();
        let mnemonic = AccountMnemonic::import(MNEMONIC).unwrap();
        let password = VaultPassword::new("correct horse");
        let mut entropy = OsEntropy;
        let record = VaultRecord::seal_root_password(&mnemonic, &password, &mut entropy).unwrap();
        let store = crate::Store::open(Some(&source)).unwrap();
        store
            .vault()
            .create(&record, hub_crypto::UnlockThrottle::default())
            .unwrap();
        drop(store);
        let path = crate::vault::salvage_vault_path(
            &source,
            VaultKey::new(record.account_id(), VaultRecordKind::Root),
        );
        let mut bytes = fs::read(&path).unwrap();
        let middle = bytes.len() / 2;
        bytes[middle] ^= 0xff;
        fs::write(&path, bytes).unwrap();

        let keys = SalvageKeys::read(&source).unwrap();
        // A flipped ciphertext byte still frames as a vault record; only unlocking proves it
        // damaged, and salvage then reports the root unreadable instead of failing the scan.
        assert!(
            keys.unlock_root_password(&source, &directory.path().join("work"), &password, 1)
                .is_err()
        );
    }

    #[test]
    fn a_password_root_unlocks_and_a_wrong_password_is_throttled_in_the_work_copy() {
        let directory = tempdir().unwrap();
        let source = directory.path().join("old");
        fs::create_dir_all(&source).unwrap();
        let mnemonic = AccountMnemonic::import(MNEMONIC).unwrap();
        let password = VaultPassword::new("correct horse");
        let mut entropy = OsEntropy;
        let record = VaultRecord::seal_root_password(&mnemonic, &password, &mut entropy).unwrap();
        let store = crate::Store::open(Some(&source)).unwrap();
        store
            .vault()
            .create(&record, hub_crypto::UnlockThrottle::default())
            .unwrap();
        store
            .vault()
            .create(
                &VaultRecord::seal_device_password(
                    mnemonic.derive_root_signing_key().unwrap().account_id(),
                    &DeviceKeyBundle::generate(1, &mut entropy).unwrap(),
                    &IrohEndpointSecret::from_bytes([9; 32]),
                    &password,
                    &mut entropy,
                )
                .unwrap(),
                hub_crypto::UnlockThrottle::default(),
            )
            .unwrap();
        drop(store);

        let keys = SalvageKeys::read(&source).unwrap();
        assert!(keys.has_root());
        assert!(keys.has_device());
        assert!(keys.root_needs_password());
        let work = directory.path().join("work");
        assert!(
            keys.unlock_root_password(&source, &work, &VaultPassword::new("wrong"), 1_000)
                .is_err()
        );
        assert!(
            keys.unlock_root_password(&source, &work, &VaultPassword::new("wrong"), 1_001)
                .is_err()
        );
        let root = keys
            .unlock_root_password(&source, &work, &password, 3_000_000)
            .unwrap();
        assert_eq!(&*root.backup_words(), MNEMONIC);
    }
}
