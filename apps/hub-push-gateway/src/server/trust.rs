//! Dynamic mailbox store trust. A store introduces itself with its own signed
//! service description (`POST /v1/introduce`): the descriptor and introduction
//! its Describe answer carries, both signed by its service key and naming its
//! store id and transport endpoint. From then until the descriptor expires the
//! gateway takes wake batches signed by that endpoint.
//!
//! A self-signed description proves the endpoint, store id and service key
//! belong together, not that the store is honest: anyone can make one. So the
//! gateway's defence is cost, kept per store (service key and store id, never
//! a pool strangers share): a new store starts with one full batch and a slow
//! refill, and its budget grows with the wakes the providers accepted for it.
//! Accepted wakes need real device tokens, which the per-token spacing bounds,
//! so a fake store cannot buy itself a large budget. A store whose wakes mostly
//! fail (tokens the providers do not know, registrations that do not open)
//! falls back to a floor rate. Both tables are bounded and evict their least
//! recently used entry; an evicted store introduces itself again and starts
//! over, it is never refused.

use std::{collections::HashMap, hash::Hash, time::Duration};

use hub_core::{
    codec::decode_canonical_body,
    ids::IrohEndpointId,
    mailbox::{ids::StoreId, replies::DescribeReply, service::OPTIONAL_PUSH},
    push::PushWakeResult,
    wire::Ed25519PublicKey,
};
use hub_crypto::mailbox::verify_service_description;
use tokio::time::Instant;

use crate::limits::Rate;

/// A store's identity for its budget: a forger can claim a store id, never
/// another store's service key.
pub(super) type StoreKey = ([u8; 32], StoreId);

/// How far a descriptor's issue time may run ahead of the gateway's clock.
const MAX_ISSUE_SKEW_MS: u64 = 60_000;
/// How long accepted and failed wakes count towards a store's standing: they
/// decay by `e` over a day.
const STANDING_DECAY_SECS: f64 = 86_400.0;
/// Accepted wakes after which a store is proven: served from the in-flight
/// capacity the pinned mailboxes use rather than the newcomers' share.
const PROVEN_SENT: f64 = 64.0;
/// One full batch: every store, however new or noisy, can send one.
const BASE_BURST: f64 = 64.0;
const MAX_BURST: f64 = 4_000.0;
const BASE_PER_SECOND: f64 = 1.0;
/// Accepted wakes a day per extra wake a second of refill.
const SENT_PER_EXTRA_PER_SECOND: f64 = 300.0;
const MAX_PER_SECOND: f64 = 200.0;
/// A store whose failures pass this many, and four times its accepted
/// wakes, is noisy: one full batch every 16 minutes until it recovers.
const NOISY_FAILED: f64 = 32.0;
const NOISY_PER_SECOND: f64 = 1.0 / 16.0;

/// Why an introduction was refused.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum IntroduceError {
    /// Not a canonical Describe answer.
    Malformed,
    /// A signature, the pair's identities or its lifetime do not check out.
    Forged,
    /// Expired, or issued in the gateway's future.
    Stale,
    /// The descriptor does not offer push.
    NoPush,
}

/// Checks a store's signed description against itself and the gateway's
/// clock, returning its endpoint, store key and expiry.
pub(super) fn verify_introduction(
    body: &[u8],
    now_ms: u64,
) -> Result<(IrohEndpointId, StoreKey, u64), IntroduceError> {
    let reply =
        decode_canonical_body::<DescribeReply>(body).map_err(|_| IntroduceError::Malformed)?;
    let descriptor = reply
        .descriptor
        .decode()
        .map_err(|_| IntroduceError::Malformed)?;
    let introduction = reply
        .introduction
        .decode()
        .map_err(|_| IntroduceError::Malformed)?;
    verify_service_description(
        descriptor.store_id,
        Ed25519PublicKey::from_bytes(descriptor.service_key),
        &descriptor,
        &introduction,
    )
    .map_err(|_| IntroduceError::Forged)?;
    if descriptor.expires_at <= now_ms
        || descriptor.issued_at > now_ms.saturating_add(MAX_ISSUE_SKEW_MS)
    {
        return Err(IntroduceError::Stale);
    }
    if descriptor.optional_flags & OPTIONAL_PUSH == 0 {
        return Err(IntroduceError::NoPush);
    }
    Ok((
        IrohEndpointId::from_bytes(descriptor.endpoint),
        (descriptor.service_key, descriptor.store_id),
        descriptor.expires_at,
    ))
}

/// A map of at most `capacity` entries that evicts its least recently used.
#[derive(Debug)]
pub(super) struct Lru<K, V> {
    map: HashMap<K, (V, u64)>,
    order: std::collections::BTreeMap<u64, K>,
    next: u64,
    capacity: usize,
}

impl<K: Eq + Hash + Copy, V> Lru<K, V> {
    pub(super) fn new(capacity: usize) -> Self {
        Self {
            map: HashMap::new(),
            order: std::collections::BTreeMap::new(),
            next: 0,
            capacity: capacity.max(1),
        }
    }

    #[cfg(test)]
    pub(super) fn len(&self) -> usize {
        self.map.len()
    }

    pub(super) fn peek(&self, key: &K) -> Option<&V> {
        self.map.get(key).map(|(value, _)| value)
    }

    fn touch(&mut self, key: K) -> u64 {
        self.next += 1;
        let stamp = self.next;
        self.order.insert(stamp, key);
        stamp
    }

