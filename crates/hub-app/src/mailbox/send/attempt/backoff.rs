//! Per-copy retry pacing for contact mailbox attempts (tester log 2026-12-05: one copy the
//! mailbox never stored was retried every 5 s for two days).
//!
//! A copy whose attempt stored nothing waits a capped, jittered doubling before its next one;
//! a stored copy forgets its failures, and so does every copy once the device's network or
//! foreground changes ([`SendBackoff::clear`]). One entry per copy that is failing now: a copy
//! leaves the book when it is stored or given up, so the book never holds more than the
//! account's open send rows.
use hub_store::mailbox::send_intent::SendKey;
use std::{collections::BTreeMap, sync::Mutex, time::Duration};

/// The wait after a copy's first failed attempt.
pub(crate) const SEND_RETRY_FIRST: Duration = Duration::from_secs(2);
/// The longest wait between two attempts of one failing copy.
pub(crate) const SEND_RETRY_CAP: Duration = Duration::from_secs(5 * 60);
/// How long a copy whose message already reached its recipient may keep failing before its
/// optional protection ends as incomplete; a copy still carrying an undelivered message runs
/// to its own deadline instead.
pub(crate) const SOFT_PROTECTION_GIVE_UP_MS: u64 = 24 * 60 * 60 * 1000;

/// One failing copy's run of failed attempts.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct SendFailures {
    /// Failed attempts since the copy was last stored or the network last changed.
    pub(crate) count: u32,
    /// Corrected time of the run's first failure.
    pub(crate) since_ms: u64,
}

/// The account's failing copies.
#[derive(Default)]
pub struct SendBackoff {
    failing: Mutex<BTreeMap<SendKey, SendFailures>>,
}

impl SendBackoff {
    fn with<T>(&self, change: impl FnOnce(&mut BTreeMap<SendKey, SendFailures>) -> T) -> T {
        change(
            &mut self
                .failing
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner),
        )
    }

    /// How long a lost result of `key`'s next attempt waits before the copy is tried again.
    pub(crate) fn retry_delay(&self, key: SendKey) -> Duration {
        let failures = self.with(|failing| failing.get(&key).map_or(0, |run| run.count));
        crate::backoff::jittered(SEND_RETRY_FIRST, SEND_RETRY_CAP, failures.saturating_add(1))
    }

    /// `key`'s attempt stored nothing; its run so far.
    pub(crate) fn failed(&self, key: SendKey, now_ms: u64) -> SendFailures {
        self.with(|failing| {
            let run = failing.entry(key).or_insert(SendFailures {
                count: 0,
                since_ms: now_ms,
            });
            run.count = run.count.saturating_add(1);
            *run
        })
    }

    /// `key` is stored, or its work ended: it starts afresh.
    pub(crate) fn settled(&self, key: SendKey) {
        self.with(|failing| failing.remove(&key));
    }

    /// The device's network or foreground changed: every copy may get through now.
    pub(crate) fn clear(&self) {
        self.with(BTreeMap::clear);
    }

    /// Copies failing now.
    #[cfg(test)]
    pub(crate) fn len(&self) -> usize {
        self.with(|failing| failing.len())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use hub_core::{
        ids::{AccountId, DeliveryId},
        mailbox::copy::InnerKind,
    };

    fn key(id: u8) -> SendKey {
        SendKey {
            account: AccountId::from_bytes([1; 32]),
            logical_id: DeliveryId::from_bytes([id; 16]),
            revision: 0,
            kind: InnerKind::PACKET,
        }
    }

    #[test]
    fn a_failing_copy_backs_off_to_the_cap_and_a_stored_one_starts_over() {
        let book = SendBackoff::default();
        assert!(book.retry_delay(key(1)) <= SEND_RETRY_FIRST);
        for attempt in 1..=40_u32 {
            let run = book.failed(key(1), 1_000);
            assert_eq!(run.count, attempt);
            assert_eq!(run.since_ms, 1_000, "the run keeps its first failure");
        }
        let waits: Vec<_> = (0..32).map(|_| book.retry_delay(key(1))).collect();
        assert!(waits.iter().all(|wait| *wait <= SEND_RETRY_CAP));
        assert!(waits.iter().all(|wait| *wait >= SEND_RETRY_CAP / 2));
        assert!(book.retry_delay(key(2)) <= SEND_RETRY_FIRST, "per copy");
        book.settled(key(1));
        assert!(book.retry_delay(key(1)) <= SEND_RETRY_FIRST);
        assert_eq!(book.len(), 0);
    }

    #[test]
    fn many_failed_attempts_keep_one_entry_per_copy_and_a_network_change_clears_them() {
        let book = SendBackoff::default();
        for attempt in 0..10_000_u64 {
            for copy in 0..3 {
                book.failed(key(copy), attempt);
            }
        }
        assert_eq!(book.len(), 3);
        book.clear();
        assert_eq!(book.len(), 0);
        assert!(book.retry_delay(key(0)) <= SEND_RETRY_FIRST);
    }
}
