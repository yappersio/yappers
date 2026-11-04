//! In-memory rate limits, bounded: per mailbox, per device token, and the
//! nonce replay window. A restart forgets them.

use std::{
    collections::{BTreeSet, HashMap, HashSet, VecDeque},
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
            return Err(Duration::from_secs(1));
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
    /// New, and there is room to remember it.
    Fresh,
    /// Seen within the window.
    Replayed,
    /// The window, or its source's share of it, is full.
    Full,
}

/// The nonces each source sent within `window`: at most `capacity` in all and
/// `per_source` from one source, so no source can fill it for the others.
/// Checking a nonce and remembering it are separate steps, so a request
/// refused between them (past its source's rate) uses none of it.
#[derive(Debug)]
pub struct ReplayWindow<S> {
    seen: HashSet<(S, [u8; 16])>,
    order: VecDeque<(S, [u8; 16], Instant)>,
    by_source: HashMap<S, usize>,
    window: Duration,
    capacity: usize,
    per_source: usize,
}

impl<S: Eq + Hash + Copy> ReplayWindow<S> {
    #[must_use]
    pub fn new(window: Duration, capacity: usize, per_source: usize) -> Self {
        Self {
            seen: HashSet::new(),
            order: VecDeque::new(),
            by_source: HashMap::new(),
            window,
            capacity,
            per_source,
        }
    }

    fn expire(&mut self, now: Instant) {
        while let Some((source, nonce, at)) = self.order.front().copied() {
            if now.duration_since(at) < self.window {
                break;
            }
            self.order.pop_front();
            self.seen.remove(&(source, nonce));
            if let Some(count) = self.by_source.get_mut(&source) {
                *count -= 1;
                if *count == 0 {
                    self.by_source.remove(&source);
                }
            }
        }
    }

    /// What `nonce` from `source` is at `now`; remembers nothing.
    pub fn check(&mut self, source: S, nonce: [u8; 16], now: Instant) -> Replay {
        self.expire(now);
        if self.seen.contains(&(source, nonce)) {
            Replay::Replayed
        } else if self.seen.len() >= self.capacity
            || self.by_source.get(&source).copied().unwrap_or_default() >= self.per_source
        {
            Replay::Full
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
    /// `now` under the same lock.
    pub fn record(&mut self, source: S, nonce: [u8; 16], now: Instant) {
        if self.seen.insert((source, nonce)) {
            self.order.push_back((source, nonce, now));
            *self.by_source.entry(source).or_default() += 1;
        }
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

    #[test]
    fn a_full_limiter_drops_refilled_buckets_first() {
        let mut limiter = Limiter::new(1);
        let start = Instant::now();
        let rates = [Rate::spaced(Duration::from_secs(1))];
        limiter.take(1, &rates, 1.0, start).unwrap();
        assert!(limiter.take(2, &rates, 1.0, start).is_err());
        assert!(
            limiter
                .take(2, &rates, 1.0, start + Duration::from_secs(2))
                .is_ok()
        );
    }

    #[test]
    fn a_nonce_is_remembered_once_and_each_source_keeps_its_share() {
        let mut window = ReplayWindow::new(Duration::from_secs(120), 3, 2);
        let start = Instant::now();
        assert_eq!(window.check(1, [1; 16], start), Replay::Fresh);
        window.record(1, [1; 16], start);
        assert_eq!(window.check(1, [1; 16], start), Replay::Replayed);
        assert_eq!(
            window.check(2, [1; 16], start),
            Replay::Fresh,
            "nonces are per source"
        );
        window.record(1, [2; 16], start);
        assert_eq!(
            window.check(1, [3; 16], start),
            Replay::Full,
            "source 1's share"
        );
        assert_eq!(window.check(2, [3; 16], start), Replay::Fresh);
        window.record(2, [3; 16], start);
        assert_eq!(
            window.check(3, [3; 16], start),
            Replay::Full,
            "the whole window"
        );
        let later = start + Duration::from_secs(121);
        assert_eq!(window.check(1, [1; 16], later), Replay::Fresh, "aged out");
    }

    /// A nonce checked but never recorded (its request refused) uses no room.
    #[test]
    fn a_checked_nonce_uses_no_room_until_recorded() {
        let mut window = ReplayWindow::new(Duration::from_secs(120), 1, 1);
        let start = Instant::now();
        for nonce in 0..10_u8 {
            assert_eq!(window.check(1, [nonce; 16], start), Replay::Fresh);
        }
        assert_eq!(window.check(2, [9; 16], start), Replay::Fresh);
    }
}
