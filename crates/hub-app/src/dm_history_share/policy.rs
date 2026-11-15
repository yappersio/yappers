//! #182: the small policies that keep a share request from being a flood.

use std::{
    collections::HashMap,
    sync::{Mutex, PoisonError},
    time::Duration,
};

use hub_core::ids::AccountId;
use tokio::time::Instant;

/// A contact may send two requests at once, then one every ten minutes.
const BURST: u32 = 2;
const PER_REQUEST: Duration = Duration::from_secs(10 * 60);
/// Full buckets are forgotten once the book holds this many.
const PRUNE_AT: usize = 64;

/// A per-contact GCRA over incoming DM-history requests, its own instance beside the live-DM
/// rate. The limit is against a flood, not a person picking a range.
#[derive(Default)]
pub(crate) struct DmHistoryShareRate {
    full_at: Mutex<HashMap<(AccountId, AccountId), Instant>>,
}

impl DmHistoryShareRate {
    /// Spends one token of `contact`'s bucket at `now`; `false` when it is empty.
    pub(crate) fn admit(&self, local: AccountId, contact: AccountId, now: Instant) -> bool {
        let mut buckets = self.full_at.lock().unwrap_or_else(PoisonError::into_inner);
        if buckets.len() >= PRUNE_AT {
            buckets.retain(|_, full_at| *full_at > now);
        }
        let full_at = buckets.get(&(local, contact)).copied().unwrap_or(now);
        let next = full_at.max(now) + PER_REQUEST;
        if next.duration_since(now) > PER_REQUEST * BURST {
            return false;
        }
        buckets.insert((local, contact), next);
        true
    }

    /// Test-only: whether this contact has ever spent a token on this instance.
    #[cfg(test)]
    pub(crate) fn is_spent_for_test(&self, local: AccountId, contact: AccountId) -> bool {
        self.full_at
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .contains_key(&(local, contact))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_contact_may_ask_twice_then_once_every_ten_minutes() {
        let rate = DmHistoryShareRate::default();
        let (local, contact) = (
            AccountId::from_bytes([1; 32]),
            AccountId::from_bytes([2; 32]),
        );
        let start = Instant::now();
        assert!(rate.admit(local, contact, start));
        assert!(rate.admit(local, contact, start));
        assert!(!rate.admit(local, contact, start));
        assert!(!rate.admit(
            local,
            contact,
            start + PER_REQUEST - Duration::from_millis(1)
        ));
        assert!(rate.admit(local, contact, start + PER_REQUEST));
        assert!(!rate.admit(local, contact, start + PER_REQUEST));
    }
}
