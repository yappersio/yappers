//! Process-local cache of accepted account authorities (ADR 0055 plan slice
//! P3).
//!
//! B1 after P2 found resolving an author's [`AcceptedRoomAccountAuthority`]
//! costing about 0.55 ms of every admission: each resolve reloaded the
//! account's whole governance closure, re-ran
//! `hub_viewbase::validate_complete_governance` over every signature, rebuilt
//! the manifest commitment and, for a peer, paged through every trusted
//! manifest -- to build the same authority as the time before. This cache
//! keeps, per account and room, the last authority built together with the
//! [`RoomAccountAuthorityStamp`] read right before building it: the rows its
//! inputs live under, which every write of a governance operation or a
//! trusted manifest rewrites and which never return to an earlier value (see
//! `hub_store::RoomAccountAuthorityStamp`). A resolve reads the stamp -- one
//! small store read -- and returns the cached authority itself when it is
//! unchanged; any other stamp builds exactly as without the cache, and the
//! new authority replaces the entry.
//!
//! An entry never claims a stamp newer than what it was built from, since
//! the stamp is read before the inputs: a write racing a build leaves an
//! entry under a stamp the next resolve no longer reads, which rebuilds.
//! Correctness never rests on an explicit invalidation, but
//! `super::ScopedRoomUseCases::persist_peer_account_authority`, the path that
//! writes a peer's authority rows, still drops the peer's entries.
//!
//! P2.1 (ADR 0057 D10, A-3): entries are keyed by account -- the stamp is
//! the account's, whatever the room -- each holding the authority built for
//! every room it was asked for. S8: the cache is sized to the largest Space
//! this device holds plus [`CACHE_MARGIN`], never below
//! [`MIN_CACHED_ACCOUNTS`] and never above [`MAX_CACHED_ACCOUNTS`], so a pass
//! over one Space never evicts what the pass itself needs; past its size it
//! evicts the least recently used account in order. Its `Mutex` is held for
//! one lookup, insert or invalidation, never across a store read or a build.

use std::{
    collections::BTreeMap,
    sync::{Arc, Mutex, MutexGuard, PoisonError},
};

use hub_core::ids::{AccountId, RoomId};
use hub_room::AcceptedRoomAccountAuthority;
use hub_store::RoomAccountAuthorityStamp;

use super::ScopedRoomError;

/// S8: the most accounts the cache holds, whatever the Spaces' sizes: the
/// hard ceiling for an unusually large Space. An authority holds its
/// account's governance closure and manifests, a few kilobytes for an
/// ordinary account.
pub(super) const MAX_CACHED_ACCOUNTS: usize = 16_384;

/// S8: the fewest accounts the cache holds, whatever the Spaces' sizes.
pub(super) const MIN_CACHED_ACCOUNTS: usize = 1_024;

/// S8: the room a pass over the largest Space needs beyond its members.
pub(super) const CACHE_MARGIN: usize = 256;

/// One account's cached authorities: the stamp they were built under, and
/// the authority of each room it was resolved for.
struct CachedAccount {
    stamp: RoomAccountAuthorityStamp,
    rooms: BTreeMap<RoomId, Arc<AcceptedRoomAccountAuthority>>,
    /// Monotonic "last used" tick for least-recently-used eviction.
    touched_at: u64,
}

#[derive(Default)]
struct CachedAuthorities {
    entries: BTreeMap<AccountId, CachedAccount>,
    /// S8: each held Space's member count, as last noted: the largest sizes
    /// the cache.
    members: BTreeMap<RoomId, usize>,
    /// S8: the least recently used accounts first, so eviction is one
    /// `pop_first`, never a scan.
    order: BTreeMap<u64, AccountId>,
    /// The most recently assigned `touched_at`. Wraps rather than panics; a
    /// `u64` tick never wraps within one process's lifetime in practice.
    next_tick: u64,
}

impl CachedAuthorities {
    fn bump_tick(&mut self) -> u64 {
        self.next_tick = self.next_tick.wrapping_add(1);
        self.next_tick
    }

    /// S8: the largest noted Space plus a margin, within the cache's bounds.
    fn capacity(&self, ceiling: usize) -> usize {
        let largest = self.members.values().copied().max().unwrap_or(0);
        largest
            .saturating_add(CACHE_MARGIN)
            .max(MIN_CACHED_ACCOUNTS)
            .min(ceiling)
    }

    fn remove(&mut self, account_id: AccountId) -> Option<CachedAccount> {
        let entry = self.entries.remove(&account_id)?;
        self.order.remove(&entry.touched_at);
        Some(entry)
    }
}

/// One app's cache of accepted account authorities, held by
/// `registry::ScopedRoomRuntime` and served through [`Self::resolve`].
pub(super) struct AuthorityCache {
    authorities: Mutex<CachedAuthorities>,
    /// The hard ceiling: [`MAX_CACHED_ACCOUNTS`] in production (see
    /// `Default`); a smaller value only ever comes from a test exercising
    /// eviction, and 0 caches nothing.
    capacity: usize,
    /// Test-only: how many resolves built an authority rather than finding
    /// it cached.
    #[cfg(test)]
    builds: std::sync::atomic::AtomicU64,
}

impl Default for AuthorityCache {
    fn default() -> Self {
        Self::with_capacity(MAX_CACHED_ACCOUNTS)
    }
}

impl AuthorityCache {
    /// The bot swarm's memory breakdown (`crate::swarm_hooks`): the
    /// accounts whose authority is cached.
    #[cfg(feature = "swarm-hooks")]
    pub(super) fn swarm_entries(&self) -> usize {
        self.lock().entries.len()
    }

