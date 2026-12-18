use std::{io, path::PathBuf};

pub type StoreResult<T> = Result<T, StoreError>;

#[derive(Debug, thiserror::Error)]
pub enum StoreError {
    #[error("cannot resolve Hub data directory: {0}")]
    DataDir(#[source] io::Error),
    #[error("Hub data directory is already owned by another process: {0}")]
    DataDirLocked(PathBuf),
    #[error("cannot open Hub data-directory lock {path}: {source}")]
    LockOpen {
        path: PathBuf,
        #[source]
        source: io::Error,
    },
    #[error("cannot acquire Hub data-directory lock {path}: {source}")]
    LockAcquire {
        path: PathBuf,
        #[source]
        source: io::Error,
    },
    #[error("cannot open Hub database {path}: {source}")]
    DatabaseOpen {
        path: PathBuf,
        #[source]
        source: redb::DatabaseError,
    },
    #[error("Hub database transaction failed: {0}")]
    Transaction(#[from] redb::TransactionError),
    #[error("cannot configure Hub database durability: {0}")]
    Durability(#[from] redb::SetDurabilityError),
    #[error("Hub database table operation failed: {0}")]
    Table(#[source] Box<redb::TableError>),
    #[error("Hub database storage operation failed: {0}")]
    Storage(#[from] redb::StorageError),
    #[error("Hub database commit failed: {0}")]
    Commit(#[from] redb::CommitError),
    #[error("unsupported Hub database schema {found}; this build supports {supported}")]
    UnsupportedSchema { found: u64, supported: u64 },
    #[error("Hub database schema metadata is missing")]
    MissingSchema,
    /// Local data a newer app wrote in a format this build cannot read: the database stamped a
    /// higher reader level, or a file's own version field is past this build's. Updating the app
    /// reads it; the data is good and is never moved aside.
    #[error("{0} was written by a newer app; update the app to open it")]
    NeedsNewerApp(&'static str),
    #[error("Hub durable index is corrupt: {0}")]
    Corrupt(&'static str),
    /// A retained account body has future semantics; callers keep it read-only.
    #[error("stored account body requires a newer reader: {0:?}")]
    UnknownBody(hub_core::codec::UnknownPart),
    #[error("vault record does not exist")]
    VaultNotFound,
    #[error("vault record already exists")]
    VaultAlreadyExists,
    #[error("vault compare-and-replace conflict: expected revision {expected}, found {actual}")]
    VaultConflict { expected: u64, actual: u64 },
    #[error("vault record identity does not match its storage key")]
    VaultIdentityMismatch,
    #[error("vault record codec rejected persisted bytes")]
    VaultCodec(#[source] hub_crypto::VaultError),
    #[error("vault file is corrupt: {reason}")]
    VaultCorrupt { reason: &'static str },
    #[error("vault I/O operation {operation} failed for {path}: {source}")]
    VaultIo {
        operation: &'static str,
        path: PathBuf,
        #[source]
        source: io::Error,
    },
    #[error("mailbox control capacity is exhausted")]
    ControlCapacity,
    #[error("initial identity journal conflicts with durable local identity")]
    IdentityInitConflict,
    #[error("initial identity journal is corrupt: {0}")]
    IdentityInitCorrupt(&'static str),
    #[error("initial identity journal I/O operation {operation} failed for {path}: {source}")]
    IdentityInitIo {
        operation: &'static str,
        path: PathBuf,
        #[source]
        source: io::Error,
    },
    #[error("account backup marker conflicts with durable local identity")]
    AccountBackupConflict,
    #[error("account backup marker is corrupt: {0}")]
    AccountBackupCorrupt(&'static str),
    #[error("account backup marker I/O operation {operation} failed for {path}: {source}")]
    AccountBackupIo {
        operation: &'static str,
        path: PathBuf,
        #[source]
        source: io::Error,
    },
    /// The folder's data-at-rest key did not open (ADR 0067): a keystore that refused or is not
    /// there, or a damaged `data-key` file.
    #[error("the data-at-rest key did not open: {0}")]
    DataKey(#[source] hub_crypto::VaultError),
    #[error("salvage I/O failed: {0}")]
    SalvageIo(#[from] io::Error),
}

impl From<redb::TableError> for StoreError {
    fn from(error: redb::TableError) -> Self {
        Self::Table(Box::new(error))
    }
}

/// What a store error means for the person in front of the app, so a failed start can say what
/// happened and offer the way forward that fits it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StoreFailureKind {
    /// The data directory or a file in it could not be read or written: a permission or another
    /// unknown I/O failure.
    Io,
    /// Another program holds the store file or the data folder (a sharing or lock violation).
    /// Retrying after it closes is the way forward; the data is good.
    Busy,
    /// The disk has no space: free some and retry. The data is good.
    DiskFull,
    /// Stored data failed a check: the database, an index, the vault or a journal.
    Corrupt,
    /// The database was written by a build with another schema.
    Schema,
    /// Good data a newer app wrote: only updating the app reads it.
    NeedsNewerApp,
    /// The OS keystore did not release the data-at-rest key: Retry once it is back.
    KeystoreUnavailable,
    /// Anything else.
    Other,
}

impl StoreError {
    #[must_use]
    pub fn failure_kind(&self) -> StoreFailureKind {
        match self {
            Self::DataDir(error) => io_failure_kind(error),
            Self::DataDirLocked(_) => StoreFailureKind::Busy,
            Self::LockOpen { source, .. }
            | Self::LockAcquire { source, .. }
            | Self::VaultIo { source, .. }
            | Self::IdentityInitIo { source, .. }
            | Self::AccountBackupIo { source, .. } => io_failure_kind(source),
            Self::SalvageIo(error) => io_failure_kind(error),
            Self::DatabaseOpen { source, .. } => match source {
                redb::DatabaseError::Storage(storage) => storage_failure_kind(storage),
                redb::DatabaseError::RepairAborted => StoreFailureKind::Corrupt,
                _ => StoreFailureKind::Other,
            },
            Self::Transaction(redb::TransactionError::Storage(storage))
            | Self::Commit(redb::CommitError::Storage(storage))
            | Self::Storage(storage) => storage_failure_kind(storage),
            Self::Table(error) => match error.as_ref() {
                redb::TableError::Storage(storage) => storage_failure_kind(storage),
                _ => StoreFailureKind::Other,
            },
            Self::UnsupportedSchema { .. } | Self::MissingSchema => StoreFailureKind::Schema,
            Self::DataKey(
                hub_crypto::VaultError::ProtectorUnavailable
                | hub_crypto::VaultError::UnlockFailed
                | hub_crypto::VaultError::EntropyUnavailable,
            ) => StoreFailureKind::KeystoreUnavailable,
            Self::NeedsNewerApp(_)
            | Self::VaultCodec(hub_crypto::VaultError::NeedsNewerApp(_))
            | Self::DataKey(hub_crypto::VaultError::NeedsNewerApp(_)) => {
                StoreFailureKind::NeedsNewerApp
            }
            Self::Corrupt(_)
            | Self::DataKey(_)
            | Self::VaultCodec(_)
            | Self::VaultCorrupt { .. }
            | Self::VaultIdentityMismatch
            | Self::IdentityInitCorrupt(_)
            | Self::AccountBackupCorrupt(_) => StoreFailureKind::Corrupt,
            Self::ControlCapacity
            | Self::Transaction(_)
            | Self::Commit(_)
            | Self::Durability(_)
            | Self::VaultNotFound
            | Self::VaultAlreadyExists
            | Self::VaultConflict { .. }
            | Self::IdentityInitConflict
            | Self::AccountBackupConflict => StoreFailureKind::Other,
            Self::UnknownBody(_) => StoreFailureKind::Other,
        }
    }
}

impl StoreFailureKind {
    /// What the first store-level failure in `error`'s source chain means, or `None` when the
    /// chain holds none: the first node [`Self::of_node`] can read decides. A wrapper made with
    /// `#[error(transparent)]` hides the store error it holds from `source()`, so a caller that
    /// knows such a wrapper reads its inner error itself and may start the walk there.
    #[must_use]
    pub fn of_chain(error: &(dyn std::error::Error + 'static)) -> Option<Self> {
        let mut next: Option<&(dyn std::error::Error + 'static)> = Some(error);
        while let Some(node) = next {
            if let Some(kind) = Self::of_node(node) {
                return Some(kind);
            }
            next = node.source();
        }
        None
    }

    /// What one error means if it is a store error, a database error or an I/O error; `None` for
    /// any other error.
    #[must_use]
    pub fn of_node(error: &(dyn std::error::Error + 'static)) -> Option<Self> {
        if let Some(store) = error.downcast_ref::<StoreError>() {
            return Some(store.failure_kind());
        }
        if let Some(storage) = error.downcast_ref::<redb::StorageError>() {
            return Some(storage_failure_kind(storage));
        }
        // The database's own errors carry their storage error as a variant, not as a source.
        if let Some(redb::DatabaseError::Storage(storage)) =
            error.downcast_ref::<redb::DatabaseError>()
        {
            return Some(storage_failure_kind(storage));
        }
        if let Some(redb::TransactionError::Storage(storage)) =
            error.downcast_ref::<redb::TransactionError>()
        {
            return Some(storage_failure_kind(storage));
        }
        if let Some(redb::CommitError::Storage(storage)) = error.downcast_ref::<redb::CommitError>()
        {
            return Some(storage_failure_kind(storage));
        }
        if let Some(redb::TableError::Storage(storage)) = error.downcast_ref::<redb::TableError>() {
            return Some(storage_failure_kind(storage));
        }
        error.downcast_ref::<io::Error>().map(io_failure_kind)
    }
}

fn storage_failure_kind(error: &redb::StorageError) -> StoreFailureKind {
    match error {
        redb::StorageError::Io(error) => io_failure_kind(error),
        redb::StorageError::PreviousIo => StoreFailureKind::Io,
        redb::StorageError::Corrupted(_) => StoreFailureKind::Corrupt,
        _ => StoreFailureKind::Other,
    }
}

/// A held store file and a full disk are the two I/O failures whose data is certainly good, so
/// they get their own startup codes and only Retry. Windows reports them as raw
/// `ERROR_SHARING_VIOLATION` (32), `ERROR_LOCK_VIOLATION` (33) and `ERROR_DISK_FULL` (112) even
/// where the standard kind is only `PermissionDenied`.
fn io_failure_kind(error: &std::io::Error) -> StoreFailureKind {
    #[cfg(windows)]
    match error.raw_os_error() {
        Some(32 | 33) => return StoreFailureKind::Busy,
        Some(112) => return StoreFailureKind::DiskFull,
        _ => {}
    }
    match error.kind() {
        std::io::ErrorKind::StorageFull | std::io::ErrorKind::QuotaExceeded => {
            StoreFailureKind::DiskFull
        }
        std::io::ErrorKind::ResourceBusy => StoreFailureKind::Busy,
        _ => StoreFailureKind::Io,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn database_open(error: std::io::Error) -> StoreError {
        StoreError::DatabaseOpen {
            path: std::path::PathBuf::from("hub.redb"),
            source: redb::DatabaseError::Storage(redb::StorageError::Io(error)),
        }
    }

    #[test]
    fn a_busy_store_and_a_full_disk_keep_their_own_kind() {
        assert_eq!(
            database_open(std::io::Error::from(std::io::ErrorKind::ResourceBusy)).failure_kind(),
            StoreFailureKind::Busy
        );
        assert_eq!(
            database_open(std::io::Error::from(std::io::ErrorKind::StorageFull)).failure_kind(),
            StoreFailureKind::DiskFull
        );
        assert_eq!(
            database_open(std::io::Error::from(std::io::ErrorKind::QuotaExceeded)).failure_kind(),
            StoreFailureKind::DiskFull
        );
        assert_eq!(
            database_open(std::io::Error::from(std::io::ErrorKind::PermissionDenied))
                .failure_kind(),
            StoreFailureKind::Io
        );
    }

    /// Windows names a held file and a full disk by raw code even when the standard kind is only
    /// `PermissionDenied`; those are the codes the startup screen sees.
    #[cfg(windows)]
    #[test]
    fn windows_sharing_lock_and_disk_full_codes_have_their_own_kind() {
        for code in [32, 33] {
            assert_eq!(
                database_open(std::io::Error::from_raw_os_error(code)).failure_kind(),
                StoreFailureKind::Busy,
                "raw code {code}"
            );
        }
        assert_eq!(
            database_open(std::io::Error::from_raw_os_error(112)).failure_kind(),
            StoreFailureKind::DiskFull
        );
    }

    #[test]
    fn a_held_data_folder_lock_is_busy() {
        assert_eq!(
            StoreError::DataDirLocked(std::path::PathBuf::from("data")).failure_kind(),
            StoreFailureKind::Busy
        );
    }

    #[test]
    fn the_first_store_failure_in_a_source_chain_decides() {
        #[derive(Debug, thiserror::Error)]
        #[error("outer step failed")]
        struct Outer(#[source] Middle);
        #[derive(Debug, thiserror::Error)]
        #[error("middle step failed")]
        struct Middle(#[source] StoreError);
        #[derive(Debug, thiserror::Error)]
        #[error("no store error here")]
        struct Plain;

        let full = Outer(Middle(database_open(std::io::Error::from(
            std::io::ErrorKind::StorageFull,
        ))));
        assert_eq!(
            StoreFailureKind::of_chain(&full),
            Some(StoreFailureKind::DiskFull)
        );
        let io = Outer(Middle(StoreError::DataDir(std::io::Error::from(
            std::io::ErrorKind::PermissionDenied,
        ))));
        assert_eq!(StoreFailureKind::of_chain(&io), Some(StoreFailureKind::Io));
        assert_eq!(StoreFailureKind::of_chain(&Plain), None);
        // A wrapper that hides the store error leaves the database error under it: a full disk
        // is still a full disk.
        #[derive(Debug, thiserror::Error)]
        #[error("hidden store step failed")]
        struct Hidden(#[source] redb::DatabaseError);
        let hidden = Hidden(redb::DatabaseError::Storage(redb::StorageError::Io(
            std::io::Error::from(std::io::ErrorKind::StorageFull),
        )));
        assert_eq!(
            StoreFailureKind::of_chain(&hidden),
            Some(StoreFailureKind::DiskFull)
        );
        assert_eq!(
            StoreFailureKind::of_chain(&std::io::Error::from(std::io::ErrorKind::StorageFull)),
            Some(StoreFailureKind::DiskFull)
        );
    }
}
