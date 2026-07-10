//! Durable source-chain, document, inbox, and outbox storage.

mod data_dir;
mod db;
mod error;
mod migration;
mod schema;

pub use data_dir::{DataDir, HUB_DATA_DIR_ENV};
pub use db::Store;
pub use error::{StoreError, StoreResult};
pub use migration::CURRENT_SCHEMA_VERSION;

pub const CRATE_ROLE: &str = "durable logs, documents, inbox, and outbox boundary";
