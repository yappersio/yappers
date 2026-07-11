//! Durable source-chain, document, inbox, and outbox storage.

mod activity;
mod backup;
mod data_dir;
mod db;
mod documents;
mod error;
mod governance;
mod inbox;
mod migration;
mod outbox;
mod schema;
mod source_log;
mod vault;

pub use data_dir::{DataDir, HUB_DATA_DIR_ENV};
pub use db::Store;
pub use documents::{
    CheckpointSnapshot, DocumentRepository, DocumentSnapshot, DocumentStoreError, DocumentSummary,
    MAX_CHECKPOINT_BYTES, MAX_DOCUMENT_BYTES, MAX_DOCUMENTS,
};
pub use error::{StoreError, StoreResult};
pub use governance::{
    GovernancePage, GovernanceRepository, GovernanceStoreError, MAX_GOVERNANCE_FRONTIER,
    MAX_GOVERNANCE_OPERATIONS,
};
pub use inbox::{
    InboxProcessingClaim, InboxReceiveContext, InboxReceiveKind, InboxReceiveOutcome,
    InboxRepository, InboxStoreError, ReplaySnapshot,
};
pub use migration::CURRENT_SCHEMA_VERSION;
pub use outbox::{
    OutboxAllocation, OutboxAttempt, OutboxDelivery, OutboxRepository, OutboxState, OutboxStatus,
    OutboxStoreError, SenderSelector,
};
pub use source_log::{
    SourceCatalogEntry, SourceCatalogPage, SourceHead, SourcePage, SourceRepository,
    SourceSelector, SourceStoreError,
};
pub use vault::{VaultAccessError, VaultKey, VaultRepository, VaultSnapshot};

pub const CRATE_ROLE: &str = "durable logs, documents, inbox, and outbox boundary";
pub use activity::{
    ActivityRecord, ActivityRepository, ActivityStoreError, MAX_ACTIVITY_BYTES,
    MAX_ACTIVITY_RECORDS_PER_ACCOUNT, MAX_RECENT_ACTIVITY,
};
