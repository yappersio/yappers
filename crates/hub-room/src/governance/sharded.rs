//! A map whose copies share their parts (P-SPACE-CHECKPOINTS SC1): the
//! governance state is kept one record at a time while readers still hold
//! the version before a change, so copying it must not copy every member.
//! [`Sharded`] splits a map into [`SHARDS`] parts by the first byte of its
//! key, each behind an `Arc`: a copy shares every part, and a change copies
//! only the part it touches. The keys are hashes, so the parts stay even.
//!
//! The part of a key is its first byte's top bits, so the parts in order hold
//! the keys in order and iterating them in turn iterates the map in key
//! order, exactly as a `BTreeMap` would.

use std::{collections::BTreeMap, fmt, sync::Arc};

use hub_core::ids::{
    AccountId, ChainRef, ChannelKeyEpochId, RoomCategoryId, RoomChannelId, RoomOperationId,
};

/// How many parts a [`Sharded`] map holds.
pub(super) const SHARDS: usize = 64;

/// A key of a [`Sharded`] map: which part it lives in, monotone in the
/// key's order.
pub(super) trait ShardKey: Ord {
    fn shard(&self) -> usize;
}

macro_rules! id_shard_key {
    ($($id:ty),*) => {
        $(
            impl ShardKey for $id {
                fn shard(&self) -> usize {
                    usize::from(self.as_bytes()[0]) * SHARDS / 256
                }
            }
        )*
    };
}

id_shard_key!(
    AccountId,
    ChainRef,
    ChannelKeyEpochId,
    RoomCategoryId,
    RoomChannelId,
    RoomOperationId
);

impl ShardKey for [u8; 32] {
    fn shard(&self) -> usize {
        usize::from(self[0]) * SHARDS / 256
    }
}

impl<A: ShardKey, B: Ord> ShardKey for (A, B) {
    fn shard(&self) -> usize {
        self.0.shard()
    }
}

impl<A: ShardKey, B: Ord, C: Ord> ShardKey for (A, B, C) {
    fn shard(&self) -> usize {
        self.0.shard()
    }
}

/// A map split into parts shared between its copies (see the module
/// documentation). An empty part holds no allocation.
pub(super) struct Sharded<K, V> {
    shards: Vec<Option<Arc<BTreeMap<K, V>>>>,
}

impl<K, V> Clone for Sharded<K, V> {
    fn clone(&self) -> Self {
        Self {
            shards: self.shards.clone(),
        }
    }
}

impl<K, V> Default for Sharded<K, V> {
    fn default() -> Self {
        Self {
            shards: vec![None; SHARDS],
        }
    }
}

impl<K: fmt::Debug, V: fmt::Debug> fmt::Debug for Sharded<K, V> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.debug_map().entries(self.iter()).finish()
    }
}

impl<K: PartialEq, V: PartialEq> PartialEq for Sharded<K, V> {
    fn eq(&self, other: &Self) -> bool {
        self.iter().eq(other.iter())
    }
}

impl<K: Eq, V: Eq> Eq for Sharded<K, V> {}

impl<K, V> Sharded<K, V> {
    pub(super) fn same_values_by(&self, other: &Self, equal: impl Fn(&V, &V) -> bool) -> bool
    where
        K: Eq,
    {
        self.shards
            .iter()
            .zip(&other.shards)
            .all(|(left, right)| match (left, right) {
                (None, None) => true,
                (Some(left), Some(right)) if Arc::ptr_eq(left, right) => true,
                (Some(left), Some(right)) => {
                    left.len() == right.len()
                        && left.iter().zip(right.iter()).all(
                            |((left_key, left), (right_key, right))| {
                                left_key == right_key && equal(left, right)
                            },
                        )
                }
                _ => false,
            })
    }

    /// Cardinality from the fixed 64 part headers, without visiting entries.
    pub(super) fn len(&self) -> usize {
        self.shards.iter().flatten().map(|shard| shard.len()).sum()
    }

