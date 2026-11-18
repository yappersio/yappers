use std::{
    fs::{self, File},
    io::{Read, Write},
    path::{Path, PathBuf},
};

use hub_core::ids::AccountId;

use crate::{
    Store, StoreError, StoreResult,
    durable_fs::{MoveFileMode, move_file, sync_parent},
};

const MARKER_FILE: &str = "account-backup.pending";
const MARKER_TEMP_FILE: &str = "account-backup.pending.tmp";
const MARKER_MAGIC: &[u8; 8] = b"HUBBACK\0";
const MARKER_VERSION: u16 = 1;
const BOUND_TAG: u16 = 1;
const CONFIRMED_TAG: u16 = 2;
const HEADER_BYTES: usize = 12;
const BOUND_BYTES: usize = HEADER_BYTES + AccountId::BYTE_LEN;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum BackupMarker {
    Bound(AccountId),
    Confirmed(AccountId),
}

pub struct AccountBackupRepository<'store> {
    store: &'store Store,
}

impl<'store> AccountBackupRepository<'store> {
    pub(crate) const fn new(store: &'store Store) -> Self {
        Self { store }
    }

    pub fn begin(&self, account_id: AccountId) -> StoreResult<()> {
        let _guard = self
            .store
            .account_backup_guard
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        remove_stale_temp(self.store.data_dir())?;
        if read_marker(self.store.data_dir())?.is_some()
            || self.store.local_identity()?.is_some()
            || crate::identity_init::has_pending_install(self.store)?
        {
            return Err(StoreError::AccountBackupConflict);
        }
        publish_new(
            self.store.data_dir(),
            &encode_marker(BackupMarker::Bound(account_id)),
        )
    }

    /// Drops `account_id`'s reminder after its create failed before any identity install began,
    /// so the user can retry at once. A reminder another state may own is kept for the open's
    /// reconciliation: one of another account, or any once an identity, an install journal or
    /// a vault record exists.
    pub fn abandon(&self, account_id: AccountId) -> StoreResult<()> {
        let _guard = self
            .store
            .account_backup_guard
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let ours = read_marker(self.store.data_dir())? == Some(BackupMarker::Bound(account_id));
        if !ours
            || crate::identity_init::current_identity_marker(self.store)?.is_some()
            || crate::identity_init::has_pending_install(self.store)?
            || self.store.vault().has_any_records()?
        {
            return Ok(());
        }
        remove_marker(self.store.data_dir())
    }

    pub fn pending_for(&self, account_id: AccountId) -> StoreResult<bool> {
        let _guard = self
            .store
            .account_backup_guard
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        match read_marker(self.store.data_dir())? {
            Some(BackupMarker::Bound(bound)) if bound == account_id => Ok(true),
            Some(BackupMarker::Confirmed(bound)) if bound == account_id => Ok(false),
            Some(BackupMarker::Bound(_)) => Err(StoreError::AccountBackupConflict),
            Some(BackupMarker::Confirmed(_)) => Err(StoreError::AccountBackupConflict),
            None => Ok(false),
        }
    }

    pub fn confirm(&self, account_id: AccountId) -> StoreResult<()> {
        let _guard = self
            .store
            .account_backup_guard
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        match read_marker(self.store.data_dir())? {
            Some(BackupMarker::Bound(bound)) if bound == account_id => replace_marker(
                self.store.data_dir(),
                &encode_marker(BackupMarker::Confirmed(account_id)),
            ),
            Some(BackupMarker::Confirmed(bound)) if bound == account_id => Ok(()),
            Some(BackupMarker::Bound(_)) | Some(BackupMarker::Confirmed(_)) | None => {
                Err(StoreError::AccountBackupConflict)
            }
        }
    }
}

pub(crate) fn ensure_absent(store: &Store) -> StoreResult<()> {
    if read_marker(store.data_dir())?.is_none() {
        Ok(())
    } else {
        Err(StoreError::AccountBackupConflict)
    }
}

pub(crate) fn ensure_bound(store: &Store, account_id: AccountId) -> StoreResult<()> {
    match read_marker(store.data_dir())? {
        Some(BackupMarker::Bound(bound)) if bound == account_id => Ok(()),
        _ => Err(StoreError::AccountBackupConflict),
    }
}

pub(crate) fn reconcile(store: &Store) -> StoreResult<()> {
    let _guard = store
        .account_backup_guard
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    remove_stale_temp(store.data_dir())?;
    let marker = match read_marker(store.data_dir()) {
        Ok(Some(marker)) => marker,
        Ok(None) => return Ok(()),
        // The marker is UI-flow state, not key material: one that does not decode never fails
        // the open; it is dropped.
        Err(StoreError::AccountBackupCorrupt(reason)) => {
            tracing::warn!(reason, "dropping an unreadable backup marker");
            return remove_marker(store.data_dir());
        }
        Err(error) => return Err(error),
    };
    let identity = crate::identity_init::current_identity_marker(store)?;
    match (marker, identity) {
        (BackupMarker::Bound(_), None) if !store.vault().has_any_records()? => {
            remove_marker(store.data_dir())
        }
        (BackupMarker::Bound(_), None) => Ok(()),
        (BackupMarker::Bound(account_id), Some(identity))
            if account_id == identity.account_id() =>
        {
            Ok(())
        }
        // A marker of another account is stale: the backup flow it belongs to cannot finish here.
        // It is UI-flow state, not key material, so it is dropped and the open goes on.
        (BackupMarker::Bound(stale), Some(_)) => {
            tracing::warn!(account = ?stale, "dropping a backup marker of another account");
            remove_marker(store.data_dir())
        }
        (BackupMarker::Confirmed(account_id), Some(identity))
            if account_id == identity.account_id() =>
        {
            remove_marker(store.data_dir())
        }
        (BackupMarker::Confirmed(_), None) if !store.vault().has_any_records()? => {
            remove_marker(store.data_dir())
        }
        (BackupMarker::Confirmed(_), None) => Ok(()),
        (BackupMarker::Confirmed(stale), Some(_)) => {
            tracing::warn!(account = ?stale, "dropping a backup marker of another account");
            remove_marker(store.data_dir())
        }
    }
}

