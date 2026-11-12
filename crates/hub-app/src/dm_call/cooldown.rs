//! US-04: how long a peer waits before ringing this device again after a
//! declined or missed ring.
//!
//! A decline holds the peer off for 60 s, doubling per consecutive decline
//! up to 15 min; a missed ring adds 30 s, doubling up to 5 min. A connected
//! call, or an hour without a ring, forgets the peer. The callee enforces it
//! (a ring inside it is answered `DECLINE` before `RINGING`, before any
//! notification); the caller keeps the same book for the peers it calls, so
//! it says "declined, try later" without dialing.
//!
//! The book lives in memory: a restart forgets it, which an abusive caller
//! cannot cause, and it holds only contacts (a ring is admitted from an
//! accepted contact only), each forgotten an hour after its last ring.

use std::{collections::HashMap, time::Duration};

use hub_core::ids::AccountId;
use tokio::time::Instant;

const DECLINE_BASE: Duration = Duration::from_secs(60);
const DECLINE_MAX: Duration = Duration::from_secs(15 * 60);
const MISS_BASE: Duration = Duration::from_secs(30);
const MISS_MAX: Duration = Duration::from_secs(5 * 60);
/// A peer without a ring this long starts over.
const FORGET_AFTER: Duration = Duration::from_secs(60 * 60);

/// What ended a ring, for the book.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum RingEnd {
    Declined,
    Missed,
    /// The callee was cooling down: hold off one decline's base, without
    /// another doubling (the caller's side only).
    TryLater,
}

#[derive(Default)]
pub(super) struct RingCooldowns {
    peers: HashMap<AccountId, PeerCooldown>,
}

struct PeerCooldown {
    until: Instant,
    declines: u32,
    misses: u32,
    last_ring: Instant,
}

impl RingCooldowns {
    /// A ring with `peer` now: `Some(until)` while `peer` still cools down.
    /// Counts as a ring for the hour after which the peer is forgotten.
    pub(super) fn ring(&mut self, peer: AccountId, now: Instant) -> Option<Instant> {
        self.forget_stale(now);
        let cooldown = self.peers.get_mut(&peer)?;
        cooldown.last_ring = now;
        (cooldown.until > now).then_some(cooldown.until)
    }

    /// Records how a ring with `peer` ended.
    pub(super) fn ended(&mut self, peer: AccountId, end: RingEnd, now: Instant) {
        self.forget_stale(now);
        let cooldown = self.peers.entry(peer).or_insert(PeerCooldown {
            until: now,
            declines: 0,
            misses: 0,
            last_ring: now,
        });
        cooldown.last_ring = now;
        let hold = match end {
            RingEnd::Declined => {
                cooldown.declines = cooldown.declines.saturating_add(1);
                doubled(DECLINE_BASE, cooldown.declines, DECLINE_MAX)
            }
            RingEnd::Missed => {
                cooldown.misses = cooldown.misses.saturating_add(1);
                doubled(MISS_BASE, cooldown.misses, MISS_MAX)
            }
            RingEnd::TryLater => DECLINE_BASE,
        };
        cooldown.until = cooldown.until.max(now + hold);
    }

    /// A connected call, or this device calling `peer` itself: forgets it.
    pub(super) fn forget(&mut self, peer: AccountId) {
        self.peers.remove(&peer);
    }

    fn forget_stale(&mut self, now: Instant) {
        self.peers
            .retain(|_, cooldown| now.duration_since(cooldown.last_ring) < FORGET_AFTER);
    }
}

/// `base`, doubled for each step after the first, at most `max`.
fn doubled(base: Duration, step: u32, max: Duration) -> Duration {
    let doublings = step.saturating_sub(1).min(16);
    base.saturating_mul(1 << doublings).min(max)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn peer() -> AccountId {
        AccountId::from_bytes([7; 32])
    }

    #[test]
    fn declines_double_to_fifteen_minutes_and_misses_to_five() {
        let declines: Vec<_> = (1..=6)
            .map(|step| doubled(DECLINE_BASE, step, DECLINE_MAX).as_secs())
            .collect();
        assert_eq!(declines, [60, 120, 240, 480, 900, 900]);
        let misses: Vec<_> = (1..=6)
            .map(|step| doubled(MISS_BASE, step, MISS_MAX).as_secs())
            .collect();
        assert_eq!(misses, [30, 60, 120, 240, 300, 300]);
    }

    #[test]
    fn an_hour_without_a_ring_forgets_the_peer() {
        let start = Instant::now();
        let mut book = RingCooldowns::default();
        book.ended(peer(), RingEnd::Declined, start);
        assert!(book.ring(peer(), start + Duration::from_secs(59)).is_some());
        assert!(book.ring(peer(), start + Duration::from_secs(60)).is_none());
        let later = start + Duration::from_secs(60) + FORGET_AFTER;
        assert!(book.ring(peer(), later).is_none());
        book.ended(peer(), RingEnd::Declined, later);
        assert_eq!(
            book.ring(peer(), later),
            Some(later + DECLINE_BASE),
            "the doubling started over"
        );
    }
}