    /// Every entry, ascending by key.
    pub(super) fn iter(&self) -> impl Iterator<Item = (&K, &V)> + '_ {
        self.shards.iter().flatten().flat_map(|shard| shard.iter())
    }

    pub(super) fn keys(&self) -> impl Iterator<Item = &K> + '_ {
        self.iter().map(|(key, _)| key)
    }

    /// Test-only: how many of the fixed parts this map does not share with
    /// `other`.
    #[cfg(test)]
    pub(super) fn differing_shards(&self, other: &Self) -> usize {
        self.shards
            .iter()
            .zip(&other.shards)
            .filter(|(left, right)| match (left, right) {
                (None, None) => false,
                (Some(left), Some(right)) => !Arc::ptr_eq(left, right),
                _ => true,
            })
            .count()
    }

    /// Test-only: the bytes this map's own allocations hold, counting each
    /// shared part once however many maps share it.
    #[cfg(test)]
    pub(super) fn estimated_bytes(&self, seen: &mut std::collections::BTreeSet<usize>) -> usize {
        let mut bytes = self.shards.capacity() * std::mem::size_of::<Option<Arc<BTreeMap<K, V>>>>();
        for shard in self.shards.iter().flatten() {
            let pointer = Arc::as_ptr(shard) as *const () as usize;
            if seen.insert(pointer) {
                bytes += std::mem::size_of::<BTreeMap<K, V>>()
                    + shard.len() * (std::mem::size_of::<(K, V)>() + 24);
            }
        }
        bytes
    }

    pub(super) fn values(&self) -> impl Iterator<Item = &V> + '_ {
        self.iter().map(|(_, value)| value)
    }
}

impl<K: ShardKey, V> Sharded<K, V> {
    /// Ascending continuation without wrapping or walking entries before `after`.
    /// Seek once within its shard, then inspect only the remaining shard headers.
    pub(super) fn range_after(&self, after: Option<K>) -> impl Iterator<Item = (&K, &V)> + '_ {
        use std::ops::Bound;
        let index = after.as_ref().map_or(0, ShardKey::shard);
        let first = self.shards[index]
            .as_ref()
            .map(|shard| {
                shard.range((
                    after.map_or(Bound::Unbounded, Bound::Excluded),
                    Bound::Unbounded,
                ))
            })
            .into_iter()
            .flatten();
        first.chain(
            self.shards[index + 1..]
                .iter()
                .flatten()
                .flat_map(|shard| shard.iter()),
        )
    }

    /// Starts at `start` inclusively, ascending, then wraps once to smaller keys. The limit
    /// counts examined entries before a caller filters them. Range seeks skip the prefix
    /// without visiting it; at most the fixed 64 shard headers are inspected.
    pub(super) fn range_from_wrapping(
        &self,
        start: K,
        examined_budget: usize,
    ) -> impl Iterator<Item = (&K, &V)> + '_
    where
        K: Clone,
    {
        let index = start.shard();
        let starting_shard = self.shards[index].as_ref();
        let first = starting_shard
            .map(|shard| shard.range(start.clone()..))
            .into_iter()
            .flatten();
        let wrapped_start = starting_shard
            .map(|shard| shard.range(..start))
            .into_iter()
            .flatten();
        first
            .chain(
                self.shards[index + 1..]
                    .iter()
                    .flatten()
                    .flat_map(|shard| shard.iter()),
            )
            .chain(
                self.shards[..index]
                    .iter()
                    .flatten()
                    .flat_map(|shard| shard.iter()),
            )
            .chain(wrapped_start)
            .take(examined_budget)
    }

    pub(super) fn get(&self, key: &K) -> Option<&V> {
        self.shards[key.shard()].as_ref()?.get(key)
    }

    pub(super) fn contains_key(&self, key: &K) -> bool {
        self.get(key).is_some()
    }
}

