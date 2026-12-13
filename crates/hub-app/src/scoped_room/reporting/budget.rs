//! Report session budgets per refill and the bounded per-peer cache. Callers enforce authority.
use std::collections::{HashMap, VecDeque};

use hub_core::reporting::{
    REPORT_EXCHANGE_BYTES, REPORT_OFFERS, REPORT_RELAY_BYTES, SIGNED_REPORT_STATUS_BYTES,
};
use hub_store::reporting::{MAX_OPEN_REPORTS_PER_REPORTER, MAX_REPORTS_PER_ROOM, MAX_ROOM_ENTRIES};
const BOOK_PAGES: usize = MAX_ROOM_ENTRIES / REPORT_OFFERS;
const SESSION_FRAME_BUDGET: usize = 6144;
const SESSION_BYTE_BUDGET: usize = 48 * 1024 * 1024;
// Four-entry offers can each produce a want, status, report receipt and status receipt.
pub(super) const SESSION_FRAMES: usize = 5 * BOOK_PAGES + 2 * MAX_REPORTS_PER_ROOM;
// An ordinary reporter sends only its open reports: their offer pages and bodies.
pub(super) const REPORTER_FRAMES: usize =
    2 * (MAX_OPEN_REPORTS_PER_REPORTER.div_ceil(REPORT_OFFERS) + MAX_OPEN_REPORTS_PER_REPORTER);
pub(super) const REPORTER_BYTES: usize =
    MAX_OPEN_REPORTS_PER_REPORTER * REPORT_RELAY_BYTES + REPORTER_FRAMES * REPORT_EXCHANGE_BYTES;
pub(super) const SESSION_BYTES: usize = SESSION_FRAMES * (2 + 32 + 1 + 1024)
    + MAX_REPORTS_PER_ROOM * REPORT_RELAY_BYTES
    + 2 * MAX_ROOM_ENTRIES * (2 + SIGNED_REPORT_STATUS_BYTES)
    + MAX_ROOM_ENTRIES * (130 + 3 * 32);
const _: () = assert!(SESSION_FRAMES <= SESSION_FRAME_BUDGET);
const _: () = assert!(SESSION_BYTES <= SESSION_BYTE_BUDGET && REPORTER_FRAMES < SESSION_FRAMES);
const _: () = assert!(REPORTER_BYTES < SESSION_BYTES);
/// Constant-time membership/removal with bounded FIFO storage, including tombstones.
pub(super) struct BoundedSet<K, V = (), const N: usize = MAX_ROOM_ENTRIES> {
    values: HashMap<K, (u64, V)>,
    order: VecDeque<(K, u64)>,
}
impl<K, V, const N: usize> Default for BoundedSet<K, V, N> {
    fn default() -> Self {
        Self {
            values: HashMap::new(),
            order: VecDeque::new(),
        }
    }
}
impl<K: Copy + Eq + std::hash::Hash, V, const N: usize> BoundedSet<K, V, N> {
    pub fn get(&self, key: &K) -> Option<&V> {
        self.values.get(key).map(|(_, v)| v)
    }
    pub fn contains(&self, key: &K) -> bool {
        self.values.contains_key(key)
    }
    pub fn remove(&mut self, key: &K) -> Option<V> {
        self.values.remove(key).map(|(_, v)| v)
    }
    pub fn insert(&mut self, key: K, value: V) {
        if let Some((_, held)) = self.values.get_mut(&key) {
            *held = value;
            return;
        }
        if self.values.len() == N {
            self.pop_front();
        }
        if self.order.len() >= 2 * N {
            self.order.retain(|(key, ticket)| {
                self.values.get(key).is_some_and(|(held, _)| held == ticket)
            });
        }
        let ticket = self.order.back().map_or(0, |(_, ticket)| ticket + 1);
        self.values.insert(key, (ticket, value));
        self.order.push_back((key, ticket));
    }
    pub fn get_mut(&mut self, key: &K) -> Option<&mut V> {
        self.values.get_mut(key).map(|(_, v)| v)
    }
    pub fn iter_mut(&mut self) -> impl Iterator<Item = (&K, &mut V)> {
        self.values.iter_mut().map(|(k, (_, v))| (k, v))
    }
    pub fn pop_front(&mut self) -> Option<(K, V)> {
        while let Some((key, ticket)) = self.order.pop_front() {
            if self.values.get(&key).map(|(held, _)| *held) == Some(ticket) {
                return self.remove(&key).map(|v| (key, v));
            }
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn reporting_bounded_set_removals_reinsertions_and_fifo_storage_stay_bounded() {
        let mut cache = BoundedSet::<u64, u64, 4>::default();
        for n in 0..1000 {
            cache.insert(n, n);
            if n.is_multiple_of(2) {
                assert_eq!(cache.remove(&n), Some(n));
                cache.insert(n, n + 1);
            }
            assert!(cache.values.len() <= 4 && cache.order.len() <= 8);
        }
        assert_eq!(cache.get(&999), Some(&999));
        let mut previous = None;
        while let Some((key, _)) = cache.pop_front() {
            assert!(previous.is_none_or(|old| old < key));
            previous = Some(key);
        }
    }
    #[test]
    fn reporting_cache_tombstones_do_not_evict_live_retries() {
        let mut set = BoundedSet::<u64, (), 4>::default();
        for n in 1..=3 {
            set.insert(n, ());
        }
        set.remove(&2);
        set.insert(4, ());
        set.insert(5, ());
        assert!([1, 3, 4, 5].iter().all(|id| set.contains(id)));
    }
}