    /// The entry for `key`, made with `make` (evicting the least recently used
    /// at capacity) when absent; either way now the most recently used.
    pub(super) fn entry(&mut self, key: K, make: impl FnOnce() -> V) -> &mut V {
        if let Some((_, stamp)) = self.map.get(&key) {
            let old = *stamp;
            self.order.remove(&old);
        } else if self.map.len() >= self.capacity
            && let Some((_, evicted)) = self.order.pop_first()
        {
            self.map.remove(&evicted);
        }
        let stamp = self.touch(key);
        let slot = self.map.entry(key).or_insert_with(|| (make(), stamp));
        slot.1 = stamp;
        &mut slot.0
    }

    /// Sets `key` to `value`, now the most recently used.
    pub(super) fn insert(&mut self, key: K, value: V) {
        let mut value = Some(value);
        let slot = self.entry(key, || value.take().expect("made once"));
        if let Some(value) = value {
            *slot = value;
        }
    }
}

/// A store's budget and standing.
#[derive(Debug)]
pub(super) struct StoreBudget {
    tokens: f64,
    updated: Instant,
    /// Wakes the providers accepted, decayed.
    sent: f64,
    /// Wakes that failed: unknown tokens, registrations that did not open.
    failed: f64,
}

impl StoreBudget {
    pub(super) fn new(now: Instant) -> Self {
        Self {
            tokens: BASE_BURST,
            updated: now,
            sent: 0.0,
            failed: 0.0,
        }
    }

    fn noisy(&self) -> bool {
        self.failed >= NOISY_FAILED && self.failed > 4.0 * self.sent
    }

    /// Whether the store has proven itself with accepted wakes.
    pub(super) fn proven(&self) -> bool {
        self.sent >= PROVEN_SENT && !self.noisy()
    }

    /// The store's rate from its standing: it grows with accepted wakes.
    pub(super) fn rate(&self) -> Rate {
        if self.noisy() {
            return Rate {
                per_second: NOISY_PER_SECOND,
                burst: BASE_BURST,
            };
        }
        Rate {
            per_second: (BASE_PER_SECOND + self.sent / SENT_PER_EXTRA_PER_SECOND)
                .min(MAX_PER_SECOND),
            burst: (BASE_BURST + self.sent).min(MAX_BURST),
        }
    }

    /// Refills at the current rate and decays the standing to `now`.
    fn advance(&mut self, now: Instant) {
        let elapsed = now.saturating_duration_since(self.updated).as_secs_f64();
        let rate = self.rate();
        self.tokens = (self.tokens + elapsed * rate.per_second).min(rate.burst);
        let decay = (-elapsed / STANDING_DECAY_SECS).exp();
        self.sent *= decay;
        self.failed *= decay;
        self.updated = self.updated.max(now);
    }

    fn wait_for(&self, tokens: f64, cost: f64) -> Duration {
        if tokens >= cost {
            Duration::ZERO
        } else {
            Duration::from_secs_f64((cost - tokens) / self.rate().per_second)
        }
    }

    /// How long until `cost` wakes fit; charges nothing.
    pub(super) fn wait(&self, cost: f64, now: Instant) -> Duration {
        let elapsed = now.saturating_duration_since(self.updated).as_secs_f64();
        let rate = self.rate();
        let tokens = (self.tokens + elapsed * rate.per_second).min(rate.burst);
        self.wait_for(tokens, cost)
    }

    pub(super) fn take(&mut self, cost: f64, now: Instant) -> Result<(), Duration> {
        self.advance(now);
        let wait = self.wait_for(self.tokens, cost);
        if wait.is_zero() {
            self.tokens -= cost;
            Ok(())
        } else {
            Err(wait)
        }
    }

    /// Counts what became of one wake towards the store's standing.
    pub(super) fn record(&mut self, result: PushWakeResult, now: Instant) {
        self.advance(now);
        match result {
            PushWakeResult::SENT => self.sent += 1.0,
            PushWakeResult::GONE | PushWakeResult::REJECTED => self.failed += 1.0,
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_lru_evicts_its_least_recently_used() {
        let mut lru = Lru::new(2);
        *lru.entry(1, || 10) += 1;
        lru.entry(2, || 20);
        lru.entry(1, || 0);
        lru.entry(3, || 30);
        assert_eq!(lru.len(), 2);
        assert_eq!(lru.peek(&1), Some(&11), "touched, so kept");
        assert_eq!(lru.peek(&2), None);
        assert_eq!(lru.peek(&3), Some(&30));
    }

    #[test]
    fn a_store_budget_grows_with_accepted_wakes_and_shrinks_when_noisy() {
        let start = Instant::now();
        let mut budget = StoreBudget::new(start);
        assert!(budget.take(64.0, start).is_ok(), "one full batch");
        assert!(budget.take(1.0, start).is_err());
        assert!(!budget.proven());
        let base = budget.rate();
        for _ in 0..3_000 {
            budget.record(PushWakeResult::SENT, start);
        }
        assert!(budget.proven());
        let grown = budget.rate();
        assert!(grown.per_second >= 10.0 * base.per_second);
        assert!(grown.burst > 3_000.0);
        let mut noisy = StoreBudget::new(start);
        for _ in 0..64 {
            noisy.record(PushWakeResult::GONE, start);
        }
        assert!(!noisy.proven());
        assert!(noisy.rate().per_second < base.per_second);
        assert_eq!(noisy.rate().burst, BASE_BURST, "still one full batch");
    }

    #[test]
    fn standing_decays_over_days() {
        let start = Instant::now();
        let mut budget = StoreBudget::new(start);
        for _ in 0..1_000 {
            budget.record(PushWakeResult::SENT, start);
        }
        budget.advance(start + Duration::from_secs(10 * 86_400));
        assert!(budget.sent < 1.0);
        assert!(!budget.proven());
    }
}
