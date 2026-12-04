//! The endpoints that authenticated a mailbox session on this service lately, with the
//! allocation each proved and whether it was established then: what a service beside the
//! mailbox (its link preview service) serves, and the account it charges (MBX-03: endpoint ids
//! are free, so a requester is its account, never its endpoint). Only an endpoint that proved an
//! allocation is named, so strangers cannot fill it.
//! Bounded in entries ([`AUTHENTICATED_ENDPOINTS_MAX`], the least recently authenticated going
//! first, so a new one always gets in) and in time ([`AUTHENTICATED_ENDPOINT_TTL`] since an
//! endpoint last authenticated). Kept in memory only.

use std::{
    collections::{BTreeMap, HashMap},
    sync::{Arc, Mutex, PoisonError},
    time::{Duration, Instant},
};

/// The most endpoints the set names at once.
pub const AUTHENTICATED_ENDPOINTS_MAX: usize = 65_536;
/// How long an endpoint stays named after it last authenticated.
pub const AUTHENTICATED_ENDPOINT_TTL: Duration = Duration::from_secs(24 * 60 * 60);

/// What an endpoint proved when it last authenticated.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Authenticated {
    /// The allocation its session proved.
    pub account: [u8; 32],
    /// Whether the store counted that allocation as established then.
    pub established: bool,
}

/// A shared, bounded set of endpoints that authenticated a mailbox session lately.
#[derive(Clone, Debug)]
pub struct AuthenticatedEndpoints {
    book: Arc<Mutex<Book>>,
}

#[derive(Debug)]
struct Book {
    capacity: usize,
    ttl: Duration,
    /// Each endpoint's last authentication, its place in `order`, and its [`Authenticated`].
    endpoints: HashMap<[u8; 32], (Instant, u64, Authenticated)>,
    /// The endpoints by last authentication, oldest first.
    order: BTreeMap<u64, [u8; 32]>,
    next: u64,
}

impl Default for AuthenticatedEndpoints {
    fn default() -> Self {
        Self::bounded(AUTHENTICATED_ENDPOINTS_MAX, AUTHENTICATED_ENDPOINT_TTL)
    }
}

impl AuthenticatedEndpoints {
    fn bounded(capacity: usize, ttl: Duration) -> Self {
        Self {
            book: Arc::new(Mutex::new(Book {
                capacity,
                ttl,
                endpoints: HashMap::new(),
                order: BTreeMap::new(),
                next: 0,
            })),
        }
    }

    /// Names `endpoint`, which just authenticated a session as `who`, or refreshes it.
    pub fn note(&self, endpoint: [u8; 32], who: Authenticated) {
        self.note_at(endpoint, who, Instant::now());
    }

    /// What `endpoint` proved, if it authenticated a session within
    /// [`AUTHENTICATED_ENDPOINT_TTL`].
    #[must_use]
    pub fn get(&self, endpoint: &[u8; 32]) -> Option<Authenticated> {
        self.get_at(endpoint, Instant::now())
    }

    fn note_at(&self, endpoint: [u8; 32], who: Authenticated, now: Instant) {
        let mut book = self.book.lock().unwrap_or_else(PoisonError::into_inner);
        let Book {
            capacity,
            ttl,
            endpoints,
            order,
            next,
        } = &mut *book;
        if let Some((_, place, _)) = endpoints.remove(&endpoint) {
            order.remove(&place);
        }
        // The expired go first, then the least recently authenticated while full.
        while let Some((&place, &oldest)) = order.first_key_value() {
            let expired = endpoints
                .get(&oldest)
                .is_none_or(|(seen, _, _)| now.saturating_duration_since(*seen) >= *ttl);
            if !expired && endpoints.len() < *capacity {
                break;
            }
            order.remove(&place);
            endpoints.remove(&oldest);
        }
        if *capacity == 0 {
            return;
        }
        let place = *next;
        *next += 1;
        endpoints.insert(endpoint, (now, place, who));
        order.insert(place, endpoint);
    }

