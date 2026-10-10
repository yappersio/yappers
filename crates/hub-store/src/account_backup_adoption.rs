//! P-ACCOUNT-BACKUP: the crash-safe journal of one pending backup-file adoption per account.
//!
//! The journal keeps the exact root-signed encrypted file, never plaintext, so an adoption a
//! crash or restart interrupted resumes from the same bytes once the root is unlocked again.
//! Every adoption step is an idempotent merge of original signed records, so resuming repeats
//! finished steps harmlessly. A row grants nothing: adoption verifies the file again.
use hub_core::{account_backup::AccountBackupVersion, ids::AccountId};
use hub_crypto::account_backup::verify_account_backup;
use redb::{ReadableDatabase, ReadableTable};

use crate::{Store, StoreError, schema};

/// u16 format, u64 counter, device id, ciphertext hash, then the exact file bytes.
const HEADER_BYTES: usize = 2 + 8 + 32 + 32;

#[derive(Debug, thiserror::Error)]
pub enum AccountBackupAdoptionError {
    #[error(transparent)]
    Store(#[from] StoreError),
    #[error("account backup file is not a verified backup of this account")]
    Unverified,
}

/// One unfinished adoption: the verified file it started from.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PendingAccountBackupAdoption {
    pub backup_version: AccountBackupVersion,
    pub ciphertext_hash: [u8; 32],
    blob: Vec<u8>,
}

impl PendingAccountBackupAdoption {
    pub fn blob(&self) -> &[u8] {
        &self.blob
    }
}

pub struct AccountBackupAdoptionRepository<'store> {
    store: &'store Store,
}

impl Store {
    pub fn account_backup_adoptions(&self) -> AccountBackupAdoptionRepository<'_> {
        AccountBackupAdoptionRepository { store: self }
    }
}

impl AccountBackupAdoptionRepository<'_> {
    /// The unfinished adoption of `owner`, if any. A row this build cannot read, or one whose
    /// file no longer verifies, reads as none: the next import replaces it, and startup never
    /// fails on it.
    pub fn pending(
        &self,
        owner: AccountId,
    ) -> Result<Option<PendingAccountBackupAdoption>, AccountBackupAdoptionError> {
        let read = self
            .store
            .database()
            .begin_read()
            .map_err(StoreError::from)?;
        let table = read
            .open_table(schema::ACCOUNT_BACKUP_ADOPTIONS)
            .map_err(StoreError::from)?;
        let Some(row) = table
            .get(owner.as_bytes().as_slice())
            .map_err(StoreError::from)?
        else {
            return Ok(None);
        };
        Ok(decode(owner, row.value()))
    }

    /// Durably records the adoption of `blob` before any of its records is merged, replacing
    /// an earlier unfinished one. The file must verify as `owner`'s root-signed backup.
    pub fn begin(
        &self,
        owner: AccountId,
        blob: &[u8],
    ) -> Result<PendingAccountBackupAdoption, AccountBackupAdoptionError> {
        let verified = verify_account_backup(blob, owner)
            .map_err(|_| AccountBackupAdoptionError::Unverified)?;
        let unsigned = &verified.envelope().unsigned;
        let pending = PendingAccountBackupAdoption {
            backup_version: unsigned.metadata.backup_version,
            ciphertext_hash: unsigned.ciphertext_hash,
            blob: blob.to_vec(),
        };
        let mut value = Vec::with_capacity(HEADER_BYTES + blob.len());
        value.extend_from_slice(&1u16.to_be_bytes());
        value.extend_from_slice(&pending.backup_version.counter.to_be_bytes());
        value.extend_from_slice(pending.backup_version.author_device_id.as_bytes());
        value.extend_from_slice(&pending.ciphertext_hash);
        value.extend_from_slice(blob);
        let mut write = self
            .store
            .database()
            .begin_write()
            .map_err(StoreError::from)?;
        durable(&mut write)?;
        write
            .open_table(schema::ACCOUNT_BACKUP_ADOPTIONS)
            .map_err(StoreError::from)?
            .insert(owner.as_bytes().as_slice(), value.as_slice())
            .map_err(StoreError::from)?;
        write.commit().map_err(StoreError::from)?;
        Ok(pending)
    }

    /// Ends the adoption of the file with `ciphertext_hash`. A row of another file -- a newer
    /// import that replaced it meanwhile -- stays. Returns whether a row was removed.
    pub fn finish(
        &self,
        owner: AccountId,
        ciphertext_hash: [u8; 32],
    ) -> Result<bool, AccountBackupAdoptionError> {
        let mut write = self
            .store
            .database()
            .begin_write()
            .map_err(StoreError::from)?;
        durable(&mut write)?;
        let removed = {
            let mut table = write
                .open_table(schema::ACCOUNT_BACKUP_ADOPTIONS)
                .map_err(StoreError::from)?;
            let matches = match table
                .get(owner.as_bytes().as_slice())
                .map_err(StoreError::from)?
            {
                // An unreadable row is dropped too: it can never resume.
                Some(row) => decode(owner, row.value())
                    .is_none_or(|pending| pending.ciphertext_hash == ciphertext_hash),
                None => false,
            };
            if matches {
                table
                    .remove(owner.as_bytes().as_slice())
                    .map_err(StoreError::from)?;
            }
            matches
        };
        write.commit().map_err(StoreError::from)?;
        Ok(removed)
    }
}