impl<K: ShardKey + Clone, V: Clone> Sharded<K, V> {
    /// The part holding `key`, copied first if a copy of the map shares it.
    fn shard_mut(&mut self, key: &K) -> &mut BTreeMap<K, V> {
        let shard = self.shards[key.shard()].get_or_insert_with(Arc::default);
        Arc::make_mut(shard)
    }

    pub(super) fn insert(&mut self, key: K, value: V) -> Option<V> {
        self.shard_mut(&key).insert(key, value)
    }

    pub(super) fn remove(&mut self, key: &K) -> Option<V> {
        let index = key.shard();
        let shard = self.shards[index].as_mut()?;
        if !shard.contains_key(key) {
            return None;
        }
        let map = Arc::make_mut(shard);
        let removed = map.remove(key);
        if map.is_empty() {
            self.shards[index] = None;
        }
        removed
    }

    /// The value of `key`, inserted as the default first when absent.
    pub(super) fn get_or_default(&mut self, key: K) -> &mut V
    where
        V: Default,
    {
        self.shard_mut(&key).entry(key).or_default()
    }

    /// Changes the value of `key` with `change`, the default standing in for
    /// an absent one, and drops it once `empty` says it holds nothing.
    pub(super) fn update(
        &mut self,
        key: K,
        change: impl FnOnce(&mut V),
        empty: impl FnOnce(&V) -> bool,
    ) where
        V: Default,
    {
        let value = self.get_or_default(key.clone());
        change(value);
        if empty(value) {
            self.remove(&key);
        }
    }

