//! Durable source-chain, document, inbox, and outbox storage.

mod data_dir;
mod db;
mod error;
mod governance;
mod migration;
mod outbox;
mod schema;
mod source_log;
mod vault;

pub use data_dir::{DataDir, HUB_DATA_DIR_ENV};
pub use db::Store;
pub use error::{StoreError, StoreResult};
pub use governance::{
    GovernanceRepository, GovernanceStoreError, MAX_GOVERNANCE_FRONTIER, MAX_GOVERNANCE_OPERATIONS,
};
pub use migration::CURRENT_SCHEMA_VERSION;
pub use outbox::{
    OutboxAllocation, OutboxDelivery, OutboxRepository, OutboxState, OutboxStoreError,
    SenderSelector,
};
pub use source_log::{SourceHead, SourcePage, SourceRepository, SourceSelector, SourceStoreError};
pub use vault::{VaultAccessError, VaultKey, VaultRepository, VaultSnapshot};

pub const CRATE_ROLE: &str = "durable logs, documents, inbox, and outbox boundary";
