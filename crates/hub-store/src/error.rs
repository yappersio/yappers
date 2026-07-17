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
    Table(#[from] redb::TableError),
    #[error("Hub database storage operation failed: {0}")]
    Storage(#[from] redb::StorageError),
    #[error("Hub database commit failed: {0}")]
    Commit(#[from] redb::CommitError),
    #[error("unsupported Hub database schema {found}; this build supports {supported}")]
    UnsupportedSchema { found: u64, supported: u64 },
    #[error("Hub database schema metadata is missing")]
    MissingSchema,
    #[error("Hub database table set is missing, extra, or incompatible")]
    TableSetMismatch,
    #[error(
        "cannot archive incompatible prerelease Hub data during {operation} at {path}: {source}"
    )]
    PrereleaseArchiveIo {
        operation: &'static str,
        path: PathBuf,
        #[source]
        source: io::Error,
    },
    #[error("Hub durable index is corrupt: {0}")]
    Corrupt(&'static str),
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
}
