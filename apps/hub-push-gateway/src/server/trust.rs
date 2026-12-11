//! Dynamic mailbox store trust. A store introduces itself (`POST /v1/introduce`)
//! with its own signed service description, the descriptor and introduction
//! its Describe answer carries, both signed by its service key and naming its
//! store id and transport endpoint, wrapped in an envelope its endpoint key
//! signs with a fresh issue time ([`hub_crypto::push::verify_push_introduction`]).
//! Only the endpoint's holder can introduce it, so nobody can point another
//! store's endpoint at their own service key. From then until the descriptor
//! expires the gateway takes wake batches signed by that endpoint. A live
//! introduction is never replaced by one naming another store, and its expiry
//! never moves earlier, so even a replayed envelope cannot take an endpoint's
//! standing or cut its introduction short.
//!
//! A self-signed description proves the endpoint, store id and service key
//! belong together, not that the store is honest: anyone can make one. So the
//! gateway's defence is cost, kept per store (service key and store id): a new
//! store starts with one full batch and a slow refill, and its budget grows
//! with the wakes the providers accepted for it. Accepted wakes need real
//! device tokens, which the per-token spacing bounds, so a fake store cannot
//! buy itself a large budget. A store whose wakes mostly fail (tokens the
//! providers do not know, registrations that do not open) falls back to a
//! floor rate. Unproven stores also share one ingress rate (the server's), so
//! a flood of made-up stores cannot reach the providers faster than it.
//!
//! The tables are bounded and evict their least recently used entry, in two
//! tiers: proven stores and their introductions in one, everything else in the
//! other. A flood of new stores evicts only other newcomers, never a proven
//! store's standing or introduction; an evicted newcomer introduces itself
//! again and starts over, it is never refused.

use std::{collections::HashMap, hash::Hash, time::Duration};

use hub_core::{
    codec::decode_canonical_body,
    ids::IrohEndpointId,
    mailbox::{ids::StoreId, replies::DescribeReply, service::OPTIONAL_PUSH},
    push::PushWakeResult,
    wire::Ed25519PublicKey,
};
use hub_crypto::{mailbox::verify_service_description, push::verify_push_introduction};
use tokio::time::Instant;

use crate::limits::Rate;

/// A store's identity for its budget: a forger can claim a store id, never
/// another store's service key.
pub(super) type StoreKey = ([u8; 32], StoreId);

/// How far an envelope's or a descriptor's issue time may be from the
/// gateway's clock.
const MAX_ISSUE_SKEW_MS: u64 = 60_000;
/// How long accepted and failed wakes count towards a store's standing: they
/// decay by `e` over a day.
const STANDING_DECAY_SECS: f64 = 86_400.0;
/// Accepted wakes after which a store is proven: its entries move to the
/// proven tier, it skips the newcomers' ingress, and it is served from the
/// in-flight capacity the pinned mailboxes use.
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
    /// Not an introduction envelope around a canonical Describe answer.
    Malformed,
    /// A signature, the pair's identities, its lifetime, or the endpoint the
    /// envelope's signer and the descriptor name do not check out.
    Forged,
    /// The envelope or the descriptor is out of date, or from the future.
    Stale,
    /// The descriptor does not offer push.
    NoPush,
    /// The endpoint has a live introduction naming another store.
    Conflict,
}

/// A checked introduction: the endpoint, its store and the expiry.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Introduced {
    pub(super) endpoint: IrohEndpointId,
    pub(super) store: StoreKey,
    pub(super) expires_at: u64,
}

/// Checks an introduction envelope's endpoint signature and freshness, then
/// the store's signed description against itself, the envelope's endpoint
/// and the gateway's clock.
pub(super) fn verify_introduction(body: &[u8], now_ms: u64) -> Result<Introduced, IntroduceError> {
    let envelope = verify_push_introduction(body).map_err(|_| IntroduceError::Forged)?;
    if envelope.issued_at_ms.abs_diff(now_ms) > MAX_ISSUE_SKEW_MS {
        return Err(IntroduceError::Stale);
    }
    let reply = decode_canonical_body::<DescribeReply>(envelope.description)
        .map_err(|_| IntroduceError::Malformed)?;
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
    if descriptor.endpoint != *envelope.endpoint.as_bytes() {
        return Err(IntroduceError::Forged);
    }
    if descriptor.expires_at <= now_ms
        || descriptor.issued_at > now_ms.saturating_add(MAX_ISSUE_SKEW_MS)
    {
        return Err(IntroduceError::Stale);
    }
    if descriptor.optional_flags & OPTIONAL_PUSH == 0 {
        return Err(IntroduceError::NoPush);
    }
    Ok(Introduced {
        endpoint: envelope.endpoint,
        store: (descriptor.service_key, descriptor.store_id),
        expires_at: descriptor.expires_at,
    })
}

