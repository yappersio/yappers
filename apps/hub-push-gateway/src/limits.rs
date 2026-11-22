//! In-memory rate limits, bounded: per device token, per pinned mailbox, and
//! the nonce replay window. A full table evicts; it never refuses a newcomer,
//! so a real recipient never loses its push to a full table. A restart forgets
//! them.

use std::{
    collections::{BTreeSet, HashMap, VecDeque},
    hash::Hash,
    time::Duration,
};

use tokio::time::Instant;

/// A token bucket: `burst` at most, refilled at `per_second`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Rate {
    pub per_second: f64,
    pub burst: f64,
}

impl Rate {
    #[must_use]
    pub fn per(count: u32, period: Duration) -> Self {
        Self {
            per_second: f64::from(count) / period.as_secs_f64(),
            burst: f64::from(count),
        }
    }

    /// One every `spacing`, no burst.
    #[must_use]
    pub fn spaced(spacing: Duration) -> Self {
        Self {
            per_second: 1.0 / spacing.as_secs_f64(),
            burst: 1.0,
        }
    }
}

#[derive(Debug)]
struct Bucket {
    tokens: f64,
    updated: Instant,
    rate: Rate,
}

/// One immutable profile per key and one expiry-index entry per bucket set.
/// Maintenance visits at most 64 due entries per request, never the whole map.
/// At capacity a new key evicts the bucket nearest to refilled: the one whose
/// loss gives its key the least extra budget.
#[derive(Debug)]
struct Buckets {
    values: Vec<Bucket>,
    full_at: Option<Instant>,
}
#[derive(Debug)]
pub struct Limiter<K> {
    buckets: HashMap<K, Buckets>,
    expiry: BTreeSet<(Instant, K)>,
    capacity: usize,
}
const CLEANUP_TURN: usize = 64;
impl<K: Eq + Hash + Copy + Ord> Limiter<K> {
    #[must_use]
    pub fn new(capacity: usize) -> Self {
        Self {
            buckets: HashMap::new(),
            expiry: BTreeSet::new(),
            capacity,
        }
    }
    #[cfg(test)]
    pub fn contains_key(&self, key: &K) -> bool {
        self.buckets.contains_key(key)
    }

    /// Checks without charging, allocating or maintenance, using the retained profile.
    pub fn wait_existing(&self, key: K, _rates: &[Rate], cost: f64, now: Instant) -> Duration {
        self.buckets
            .get(&key)
            .into_iter()
            .flat_map(|set| &set.values)
            .fold(Duration::ZERO, |wait, bucket| {
                let available = (bucket.tokens
                    + now.duration_since(bucket.updated).as_secs_f64() * bucket.rate.per_second)
                    .min(bucket.rate.burst);
                if available < cost {
                    wait.max(Duration::from_secs_f64(
                        (cost - available) / bucket.rate.per_second,
                    ))
                } else {
                    wait
                }
            })
    }
    fn maintain(&mut self, now: Instant) {
        for _ in 0..CLEANUP_TURN {
            let Some((due, key)) = self.expiry.first().copied() else {
                break;
            };
            if due > now {
                break;
            }
            self.expiry.pop_first();
            self.buckets.remove(&key);
        }
    }
    /// Takes from every bucket atomically. A key cannot change its profile while
    /// it retains spent capacity. Unrepresentably distant expiry stays retained.
    pub fn take(
        &mut self,
        key: K,
        rates: &[Rate],
        cost: f64,
        now: Instant,
    ) -> Result<(), Duration> {
        self.maintain(now);
        if !self.buckets.contains_key(&key) && self.buckets.len() >= self.capacity {
            let Some((_, evicted)) = self.expiry.pop_first() else {
                return Err(Duration::from_secs(1));
            };
            self.buckets.remove(&evicted);
        }
        let set = self.buckets.entry(key).or_insert_with(|| Buckets {
            values: rates
                .iter()
                .map(|rate| Bucket {
                    tokens: rate.burst,
                    updated: now,
                    rate: *rate,
                })
                .collect(),
            full_at: None,
        });
        if set.values.len() != rates.len()
            || set
                .values
                .iter()
                .zip(rates)
                .any(|(bucket, rate)| bucket.rate != *rate)
        {
            return Err(Duration::from_secs(1));
        }
        if let Some(old) = set.full_at {
            self.expiry.remove(&(old, key));
        }
        let mut wait = Duration::ZERO;
        for bucket in &mut set.values {
            bucket.tokens = (bucket.tokens
                + now.duration_since(bucket.updated).as_secs_f64() * bucket.rate.per_second)
                .min(bucket.rate.burst);
            bucket.updated = now;
            if bucket.tokens < cost {
                wait = wait.max(Duration::from_secs_f64(
                    (cost - bucket.tokens) / bucket.rate.per_second,
                ));
            }
        }
        if wait.is_zero() {
            for bucket in &mut set.values {
                bucket.tokens -= cost;
            }
        }
        let mut refill = Duration::ZERO;
        for bucket in &set.values {
            if bucket.tokens < bucket.rate.burst {
                // Round conservatively; no early expiry from float-to-nanosecond rounding.
                refill = refill.max(
                    Duration::from_secs_f64(
                        (bucket.rate.burst - bucket.tokens) / bucket.rate.per_second,
                    )
                    .saturating_add(Duration::from_nanos(1)),
                );
            }
        }
        set.full_at = now.checked_add(refill);
        if let Some(due) = set.full_at {
            self.expiry.insert((due, key));
        }
        if wait.is_zero() { Ok(()) } else { Err(wait) }
    }
}

