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
    /// higher reader level. Updating the app reads it; the data is good and is never moved aside.
    #[error("{0} was written by a newer app; update the app to open it")]
    NeedsNewerApp(&'static str),
    /// A stored file's format-version field names a level past this build's: a newer app or a
    /// damaged field. Start fresh is offered behind a second confirmation (D9a).
    #[error("{0} has a format version this build does not read")]
    VersionUnreadable(&'static str),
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
    /// The data directory or a file in it could not be read or written: a full disk, a permission,
    /// another program holding it.
    Io,
    /// Stored data failed a check: the database, an index, the vault or a journal.
    Corrupt,
    /// The database was written by a build with another schema.
    Schema,
    /// Good data a newer app wrote: only updating the app reads it.
    NeedsNewerApp,
    /// A file's own version field is past this build's: newer data or damage; Start fresh behind
    /// a second confirmation.
    VersionUnreadable,
    /// Anything else.
    Other,
}

impl StoreError {
    #[must_use]
    pub fn failure_kind(&self) -> StoreFailureKind {
        match self {
            Self::DataDir(_)
            | Self::DataDirLocked(_)
            | Self::LockOpen { .. }
            | Self::LockAcquire { .. }
            | Self::VaultIo { .. }
            | Self::IdentityInitIo { .. }
            | Self::AccountBackupIo { .. }
            | Self::SalvageIo(_) => StoreFailureKind::Io,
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
            Self::NeedsNewerApp(_) => StoreFailureKind::NeedsNewerApp,
            Self::VersionUnreadable(_) => StoreFailureKind::VersionUnreadable,
            Self::Corrupt(_)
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

fn storage_failure_kind(error: &redb::StorageError) -> StoreFailureKind {
    match error {
        redb::StorageError::Io(_) | redb::StorageError::PreviousIo => StoreFailureKind::Io,
        redb::StorageError::Corrupted(_) => StoreFailureKind::Corrupt,
        _ => StoreFailureKind::Other,
    }
}