fn durable(write: &mut redb::WriteTransaction) -> Result<(), AccountBackupAdoptionError> {
    write
        .set_durability(redb::Durability::Immediate)
        .map_err(StoreError::from)?;
    write.set_two_phase_commit(true);
    write.set_quick_repair(true);
    Ok(())
}

fn decode(owner: AccountId, bytes: &[u8]) -> Option<PendingAccountBackupAdoption> {
    if bytes.len() <= HEADER_BYTES || bytes[..2] != 1u16.to_be_bytes() {
        return None;
    }
    let blob = &bytes[HEADER_BYTES..];
    let verified = verify_account_backup(blob, owner).ok()?;
    let unsigned = &verified.envelope().unsigned;
    let counter = u64::from_be_bytes(bytes[2..10].try_into().ok()?);
    let device: [u8; 32] = bytes[10..42].try_into().ok()?;
    let hash: [u8; 32] = bytes[42..74].try_into().ok()?;
    if unsigned.metadata.backup_version.counter != counter
        || unsigned.metadata.backup_version.author_device_id.as_bytes() != &device
        || unsigned.ciphertext_hash != hash
    {
        return None;
    }
    Some(PendingAccountBackupAdoption {
        backup_version: unsigned.metadata.backup_version,
        ciphertext_hash: hash,
        blob: blob.to_vec(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::account_backup_test_vectors::{BASE, NEXT, hex_blob, owner};

    #[test]
    fn journal_survives_restart_and_finishes_only_its_own_file() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(Some(dir.path())).unwrap();
        let base = hex_blob(BASE);
        let next = hex_blob(NEXT);
        assert_eq!(
            store.account_backup_adoptions().pending(owner()).unwrap(),
            None
        );
        let started = store
            .account_backup_adoptions()
            .begin(owner(), &base)
            .unwrap();
        assert_eq!(started.blob(), base.as_slice());
        drop(store);
        // A crash after begin: the same verified bytes are found after reopening.
        let store = Store::open(Some(dir.path())).unwrap();
        let pending = store
            .account_backup_adoptions()
            .pending(owner())
            .unwrap()
            .unwrap();
        assert_eq!(pending, started);
        // A newer import replaces the row; finishing the older file leaves it.
        let replaced = store
            .account_backup_adoptions()
            .begin(owner(), &next)
            .unwrap();
        assert!(
            !store
                .account_backup_adoptions()
                .finish(owner(), started.ciphertext_hash)
                .unwrap()
        );
        assert_eq!(
            store.account_backup_adoptions().pending(owner()).unwrap(),
            Some(replaced.clone())
        );
        assert!(
            store
                .account_backup_adoptions()
                .finish(owner(), replaced.ciphertext_hash)
                .unwrap()
        );
        assert_eq!(
            store.account_backup_adoptions().pending(owner()).unwrap(),
            None
        );
    }

    #[test]
    fn unverified_files_are_never_journaled_and_damaged_rows_read_as_none() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(Some(dir.path())).unwrap();
        let mut tampered = hex_blob(BASE);
        let last = tampered.len() - 1;
        tampered[last] ^= 1;
        assert!(matches!(
            store.account_backup_adoptions().begin(owner(), &tampered),
            Err(AccountBackupAdoptionError::Unverified)
        ));
        let other = AccountId::from_bytes([9; 32]);
        assert!(matches!(
            store
                .account_backup_adoptions()
                .begin(other, &hex_blob(BASE)),
            Err(AccountBackupAdoptionError::Unverified)
        ));
        assert_eq!(
            store.account_backup_adoptions().pending(owner()).unwrap(),
            None
        );
        let write = store.database().begin_write().unwrap();
        write
            .open_table(schema::ACCOUNT_BACKUP_ADOPTIONS)
            .unwrap()
            .insert(owner().as_bytes().as_slice(), &[0, 1, 2][..])
            .unwrap();
        write.commit().unwrap();
        assert_eq!(
            store.account_backup_adoptions().pending(owner()).unwrap(),
            None
        );
        // A damaged row never blocks a later import, and finishing drops it.
        assert!(
            store
                .account_backup_adoptions()
                .finish(owner(), [0; 32])
                .unwrap()
        );
    }
}
