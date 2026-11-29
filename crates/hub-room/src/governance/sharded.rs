//! A map whose copies share their parts (P-SPACE-CHECKPOINTS SC1): the
//! governance state is kept one record at a time while readers still hold
//! the version before a change, so copying it must not copy every member.
//! [`Sharded`] splits a map into [`SHARDS`] groups of [`SHARDS`] parts by the
//! first twelve bits of its key, each group and each part behind an `Arc`: a
//! copy shares every group, and a change copies only the group and the part
//! it touches -- a sixty-fourth of a group's headers and a four-thousandth of
//! the entries -- so a batch of changes spread over the keys copies what it
//! touches, not the map (round 11). The keys are hashes, so the parts stay
//! even.
//!
//! The part of a key is its leading bits, so the parts in order hold the
//! keys in order and iterating them in turn iterates the map in key order,
//! exactly as a `BTreeMap` would.

use std::{collections::BTreeMap, fmt, sync::Arc};

use hub_core::ids::{
    AccountId, ChainRef, ChannelKeyEpochId, RoomCategoryId, RoomChannelId, RoomOperationId,
};

/// How many groups a [`Sharded`] map holds, and how many parts each group.
pub(super) const SHARDS: usize = 64;

/// A key of a [`Sharded`] map: which part it lives in, of `SHARDS * SHARDS`,
/// monotone in the key's order.
pub(super) trait ShardKey: Ord {
    fn shard(&self) -> usize;
}

/// The part of a key whose leading bytes are `bytes`: its first twelve bits.
fn part_of(bytes: &[u8]) -> usize {
    (usize::from(bytes[0]) << 4) | usize::from(bytes[1] >> 4)
}

