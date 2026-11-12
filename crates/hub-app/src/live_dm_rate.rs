//! US-03: a per-contact token bucket on live DM ingress.
//!
//! An accepted contact's DM items (messages, replies, files, edits, reactions and deletes) over
//! a live link spend one token each from a bucket of [`BURST`] that refills [`REFILL_PER_SEC`]
//! a second. A packet that finds the bucket empty is deferred, never dropped: it is refused
//! without a receipt, so the sender's outbox keeps it and retries it later. Mailbox redelivery
//! is not metered (it is already paced by the poll). This is a cap against floods: a person
//! typing never meets it.
//!
//! Only contacts this device accepted get a bucket (it is charged after the contact check), so
//! the book is bounded by the contact list; a full bucket is dropped as it is no longer needed.

use std::{
    collections::HashMap,
    sync::{Mutex, PoisonError},
};

use hub_core::ids::AccountId;

/// The DM items a contact may send at once.
pub(crate) const BURST: u64 = 30;
/// The tokens a contact's bucket regains each second.
pub(crate) const REFILL_PER_SEC: u64 = 2;
const MS_PER_TOKEN: u64 = 1_000 / REFILL_PER_SEC;
/// Full buckets are forgotten once the book holds this many.
const PRUNE_AT: usize = 64;

#[derive(Default)]
pub(crate) struct LiveDmRate {
    /// Per (local account, contact): the time at which the bucket is full again, in Unix ms.
    /// The bucket holds `BURST - (full_at - now) / MS_PER_TOKEN` tokens (a GCRA).
    full_at_ms: Mutex<HashMap<(AccountId, AccountId), u64>>,
}

impl LiveDmRate {
    /// Spends one token of `contact`'s bucket at `now_ms`; `false` when it is empty.
    pub(crate) fn admit(&self, local: AccountId, contact: AccountId, now_ms: u64) -> bool {
        let mut buckets = self
            .full_at_ms
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if buckets.len() >= PRUNE_AT {
            buckets.retain(|_, full_at| *full_at > now_ms);
        }
        let full_at = buckets.get(&(local, contact)).copied().unwrap_or(now_ms);
        let next = full_at.max(now_ms) + MS_PER_TOKEN;
        if next - now_ms > BURST * MS_PER_TOKEN {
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
        let start = 1_000_000;
        for _ in 0..BURST {
            assert!(rate.admit(local, contact, start));
        }
        assert!(!rate.admit(local, contact, start), "the 31st waits");
        assert!(
            rate.admit(local, other, start),
            "each contact has its own bucket"
        );
        assert!(!rate.admit(local, contact, start + MS_PER_TOKEN - 1));
        assert!(rate.admit(local, contact, start + MS_PER_TOKEN));
        assert!(!rate.admit(local, contact, start + MS_PER_TOKEN));
        // A full bucket is the same as a fresh one.
        let full = start + MS_PER_TOKEN + BURST * MS_PER_TOKEN;
        for _ in 0..BURST {
            assert!(rate.admit(local, contact, full));
        }
        assert!(!rate.admit(local, contact, full));
    }
}
