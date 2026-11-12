//! US-03: a per-contact token bucket on live DM ingress.
//!
//! An accepted contact's DM items (messages, replies, files, edits, reactions and deletes) over
//! a live link spend one token each from a bucket of [`BURST`] that refills [`REFILL_PER_SEC`]
//! a second. A packet that finds the bucket empty is deferred, never dropped: it is refused
//! without a receipt, so the sender's outbox keeps it and retries it later. Mailbox redelivery
//! is not metered (it is already paced by the poll), so a backlog after an offline spell is
//! delayed, not lost. This is a cap against floods: a person typing never meets it.
//!
//! The bucket runs on the monotonic clock (F5): a wall-clock step never refills or drains it.
//! Only contacts this device accepted get a bucket (it is charged after the contact check), so
//! the book is bounded by the contact list; a full bucket is dropped as it is no longer needed.

use std::{
    collections::HashMap,
    sync::{Mutex, PoisonError},
    time::Duration,
};

use hub_core::ids::AccountId;
use tokio::time::Instant;

/// The DM items a contact may send at once.
pub(crate) const BURST: u32 = 30;
/// The tokens a contact's bucket regains each second.
pub(crate) const REFILL_PER_SEC: u32 = 2;
const PER_TOKEN: Duration = Duration::from_millis(1_000 / REFILL_PER_SEC as u64);
/// Full buckets are forgotten once the book holds this many.
const PRUNE_AT: usize = 64;

#[derive(Default)]
pub(crate) struct LiveDmRate {
    /// Per (local account, contact): when the bucket is full again. It holds
    /// `BURST - (full_at - now) / PER_TOKEN` tokens (a GCRA).
    full_at: Mutex<HashMap<(AccountId, AccountId), Instant>>,
}

impl LiveDmRate {
    /// Spends one token of `contact`'s bucket at `now`; `false` when it is empty.
    pub(crate) fn admit(&self, local: AccountId, contact: AccountId, now: Instant) -> bool {
        let mut buckets = self.full_at.lock().unwrap_or_else(PoisonError::into_inner);
        if buckets.len() >= PRUNE_AT {
            buckets.retain(|_, full_at| *full_at > now);
        }
        let full_at = buckets.get(&(local, contact)).copied().unwrap_or(now);
        let next = full_at.max(now) + PER_TOKEN;
        if next.duration_since(now) > PER_TOKEN * BURST {
            return false;
        }
        buckets.insert((local, contact), next);
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_burst_of_thirty_then_two_a_second() {
        let rate = LiveDmRate::default();
        let (local, contact) = (
            AccountId::from_bytes([1; 32]),
            AccountId::from_bytes([2; 32]),
        );
        let other = AccountId::from_bytes([3; 32]);
        let start = Instant::now();
        for _ in 0..BURST {
            assert!(rate.admit(local, contact, start));
        }
        assert!(!rate.admit(local, contact, start), "the 31st waits");
        assert!(
            rate.admit(local, other, start),
            "each contact has its own bucket"
        );
        let almost = start + PER_TOKEN - Duration::from_millis(1);
        assert!(!rate.admit(local, contact, almost));
        assert!(rate.admit(local, contact, start + PER_TOKEN));
        assert!(!rate.admit(local, contact, start + PER_TOKEN));
        // A full bucket is the same as a fresh one.
        let full = start + PER_TOKEN + PER_TOKEN * BURST;
        for _ in 0..BURST {
            assert!(rate.admit(local, contact, full));
        }
        assert!(!rate.admit(local, contact, full));
    }
}
