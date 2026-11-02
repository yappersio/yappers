//! Internal canonical persistence boundaries, without database keys or transactions.
//!
//! These rows use u32 for the 32-slot bitmap and UTC-day counters, u64 for
//! sequence positions, charges and cursors, and E64 for every body. Signed
//! control children retain their exact original bytes. A decoded row alone
//! establishes no cryptographic authority and performs no store mutation.

/// Durable bounded authority and recovery acquisition allowances.
pub mod client_acquisition;
/// Outbox-owned visible live-only authoring outcomes.
pub mod client_availability;
/// Current owner control, accepted authority and compact revocation indexes.
pub mod client_control;
/// Later-store enrollment targets and bounded exact own-device proposals.
pub mod client_enrollment;
/// Nonconsuming client scan hints and bounded unsupported-response evidence.
pub mod client_fetch;
/// House outbox identity/retry metadata, without a second mailbox custody ledger.
pub mod client_outbox;
/// Exact future mailbox content with its original portable authority proof.
pub mod client_parked;
/// Authenticated client receive identities, ACKs, receipts and bounded quarantine.
pub mod client_receive;
/// Exact first-contact request intents and explicit authorized epoch variants.
pub mod client_request;
/// Bounded encrypted record staging and recovery progress.
pub mod client_restore;
/// Frozen client send identities, destinations and bounded local accounting.
pub mod client_send;
/// Restartable progress for bounded own-account mailbox state transfers.
pub mod client_sync;
/// Exact received contact tickets and local installation authority.
pub mod client_ticket;
/// Exact grant ownership, control counts and admission-rate buckets.
pub mod control_rows;
/// Mutable global and allocation resource counters with extension preservation.
pub mod counters;
/// Bounded copy metadata, usage, rates, wakes and maintenance progress.
pub mod data_rows;
/// Admission binding and accepted-roster rollback floor.
pub mod ledger;
/// Paged-record candidates, current pointers and bounded reclamation metadata.
pub mod record_rows;
/// Resident sealed-copy ownership, pending bits and holder evidence.
pub mod resident;
/// Private supersession metadata and fixed authority-retirement deadlines.
pub mod retirement;
/// Slot maintenance progress and retained signed control state.
pub mod slots;

#[cfg(test)]
mod tests;