/// What offering a nonce to the replay window found.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Replay {
    /// New: no batch of this source with this nonce was taken in the window.
    Fresh,
    /// Seen within the window.
    Replayed,
    /// Issued no later than a nonce of the same source the window had to
    /// evict: it could be that batch again, so it is refused as stale.
    Stale,
}

/// One source's remembered nonces, oldest first, and the issue time at or
/// before which its batches are stale because one of its nonces was evicted.
#[derive(Debug, Default)]
struct Source {
    nonces: VecDeque<([u8; 16], u64)>,
    floor_ms: u64,
    floor_set: Option<Instant>,
}

/// The nonces each source sent within `window`: `capacity` in all and
/// `per_source` from one source. A full window, or a full share, evicts the
/// oldest nonce and raises that source's stale floor to its issue time, so an
/// evicted batch can never be replayed and nothing fresh is ever refused. An
/// inflated issue time raises only its own source's floor. Checking a nonce
/// and remembering it are separate steps, so a request refused between them
/// uses none of it.
#[derive(Debug)]
pub struct ReplayWindow<S> {
    seen: HashMap<(S, [u8; 16]), Instant>,
    /// Every record by time; entries evicted early are skipped when reached.
    order: VecDeque<(S, [u8; 16], Instant)>,
    /// Each eviction's record time, so a source's floor is dropped once moot.
    floors: VecDeque<(S, Instant)>,
    sources: HashMap<S, Source>,
    window: Duration,
    capacity: usize,
    per_source: usize,
}

impl<S: Eq + Hash + Copy> ReplayWindow<S> {
    #[must_use]
    pub fn new(window: Duration, capacity: usize, per_source: usize) -> Self {
        Self {
            seen: HashMap::new(),
            order: VecDeque::new(),
            floors: VecDeque::new(),
            sources: HashMap::new(),
            window,
            capacity: capacity.max(1),
            per_source: per_source.max(1),
        }
    }

    /// Drops `source` once it holds no nonce and its floor is past the window:
    /// a batch at or under the floor is then stale by its issue time anyway.
    fn settle(&mut self, source: S, now: Instant) {
        if self.sources.get(&source).is_some_and(|entry| {
            entry.nonces.is_empty()
                && entry
                    .floor_set
                    .is_none_or(|set| now.duration_since(set) >= self.window)
        }) {
            self.sources.remove(&source);
        }
    }

