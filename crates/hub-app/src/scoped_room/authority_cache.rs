//! Process-local cache of accepted account authorities (ADR 0055 plan slice
//! P3).
//!
//! B1 after P2 found resolving an author's [`AcceptedRoomAccountAuthority`]
//! costing about 0.55 ms of every admission: each resolve reloaded the
//! account's whole governance closure, re-ran
//! `hub_viewbase::validate_complete_governance` over every signature, rebuilt
//! the manifest commitment and, for a peer, paged through every trusted
//! manifest -- to build the same authority as the time before. This cache
//! keeps, per (room, account), the last authority built together with the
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
//! Bounded by [`MAX_CACHED_AUTHORITIES`] entries, evicting the least recently
//! used first. Its `Mutex` is held for one lookup, insert or invalidation,
//! never across a store read or a build.

use std::{
    collections::BTreeMap,
    sync::{Arc, Mutex, MutexGuard, PoisonError},
};

use hub_core::ids::{AccountId, RoomId};
use hub_room::AcceptedRoomAccountAuthority;
use hub_store::RoomAccountAuthorityStamp;

use super::ScopedRoomError;

/// Upper bound on cached authorities, one per (room, account): every member
/// of two 500-member Spaces, with room to spare. An authority holds its
/// account's governance closure and manifests, a few kilobytes for an
/// ordinary account.
const MAX_CACHED_AUTHORITIES: usize = 1_024;

struct CachedAuthority {
    stamp: RoomAccountAuthorityStamp,
    authority: Arc<AcceptedRoomAccountAuthority>,
    /// Monotonic "last used" tick for least-recently-used eviction.
    touched_at: u64,
}

#[derive(Default)]
struct CachedAuthorities {
    entries: BTreeMap<(RoomId, AccountId), CachedAuthority>,
    /// The most recently assigned `touched_at`. Wraps rather than panics; a
    /// `u64` tick never wraps within one process's lifetime in practice.
    next_tick: u64,
}

impl CachedAuthorities {
    fn bump_tick(&mut self) -> u64 {
        self.next_tick = self.next_tick.wrapping_add(1);
        self.next_tick
    }
}

/// One app's cache of accepted account authorities, held by
/// `registry::ScopedRoomRuntime` and served through [`Self::resolve`].
pub(super) struct AuthorityCache {
    authorities: Mutex<CachedAuthorities>,
    /// [`MAX_CACHED_AUTHORITIES`] in production (see `Default`); a smaller
    /// value only ever comes from a test exercising eviction.
    capacity: usize,
    /// Test-only: how many resolves built an authority rather than finding
    /// it cached.
    #[cfg(test)]
    builds: std::sync::atomic::AtomicU64,
}

impl Default for AuthorityCache {
    fn default() -> Self {
        Self::with_capacity(MAX_CACHED_AUTHORITIES)
    }
}

impl AuthorityCache {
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

    /// `account_id`'s authority for `room_id`: the cached one when it was
    /// built under `stamp`, read by the caller right before this call, else
    /// whatever `build` builds from the store, cached under `stamp`. `build`
    /// returning `None` -- nothing to build from -- caches nothing.
    pub(super) fn resolve(
        &self,
        room_id: RoomId,
        account_id: AccountId,
        stamp: RoomAccountAuthorityStamp,
        build: impl FnOnce() -> Result<Option<AcceptedRoomAccountAuthority>, ScopedRoomError>,
    ) -> Result<Option<Arc<AcceptedRoomAccountAuthority>>, ScopedRoomError> {
        let key = (room_id, account_id);
        if let Some(authority) = self.lookup(key, &stamp) {
            return Ok(Some(authority));
        }
        #[cfg(test)]
        self.builds
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let Some(authority) = build()? else {
            return Ok(None);
        };
        let authority = Arc::new(authority);
        self.insert(key, stamp, Arc::clone(&authority));
        Ok(Some(authority))
    }

    /// `key`'s cached authority if it was built under `stamp`. Counts as a
    /// use for eviction.
    fn lookup(
        &self,
        key: (RoomId, AccountId),
        stamp: &RoomAccountAuthorityStamp,
    ) -> Option<Arc<AcceptedRoomAccountAuthority>> {
        let mut authorities = self.lock();
        let tick = authorities.bump_tick();
        let entry = authorities.entries.get_mut(&key)?;
        if entry.stamp != *stamp {
            return None;
        }
        entry.touched_at = tick;
        Some(Arc::clone(&entry.authority))
    }

    /// Stores `authority` as `key`'s, built under `stamp`, evicting the
    /// least recently used entries first while the cache is full. A scan
    /// for the oldest tick rather than an O(1) LRU list, like the reduced
    /// state cache: it runs only on a build.
    fn insert(
        &self,
        key: (RoomId, AccountId),
        stamp: RoomAccountAuthorityStamp,
        authority: Arc<AcceptedRoomAccountAuthority>,
    ) {
        if self.capacity == 0 {
            return;
        }
        let mut authorities = self.lock();
        authorities.entries.remove(&key);
        while authorities.entries.len() >= self.capacity {
            let Some(oldest) = authorities
                .entries
                .iter()
                .min_by_key(|(_, entry)| entry.touched_at)
                .map(|(candidate, _)| *candidate)
            else {
                break;
            };
            authorities.entries.remove(&oldest);
        }
        let touched_at = authorities.bump_tick();
        authorities.entries.insert(
            key,
            CachedAuthority {
                stamp,
                authority,
                touched_at,
            },
        );
    }

    /// Drops every room's entry for `account_id`.
    pub(super) fn invalidate_account(&self, account_id: AccountId) {
        self.lock()
            .entries
            .retain(|(_, cached_account_id), _| *cached_account_id != account_id);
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
        self.lock().entries.contains_key(&(room_id, account_id))
    }
}
