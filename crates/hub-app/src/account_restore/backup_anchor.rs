//! Migrate the old sealed discovery floor before the first new observation.
//! Only J1's attempt-bound key is written. A failed raise stays pending in this
//! process and prevents admission until its durable retry succeeds.
use std::path::Path;
use std::sync::{Mutex, PoisonError};

use hub_core::{account_backup::AccountBackupVersion, ids::AccountId};
use hub_store::{RestoreDecisionIdentity, Store};

use crate::AccountBackupImportError;

const BACKUP_ANCHOR_FILE: &str = "restore-backup-anchor.bin";

#[derive(Default)]
pub(crate) struct BackupAnchor(
    Mutex<Option<(RestoreDecisionIdentity, AccountBackupVersion)>>,
    #[cfg(test)] std::sync::atomic::AtomicBool,
);

impl BackupAnchor {
    #[cfg(test)]
    pub(crate) fn fail_next_raise(&self) {
        self.1.store(true, std::sync::atomic::Ordering::Relaxed);
    }

    pub(crate) fn raise(
        &self,
        store: &Store,
        owner: AccountId,
        version: AccountBackupVersion,
    ) -> Result<(), AccountBackupImportError> {
        self.persist(store, owner, Some(version))
    }

    pub(crate) fn ensure(
        &self,
        store: &Store,
        owner: AccountId,
    ) -> Result<(), AccountBackupImportError> {
        self.persist(store, owner, None)
    }

    fn persist(
        &self,
        store: &Store,
        owner: AccountId,
        observed: Option<AccountBackupVersion>,
    ) -> Result<(), AccountBackupImportError> {
        let journal = store.account_backup_adoptions();
        let attempt = journal.restore_identity(owner)?;
        let mut held = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        let remembered = held
            .filter(|(id, _)| *id == attempt)
            .map(|(_, floor)| floor);
        let newest = observed.max(remembered);
        *held = newest.map(|floor| (attempt, floor));
        let saved = journal.restore_anchor(attempt)?;
        // Discovery runs during words recovery. Durably raise its observation
        // even when a damaged previous document would prevent *installation*.
        // Admission below is the only operation allowed to mark the cutover.
        if observed.is_some() {
            if let Some(version) = newest
                && saved.is_none_or(|floor| version > floor)
            {
                #[cfg(test)]
                if self.1.swap(false, std::sync::atomic::Ordering::Relaxed) {
                    return Err(hub_store::StoreError::IdentityInitConflict.into());
                }
                journal.raise_restore_anchor(attempt, version)?;
            }
            return Ok(());
        }
        let imported = journal.anchor_imported(attempt)?;
        let old = if imported {
            None
        } else {
            legacy_floor(store.data_dir())?
        };
        if let Some(version) = newest.max(saved).max(old) {
            *held = Some((attempt, version));
            if !imported {
                journal.import_restore_anchor(attempt, version)?;
            } else if saved.is_none_or(|old| version > old) {
                journal.raise_restore_anchor(attempt, version)?;
            }
        }
        Ok(())
    }

    /// Called only on explicit abandonment. Never remove a damaged document.
    pub(crate) fn clear(&self, data_dir: &Path) {
        *self.0.lock().unwrap_or_else(PoisonError::into_inner) = None;
        if let Ok(Some(_)) = legacy_floor(data_dir)
            && let Err(error) = std::fs::remove_file(data_dir.join(BACKUP_ANCHOR_FILE))
        {
            tracing::warn!(%error, "restore: could not retire abandoned legacy anchor");
        }
    }
}

fn legacy_floor(data_dir: &Path) -> Result<Option<AccountBackupVersion>, AccountBackupImportError> {
    let path = data_dir.join(BACKUP_ANCHOR_FILE);
    match std::fs::symlink_metadata(&path) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error.into()),
        Ok(metadata) if !metadata.is_file() => {
            return Err(hub_store::StoreError::Corrupt("restore anchor file").into());
        }
        Ok(_) => {}
    }
    let key = hub_store::data_key::for_data_dir(data_dir)?;
    let Some(bytes) = key
        .sealed_files(hub_crypto::DataPurpose::JsonDocs)
        .read(&path, BACKUP_ANCHOR_FILE)?
    else {
        return Err(AccountBackupImportError::Changed);
    };
    let (version, tail) = postcard::take_from_bytes(&bytes)
        .map_err(|_| hub_store::StoreError::Corrupt("restore backup anchor"))?;
    if !tail.is_empty() {
        return Err(hub_store::StoreError::Corrupt("restore backup anchor").into());
    }
    Ok(Some(version))
}
