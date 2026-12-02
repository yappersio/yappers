//! Synchronous mailbox custody with explicit durable transaction boundaries.
//!
//! This crate owns database keys, resource accounting and crash recovery. It has
//! no async runtime, listener or network transport. Every acceptance follows an
//! Immediate commit; actor authority is rechecked at each operation (I01, I04).

#![deny(missing_docs)]
#![deny(clippy::unwrap_used, clippy::expect_used)]
#![deny(clippy::panic, clippy::indexing_slicing)]

mod activity;
mod audit;
mod authentication;
mod authority;
mod backend;
mod capacity;
mod clock;
mod compaction;
mod config;
mod control;
pub(crate) mod counters;
mod data;
mod db;
mod dormancy;
mod error;
mod eviction;
mod expiry;
mod fair;
mod grants;
mod group;
mod inbox;
mod order;
mod orphans;
mod policy;
mod pools;
mod put;
mod quarantine;
mod quota;
mod rate;
mod reclaim;
mod records;
mod request_pool;
mod request_put;
mod request_work;
mod scheduling;
pub(crate) mod schema;
mod signup;
mod slot_counts;
mod slots;
mod standing;
mod statistics;
pub use statistics::Statistics;
#[cfg(feature = "swarm-hooks")]
mod swarm;
#[cfg(feature = "swarm-hooks")]
pub use swarm::SwarmCopy;
pub(crate) mod tables;
mod transaction;
mod types;
mod wake;
mod work_floor;

pub use clock::{ClockHealth, ClockSample};
pub use config::StoreConfig;
pub use db::Store;
pub use error::{Result, StoreError};
pub use hub_core::mailbox::inbox::AckDisposition;
pub use types::{
    Actor, ControlDigest, Incarnation, PendingPage, RecordPage, RequestContext, StoreCommit,
    StoredBody,
};

pub use wake::WakeDispatch;

pub use group::{
    MAX_GROUP_BYTES, MAX_GROUP_DELAY_MS, MAX_GROUP_MUTATIONS, MutationReply, MutationRequest,
    ReadyMutation,
};
pub use request_work::{VerifiedWork, WorkToVerify};
pub use scheduling::{MaintenanceCursor, MaintenanceOutcome};
pub use signup::SignupOptions;
#[cfg(test)]
mod test_support;

pub use compaction::{CompactionPressure, CompactionReport};

pub use capacity::CapacityProbe;
#[cfg(test)]
mod startup_tests;
#[cfg(test)]
mod test_hooks;

#[cfg(test)]
mod crash_tests;

#[cfg(test)]
mod fault_tests;

#[cfg(test)]
mod model_tests;