fn encode_marker(marker: BackupMarker) -> Vec<u8> {
    let mut bytes = Vec::with_capacity(BOUND_BYTES);
    bytes.extend_from_slice(MARKER_MAGIC);
    bytes.extend_from_slice(&MARKER_VERSION.to_be_bytes());
    match marker {
        BackupMarker::Bound(account_id) => {
            bytes.extend_from_slice(&BOUND_TAG.to_be_bytes());
            bytes.extend_from_slice(account_id.as_bytes());
        }
        BackupMarker::Confirmed(account_id) => {
            bytes.extend_from_slice(&CONFIRMED_TAG.to_be_bytes());
            bytes.extend_from_slice(account_id.as_bytes());
        }
    }
    bytes
}

fn decode_marker(bytes: &[u8]) -> StoreResult<BackupMarker> {
    if bytes.len() < HEADER_BYTES || &bytes[..8] != MARKER_MAGIC {
        return Err(StoreError::AccountBackupCorrupt("invalid marker header"));
    }
    let version = u16::from_be_bytes([bytes[8], bytes[9]]);
    if version > MARKER_VERSION {
        return Err(StoreError::NeedsNewerApp("the account backup marker"));
    }
    let tag = u16::from_be_bytes([bytes[10], bytes[11]]);
    match (version, tag, bytes.len()) {
        (MARKER_VERSION, BOUND_TAG, BOUND_BYTES) => {
            let account_id = bytes[HEADER_BYTES..]
                .try_into()
                .map(AccountId::from_bytes)
                .map_err(|_| StoreError::AccountBackupCorrupt("invalid account id"))?;
            Ok(BackupMarker::Bound(account_id))
        }
        (MARKER_VERSION, CONFIRMED_TAG, BOUND_BYTES) => {
            let account_id = bytes[HEADER_BYTES..]
                .try_into()
                .map(AccountId::from_bytes)
                .map_err(|_| StoreError::AccountBackupCorrupt("invalid account id"))?;
            Ok(BackupMarker::Confirmed(account_id))
        }
        _ => Err(StoreError::AccountBackupCorrupt(
            "unsupported marker version, state, or length",
        )),
    }
}

fn read_marker(data_dir: &Path) -> StoreResult<Option<BackupMarker>> {
    let path = data_dir.join(MARKER_FILE);
    let mut file = match File::open(&path) {
        Ok(file) => file,
        Err(source) if source.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(source) => return Err(backup_io("open", &path, source)),
    };
    let length = file
        .metadata()
        .map_err(|source| backup_io("metadata", &path, source))?
        .len();
    if length > BOUND_BYTES as u64 {
        return Err(StoreError::AccountBackupCorrupt("marker exceeds its limit"));
    }
    let mut bytes = Vec::with_capacity(length as usize);
    file.read_to_end(&mut bytes)
        .map_err(|source| backup_io("read", &path, source))?;
    decode_marker(&bytes).map(Some)
}

fn publish_new(data_dir: &Path, bytes: &[u8]) -> StoreResult<()> {
    let temp = stage_temp(data_dir, bytes)?;
    let marker = data_dir.join(MARKER_FILE);
    move_file(&temp, &marker, MoveFileMode::PublishNew)
        .map_err(|source| backup_io("publish", &marker, source))?;
    sync_parent(data_dir).map_err(|source| backup_io("sync directory", data_dir, source))
}

fn replace_marker(data_dir: &Path, bytes: &[u8]) -> StoreResult<()> {
    let temp = stage_temp(data_dir, bytes)?;
    let marker = data_dir.join(MARKER_FILE);
    move_file(&temp, &marker, MoveFileMode::ReplaceExisting)
        .map_err(|source| backup_io("replace", &marker, source))?;
    sync_parent(data_dir).map_err(|source| backup_io("sync directory", data_dir, source))
}

fn stage_temp(data_dir: &Path, bytes: &[u8]) -> StoreResult<PathBuf> {
    let path = data_dir.join(MARKER_TEMP_FILE);
    let mut file = crate::data_dir::private_file_options()
        .write(true)
        .create_new(true)
        .open(&path)
        .map_err(|source| backup_io("create temp", &path, source))?;
    file.write_all(bytes)
        .map_err(|source| backup_io("write temp", &path, source))?;
    file.sync_all()
        .map_err(|source| backup_io("sync temp", &path, source))?;
    Ok(path)
}

fn remove_marker(data_dir: &Path) -> StoreResult<()> {
    let path = data_dir.join(MARKER_FILE);
    fs::remove_file(&path).map_err(|source| backup_io("remove", &path, source))?;
    sync_parent(data_dir).map_err(|source| backup_io("sync directory", data_dir, source))
}

fn remove_stale_temp(data_dir: &Path) -> StoreResult<()> {
    let path = data_dir.join(MARKER_TEMP_FILE);
    match fs::remove_file(&path) {
        Ok(()) => {
            sync_parent(data_dir).map_err(|source| backup_io("sync directory", data_dir, source))
        }
        Err(source) if source.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(source) => Err(backup_io("remove stale temp", &path, source)),
    }
}

fn backup_io(operation: &'static str, path: &Path, source: std::io::Error) -> StoreError {
    StoreError::AccountBackupIo {
        operation,
        path: PathBuf::from(path),
        source,
    }
}

#[cfg(test)]
mod tests;
