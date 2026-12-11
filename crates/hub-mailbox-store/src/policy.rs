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
/// Unread stranger requests one allocation holds at once. Room for a large
/// circle: each requester is bounded by its own budget (`work_floor.rs`),
/// not by a share of this.
#[cfg(not(test))]
pub(crate) const PUBLIC_POOL_ITEMS: u32 = 256;
/// Tests fill a smaller pool so filling it needs no slow work.
#[cfg(test)]
pub(crate) const PUBLIC_POOL_ITEMS: u32 = 64;
/// Unread invitation requests one allocation holds at once.
pub(crate) const INVITATION_POOL_ITEMS: u32 = 64;
/// Resident bytes of `items` fixed-class (4 KiB) requests with their metadata.
pub(crate) fn pool_bytes(items: u32) -> u64 {
    u64::from(items) * (4096 + crate::quota::RESIDENT_OVERHEAD)
}
/// Message wake coalescing interval.
pub(crate) const MESSAGE_WAKE_DELAY_MS: u64 = 3_000;
/// Maximum lifetime of a coalesced wake, including retries.
pub(crate) const WAKE_DEADLINE_MS: u64 = 120_000;
/// Maximum dispatch lease before another bounded attempt can proceed.
pub(crate) const WAKE_LEASE_MS: u64 = 5_000;

/// MBX-12: how many UTC days after its admission a copy one device holds may be evicted for
/// quota although a sibling device has not fetched it yet: the sibling reconciles from the
/// holder device. Well inside the 15 days after which a silent device turns dormant.
///
/// bound: object -- one time window or age; nothing accumulates.
pub(crate) const HELD_SIBLING_WAIT_DAYS: u32 = 2;

/// Conservative maximum retention in this release, used for authority retirement.
///
/// bound: object -- one time window or age; nothing accumulates.
pub(crate) const MAX_RETENTION_DAYS: u16 = 30;
