//! Migrate the old sealed discovery floor before the first admission.
//! Only J1's attempt-bound key is written. A failed raise stays pending in this
//! process and prevents admission until its durable retry succeeds.
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};

use hub_core::{account_backup::AccountBackupVersion, ids::AccountId};
use hub_store::{RestoreDecisionIdentity, Store};

use crate::{AccountBackupImportError, HubApp};

const BACKUP_ANCHOR_FILE: &str = "restore-backup-anchor.bin";

#[derive(Default)]
pub(crate) struct BackupAnchor {
    state: Mutex<AnchorState>,
    #[cfg(test)]
    fail_next: std::sync::atomic::AtomicBool,
}

#[derive(Default)]
struct AnchorState {
    // Keep an observation even if the first read of the attempt itself fails.
    // Abandon clears both slots before different words can use this directory.
    unbound: Option<(AccountId, AccountBackupVersion)>,
    floor: Option<(RestoreDecisionIdentity, AccountBackupVersion)>,
}

impl BackupAnchor {
    #[cfg(test)]
    pub(crate) fn fail_next_raise(&self) {
        self.fail_next
            .store(true, std::sync::atomic::Ordering::Relaxed);
    }

    /// The history and routes are independently useful. A failed floor write
    /// stays pending for the next observation or the mandatory admission check.
    #[cfg(test)]
    pub(super) fn observe(&self, store: &Store, owner: AccountId, version: AccountBackupVersion) {
        if let Err(error) = crate::run_store_work(|| self.raise(store, owner, version)) {
            tracing::warn!(?error, "restore: retrying discovery floor before admission");
        }
    }

    pub(crate) fn raise(
        &self,
        store: &Store,
        owner: AccountId,
        version: AccountBackupVersion,
    ) -> Result<(), AccountBackupImportError> {
        self.persist(store, owner, Some(version), false)
    }

    /// Retry a failed discovery write without making activation depend on
    /// reading or importing a previous installation's sealed document.
    pub(super) fn retry_discovery(
        &self,
        store: &Store,
        owner: AccountId,
    ) -> Result<(), AccountBackupImportError> {
        self.persist(store, owner, None, false)
    }

    pub(crate) fn ensure(
        &self,
        store: &Store,
        owner: AccountId,
    ) -> Result<(), AccountBackupImportError> {
        self.persist(store, owner, None, true)
    }

    fn persist(
        &self,
        store: &Store,
        owner: AccountId,
        observed: Option<AccountBackupVersion>,
        admission: bool,
    ) -> Result<(), AccountBackupImportError> {
        let journal = store.account_backup_adoptions();
        let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        let pending = state
            .unbound
            .filter(|(id, _)| *id == owner)
            .map(|(_, floor)| floor);
        let latest = observed.max(pending);
        state.unbound = latest.map(|floor| (owner, floor));
        let attempt = journal.restore_identity(owner)?;
        let remembered = state
            .floor
            .filter(|(id, _)| *id == attempt)
            .map(|(_, floor)| floor);
        let newest = latest.max(remembered);
        state.floor = newest.map(|floor| (attempt, floor));
        state.unbound = None;
        let saved = journal.restore_anchor(attempt)?;
        // Discovery runs during words recovery. Durably raise its observation
        // even when a damaged previous document would prevent *installation*.
        // Admission below is the only operation allowed to mark the cutover.
        if !admission {
            if let Some(version) = newest
                && saved.is_none_or(|floor| version > floor)
            {
                #[cfg(test)]
                if self
                    .fail_next
                    .swap(false, std::sync::atomic::Ordering::Relaxed)
                {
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
            state.floor = Some((attempt, version));
            if !imported {
                journal.import_restore_anchor(attempt, version)?;
                if old.is_some()
                    && let Err(error) = archive_legacy(store.data_dir())
                {
                    // The committed marker already protects this attempt.
                    tracing::warn!(?error, "restore: could not archive the imported anchor");
                }
            } else if saved.is_none_or(|old| version > old) {
                journal.raise_restore_anchor(attempt, version)?;
            }
        }
        Ok(())
    }

    /// An abandoned attempt cannot lend its unbound floor to different words.
    pub(crate) fn clear(&self, data_dir: &Path) {
        let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        *state = AnchorState::default();
        if let Err(error) = archive_legacy(data_dir) {
            tracing::warn!(?error, "restore: could not archive the abandoned anchor");
        }
    }
}

impl HubApp {
    /// Explicit recovery after a failed restore review. Keep the original
    /// sealed bytes for repair. A valid floor, missing key or I/O failure
    /// cannot be bypassed here. A repaired file needs only a normal retry.
    pub fn ignore_damaged_restore_backup_anchor(
        &self,
    ) -> Result<Option<PathBuf>, AccountBackupImportError> {
        let guard = self
            .account_restore
            .backup_anchor
            .state
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let dir = self.store().data_dir();
        match legacy_floor(dir) {
            Ok(_) => return Ok(None),
            Err(AccountBackupImportError::Io(error))
                if error.kind() == std::io::ErrorKind::InvalidData => {}
            Err(AccountBackupImportError::Store(hub_store::StoreError::Corrupt(
                "restore backup anchor",
            ))) => {}
            Err(error) => return Err(error),
        }
        let archived = archive_legacy(dir)?;
        drop(guard);
        self.retry_restore_backup_search();
        Ok(archived)
    }
}

fn legacy_exists(path: &Path) -> Result<bool, AccountBackupImportError> {
    match std::fs::symlink_metadata(path) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(error.into()),
        Ok(metadata) if metadata.is_file() => Ok(true),
        Ok(_) => Err(hub_store::StoreError::Corrupt("restore anchor file").into()),
    }
}

/// Reserve a fresh directory so rename never overwrites an earlier archive.
/// Keep the original basename, which is bound into the sealed document.
fn archive_legacy(data_dir: &Path) -> Result<Option<PathBuf>, AccountBackupImportError> {
    let path = data_dir.join(BACKUP_ANCHOR_FILE);
    if !legacy_exists(&path)? {
        return Ok(None);
    }
    let mut suffix = [0; 16];
    hub_crypto::EntropySource::fill(&mut hub_crypto::OsEntropy, &mut suffix)
        .map_err(|_| AccountBackupImportError::Changed)?;
    let archive = data_dir.join(format!(
        "restore-anchor-{:032x}",
        u128::from_le_bytes(suffix)
    ));
    std::fs::create_dir(&archive)?;
    let saved = archive.join(BACKUP_ANCHOR_FILE);
    std::fs::rename(path, &saved)?;
    hub_store::sync_directory(&archive)?;
    hub_store::sync_directory(data_dir)?;
    Ok(Some(saved))
}

fn legacy_floor(data_dir: &Path) -> Result<Option<AccountBackupVersion>, AccountBackupImportError> {
    let path = data_dir.join(BACKUP_ANCHOR_FILE);
    if !legacy_exists(&path)? {
        return Ok(None);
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