    fn expire(&mut self, now: Instant) {
        while let Some((source, nonce, at)) = self.order.front().copied() {
            if now.duration_since(at) < self.window {
                break;
            }
            self.order.pop_front();
            if self.seen.get(&(source, nonce)) == Some(&at) {
                self.seen.remove(&(source, nonce));
                if let Some(entry) = self.sources.get_mut(&source)
                    && entry.nonces.front().map(|(front, _)| *front) == Some(nonce)
                {
                    entry.nonces.pop_front();
                }
            }
            self.settle(source, now);
        }
        while let Some((source, at)) = self.floors.front().copied() {
            if now.duration_since(at) < self.window {
                break;
            }
            self.floors.pop_front();
            self.settle(source, now);
        }
    }

    /// Forgets `source`'s oldest nonce and raises its floor to that issue time.
    fn evict_oldest_of(&mut self, source: S, now: Instant) {
        let Some(entry) = self.sources.get_mut(&source) else {
            return;
        };
        let Some((nonce, issued_at_ms)) = entry.nonces.pop_front() else {
            return;
        };
        let recorded = self.seen.remove(&(source, nonce)).unwrap_or(now);
        entry.floor_ms = entry.floor_ms.max(issued_at_ms);
        entry.floor_set = Some(entry.floor_set.map_or(recorded, |set| set.max(recorded)));
        self.floors.push_back((source, recorded));
    }

    /// What `nonce` from `source`, issued at `issued_at_ms`, is at `now`;
    /// remembers nothing.
    pub fn check(&mut self, source: S, nonce: [u8; 16], issued_at_ms: u64, now: Instant) -> Replay {
        self.expire(now);
        if self.seen.contains_key(&(source, nonce)) {
            Replay::Replayed
        } else if self
            .sources
            .get(&source)
            .is_some_and(|entry| entry.floor_set.is_some() && issued_at_ms <= entry.floor_ms)
        {
            Replay::Stale
        } else {
            Replay::Fresh
        }
    }

    /// How many nonces the window holds.
    #[cfg(test)]
    pub fn len(&self) -> usize {
        self.seen.len()
    }

    /// Remembers `nonce` from `source`, which [`Self::check`] found fresh at
    /// `now` under the same lock, evicting the oldest nonce first when its
    /// source's share or the whole window is full.
    pub fn record(&mut self, source: S, nonce: [u8; 16], issued_at_ms: u64, now: Instant) {
        if self.seen.contains_key(&(source, nonce)) {
            return;
        }
        if self
            .sources
            .get(&source)
            .is_some_and(|entry| entry.nonces.len() >= self.per_source)
        {
            self.evict_oldest_of(source, now);
        }
        while self.seen.len() >= self.capacity {
            let Some((oldest, nonce, at)) = self.order.pop_front() else {
                break;
            };
            if self.seen.get(&(oldest, nonce)) == Some(&at) {
                self.evict_oldest_of(oldest, now);
            }
        }
        self.seen.insert((source, nonce), now);
        self.order.push_back((source, nonce, now));
        self.sources
            .entry(source)
            .or_default()
            .nonces
            .push_back((nonce, issued_at_ms));
    }
}

#[cfg(test)]
mod tests {
    mod profile_tests;
    use super::*;

    #[test]
    fn a_bucket_refills_and_reports_its_wait() {
        let mut limiter = Limiter::new(4);
        let start = Instant::now();
        let rates = [
            Rate::spaced(Duration::from_secs(3)),
            Rate::per(2, Duration::from_secs(3_600)),
        ];
        assert!(limiter.take(1, &rates, 1.0, start).is_ok());
        let wait = limiter.take(1, &rates, 1.0, start).unwrap_err();
        assert!(wait > Duration::from_secs(2) && wait <= Duration::from_secs(3));
        assert!(
            limiter.take(2, &rates, 1.0, start).is_ok(),
            "another key has its own"
        );
        assert!(
            limiter
                .take(1, &rates, 1.0, start + Duration::from_secs(3))
                .is_ok()
        );
        assert!(
            limiter
                .take(1, &rates, 1.0, start + Duration::from_secs(6))
                .is_err(),
            "the hourly bucket is spent"
        );
    }

