//! Local provider health used to rank already-authorized ciphertext sources.

use std::collections::{BTreeMap, BTreeSet};

use hub_core::ids::{AccountId, DeviceId};

pub const MAX_PROVIDER_CANDIDATES: usize = 8;
pub const MAX_TRACKED_PROVIDER_HEALTH: usize = 1_024;
pub const INITIAL_PROVIDER_BACKOFF_MS: u64 = 1_000;
pub const MAX_PROVIDER_BACKOFF_MS: u64 = 5 * 60 * 1_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ProviderCandidateKey {
    pub account_id: AccountId,
    pub device_id: DeviceId,
    pub device_generation: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ProviderCandidate<T> {
    pub key: ProviderCandidateKey,
    pub value: T,
}

impl<T> ProviderCandidate<T> {
    #[must_use]
    pub const fn new(key: ProviderCandidateKey, value: T) -> Self {
        Self { key, value }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ProviderHealthSnapshot {
    pub consecutive_failures: u32,
    pub last_success_ms: Option<u64>,
    pub eligible_at_ms: u64,
}

#[derive(Clone, Copy, Debug, Default)]
struct ProviderHealthEntry {
    consecutive_failures: u32,
    last_success_ms: Option<u64>,
    eligible_at_ms: u64,
    last_observation_ms: u64,
}

#[derive(Clone, Debug, Default)]
pub struct ProviderHealth {
    entries: BTreeMap<ProviderCandidateKey, ProviderHealthEntry>,
}

impl ProviderHealth {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Records transport success. This local observation never grants authority.
    pub fn record_success(&mut self, key: ProviderCandidateKey, now_ms: u64) {
        let entry = self.entry_mut(key, now_ms);
        entry.consecutive_failures = 0;
        entry.last_success_ms = Some(now_ms);
        entry.eligible_at_ms = now_ms;
        entry.last_observation_ms = now_ms;
    }

    /// Records transport failure and applies bounded exponential backoff.
    pub fn record_failure(&mut self, key: ProviderCandidateKey, now_ms: u64) {
        let entry = self.entry_mut(key, now_ms);
        entry.consecutive_failures = entry.consecutive_failures.saturating_add(1);
        let exponent = entry.consecutive_failures.saturating_sub(1).min(31);
        let backoff = INITIAL_PROVIDER_BACKOFF_MS
            .saturating_mul(1_u64 << exponent)
            .min(MAX_PROVIDER_BACKOFF_MS);
        entry.eligible_at_ms = now_ms.saturating_add(backoff);
        entry.last_observation_ms = now_ms;
    }

    #[must_use]
    pub fn snapshot(&self, key: ProviderCandidateKey) -> Option<ProviderHealthSnapshot> {
        self.entries.get(&key).map(|entry| ProviderHealthSnapshot {
            consecutive_failures: entry.consecutive_failures,
            last_success_ms: entry.last_success_ms,
            eligible_at_ms: entry.eligible_at_ms,
        })
    }

    /// Ranks caller-supplied, already-authorized candidates without authorizing them.
    /// Candidates still in backoff are omitted until their eligibility time.
    pub fn ordered_candidates<T: Clone>(
        &self,
        candidates: &[ProviderCandidate<T>],
        now_ms: u64,
    ) -> Result<Vec<ProviderCandidate<T>>, ProviderSelectionError> {
        if candidates.len() > MAX_PROVIDER_CANDIDATES {
            return Err(ProviderSelectionError::TooManyCandidates {
                count: candidates.len(),
                max: MAX_PROVIDER_CANDIDATES,
            });
        }

        let mut keys = BTreeSet::new();
        for candidate in candidates {
            if !keys.insert(candidate.key) {
                return Err(ProviderSelectionError::DuplicateCandidate(candidate.key));
            }
        }

        let mut ordered: Vec<_> = candidates
            .iter()
            .filter(|candidate| {
                self.entries
                    .get(&candidate.key)
                    .is_none_or(|health| now_ms >= health.eligible_at_ms)
            })
            .cloned()
            .collect();
        ordered.sort_by(|left, right| {
            let left_health = self.entries.get(&left.key);
            let right_health = self.entries.get(&right.key);
            failure_count(left_health)
                .cmp(&failure_count(right_health))
                .then_with(|| recent_success(right_health).cmp(&recent_success(left_health)))
                .then_with(|| left.key.cmp(&right.key))
        });
        Ok(ordered)
    }

    fn entry_mut(&mut self, key: ProviderCandidateKey, now_ms: u64) -> &mut ProviderHealthEntry {
        if !self.entries.contains_key(&key) && self.entries.len() >= MAX_TRACKED_PROVIDER_HEALTH {
            let evicted = self
                .entries
                .iter()
                .min_by_key(|(candidate_key, health)| (health.last_observation_ms, **candidate_key))
                .map(|(candidate_key, _)| *candidate_key)
                .expect("full provider health map is non-empty");
            self.entries.remove(&evicted);
        }
        self.entries.entry(key).or_insert(ProviderHealthEntry {
            last_observation_ms: now_ms,
            ..ProviderHealthEntry::default()
        })
    }
}

fn failure_count(health: Option<&ProviderHealthEntry>) -> u32 {
    health.map_or(0, |health| health.consecutive_failures)
}

fn recent_success(health: Option<&ProviderHealthEntry>) -> Option<u64> {
    health.and_then(|health| health.last_success_ms)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum ProviderSelectionError {
    #[error("provider candidate count {count} exceeds maximum {max}")]
    TooManyCandidates { count: usize, max: usize },
    #[error("duplicate provider candidate: {0:?}")]
    DuplicateCandidate(ProviderCandidateKey),
}

#[cfg(test)]
#[path = "providers_tests.rs"]
mod tests;
