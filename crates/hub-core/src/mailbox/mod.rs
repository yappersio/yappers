//! Mailbox contracts, bounded canonical bodies and pure validation.
//!
//! No storage or network effects occur here. Nested bodies retain exact canonical
//! bytes and house extension regions (I01, I21, I34).

#![deny(missing_docs)]
#![deny(warnings)]
#![deny(clippy::unwrap_used, clippy::expect_used)]
#![deny(clippy::panic, clippy::indexing_slicing)]

pub(crate) mod macros;
pub(crate) use macros::mailbox_body;

/// Allocation-bound public grant and first-contact identifiers.
pub mod allocation_binding;
/// Portable author evidence and bounded authority snapshots.
pub mod authority;
/// Small pairing credentials and later-enrollment possession proofs.
pub mod bootstrap;
/// Immutable plaintext and padded encrypted copies.
pub mod copy;
/// Canonical dispatch for all registered request and reply shapes.
pub mod dispatch;
/// Typed protocol error registry.
pub mod error;
/// Typed payload classification that preserves the enclosing operation and request ID.
pub mod frame_decode;
/// Deterministic commitments over complete current and revoked grant decisions.
pub mod grant_digest;
/// Exact-byte grant convergence with explicit revision conflicts and lifetime bounds.
pub mod grant_merge;
/// Exact ordinary and authority-read grant state.
pub mod grants;
/// Fixed-width mailbox identifiers and open numeric codes.
pub mod ids;
/// Pending, retrieval and per-slot acknowledgement contracts.
pub mod inbox;
/// Bounded inspection for authenticating future application kinds before parking.
pub mod inspect;
pub(crate) mod limits;
mod nested_proof;
/// Frame registry and exact operation size ceilings.
pub mod ops;
/// Certified plans, root rosters and signup request bodies.
pub mod provisioning;
/// Optional per-item persistence and read receipts.
pub mod receipt;
/// Canonical recovery/authority plaintext framing with bounded governance pages.
pub mod record_stream;
/// Paged record publication and recovery metadata.
pub mod records;
/// Bounded operation response bodies.
pub mod replies;
/// First-contact request, discovery and ticket exchange bodies.
pub mod request;
/// Bounded request bodies for all eighteen operations.
pub mod requests;
/// Pinned service descriptor, catalog and introduction bodies.
pub mod service;
/// Pure canonical persistence rows; database transactions belong to the store crate.
pub mod storage_types;
/// Exact sibling mailbox state and bounded state pages.
pub mod sync_types;
/// Contact tickets and root-certified device keys.
pub mod ticket;
/// Unambiguous signature and derivation transcripts.
pub mod transcript;
mod validation;
/// Separate invitation and work admission bodies.
pub mod work;

#[cfg(test)]
mod control_tests;
#[cfg(test)]
mod operation_bounds_tests;
#[cfg(test)]
mod operation_tests;
#[cfg(test)]
mod reply_tests;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod validation_tests;
#[cfg(test)]
mod wire_budget_tests;

#[cfg(test)]
mod registry_tests;