/// An endpoint's introduction: its store and the description's expiry.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Introduction {
    store: StoreKey,
    expires_at: u64,
}

/// Introductions and store budgets in two tiers: proven stores' entries, and
/// everything else. Each tier is its own LRU, so newcomers evict newcomers.
#[derive(Debug)]
pub(super) struct Trust {
    proven_introductions: Lru<IrohEndpointId, Introduction>,
    new_introductions: Lru<IrohEndpointId, Introduction>,
    proven_stores: Lru<StoreKey, StoreBudget>,
    new_stores: Lru<StoreKey, StoreBudget>,
}

impl Trust {
    pub(super) fn new(introductions: usize, stores: usize) -> Self {
        Self {
            proven_introductions: Lru::new(introductions),
            new_introductions: Lru::new(introductions),
            proven_stores: Lru::new(stores),
            new_stores: Lru::new(stores),
        }
    }

    #[cfg(test)]
    pub(super) fn introduction_count(&self) -> usize {
        self.proven_introductions.len() + self.new_introductions.len()
    }

    #[cfg(test)]
    pub(super) fn store_count(&self) -> usize {
        self.proven_stores.len() + self.new_stores.len()
    }

    fn introduction(&self, endpoint: &IrohEndpointId) -> Option<Introduction> {
        self.proven_introductions
            .peek(endpoint)
            .or_else(|| self.new_introductions.peek(endpoint))
            .copied()
    }

    /// Records `introduced`, unless the endpoint's live introduction names
    /// another store. The expiry only ever moves later.
    pub(super) fn introduce(
        &mut self,
        introduced: Introduced,
        now_ms: u64,
    ) -> Result<(), IntroduceError> {
        let mut expires_at = introduced.expires_at;
        if let Some(live) = self
            .introduction(&introduced.endpoint)
            .filter(|current| current.expires_at > now_ms)
        {
            if live.store != introduced.store {
                return Err(IntroduceError::Conflict);
            }
            expires_at = expires_at.max(live.expires_at);
        }
        let entry = Introduction {
            store: introduced.store,
            expires_at,
        };
        if self.is_proven(&introduced.store) {
            self.new_introductions.remove(&introduced.endpoint);
            self.proven_introductions.insert(introduced.endpoint, entry);
        } else {
            self.proven_introductions.remove(&introduced.endpoint);
            self.new_introductions.insert(introduced.endpoint, entry);
        }
        Ok(())
    }

    /// The store `endpoint` speaks for while its introduction is live.
    pub(super) fn store_of(&self, endpoint: &IrohEndpointId, now_ms: u64) -> Option<StoreKey> {
        self.introduction(endpoint)
            .filter(|introduction| introduction.expires_at > now_ms)
            .map(|introduction| introduction.store)
    }

    fn budget(&self, store: &StoreKey) -> Option<&StoreBudget> {
        self.proven_stores
            .peek(store)
            .or_else(|| self.new_stores.peek(store))
    }

    /// Whether `store` has proven itself with accepted wakes.
    pub(super) fn is_proven(&self, store: &StoreKey) -> bool {
        self.budget(store).is_some_and(StoreBudget::proven)
    }

    /// How long until `cost` wakes fit `store`'s budget; charges nothing.
    pub(super) fn wait(&self, store: &StoreKey, cost: f64, now: Instant) -> Duration {
        self.budget(store)
            .map_or(Duration::ZERO, |budget| budget.wait(cost, now))
    }

    /// The budget of `store`, made in the newcomers' tier when absent, and the
    /// endpoint's introduction, both now the most recently used of their tier.
    fn touch(
        &mut self,
        endpoint: IrohEndpointId,
        store: StoreKey,
        now: Instant,
    ) -> &mut StoreBudget {
        if let Some(introduction) = self.proven_introductions.peek(&endpoint).copied() {
            self.proven_introductions.insert(endpoint, introduction);
        } else if let Some(introduction) = self.new_introductions.peek(&endpoint).copied() {
            self.new_introductions.insert(endpoint, introduction);
        }
        if self.proven_stores.peek(&store).is_some() {
            self.proven_stores.entry(store, || StoreBudget::new(now))
        } else {
            self.new_stores.entry(store, || StoreBudget::new(now))
        }
    }

