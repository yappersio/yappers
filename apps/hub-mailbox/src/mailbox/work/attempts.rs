//! Expiring refusal counters apply only to offers validated by store preflight.

use super::WorkPolicy;
use crate::mailbox::policy::{
    MAX_INVALID_SOLUTIONS, MAX_WORK_ATTEMPTS, MAX_WORK_ATTEMPTS_PER_ENDPOINT,
    MAX_WORK_ATTEMPTS_PER_PURPOSE,
};
use hub_core::mailbox::work::WorkPurpose;
use hub_mailbox_store::{StoreError, VerifiedWork, WorkToVerify};
use std::collections::BTreeMap;

type Key = (u16, [u8; 16]);
struct Attempt {
    expires_at: u64,
    failures: u8,
    evaluating: u8,
    endpoint: [u8; 32],
}
#[derive(Default)]
pub(super) struct Attempts(BTreeMap<Key, Attempt>);
impl Attempts {
    fn enter(
        &mut self,
        key: Key,
        endpoint: [u8; 32],
        expires_at: u64,
        now: u64,
    ) -> Result<(), StoreError> {
        self.0.retain(|_, entry| entry.expires_at >= now);
        if now > expires_at {
            return Err(StoreError::Denied);
        }
        if let Some(entry) = self.0.get_mut(&key) {
            if entry.expires_at != expires_at
                || entry.failures.saturating_add(entry.evaluating) >= MAX_INVALID_SOLUTIONS
            {
                return Err(StoreError::Denied);
            }
            entry.evaluating += 1;
            return Ok(());
        }
        // One endpoint cannot fill the shared cache. Its own full partition drops
        // its oldest completed failure; a full purpose or store evicts the oldest
        // completed failure from any endpoint instead of refusing every newcomer.
        let purpose = key.0;
        let endpoint_entries = self
            .0
            .iter()
            .filter(|(candidate, entry)| candidate.0 == purpose && entry.endpoint == endpoint)
            .count();
        if endpoint_entries >= MAX_WORK_ATTEMPTS_PER_ENDPOINT
            && !self.evict_failed(|candidate, entry| {
                candidate.0 == purpose && entry.endpoint == endpoint
            })
        {
            return Err(StoreError::RetryLater);
        }
        let purpose_entries = self
            .0
            .range((key.0, [0; 16])..=(key.0, [u8::MAX; 16]))
            .count();
        if (self.0.len() >= MAX_WORK_ATTEMPTS || purpose_entries >= MAX_WORK_ATTEMPTS_PER_PURPOSE)
            && !self.evict_failed(|_, _| true)
        {
            return Err(StoreError::RetryLater);
        }
        self.0.insert(
            key,
            Attempt {
                expires_at,
                failures: 0,
                evaluating: 1,
                endpoint,
            },
        );
        Ok(())
    }

    /// Drops the oldest completed failure matching `eligible`, returning whether
    /// one was removed. In-progress evaluations and successful entries stay.
    fn evict_failed(&mut self, eligible: impl Fn(&Key, &Attempt) -> bool) -> bool {
        let victim = self
            .0
            .iter()
            .filter(|(_, entry)| entry.failures > 0 && entry.evaluating == 0)
            .filter(|(key, entry)| eligible(key, entry))
            .min_by_key(|(key, entry)| (entry.expires_at, *key))
            .map(|(key, _)| *key);
        victim.is_some_and(|key| self.0.remove(&key).is_some())
    }
    fn finished(&mut self, key: Key, failed: bool) {
        if let Some(entry) = self.0.get_mut(&key) {
            entry.evaluating = entry.evaluating.saturating_sub(1);
            if failed {
                entry.failures = entry.failures.saturating_add(1);
            }
            // A successful first evaluation need not occupy refusal-cache space.
            // Existing failures remain until signed expiry even if a later solution works.
            if entry.failures == 0 && entry.evaluating == 0 {
                self.0.remove(&key);
            }
        }
    }
}
impl WorkPolicy {
    #[cfg(test)]
    pub(super) fn populate_failed_offers(
        &self,
        purpose: WorkPurpose,
        now: u64,
    ) -> Result<(), StoreError> {
        let expires_at = now
            .checked_add(crate::mailbox::policy::WORK_OFFER_LIFETIME_MS)
            .ok_or(StoreError::Clock)?;
        let mut attempts = self.attempts.lock().map_err(|_| StoreError::Poisoned)?;
        // Spread the synthetic failures over many endpoints, as a real Sybil
        // would, so the test exercises global eviction rather than one bucket.
        for i in 0..MAX_WORK_ATTEMPTS_PER_PURPOSE {
            let key = (purpose.code(), (i as u128).to_be_bytes());
            let endpoint = [u8::try_from(i % 32).unwrap_or(0); 32];
            attempts.enter(key, endpoint, expires_at, now)?;
            attempts.finished(key, true);
        }
        Ok(())
    }

