//! US-04: how long a peer waits before ringing this device again after a
//! declined or missed ring.
//!
//! A decline holds the peer off for 60 s, doubling per consecutive decline
//! up to 15 min; a ring left unanswered until its timeout adds 30 s, doubling
//! up to 5 min. A ring its caller cancelled is an honest mistake until it is
//! the third in a row within 5 min (ring-and-cancel spam): only from then on
//! does each one count as a missed ring. The caller's own book never cools
//! down after its own cancel. A ring answered busy while this device is in
//! a DM call holds its caller off like a missed ring, so after the first busy
//! answer its next rings are refused until that hold or the call ends (L4).
//! A connected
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
/// Also the longest a sibling device's hold is taken for (F4).
pub(super) const DECLINE_MAX: Duration = Duration::from_secs(15 * 60);
const MISS_BASE: Duration = Duration::from_secs(30);
const MISS_MAX: Duration = Duration::from_secs(5 * 60);
/// The caller-cancelled ring in a row that starts counting as missed.
const CANCEL_STREAK: u32 = 3;
/// How close together those cancels must come.
const CANCEL_WINDOW: Duration = Duration::from_secs(5 * 60);
/// A peer without a ring this long starts over.
const FORGET_AFTER: Duration = Duration::from_secs(60 * 60);

/// What ended a ring, for the book.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum RingEnd {
    Declined,
    Missed,
    /// The caller cancelled the ring before its timeout (the callee's side).
    CallerCancelled,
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
    /// Caller-cancelled rings in a row, the first of them at `cancels_since`.
    cancels: u32,
    cancels_since: Instant,
    /// L4: rings answered busy during this device's current DM call, and
    /// until when they hold the peer off; both end with that call.
    busies: u32,
    busy_until: Option<Instant>,
    last_ring: Instant,
}

impl RingCooldowns {
    /// A ring with `peer` now: `Some(until)` while `peer` still cools down.
    /// Counts as a ring for the hour after which the peer is forgotten.
    pub(super) fn ring(&mut self, peer: AccountId, now: Instant) -> Option<Instant> {
        self.forget_stale(now);
        let cooldown = self.peers.get_mut(&peer)?;
        cooldown.last_ring = now;
        let until = cooldown
            .busy_until
            .map_or(cooldown.until, |busy| busy.max(cooldown.until));
        (until > now).then_some(until)
    }

    /// L4: a ring from `peer` was answered busy, as this device is in a DM
    /// call: each one holds the peer off like a missed ring (30 s, doubling
    /// up to 5 min), so after the first busy answer the next rings are
    /// refused before they ring, until the hold ends or the call does.
    pub(super) fn busy(&mut self, peer: AccountId, now: Instant) {
        self.forget_stale(now);
        let cooldown = self
            .peers
            .entry(peer)
            .or_insert_with(|| PeerCooldown::new(now));
        cooldown.last_ring = now;
        cooldown.busies = cooldown.busies.saturating_add(1);
        let until = now + doubled(MISS_BASE, cooldown.busies, MISS_MAX);
        cooldown.busy_until = Some(cooldown.busy_until.map_or(until, |busy| busy.max(until)));
    }

    /// L4: this device's DM call ended: what its busy answers held ends with it.
    pub(super) fn call_ended(&mut self) {
        for cooldown in self.peers.values_mut() {
            cooldown.busies = 0;
            cooldown.busy_until = None;
        }
    }

    /// Records how a ring with `peer` ended.
    pub(super) fn ended(&mut self, peer: AccountId, end: RingEnd, now: Instant) {
        self.forget_stale(now);
        let cooldown = self
            .peers
            .entry(peer)
            .or_insert_with(|| PeerCooldown::new(now));
        cooldown.last_ring = now;
        if end != RingEnd::CallerCancelled {
            cooldown.cancels = 0;
        }
        let hold = match end {
            RingEnd::Declined => {
                cooldown.declines = cooldown.declines.saturating_add(1);
                doubled(DECLINE_BASE, cooldown.declines, DECLINE_MAX)
            }
            RingEnd::Missed => cooldown.missed(),
            RingEnd::CallerCancelled => {
                if cooldown.cancels == 0
                    || now.duration_since(cooldown.cancels_since) > CANCEL_WINDOW
                {
                    cooldown.cancels = 0;
                    cooldown.cancels_since = now;
                }
                cooldown.cancels = cooldown.cancels.saturating_add(1);
                if cooldown.cancels < CANCEL_STREAK {
                    return;
                }
                cooldown.missed()
            }
            RingEnd::TryLater => DECLINE_BASE,
        };
        cooldown.until = cooldown.until.max(now + hold);
    }

    /// F4: a sibling device of this account refuses `peer` until `until`: this device holds
    /// it off as long, without counting another decline or miss.
    pub(super) fn hold_until(&mut self, peer: AccountId, until: Instant, now: Instant) {
        self.forget_stale(now);
        let cooldown = self
            .peers
            .entry(peer)
            .or_insert_with(|| PeerCooldown::new(now));
        cooldown.last_ring = now;
        cooldown.until = cooldown.until.max(until);
    }

    /// F4: every peer still held off after `now`, with when its hold ends.
    pub(super) fn holds(&self, now: Instant) -> impl Iterator<Item = (AccountId, Instant)> + '_ {
        self.peers
            .iter()
            .filter(move |(_, cooldown)| cooldown.until > now)
            .map(|(peer, cooldown)| (*peer, cooldown.until))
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

impl PeerCooldown {
    fn new(now: Instant) -> Self {
        Self {
            until: now,
            declines: 0,
            misses: 0,
            cancels: 0,
            cancels_since: now,
            busies: 0,
            busy_until: None,
            last_ring: now,
        }
    }

    /// One more missed ring: how long it holds the peer off.
    fn missed(&mut self) -> Duration {
        self.misses = self.misses.saturating_add(1);
        doubled(MISS_BASE, self.misses, MISS_MAX)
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
    fn only_the_third_cancel_in_a_row_within_5_minutes_counts() {
        let start = Instant::now();
        let mut book = RingCooldowns::default();
        book.ended(peer(), RingEnd::CallerCancelled, start);
        book.ended(peer(), RingEnd::CallerCancelled, start);
        assert!(
            book.ring(peer(), start).is_none(),
            "two cancels hold no one off"
        );
        let late = start + CANCEL_WINDOW + Duration::from_secs(1);
        book.ended(peer(), RingEnd::CallerCancelled, late);
        assert!(book.ring(peer(), late).is_none(), "the streak started over");
        book.ended(peer(), RingEnd::Declined, late);
        let after = late + DECLINE_BASE;
        book.ended(peer(), RingEnd::CallerCancelled, after);
        book.ended(peer(), RingEnd::CallerCancelled, after);
        assert!(
            book.ring(peer(), after).is_none(),
            "a decline broke the streak"
        );
        book.ended(peer(), RingEnd::CallerCancelled, after);
        assert_eq!(book.ring(peer(), after), Some(after + MISS_BASE));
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
