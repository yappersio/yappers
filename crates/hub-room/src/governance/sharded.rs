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

use hub_core::ids::{AccountId, ChannelKeyEpochId, RoomCategoryId, RoomChannelId, RoomOperationId};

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
    ChannelKeyEpochId,
    RoomCategoryId,
    RoomChannelId,
    RoomOperationId
);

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

    pub(super) fn values(&self) -> impl Iterator<Item = &V> + '_ {
        self.iter().map(|(_, value)| value)
    }
}

impl<K: ShardKey, V> Sharded<K, V> {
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
}