    /// Charges `cost` wakes to `store`'s budget.
    pub(super) fn take(
        &mut self,
        endpoint: IrohEndpointId,
        store: StoreKey,
        cost: f64,
        now: Instant,
    ) -> Result<(), Duration> {
        self.touch(endpoint, store, now).take(cost, now)
    }

    /// Gives `cost` wakes back to `store`'s budget: they were charged but made no provider
    /// request (MBX-08).
    pub(super) fn refund(
        &mut self,
        endpoint: IrohEndpointId,
        store: StoreKey,
        cost: f64,
        now: Instant,
    ) {
        self.touch(endpoint, store, now).refund(cost, now);
    }

    /// Counts what became of a batch's wakes towards `store`'s standing, and
    /// moves the store and `endpoint`'s introduction to the tier it now has.
    pub(super) fn record(
        &mut self,
        endpoint: IrohEndpointId,
        store: StoreKey,
        results: impl IntoIterator<Item = PushWakeResult>,
        now: Instant,
    ) {
        let budget = self.touch(endpoint, store, now);
        for result in results {
            budget.record(result, now);
        }
        let proven = budget.proven();
        let (from_stores, to_stores, from_introductions, to_introductions) = if proven {
            (
                &mut self.new_stores,
                &mut self.proven_stores,
                &mut self.new_introductions,
                &mut self.proven_introductions,
            )
        } else {
            (
                &mut self.proven_stores,
                &mut self.new_stores,
                &mut self.proven_introductions,
                &mut self.new_introductions,
            )
        };
        if let Some(budget) = from_stores.remove(&store) {
            to_stores.insert(store, budget);
        }
        if let Some(introduction) = from_introductions.remove(&endpoint) {
            to_introductions.insert(endpoint, introduction);
        }
    }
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

    pub(super) fn remove(&mut self, key: &K) -> Option<V> {
        let (value, stamp) = self.map.remove(key)?;
        self.order.remove(&stamp);
        Some(value)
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

    fn refund(&mut self, cost: f64, now: Instant) {
        self.advance(now);
        self.tokens = (self.tokens + cost).min(self.rate().burst);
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

    fn introduced(endpoint: u8, service: u8, expires_at: u64) -> Introduced {
        Introduced {
            endpoint: IrohEndpointId::from_bytes([endpoint; 32]),
            store: ([service; 32], StoreId::from_bytes([service; 16])),
            expires_at,
        }
    }

    /// A live introduction is never replaced by another store's, and its
    /// expiry never moves earlier; once it lapses the endpoint is free.
    #[test]
    fn a_live_introduction_keeps_its_store_and_expiry() {
        let mut trust = Trust::new(8, 8);
        let endpoint = IrohEndpointId::from_bytes([1; 32]);
        trust.introduce(introduced(1, 1, 2_000), 0).unwrap();
        assert_eq!(
            trust.introduce(introduced(1, 2, 3_000), 0),
            Err(IntroduceError::Conflict)
        );
        trust.introduce(introduced(1, 1, 1_000), 0).unwrap();
        assert_eq!(
            trust.store_of(&endpoint, 1_500),
            Some(introduced(1, 1, 0).store)
        );
        assert_eq!(trust.store_of(&endpoint, 2_000), None, "lapsed");
        trust.introduce(introduced(1, 2, 5_000), 2_000).unwrap();
        assert_eq!(
            trust.store_of(&endpoint, 2_000),
            Some(introduced(1, 2, 0).store)
        );
    }

    /// Newcomers evict newcomers: a flood of new stores never evicts a
    /// proven store's standing or its introduction.
    #[test]
    fn a_newcomer_flood_never_evicts_proven_entries() {
        let now = Instant::now();
        let mut trust = Trust::new(2, 2);
        let real = introduced(1, 1, u64::MAX);
        trust.introduce(real, 0).unwrap();
        trust.record(real.endpoint, real.store, [PushWakeResult::SENT; 64], now);
        assert!(trust.is_proven(&real.store));
        for marker in 10..200 {
            let fake = introduced(marker, marker, u64::MAX);
            trust.introduce(fake, 0).unwrap();
            trust.take(fake.endpoint, fake.store, 1.0, now).unwrap();
            trust.record(fake.endpoint, fake.store, [PushWakeResult::GONE], now);
        }
        assert_eq!(trust.store_of(&real.endpoint, 0), Some(real.store));
        assert!(trust.is_proven(&real.store));
        assert_eq!(trust.proven_stores.len(), 1);
        assert_eq!(trust.new_stores.len(), 2);
        assert_eq!(trust.new_introductions.len(), 2);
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
