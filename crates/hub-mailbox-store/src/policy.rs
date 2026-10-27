//! Store operating limits owned by docs/design/mailbox/abuse-and-capacity.md.
//! Wire maxima remain in hub-core; these bound local admission and maintenance.

/// Grant mutation batches per current slot and minute.
pub(crate) const GRANT_BATCHES_PER_MINUTE: u32 = 120;
/// New own-history items per current slot and minute.
pub(crate) const OWN_ITEMS_PER_MINUTE: u32 = 60;
/// Own-history ciphertext bytes per current slot and minute.
pub(crate) const OWN_BYTES_PER_MINUTE: u64 = 2 * 1024 * 1024;
/// New contact items per grant and minute.
pub(crate) const GRANT_ITEMS_PER_MINUTE: u32 = 120;
/// New ordinary items per allocation and minute.
pub(crate) const ALLOCATION_ITEMS_PER_MINUTE: u32 = 600;
/// Maximum new public requests per allocation and hour.
pub(crate) const PUBLIC_REQUESTS_PER_HOUR: u16 = 6;
/// Maximum new invitation requests per allocation and hour.
pub(crate) const INVITATION_REQUESTS_PER_HOUR: u16 = 32;
/// Message wake coalescing interval.
pub(crate) const MESSAGE_WAKE_DELAY_MS: u64 = 3_000;
/// Maximum lifetime of a coalesced wake, including retries.
pub(crate) const WAKE_DEADLINE_MS: u64 = 120_000;
/// Maximum dispatch lease before another bounded attempt can proceed.
pub(crate) const WAKE_LEASE_MS: u64 = 5_000;

/// Conservative maximum retention in this release, used for authority retirement.
pub(crate) const MAX_RETENTION_DAYS: u16 = 30;
