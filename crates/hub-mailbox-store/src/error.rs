//! Typed storage and scoped protocol failures; no text-matched classification.

use hub_core::{codec::CanonicalWireError, mailbox::error as codes};

/// Store result; failures never imply a durable acceptance.
pub type Result<T> = std::result::Result<T, StoreError>;

/// A storage failure or a refusal with a defined mailbox error code.
#[derive(Debug, thiserror::Error)]
pub enum StoreError {
    /// Root has closed admission to this allocation.
    #[error("mailbox allocation is closed")]
    AllocationClosed,
    /// Account is absent from this private service's allocation allowlist.
    #[error("mailbox does not allow this account")]
    AccountNotAllowed,
    /// Store format is unreadable by this implementation; preserve the files.
    #[error(
        "mailbox store format is unsupported; move mailbox.redb and admission.redb aside and start with an empty data directory (this build never deletes them)"
    )]
    Format,
    /// Image was written by a newer server; preserve it and run that server.
    #[error(
        "mailbox store format {found} is newer than this server supports ({current}); run the server that wrote it, or move mailbox.redb and admission.redb aside and start with an empty data directory (this build never deletes them)"
    )]
    NewerFormat {
        /// Format marker found in the image.
        found: u32,
        /// Format this server writes.
        current: u32,
    },
    /// An older image is not read at all; preserve it and start fresh.
    #[error(
        "mailbox store format {found} is older than this server supports ({current}); move mailbox.redb and admission.redb aside and start with an empty data directory (this build never deletes them)"
    )]
    UnsupportedFormat {
        /// Format marker found in the image.
        found: u32,
        /// Format this server writes.
        current: u32,
    },
    /// A previously populated message image has no trustworthy admission ledger.
    #[error("mailbox admission ledger requires recovery")]
    LedgerMissing,
    /// Stable service identities do not match the configured store.
    #[error("mailbox store identity mismatch")]
    Identity,
    /// Current control or its durable revision floor is unavailable/inconsistent.
    #[error("mailbox control rebuild required")]
    Rebuild,
    /// Reader authentication or session binding failed.
    #[error("mailbox authentication failed")]
    Auth,
    /// Unknown, revoked or invalid write/read grant; no blocking oracle.
    #[error("mailbox admission denied")]
    Denied,
    /// Immutable validity interval has ended.
    #[error("mailbox copy expired")]
    Expired,
    /// An allocation, grant or declared plan ceiling prevents admission.
    #[error("mailbox quota exhausted")]
    Quota,
    /// Global charged or reserved capacity prevents admission.
    #[error("mailbox store capacity exhausted")]
    Full,
    /// Bounded work cannot be scheduled immediately.
    #[error("mailbox work must retry later")]
    RetryLater,
    /// Signup or public-request admission requires purpose-bound work.
    #[error("mailbox admission work required")]
    WorkRequired,
    /// A same-revision control decision conflicts or publication CAS failed.
    #[error("mailbox control conflict")]
    Conflict,
    /// Presented control is below the retained floor.
    #[error("mailbox control is stale")]
    Stale,
    /// Requested record is not present in this authorized namespace.
    #[error("mailbox record not found")]
    NotFound,
    /// Input violates its typed protocol shape or resource bounds.
    #[error("mailbox request is malformed")]
    Malformed,
    /// One persisted row failed its own decode or shape check. Maintenance
    /// moves exactly that row aside (`quarantine.rs`); a counter or other
    /// store-wide inconsistency stays `Integrity` and is never blamed on a row.
    #[error("mailbox row is unreadable")]
    RowShape,
    /// A persisted current record failed integrity; never initialize over it.
    #[error("mailbox store integrity failure")]
    Integrity,
    /// Time health prevents admission or destructive expiry.
    #[error("mailbox admission is frozen by clock health")]
    Clock,
    /// A synchronization guard was poisoned; no further acceptance is reported.
    #[error("mailbox writer is unavailable")]
    Poisoned,
    /// Current-family semantics are not understood; retain raw evidence.
    #[error("mailbox body is unsupported")]
    Unsupported,
    /// Database open/format operation failed.
    #[error(transparent)]
    Database(#[from] redb::DatabaseError),
    /// Beginning a transaction or creating a savepoint failed.
    #[error(transparent)]
    Transaction(#[from] redb::TransactionError),
    /// A table operation failed.
    #[error(transparent)]
    Table(#[from] redb::TableError),
    /// A storage read/write failed.
    #[error(transparent)]
    Storage(#[from] redb::StorageError),
    /// Immediate durability could not be established.
    #[error(transparent)]
    Commit(#[from] redb::CommitError),
    /// Stopped database compaction failed without replacing the current image.
    #[error(transparent)]
    Compaction(#[from] redb::CompactionError),
    /// Required synchronous durability could not be configured.
    #[error(transparent)]
    Durability(#[from] redb::SetDurabilityError),
    /// A canonical row is invalid or requires an unsupported critical field.
    #[error(transparent)]
    Canonical(#[from] CanonicalWireError),
    /// Cryptographic proof validation failed.
    #[error(transparent)]
    Crypto(#[from] hub_crypto::CryptoError),
    /// Filesystem operation failed without discarding the current store.
    #[error(transparent)]
    Io(#[from] std::io::Error),
}

impl StoreError {
    pub(crate) fn is_storage_failure(&self) -> bool {
        matches!(
            self,
            Self::Database(_)
                | Self::Transaction(_)
                | Self::Table(_)
                | Self::Storage(_)
                | Self::Commit(_)
                | Self::Durability(_)
                | Self::Compaction(_)
                | Self::Io(_)
                | Self::Poisoned
        )
    }

    /// Maps a local typed failure to its bounded public protocol category.
    pub fn code(&self) -> codes::ErrorCode {
        if self.disk_full() {
            return codes::STORE_FULL;
        }
        // The service opens its database again after one of these: the next try finds it well.
        if self.is_storage_failure() {
            return codes::RETRY_LATER;
        }
        match self {
            Self::AllocationClosed => codes::ALLOCATION_CLOSED,
            Self::AccountNotAllowed => codes::ACCOUNT_NOT_ALLOWED,
            Self::Format | Self::NewerFormat { .. } | Self::UnsupportedFormat { .. } => {
                codes::UPDATE_REQUIRED
            }
            Self::Auth => codes::AUTH_FAILED,
            Self::Denied => codes::ADMISSION_DENIED,
            Self::Expired => codes::EXPIRED,
            Self::Quota => codes::QUOTA,
            Self::Full => codes::STORE_FULL,
            Self::RetryLater | Self::Clock => codes::RETRY_LATER,
            Self::WorkRequired => codes::WORK_REQUIRED,
            Self::Conflict => codes::CONFLICT,
            Self::Stale => codes::STALE_CONTROL,
            Self::NotFound => codes::NOT_FOUND,
            Self::Rebuild | Self::LedgerMissing => codes::CONTROL_REBUILD_REQUIRED,
            Self::Unsupported | Self::Canonical(CanonicalWireError::Unknown(_)) => {
                codes::UNSUPPORTED
            }
            Self::Malformed => codes::MALFORMED,
            _ => codes::INTEGRITY_FAILURE,
        }
    }

    fn disk_full(&self) -> bool {
        let storage = match self {
            Self::Storage(error) => Some(error),
            Self::Commit(redb::CommitError::Storage(error)) => Some(error),
            Self::Table(redb::TableError::Storage(error)) => Some(error),
            Self::Transaction(redb::TransactionError::Storage(error)) => Some(error),
            Self::Database(redb::DatabaseError::Storage(error)) => Some(error),
            Self::Io(error) => return error.kind() == std::io::ErrorKind::StorageFull,
            _ => None,
        };
        matches!(storage,Some(redb::StorageError::Io(error)) if error.kind()==std::io::ErrorKind::StorageFull)
    }
}
