//! In-memory rate limits, bounded: per mailbox, per device token, and the
//! nonce replay window. A restart forgets them.

use std::{
    collections::{HashMap, VecDeque},
    hash::Hash,
    time::Duration,
};

use tokio::time::Instant;

/// A token bucket: `burst` at most, refilled at `per_second`.
#[derive(Clone, Copy, Debug)]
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
}

/// Buckets by key, at most `capacity` of them: a full map first drops the
/// buckets that refilled (they hold nothing worth keeping), then refuses.
#[derive(Debug)]
pub struct Limiter<K> {
    buckets: HashMap<K, Vec<Bucket>>,
    capacity: usize,
}

impl<K: Eq + Hash + Copy> Limiter<K> {
    #[must_use]
    pub fn new(capacity: usize) -> Self {
        Self {
            buckets: HashMap::new(),
            capacity,
        }
    }

    /// Takes `cost` from every one of `rates` for `key` at `now`, or nothing
    /// if any lacks it: whether it was taken. When refused, how long until it
    /// would be.
    pub fn take(
        &mut self,
        key: K,
        rates: &[Rate],
        cost: f64,
        now: Instant,
    ) -> Result<(), Duration> {
        if !self.buckets.contains_key(&key) && self.buckets.len() >= self.capacity {
            self.buckets.retain(|_, buckets| {
                buckets.iter().zip(rates).any(|(bucket, rate)| {
                    bucket.tokens
                        + now.duration_since(bucket.updated).as_secs_f64() * rate.per_second
                        < rate.burst
                })
            });
            if self.buckets.len() >= self.capacity {
                return Err(Duration::from_secs(1));
            }
        }
        let buckets = self.buckets.entry(key).or_insert_with(|| {
            rates
                .iter()
                .map(|rate| Bucket {
                    tokens: rate.burst,
                    updated: now,
                })
                .collect()
        });
        let mut wait = Duration::ZERO;
        for (bucket, rate) in buckets.iter_mut().zip(rates) {
            bucket.tokens = (bucket.tokens
                + now.duration_since(bucket.updated).as_secs_f64() * rate.per_second)
                .min(rate.burst);
            bucket.updated = now;
            if bucket.tokens < cost {
                let missing = (cost - bucket.tokens) / rate.per_second;
                wait = wait.max(Duration::from_secs_f64(missing));
            }
        }
        if !wait.is_zero() {
            return Err(wait);
        }
        for bucket in buckets.iter_mut() {
            bucket.tokens -= cost;
        }
        Ok(())
    }
}

/// The nonces seen within `window`, at most `capacity`.
#[derive(Debug)]
pub struct ReplayWindow {
    seen: HashMap<[u8; 16], Instant>,
    order: VecDeque<([u8; 16], Instant)>,
    window: Duration,
    capacity: usize,
}

impl ReplayWindow {
    #[must_use]
    pub fn new(window: Duration, capacity: usize) -> Self {
        Self {
            seen: HashMap::new(),
            order: VecDeque::new(),
            window,
            capacity,
        }
    }

    /// Whether `nonce` is new at `now`; it is remembered if so. A full window
    /// refuses every nonce until the oldest age out.
    pub fn first_use(&mut self, nonce: [u8; 16], now: Instant) -> bool {
        while let Some((old, at)) = self.order.front().copied() {
            if now.duration_since(at) < self.window {
                break;
            }
            self.order.pop_front();
            self.seen.remove(&old);
        }
        if self.seen.contains_key(&nonce) || self.seen.len() >= self.capacity {
            return false;
        }
        self.seen.insert(nonce, now);
        self.order.push_back((nonce, now));
        true
    }
}

#[cfg(test)]
mod tests {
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
    fn a_nonce_is_taken_once_within_its_window() {
        let mut window = ReplayWindow::new(Duration::from_secs(120), 2);
        let start = Instant::now();
        assert!(window.first_use([1; 16], start));
        assert!(!window.first_use([1; 16], start));
        assert!(window.first_use([2; 16], start));
        assert!(!window.first_use([3; 16], start), "full");
        assert!(window.first_use([1; 16], start + Duration::from_secs(121)));
    }
}
