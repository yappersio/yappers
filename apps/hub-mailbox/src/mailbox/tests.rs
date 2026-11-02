//! Socket-free integration exercises the current service, store, session and wire handlers.
#![allow(clippy::unwrap_used, clippy::indexing_slicing)]

pub(crate) mod fixture;
mod isolation;
mod operations;
mod pairing_offline;

mod pools;

mod requests;

mod push;

mod refusal_leases;

mod slow_readers;

mod log_privacy;
mod revocation;
pub(in crate::mailbox) mod work_isolation;