    pub(super) fn with_capacity(capacity: usize) -> Self {
        Self {
            authorities: Mutex::new(CachedAuthorities::default()),
            capacity,
            #[cfg(test)]
            builds: std::sync::atomic::AtomicU64::new(0),
        }
    }

    /// Locks the entries, recovering from poisoning the same way every other
    /// guard in this crate does: a panic while holding it must not wedge
    /// every later caller.
    fn lock(&self) -> MutexGuard<'_, CachedAuthorities> {
        self.authorities
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    /// S8: `room_id` holds `members` members now; the largest held Space plus
    /// a margin sizes the cache, within its hard ceiling.
    pub(super) fn note_members(&self, room_id: RoomId, members: usize) {
        self.lock().members.insert(room_id, members);
    }

    /// Test-only: the account bound the noted Spaces give the cache.
    #[cfg(test)]
    pub(super) fn capacity(&self) -> usize {
        self.lock().capacity(self.capacity)
    }

    /// `account_id`'s authority for `room_id`: the cached one when it was
    /// built under `stamp`, read by the caller right before this call, else
    /// whatever `build` builds from the store, cached under `stamp` when
    /// `keep`. `build` returning `None` -- nothing to build from -- caches
    /// nothing. NW-16: a caller passes `keep` false for a room this device
    /// does not hold, so a stranger's handshakes for random room ids keep no
    /// copy of an authority per room id.
    pub(super) fn resolve(
        &self,
        room_id: RoomId,
        account_id: AccountId,
        stamp: RoomAccountAuthorityStamp,
        keep: bool,
        build: impl FnOnce() -> Result<Option<AcceptedRoomAccountAuthority>, ScopedRoomError>,
    ) -> Result<Option<Arc<AcceptedRoomAccountAuthority>>, ScopedRoomError> {
        if let Some(authority) = self.lookup(room_id, account_id, &stamp) {
            return Ok(Some(authority));
        }
        #[cfg(test)]
        self.builds
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let Some(authority) = build()? else {
            return Ok(None);
        };
        let authority = Arc::new(authority);
        if keep {
            self.insert(room_id, account_id, stamp, Arc::clone(&authority));
        }
        Ok(Some(authority))
    }

    /// `account_id`'s cached authority for `room_id` if it was built under
    /// `stamp`. Counts as a use for eviction.
    fn lookup(
        &self,
        room_id: RoomId,
        account_id: AccountId,
        stamp: &RoomAccountAuthorityStamp,
    ) -> Option<Arc<AcceptedRoomAccountAuthority>> {
        let mut authorities = self.lock();
        let tick = authorities.bump_tick();
        let entry = authorities.entries.get_mut(&account_id)?;
        if entry.stamp != *stamp {
            return None;
        }
        let authority = Arc::clone(entry.rooms.get(&room_id)?);
        let previous = entry.touched_at;
        entry.touched_at = tick;
        authorities.order.remove(&previous);
        authorities.order.insert(tick, account_id);
        Some(authority)
    }

    /// Stores `authority` as `account_id`'s for `room_id`, built under
    /// `stamp` -- an entry under another stamp starts afresh -- evicting the
    /// least recently used accounts first while the cache is full. A scan
    /// for the oldest tick rather than an O(1) LRU list: it runs only on a
    /// build into a full cache.
    fn insert(
        &self,
        room_id: RoomId,
        account_id: AccountId,
        stamp: RoomAccountAuthorityStamp,
        authority: Arc<AcceptedRoomAccountAuthority>,
    ) {
        if self.capacity == 0 {
            return;
        }
        let mut authorities = self.lock();
        let touched_at = authorities.bump_tick();
        if let Some(entry) = authorities
            .entries
            .get_mut(&account_id)
            .filter(|entry| entry.stamp == stamp)
        {
            entry.rooms.insert(room_id, authority);
            let previous = entry.touched_at;
            entry.touched_at = touched_at;
            authorities.order.remove(&previous);
            authorities.order.insert(touched_at, account_id);
            return;
        }
        authorities.remove(account_id);
        let capacity = authorities.capacity(self.capacity);
        while authorities.entries.len() >= capacity {
            let Some((_, oldest)) = authorities.order.pop_first() else {
                break;
            };
            authorities.entries.remove(&oldest);
        }
        authorities.order.insert(touched_at, account_id);
        authorities.entries.insert(
            account_id,
            CachedAccount {
                stamp,
                rooms: BTreeMap::from([(room_id, authority)]),
                touched_at,
            },
        );
    }

    /// Drops every room's entry for `account_id`.
    pub(super) fn invalidate_account(&self, account_id: AccountId) {
        self.lock().remove(account_id);
    }

    /// SW-16: the store opened its database again in place, from the disk;
    /// every entry goes, so each authority is built again from what the
    /// store holds now.
    pub(super) fn forget_what_the_store_lost(&self) {
        let mut authorities = self.lock();
        authorities.entries.clear();
        authorities.order.clear();
    }

    /// Test-only: how many resolves have built an authority so far.
    #[cfg(test)]
    pub(super) fn builds(&self) -> u64 {
        self.builds.load(std::sync::atomic::Ordering::Relaxed)
    }

    /// Test-only: whether an authority is cached for `room_id` and
    /// `account_id`, under any stamp.
    #[cfg(test)]
    pub(super) fn holds(&self, room_id: RoomId, account_id: AccountId) -> bool {
        self.lock()
            .entries
            .get(&account_id)
            .is_some_and(|entry| entry.rooms.contains_key(&room_id))
    }
}
