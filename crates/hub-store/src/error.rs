use std::{fmt, io, path::PathBuf};

use hub_core::ids::AccountId;

pub type StoreResult<T> = Result<T, StoreError>;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SourceMigrationQuota {
    Selectors,
    Operations,
    EncodedBytes,
}

impl fmt::Display for SourceMigrationQuota {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::Selectors => "selectors",
            Self::Operations => "operations",
            Self::EncodedBytes => "encoded bytes",
        })
    }
}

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
    #[error("Hub database integrity check failed for {path}: {source}")]
    DatabaseIntegrity {
        path: PathBuf,
        #[source]
        source: redb::DatabaseError,
    },
    #[error("Hub pre-migration backup is {bytes} bytes; maximum is {maximum}")]
    BackupSize { bytes: u64, maximum: u64 },
    #[error("Hub backup I/O operation {operation} failed for {path}: {source}")]
    BackupIo {
        operation: &'static str,
        path: PathBuf,
        #[source]
        source: io::Error,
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
    #[error(
        "Hub pre-V7 account {account_id:?} has {observed} source {quota}; V7 maximum is {maximum}. Migration stopped without changing the database or deleting data. Preserve the pre-migration backup; use the previous compatible Hub build to export or reduce source history, then retry"
    )]
    SourceMigrationQuotaExceeded {
        account_id: AccountId,
        quota: SourceMigrationQuota,
        observed: u64,
        maximum: u64,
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
}
