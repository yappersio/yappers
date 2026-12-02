//! Local storage accounting and policy shared by the app, the server CLI and
//! its `storage browse` TUI, and the bot MCP storage tools. See [`model`] for
//! the rules and [`scan`] for how this device is read.
//!
//! The stable core surface is deliberately small:
//!
//! - [`storage_snapshot`] is `storage_usage` and `storage_list`: one read of
//!   the account's files, Yapp state, usage by chat and by kind.
//! - [`prune_candidates`] is `storage_prune`: the oldest eligible rows for an
//!   age, chat, kind or size target; last copies are never returned.
//! - [`eviction_order`] and [`evict_to_limit`] are the automatic cache rule
//!   behind the existing content custody pass.
//! - [`StorageUnshareTarget`](hub_store::StorageUnshareTarget) and
//!   [`hub_store::StorageUnshareRepository`] are `storage_unshare`: per-file or
//!   per-chat "stop resharing" rows that grant nothing.
//!
//! A front end never deletes an entry itself. `StorageFile::can_delete` and the
//! scan's `last_known_holder` field are the shared last-copy gate.

mod model;
mod scan;

pub use model::{
    DEFAULT_YAPP_STORAGE_HOST_MAX_BYTES, StorageFile, StorageKind, StorageKindUsage, StoragePrune,
    StorageScope, StorageSnapshot, StorageTarget, StorageUsageRow, StorageYapp, YappQuotaDecision,
    evict_to_limit, eviction_order, prune_candidates, yapp_storage_quota,
};
pub use scan::{MAX_STORAGE_FILES, StorageScanError, storage_snapshot};
