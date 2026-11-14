//! The endpoint ids a pkarr relay returned a record for lately, so the DHT
//! lookup can stay quiet about them ([`super::dht_lookup`]).

use std::{
    collections::HashMap,
    sync::{Arc, Mutex, PoisonError},
    time::{Duration, Instant},
};

use iroh::EndpointId;

/// The endpoint ids a pkarr relay returned a record for lately, shared by one
/// endpoint's lookups.
#[derive(Clone, Debug, Default)]
pub(super) struct PkarrFound(Arc<Mutex<HashMap<EndpointId, Instant>>>);

/// How long a record a pkarr relay returned keeps the DHT quiet about its id.
const FOUND_FOR: Duration = Duration::from_secs(60);
/// The most ids remembered; at that many the oldest goes first.
const MAX_FOUND: usize = 1_024;

impl PkarrFound {
    /// Records that a pkarr relay returned a record for `id` at `now`.
    pub(super) fn note(&self, id: EndpointId, now: Instant) {
        let mut found = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        found.retain(|_, at| now.saturating_duration_since(*at) < FOUND_FOR);
        if !found.contains_key(&id)
            && found.len() >= MAX_FOUND
            && let Some(oldest) = found.iter().min_by_key(|(_, at)| **at).map(|(id, _)| *id)
        {
            found.remove(&oldest);
        }
        found.insert(id, now);
    }

    /// Whether a pkarr relay returned a record for `id` less than [`FOUND_FOR`] before `now`.
    pub(super) fn recently(&self, id: EndpointId, now: Instant) -> bool {
        let found = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        found
            .get(&id)
            .is_some_and(|at| now.saturating_duration_since(*at) < FOUND_FOR)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn id(marker: u8) -> EndpointId {
        iroh::SecretKey::from_bytes(&[marker; 32]).public()
    }

    fn numbered(marker: u16) -> EndpointId {
        let mut bytes = [0_u8; 32];
        bytes[..2].copy_from_slice(&marker.to_le_bytes());
        iroh::SecretKey::from_bytes(&bytes).public()
    }

    #[test]
    fn a_noted_id_is_recent() {
        let found = PkarrFound::default();
        let now = Instant::now();
        found.note(id(1), now);
        assert!(found.recently(id(1), now));
    }

    #[test]
    fn a_note_is_not_recent_after_sixty_seconds() {
        let found = PkarrFound::default();
        let now = Instant::now();
        found.note(id(1), now);
        assert!(found.recently(id(1), now + FOUND_FOR - Duration::from_millis(1)));
        assert!(!found.recently(id(1), now + FOUND_FOR));
    }

    #[test]
    fn another_id_is_not_recent() {
        let found = PkarrFound::default();
        let now = Instant::now();
        found.note(id(1), now);
        assert!(!found.recently(id(2), now));
    }

    #[test]
    fn the_oldest_id_goes_first_at_the_bound() {
        let found = PkarrFound::default();
        let now = Instant::now();
        for marker in 0..MAX_FOUND as u16 {
            found.note(
                numbered(marker),
                now + Duration::from_millis(u64::from(marker)),
            );
        }
        let oldest = numbered(0);
        let newest = numbered(MAX_FOUND as u16);
        let later = now + Duration::from_secs(1);
        assert!(found.recently(oldest, later));
        found.note(newest, later);
        assert!(!found.recently(oldest, later));
        assert!(found.recently(newest, later));
    }
}