    pub(in crate::mailbox) fn verify(
        &self,
        purpose: WorkPurpose,
        now: u64,
        work: WorkToVerify,
    ) -> Result<VerifiedWork, StoreError> {
        let key = (purpose.code(), *work.offer_nonce());
        self.attempts
            .lock()
            .map_err(|_| StoreError::Poisoned)?
            .enter(key, *work.remote_endpoint(), work.offer_expires_at(), now)?;
        #[cfg(test)]
        self.evaluations
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        let result = work.verify();
        self.attempts
            .lock()
            .map_err(|_| StoreError::Poisoned)?
            .finished(key, result.is_err());
        result
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;
    #[test]
    fn full_live_cache_evicts_the_oldest_failure_for_a_new_nonce() {
        let mut attempts = Attempts::default();
        let key = (WorkPurpose::REQUEST.code(), [9; 16]);
        for _ in 0..MAX_INVALID_SOLUTIONS {
            attempts.enter(key, [9; 32], 100, 0).unwrap();
            attempts.finished(key, true);
        }
        for i in 1..MAX_WORK_ATTEMPTS_PER_PURPOSE {
            let nonce = (i as u128).to_be_bytes();
            let endpoint = [u8::try_from(i % 32).unwrap_or(0); 32];
            attempts
                .enter((WorkPurpose::REQUEST.code(), nonce), endpoint, 100, 0)
                .unwrap();
            attempts.finished((WorkPurpose::REQUEST.code(), nonce), true);
        }
        // A full public partition leaves the complete signup partition available.
        for i in 0..MAX_WORK_ATTEMPTS_PER_PURPOSE {
            let nonce = (i as u128).to_be_bytes();
            let endpoint = [u8::try_from(i % 32).unwrap_or(0); 32];
            attempts
                .enter((WorkPurpose::SIGNUP.code(), nonce), endpoint, 100, 0)
                .unwrap();
            attempts.finished((WorkPurpose::SIGNUP.code(), nonce), true);
        }
        // A fresh endpoint still runs because one completed failure makes room.
        attempts.enter((0, [1; 16]), [0; 32], 200, 0).unwrap();
        assert_eq!(attempts.0.len(), MAX_WORK_ATTEMPTS);
        assert!(matches!(
            attempts.enter(key, [9; 32], 100, 100),
            Err(StoreError::Denied)
        ));
        attempts.enter((0, [2; 16]), [99; 32], 200, 0).unwrap();
        assert_eq!(attempts.0.len(), MAX_WORK_ATTEMPTS);
    }
    #[test]
    fn one_endpoint_cannot_fill_the_shared_cache() {
        let mut attempts = Attempts::default();
        let attacker = [7; 32];
        for i in 0..MAX_WORK_ATTEMPTS_PER_ENDPOINT {
            let key = (WorkPurpose::SIGNUP.code(), (i as u128).to_be_bytes());
            attempts.enter(key, attacker, 100, 0).unwrap();
            attempts.finished(key, true);
        }
        assert_eq!(attempts.0.len(), MAX_WORK_ATTEMPTS_PER_ENDPOINT);
        let victim = (WorkPurpose::SIGNUP.code(), [8; 16]);
        attempts.enter(victim, [8; 32], 100, 0).unwrap();
        assert!(attempts.0.get(&victim).is_some());
        attempts.finished(victim, false);
    }
    #[test]
    fn purposes_are_independent_and_expiry_is_signed_not_caller_extended() {
        let mut attempts = Attempts::default();
        let request = (WorkPurpose::REQUEST.code(), [1; 16]);
        for _ in 0..MAX_INVALID_SOLUTIONS {
            attempts.enter(request, [1; 32], 100, 0).unwrap();
            attempts.finished(request, true);
        }
        assert!(matches!(
            attempts.enter(request, [1; 32], 101, 0),
            Err(StoreError::Denied)
        ));
        attempts
            .enter((WorkPurpose::SIGNUP.code(), [1; 16]), [1; 32], 100, 0)
            .unwrap();
        assert!(matches!(
            attempts.enter((0, [2; 16]), [1; 32], 99, 100),
            Err(StoreError::Denied)
        ));
    }
    #[test]
    fn successful_first_evaluation_releases_reservation_but_concurrent_failures_stay() {
        let mut attempts = Attempts::default();
        let key = (0, [1; 16]);
        attempts.enter(key, [1; 32], 100, 0).unwrap();
        attempts.finished(key, false);
        assert!(attempts.0.is_empty());
        for _ in 0..MAX_INVALID_SOLUTIONS {
            attempts.enter(key, [1; 32], 100, 0).unwrap();
        }
        assert!(matches!(
            attempts.enter(key, [1; 32], 100, 0),
            Err(StoreError::Denied)
        ));
        attempts.finished(key, false);
        attempts.finished(key, true);
        attempts.finished(key, false);
        assert_eq!(attempts.0.get(&key).unwrap().failures, 1);
    }
}