macro_rules! id_shard_key {
    ($($id:ty),*) => {
        $(
            impl ShardKey for $id {
                fn shard(&self) -> usize {
                    part_of(self.as_bytes())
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
        part_of(self)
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

/// One part: the entries of one twelve-bit key prefix.
type Part<K, V> = Option<Arc<BTreeMap<K, V>>>;

/// One group: the parts of one six-bit key prefix.
type Group<K, V> = Vec<Part<K, V>>;

/// A map split into groups of parts shared between its copies (see the
/// module documentation). An empty group or part holds no allocation.
pub(super) struct Sharded<K, V> {
    shards: Vec<Option<Arc<Group<K, V>>>>,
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
    /// Every non-empty part with its index, ascending.
    fn parts(&self) -> impl Iterator<Item = (usize, &BTreeMap<K, V>)> + '_ {
        self.shards
            .iter()
            .enumerate()
            .filter_map(|(outer, group)| group.as_ref().map(|group| (outer, group)))
            .flat_map(|(outer, group)| {
                group.iter().enumerate().filter_map(move |(inner, part)| {
                    part.as_ref()
                        .map(|part| (outer * SHARDS + inner, part.as_ref()))
                })
            })
    }

    /// The part at `index`, if it holds anything.
    fn part(&self, index: usize) -> Option<&BTreeMap<K, V>> {
        self.shards[index / SHARDS].as_ref()?[index % SHARDS].as_deref()
    }

    /// The keys whose value differs between `self` and `other` (present in
    /// one only, or unequal by `equal`), with `self`'s value, in key order:
    /// parts both share are skipped unread. `None` once more than `limit`
    /// keys differ.
    pub(super) fn changes_by<'a>(
        &'a self,
        other: &'a Self,
        limit: usize,
        equal: impl Fn(&V, &V) -> bool,
    ) -> Option<Vec<(&'a K, Option<&'a V>)>>
    where
        K: Ord,
    {
        let mut changes = Vec::new();
        for (left, right) in self.shards.iter().zip(&other.shards) {
            if let (Some(left), Some(right)) = (left, right)
                && Arc::ptr_eq(left, right)
            {
                continue;
            }
            for inner in 0..SHARDS {
                let part = |group: &'a Option<Arc<Group<K, V>>>| {
                    group
                        .as_ref()
                        .and_then(|group| group.get(inner))
                        .and_then(|part| part.as_ref())
                };
                let (left, right) = (part(left), part(right));
                if let (Some(left), Some(right)) = (left, right)
                    && Arc::ptr_eq(left, right)
                {
                    continue;
                }
                if let Some(left) = left {
                    for (key, value) in left.iter() {
                        if right
                            .and_then(|right| right.get(key))
                            .is_none_or(|old| !equal(value, old))
                        {
                            changes.push((key, Some(value)));
                        }
                    }
                }
                if let Some(right) = right {
                    for key in right.keys() {
                        if !left.is_some_and(|left| left.contains_key(key)) {
                            changes.push((key, None));
                        }
                    }
                }
                if changes.len() > limit {
                    return None;
                }
            }
        }
        changes.sort_by(|left, right| left.0.cmp(right.0));
        Some(changes)
    }

    pub(super) fn same_values_by(&self, other: &Self, equal: impl Fn(&V, &V) -> bool) -> bool
    where
        K: Eq,
    {
        let same_part = |left: &Part<K, V>, right: &Part<K, V>| match (left, right) {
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
        };
        self.shards
            .iter()
            .zip(&other.shards)
            .all(|(left, right)| match (left, right) {
                (None, None) => true,
                (Some(left), Some(right)) if Arc::ptr_eq(left, right) => true,
                (Some(left), Some(right)) => left
                    .iter()
                    .zip(right.iter())
                    .all(|(left, right)| same_part(left, right)),
                _ => false,
            })
    }

    /// Cardinality from the part headers, without visiting entries.
    pub(super) fn len(&self) -> usize {
        self.parts().map(|(_, part)| part.len()).sum()
    }

    /// Every entry, ascending by key.
    pub(super) fn iter(&self) -> impl Iterator<Item = (&K, &V)> + '_ {
        self.parts().flat_map(|(_, part)| part.iter())
    }

    pub(super) fn keys(&self) -> impl Iterator<Item = &K> + '_ {
        self.iter().map(|(key, _)| key)
    }

    /// Test-only: how many of the parts this map does not share with
    /// `other`.
    #[cfg(test)]
    pub(super) fn differing_shards(&self, other: &Self) -> usize {
        let mut differing = 0;
        for (left, right) in self.shards.iter().zip(&other.shards) {
            match (left, right) {
                (None, None) => {}
                (Some(left), Some(right)) if Arc::ptr_eq(left, right) => {}
                (left, right) => {
                    for inner in 0..SHARDS {
                        let left = left.as_ref().and_then(|group| group[inner].as_ref());
                        let right = right.as_ref().and_then(|group| group[inner].as_ref());
                        differing += usize::from(match (left, right) {
                            (None, None) => false,
                            (Some(left), Some(right)) => !Arc::ptr_eq(left, right),
                            _ => true,
                        });
                    }
                }
            }
        }
        differing
    }

    /// Test-only: the bytes this map's own allocations hold, counting each
    /// shared group or part once however many maps share it.
    #[cfg(test)]
    pub(super) fn estimated_bytes(&self, seen: &mut std::collections::BTreeSet<usize>) -> usize {
        let mut bytes = self.shards.capacity() * std::mem::size_of::<Option<Arc<Group<K, V>>>>();
        for group in self.shards.iter().flatten() {
            let pointer = Arc::as_ptr(group) as *const () as usize;
            if !seen.insert(pointer) {
                continue;
            }
            bytes += group.capacity() * std::mem::size_of::<Part<K, V>>();
            for part in group.iter().flatten() {
                let pointer = Arc::as_ptr(part) as *const () as usize;
                if seen.insert(pointer) {
                    bytes += std::mem::size_of::<BTreeMap<K, V>>()
                        + part.len() * (std::mem::size_of::<(K, V)>() + 24);
                }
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
    /// Seek once within its part, then inspect only the remaining part headers.
    pub(super) fn range_after(&self, after: Option<K>) -> impl Iterator<Item = (&K, &V)> + '_ {
        use std::ops::Bound;
        let index = after.as_ref().map_or(0, ShardKey::shard);
        let first = self
            .part(index)
            .map(|part| {
                part.range((
                    after.map_or(Bound::Unbounded, Bound::Excluded),
                    Bound::Unbounded,
                ))
            })
            .into_iter()
            .flatten();
        first.chain(
            self.parts()
                .filter(move |(at, _)| *at > index)
                .flat_map(|(_, part)| part.iter()),
        )
    }

    /// Starts at `start` inclusively, ascending, then wraps once to smaller keys. The limit
    /// counts examined entries before a caller filters them. Range seeks skip the prefix
    /// without visiting it; only part headers are inspected.
    pub(super) fn range_from_wrapping(
        &self,
        start: K,
        examined_budget: usize,
    ) -> impl Iterator<Item = (&K, &V)> + '_
    where
        K: Clone,
    {
        let index = start.shard();
        let starting_part = self.part(index);
        let first = starting_part
            .map(|part| part.range(start.clone()..))
            .into_iter()
            .flatten();
        let wrapped_start = starting_part
            .map(|part| part.range(..start))
            .into_iter()
            .flatten();
        first
            .chain(
                self.parts()
                    .filter(move |(at, _)| *at > index)
                    .flat_map(|(_, part)| part.iter()),
            )
            .chain(
                self.parts()
                    .take_while(move |(at, _)| *at < index)
                    .flat_map(|(_, part)| part.iter()),
            )
            .chain(wrapped_start)
            .take(examined_budget)
    }

    pub(super) fn get(&self, key: &K) -> Option<&V> {
        self.part(key.shard())?.get(key)
    }

    pub(super) fn contains_key(&self, key: &K) -> bool {
        self.get(key).is_some()
    }
}

impl<K: ShardKey + Clone, V: Clone> Sharded<K, V> {
    /// The part holding `key`, its group and itself copied first if a copy
    /// of the map shares them.
    fn shard_mut(&mut self, key: &K) -> &mut BTreeMap<K, V> {
        let index = key.shard();
        let group = self.shards[index / SHARDS].get_or_insert_with(|| Arc::new(vec![None; SHARDS]));
        let part = Arc::make_mut(group)[index % SHARDS].get_or_insert_with(Arc::default);
        Arc::make_mut(part)
    }

    pub(super) fn insert(&mut self, key: K, value: V) -> Option<V> {
        self.shard_mut(&key).insert(key, value)
    }

    pub(super) fn remove(&mut self, key: &K) -> Option<V> {
        let index = key.shard();
        if !self.part(index).is_some_and(|part| part.contains_key(key)) {
            return None;
        }
        let slot = &mut self.shards[index / SHARDS];
        let group = Arc::make_mut(slot.as_mut()?);
        let part = group[index % SHARDS].as_mut()?;
        let map = Arc::make_mut(part);
        let removed = map.remove(key);
        if map.is_empty() {
            group[index % SHARDS] = None;
            if group.iter().all(Option::is_none) {
                *slot = None;
            }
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
        let untouched = id(250, 0).shard() / SHARDS;
        assert!(Arc::ptr_eq(
            map.shards[untouched].as_ref().unwrap(),
            copy.shards[untouched].as_ref().unwrap()
        ));
        assert_eq!(map.differing_shards(&copy), 1);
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
