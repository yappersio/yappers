//! US-03: a per-contact rate on live DM ingress.
//!
//! An accepted contact's DM items (messages, replies, files, edits, reactions and deletes) over
//! a live link spend one token each from a bucket of [`BURST`] that refills [`REFILL_PER_SEC`]
//! a second, and their ciphertext bytes spend from a one-hour sliding window of
//! [`BYTE_LIMIT`]. A packet that finds either limit reached is deferred, never dropped: it is
//! refused without a receipt, so the sender's outbox keeps it and retries it later. Mailbox
//! redelivery is not metered (it is already paced by the poll), so a backlog after an offline
//! spell is delayed, not lost. This is a cap against floods: a person typing, or a friend sharing
//! hundreds of photos in a day, never meets the byte window.
//!
//! The bucket runs on the monotonic clock (F5): a wall-clock step never refills or drains it.
//! Only contacts this device accepted get a bucket (it is charged after the contact check), so
//! the book is bounded by the contact list; a full bucket is dropped as it is no longer needed.

use std::{
    collections::{HashMap, VecDeque},
    sync::{Mutex, PoisonError},
    time::Duration,
};

use hub_core::ids::AccountId;
use tokio::time::Instant;

/// The DM items a contact may send at once.
pub(crate) const BURST: u32 = 30;
/// The tokens a contact's bucket regains each second.
pub(crate) const REFILL_PER_SEC: u32 = 2;
/// The ciphertext bytes a contact may send in one sliding window. Sixteen KiB messages at the
/// two-a-second item pace take about an hour to reach it; a normal heavy day stays far below.
pub(crate) const BYTE_WINDOW: Duration = Duration::from_secs(60 * 60);
/// See [`BYTE_WINDOW`].
pub(crate) const BYTE_LIMIT: u64 = 64 * 1024 * 1024;
const PER_TOKEN: Duration = Duration::from_millis(1_000 / REFILL_PER_SEC as u64);
/// Full buckets are forgotten once the book holds this many.
const PRUNE_AT: usize = 64;

#[derive(Default)]
struct ByteWindow {
    samples: VecDeque<(Instant, u64)>,
    total: u64,
}

impl ByteWindow {
    fn prune(&mut self, now: Instant) {
        while let Some((at, bytes)) = self.samples.front().copied() {
            if at + BYTE_WINDOW <= now {
                self.samples.pop_front();
                self.total = self.total.saturating_sub(bytes);
            } else {
                break;
            }
        }
    }

    fn allows(&self, bytes: u64) -> bool {
        self.total.saturating_add(bytes) <= BYTE_LIMIT
    }

    fn charge(&mut self, bytes: u64, now: Instant) {
        self.samples.push_back((now, bytes));
        self.total = self.total.saturating_add(bytes);
    }
}

#[derive(Default)]
struct Book {
    /// Per (local account, contact): when the item bucket is full again. It holds
    /// `BURST - (full_at - now) / PER_TOKEN` tokens (a GCRA).
    full_at: HashMap<(AccountId, AccountId), Instant>,
    /// Per (local account, contact): the ciphertext bytes of the last hour.
    bytes: HashMap<(AccountId, AccountId), ByteWindow>,
}

#[derive(Default)]
pub(crate) struct LiveDmRate {
    book: Mutex<Book>,
}

impl LiveDmRate {
    /// Spends one item token and `bytes` of `contact`'s window at `now`; `false` when either is
    /// exhausted, in which case nothing is charged and the sender retries.
    pub(crate) fn admit(
        &self,
        local: AccountId,
        contact: AccountId,
        bytes: u64,
        now: Instant,
    ) -> bool {
        let mut book = self.book.lock().unwrap_or_else(PoisonError::into_inner);
        if book.full_at.len() >= PRUNE_AT {
            book.full_at.retain(|_, full_at| *full_at > now);
        }
        if book.bytes.len() >= PRUNE_AT {
            for window in book.bytes.values_mut() {
                window.prune(now);
            }
            book.bytes.retain(|_, window| !window.samples.is_empty());
        }
        let key = (local, contact);
        let full_at = book.full_at.get(&key).copied().unwrap_or(now);
        let next = full_at.max(now) + PER_TOKEN;
        if next.duration_since(now) > PER_TOKEN * BURST {
            return false;
        }
        let window = book.bytes.entry(key).or_default();
        window.prune(now);
        if !window.allows(bytes) {
            return false;
        }
        window.charge(bytes, now);
        book.full_at.insert(key, next);
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pair() -> (AccountId, AccountId) {
        (
            AccountId::from_bytes([1; 32]),
            AccountId::from_bytes([2; 32]),
        )
    }

    #[test]
    fn a_burst_of_thirty_then_two_a_second() {
        let rate = LiveDmRate::default();
        let (local, contact) = pair();
        let other = AccountId::from_bytes([3; 32]);
        let start = Instant::now();
        for _ in 0..BURST {
            assert!(rate.admit(local, contact, 0, start));
        }
        assert!(!rate.admit(local, contact, 0, start), "the 31st waits");
        assert!(
            rate.admit(local, other, 0, start),
            "each contact has its own bucket"
        );
        let almost = start + PER_TOKEN - Duration::from_millis(1);
        assert!(!rate.admit(local, contact, 0, almost));
        assert!(rate.admit(local, contact, 0, start + PER_TOKEN));
        assert!(!rate.admit(local, contact, 0, start + PER_TOKEN));
        // A full bucket is the same as a fresh one.
        let full = start + PER_TOKEN + PER_TOKEN * BURST;
        for _ in 0..BURST {
            assert!(rate.admit(local, contact, 0, full));
        }
        assert!(!rate.admit(local, contact, 0, full));
    }

    /// A burst over the byte window is deferred without loss, and the same packet is accepted
    /// once the window has passed.
    #[test]
    fn a_byte_burst_is_deferred_and_arrives_after_the_window() {
        let rate = LiveDmRate::default();
        let (local, contact) = pair();
        let start = Instant::now();
        let chunk = BYTE_LIMIT / 8;
        for _ in 0..8 {
            assert!(rate.admit(local, contact, chunk, start));
        }
        assert!(
            !rate.admit(local, contact, chunk, start),
            "one more byte waits for the sender's retry"
        );
        assert!(
            rate.admit(
                local,
                contact,
                chunk,
                start + BYTE_WINDOW + Duration::from_millis(1)
            ),
            "the retry lands after the window"
        );
    }

    /// Hundreds of photos in a day, each a multi-megabyte packet, never hit a normal friend's
    /// window.
    #[test]
    fn a_heavy_but_normal_friend_is_never_refused() {
        let rate = LiveDmRate::default();
        let (local, contact) = pair();
        let start = Instant::now();
        let day = Duration::from_secs(24 * 60 * 60);
        let messages = 300_u32;
        let step = day / messages;
        for index in 0..messages {
            assert!(
                rate.admit(local, contact, 2 * 1024 * 1024, start + step * index),
                "message {index}"
            );
        }
    }
}
