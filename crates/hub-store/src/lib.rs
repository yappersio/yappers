//! Durable source-chain, document, inbox, and outbox storage.

mod activity;
mod backup;
mod data_dir;
mod db;
mod documents;
mod error;
mod governance;
mod inbox;
mod manifest;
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
pub use error::{SourceMigrationQuota, StoreError, StoreResult};
pub use governance::{
    GovernancePage, GovernanceRepository, GovernanceStoreError, MAX_GOVERNANCE_BYTES_PER_ACCOUNT,
    MAX_GOVERNANCE_FRONTIER, MAX_GOVERNANCE_OPERATIONS, MAX_GOVERNANCE_PAGE_BYTES,
};
pub use inbox::{
    InboxProcessingClaim, InboxReceiveContext, InboxReceiveKind, InboxReceiveOutcome,
    InboxRepository, InboxStoreError, ReplaySnapshot,
};
pub use manifest::{
    MAX_MANIFEST_BYTES_PER_ACCOUNT, MAX_MANIFEST_CANDIDATE_BYTES_PER_ACCOUNT,
    MAX_MANIFEST_CANDIDATES_PER_ACCOUNT, MAX_MANIFEST_PAGE_RECORDS, MAX_MANIFESTS_PER_ACCOUNT,
    ManifestPage, ManifestPutOutcome, ManifestRepository, ManifestStoreError,
    TrustedManifestUsageSnapshot,
};
pub use migration::CURRENT_SCHEMA_VERSION;
pub use outbox::{
    OutboxAllocation, OutboxAttempt, OutboxDelivery, OutboxRepository, OutboxState, OutboxStatus,
    OutboxStoreError, SenderSelector,
};
pub use source_log::{
    LocalSourceRepository, MAX_SOURCE_BYTES_PER_ACCOUNT, MAX_SOURCE_OPERATIONS_PER_ACCOUNT,
    MAX_SOURCE_PAGE_BYTES, MAX_SOURCE_SELECTORS_PER_ACCOUNT, SourceCatalogEntry, SourceCatalogPage,
    SourceHead, SourcePage, SourceSelector, SourceStoreError, SourceUsageSnapshot,
};
pub use vault::{VaultAccessError, VaultKey, VaultRepository, VaultSnapshot};

pub const CRATE_ROLE: &str = "durable logs, documents, inbox, and outbox boundary";
pub use activity::{
    ActivityRecord, ActivityRepository, ActivityStoreError, MAX_ACTIVITY_BYTES,
    MAX_ACTIVITY_RECORDS_PER_ACCOUNT, MAX_RECENT_ACTIVITY,
};