    fn get_at(&self, endpoint: &[u8; 32], now: Instant) -> Option<Authenticated> {
        let book = self.book.lock().unwrap_or_else(PoisonError::into_inner);
        book.endpoints
            .get(endpoint)
            .filter(|(seen, _, _)| now.saturating_duration_since(*seen) < book.ttl)
            .map(|(_, _, who)| *who)
    }

    #[cfg(test)]
    fn contains_at(&self, endpoint: &[u8; 32], now: Instant) -> bool {
        self.get_at(endpoint, now).is_some()
    }

    #[cfg(test)]
    fn len(&self) -> usize {
        self.book
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .endpoints
            .len()
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::indexing_slicing)]
    use super::*;

    const WHO: Authenticated = Authenticated {
        account: [9; 32],
        established: false,
    };

    fn endpoint(marker: u16) -> [u8; 32] {
        let mut endpoint = [0; 32];
        endpoint[..2].copy_from_slice(&marker.to_be_bytes());
        endpoint
    }

    #[test]
    fn a_noted_endpoint_is_named_and_no_other() {
        let set = AuthenticatedEndpoints::default();
        set.note(endpoint(1), WHO);
        assert_eq!(set.get(&endpoint(1)), Some(WHO));
        assert!(set.get(&endpoint(2)).is_none());
        // A clone shares the set.
        let clone = set.clone();
        clone.note(endpoint(2), WHO);
        assert!(set.get(&endpoint(2)).is_some());
    }

    #[test]
    fn an_endpoint_expires_a_day_after_its_last_authentication() {
        let set = AuthenticatedEndpoints::default();
        let start = Instant::now();
        set.note_at(endpoint(1), WHO, start);
        let almost = start + AUTHENTICATED_ENDPOINT_TTL - Duration::from_secs(1);
        assert!(set.contains_at(&endpoint(1), almost));
        assert!(!set.contains_at(&endpoint(1), start + AUTHENTICATED_ENDPOINT_TTL));
        // Authenticating again refreshes it.
        set.note_at(endpoint(1), WHO, almost);
        assert!(set.contains_at(&endpoint(1), start + AUTHENTICATED_ENDPOINT_TTL));
        assert!(!set.contains_at(&endpoint(1), almost + AUTHENTICATED_ENDPOINT_TTL));
        // An expired one is dropped the next time anything is noted.
        set.note_at(endpoint(2), WHO, almost + AUTHENTICATED_ENDPOINT_TTL);
        assert_eq!(set.len(), 1);
    }

    #[test]
    fn the_set_is_bounded_and_the_least_recently_authenticated_goes_first() {
        let set = AuthenticatedEndpoints::bounded(3, AUTHENTICATED_ENDPOINT_TTL);
        let start = Instant::now();
        for (offset, marker) in [1, 2, 3].into_iter().enumerate() {
            set.note_at(
                endpoint(marker),
                WHO,
                start + Duration::from_secs(offset as u64),
            );
        }
        // Endpoint 1 authenticates again, so 2 is now the oldest.
        set.note_at(endpoint(1), WHO, start + Duration::from_secs(10));
        set.note_at(endpoint(4), WHO, start + Duration::from_secs(11));
        let now = start + Duration::from_secs(12);
        assert_eq!(set.len(), 3);
        assert!(!set.contains_at(&endpoint(2), now));
        for marker in [1, 3, 4] {
            assert!(set.contains_at(&endpoint(marker), now), "{marker}");
        }
        // A flood of new endpoints keeps it at its bound, the newest always in.
        for marker in 100..1_000 {
            set.note_at(endpoint(marker), WHO, now);
            assert!(set.contains_at(&endpoint(marker), now));
        }
        assert_eq!(set.len(), 3);
    }

    #[test]
    fn the_production_bound_holds() {
        let set = AuthenticatedEndpoints::default();
        let now = Instant::now();
        for marker in 0..=u16::MAX {
            set.note_at(endpoint(marker), WHO, now);
        }
        let mut extra = endpoint(0);
        extra[2] = 1;
        set.note_at(extra, WHO, now);
        assert_eq!(set.len(), AUTHENTICATED_ENDPOINTS_MAX);
        assert!(set.contains_at(&extra, now));
        assert!(!set.contains_at(&endpoint(0), now));
    }
}