    /// Sets `key` to `value`, or removes it for `None`: whether that changed
    /// anything.
    pub(super) fn set(&mut self, key: K, value: Option<V>) -> bool
    where
        V: PartialEq,
    {
        if self.get(&key) == value.as_ref() {
            return false;
        }
        match value {
            Some(value) => {
                self.insert(key, value);
            }
            None => {
                self.remove(&key);
            }
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn id(first: u8, last: u8) -> AccountId {
        let mut bytes = [0; 32];
        bytes[0] = first;
        bytes[31] = last;
        AccountId::from_bytes(bytes)
    }

    #[test]
    fn iterates_in_key_order_across_parts() {
        let mut map = Sharded::default();
        for (first, last) in [(200, 1), (3, 9), (3, 2), (255, 0), (0, 7), (128, 4)] {
            map.insert(id(first, last), u32::from(last));
        }
        let keys: Vec<AccountId> = map.keys().copied().collect();
        let mut sorted = keys.clone();
        sorted.sort();
        assert_eq!(keys, sorted);
        assert_eq!(map.get(&id(3, 2)), Some(&2));
        assert_eq!(
            map.range_after(None)
                .map(|(key, _)| *key)
                .collect::<Vec<_>>(),
            sorted
        );
        for after in [
            id(0, 7),
            id(3, 2),
            id(3, 5),
            id(127, 255),
            id(255, 0),
            id(255, 1),
        ] {
            assert_eq!(
                map.range_after(Some(after))
                    .map(|(key, _)| *key)
                    .collect::<Vec<_>>(),
                sorted
                    .iter()
                    .copied()
                    .filter(|key| *key > after)
                    .collect::<Vec<_>>(),
            );
        }
    }

    #[test]
    fn a_change_copies_only_the_part_it_touches() {
        let mut map = Sharded::default();
        map.insert(id(1, 0), 1);
        map.insert(id(250, 0), 2);
        let copy = map.clone();
        map.insert(id(1, 1), 3);
        assert_eq!(copy.get(&id(1, 1)), None);
        assert_eq!(map.get(&id(1, 1)), Some(&3));
        let untouched = id(250, 0).shard();
        assert!(Arc::ptr_eq(
            map.shards[untouched].as_ref().unwrap(),
            copy.shards[untouched].as_ref().unwrap()
        ));
        assert!(map.remove(&id(250, 0)).is_some());
        assert!(map.shards[untouched].is_none());
        assert_eq!(copy.get(&id(250, 0)), Some(&2));
    }

    #[test]
    fn wrapping_ranges_seek_existing_and_missing_starts_across_shards() {
        let mut map = Sharded::default();
        let ordered = [(0, 7), (3, 2), (3, 9), (4, 1), (128, 4), (200, 1), (255, 0)]
            .map(|(first, last)| id(first, last));
        for key in ordered {
            map.insert(key, key);
        }
        for (start, offset) in [
            (id(3, 2), 1),
            (id(3, 5), 2),
            (id(4, 0), 3),
            (id(127, 255), 4),
            (id(255, 1), 0),
            (id(0, 0), 0),
        ] {
            let expected: Vec<_> = ordered[offset..]
                .iter()
                .chain(&ordered[..offset])
                .copied()
                .collect();
            let actual: Vec<_> = map
                .range_from_wrapping(start, 100)
                .map(|(key, value)| {
                    assert_eq!(key, value);
                    *key
                })
                .collect();
            assert_eq!(actual, expected, "start={start:?}");
            assert_eq!(
                actual
                    .iter()
                    .copied()
                    .collect::<std::collections::BTreeSet<_>>()
                    .len(),
                ordered.len()
            );
        }
        assert!(map.range_from_wrapping(id(3, 2), 0).next().is_none());
        assert_eq!(
            map.range_from_wrapping(id(255, 0), 1)
                .map(|(key, _)| *key)
                .collect::<Vec<_>>(),
            vec![id(255, 0)]
        );
        let empty: Sharded<AccountId, u32> = Sharded::default();
        assert!(empty.range_from_wrapping(id(255, 0), 100).next().is_none());
    }

    #[test]
    fn wrapping_range_bounds_rejected_entries_and_skips_a_large_prefix_by_seek() {
        use std::{cell::Cell, cmp::Ordering, rc::Rc};
        #[derive(Clone)]
        struct CountedKey {
            account: AccountId,
            comparisons: Rc<Cell<usize>>,
        }
        impl PartialEq for CountedKey {
            fn eq(&self, other: &Self) -> bool {
                self.account == other.account
            }
        }
        impl Eq for CountedKey {}
        impl PartialOrd for CountedKey {
            fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
                Some(self.cmp(other))
            }
        }
        impl Ord for CountedKey {
            fn cmp(&self, other: &Self) -> Ordering {
                self.comparisons.set(self.comparisons.get() + 1);
                self.account.cmp(&other.account)
            }
        }
        impl ShardKey for CountedKey {
            fn shard(&self) -> usize {
                self.account.shard()
            }
        }
        let comparisons = Rc::new(Cell::new(0));
        let key = |value: u32| {
            let mut bytes = [3; 32];
            bytes[28..].copy_from_slice(&value.to_be_bytes());
            CountedKey {
                account: AccountId::from_bytes(bytes),
                comparisons: Rc::clone(&comparisons),
            }
        };
        let mut map = Sharded::default();
        for value in 0..5_000 {
            map.insert(key(value), value);
        }
        comparisons.set(0);
        let values: Vec<_> = map
            .range_from_wrapping(key(2_500), 4)
            .map(|(_, value)| *value)
            .collect();
        assert_eq!(values, vec![2_500, 2_501, 2_502, 2_503]);
        assert!(
            comparisons.get() < 128,
            "range setup compared {} keys instead of seeking past the 2,500-key prefix",
            comparisons.get()
        );
        for budget in [0, 1, 4, 128, 6_000] {
            let calls = Cell::new(0);
            let found = map
                .range_from_wrapping(key(4_990), budget)
                .filter(|_| {
                    calls.set(calls.get() + 1);
                    false
                })
                .take(2)
                .count();
            assert_eq!(found, 0);
            assert_eq!(
                calls.get(),
                budget.min(5_000),
                "rejected members still spend the examined budget"
            );
        }
    }
}
