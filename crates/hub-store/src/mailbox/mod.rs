//! Mailbox client repositories in the application database; I02/I03 effects use
//! the same durable transaction as history and the existing inbox reducer.

#![deny(missing_docs)]
#![deny(warnings)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

mod abandon;
pub(crate) use abandon::abandon_in_write;
mod error;
pub(crate) mod initial_setup;
mod scan_cursor;
pub(crate) mod schema;

pub use error::{MailboxError, MailboxPool, MailboxResult};
pub use scan_cursor::MailboxScanCursor;

/// Durable foreground authority/recovery acquisition allowances.
pub mod acquisition;
/// Current signed control and shared accepted-governance authority.
pub mod control;
/// Durable later-store targets and current own-device slot proposals.
pub mod enrollment;
/// Nonconsuming scan hints and retained unsupported response evidence.
pub mod fetch_state;
/// Shared inbox/history acceptance and independent per-store ACK work.
pub mod inbox_state;
/// Authenticated own-account history using the shared archive transaction.
pub mod own_history;
/// Bounded proof-preserving house parking and atomic semantic replay.
pub mod parked;
/// Separate missing-key and authority-evidence quarantine.
pub mod quarantine;
/// Optional authenticated delivery/read receipt obligations.
pub mod receipt_intent;
/// First-contact staging and latest-authority control completion.
pub mod requests;
/// Exact encrypted record staging and bounded recovery cleanup.
pub mod restore;
/// Compact sends and exact frozen Inner/header/seed material.
pub mod send_intent;
/// Bounded attended provider checks and paced per-friend ticket work.
pub mod switching;
/// Bounded exact state staging across authenticated own-account DeviceSync sessions.
pub mod sync_state;
/// Latest-authority contact ticket installation and bounded point lookup.
pub mod tickets;
/// Bounded oldest-first own-history protection candidates and persistence.
pub mod topup;

/// A mailbox repository borrowing the application's generation-aware store.
/// It owns no database, worker, listener or background timer.
#[derive(Clone, Copy)]
pub struct MailboxRepository<'a> {
    pub(super) store: &'a crate::Store,
}

impl crate::Store {
    /// Borrows the current mailbox repositories; no cached raw database survives
    /// a store reopen. Mutations return only after their durable commit.
    pub fn mailbox(&self) -> MailboxRepository<'_> {
        MailboxRepository { store: self }
    }
}

/// Deterministic isolated fixtures available only to tests and existing test-support builds.
#[cfg(any(test, feature = "test-support"))]
pub mod test_support;