    /// A full table evicts the bucket nearest to refilled; it never refuses a
    /// new key.
    #[test]
    fn a_full_limiter_evicts_instead_of_refusing() {
        let mut limiter = Limiter::new(2);
        let start = Instant::now();
        let rates = [Rate::spaced(Duration::from_secs(10))];
        limiter.take(1, &rates, 1.0, start).unwrap();
        limiter
            .take(2, &rates, 1.0, start + Duration::from_secs(1))
            .unwrap();
        assert!(
            limiter
                .take(3, &rates, 1.0, start + Duration::from_secs(2))
                .is_ok(),
            "a newcomer is served at capacity"
        );
        assert!(!limiter.contains_key(&1), "the oldest-spent bucket left");
        assert!(limiter.contains_key(&2) && limiter.contains_key(&3));
        assert!(
            limiter
                .take(2, &rates, 1.0, start + Duration::from_secs(2))
                .is_err(),
            "a kept bucket keeps its spacing"
        );
    }

    #[test]
    fn a_nonce_is_remembered_once_per_source() {
        let mut window = ReplayWindow::new(Duration::from_secs(120), 8, 8);
        let start = Instant::now();
        assert_eq!(window.check(1, [1; 16], 100, start), Replay::Fresh);
        window.record(1, [1; 16], 100, start);
        assert_eq!(window.check(1, [1; 16], 100, start), Replay::Replayed);
        assert_eq!(
            window.check(2, [1; 16], 100, start),
            Replay::Fresh,
            "nonces are per source"
        );
        let later = start + Duration::from_secs(121);
        assert_eq!(
            window.check(1, [1; 16], 100, later),
            Replay::Fresh,
            "aged out"
        );
        assert_eq!(window.len(), 0);
        assert!(window.sources.is_empty() && window.order.is_empty());
    }

    /// A full window or share evicts the oldest nonce and refuses only batches
    /// of that same source issued no later than it: never a fresh batch, and
    /// never another source's.
    #[test]
    fn a_full_window_evicts_and_keeps_evicted_batches_unreplayable() {
        let mut window = ReplayWindow::new(Duration::from_secs(120), 3, 2);
        let start = Instant::now();
        window.record(1, [1; 16], 1_000, start);
        window.record(1, [2; 16], 1_001, start);
        assert_eq!(window.check(1, [3; 16], 1_002, start), Replay::Fresh);
        window.record(1, [3; 16], 1_002, start);
        assert_eq!(window.len(), 2, "source 1's share evicted its oldest");
        assert_eq!(
            window.check(1, [1; 16], 1_000, start),
            Replay::Stale,
            "the evicted batch cannot come back"
        );
        window.record(2, [9; 16], 50_000, start);
        window.record(3, [9; 16], 1, start);
        assert_eq!(window.len(), 3, "the whole window evicted its oldest");
        assert_eq!(window.check(1, [2; 16], 1_001, start), Replay::Stale);
        assert_eq!(window.check(1, [4; 16], 1_003, start), Replay::Fresh);
        assert_eq!(
            window.check(3, [8; 16], 2, start),
            Replay::Fresh,
            "another source's floor never applies"
        );
        let later = start + Duration::from_secs(121);
        assert_eq!(window.check(1, [1; 16], 1_000, later), Replay::Fresh);
        assert!(window.sources.is_empty() && window.floors.is_empty());
    }

    /// A nonce checked but never recorded (its request refused) uses no room.
    #[test]
    fn a_checked_nonce_uses_no_room_until_recorded() {
        let mut window = ReplayWindow::new(Duration::from_secs(120), 1, 1);
        let start = Instant::now();
        for nonce in 0..10_u8 {
            assert_eq!(window.check(1, [nonce; 16], 5, start), Replay::Fresh);
        }
        assert_eq!(window.len(), 0);
    }
}
