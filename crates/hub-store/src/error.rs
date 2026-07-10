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
}
