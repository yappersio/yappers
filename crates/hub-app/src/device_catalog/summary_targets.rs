//! Process-local cache of the targets peer-governance summaries name (R-SYNC-3).
//!
//! A device-catalog summary names the manifest and governance heads a relationship peer's
//! stored closure reduces to. Building one validates the whole closure, which every catalog
//! serve and every catalog request did again for every relationship peer. The frontier's
//! evidence-set hash names the exact closure -- it hashes the pair and every envelope's digest
//! -- so the target one hash reduces to never changes: an entry is never stale and nothing
//! invalidates it.
//!
//! Bounded by [`MAX_CACHED_SUMMARY_TARGETS`] entries, evicting the least recently used first.
//! Its `Mutex` is held for one lookup or insert, never across a store read or a validation.

use std::{
    collections::BTreeMap,
    sync::{Mutex, MutexGuard, PoisonError},
};

use hub_core::{
    governance::GovernanceRefs,
    ids::{ManifestId, PeerGovernanceEvidenceSetHash},
};

/// One entry per relationship peer, so a serve after an unchanged pass validates nothing.
const MAX_CACHED_SUMMARY_TARGETS: usize = hub_core::limits::MAX_RELATIONSHIP_PEERS;

/// The manifest and governance heads one peer closure reduces to.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct SummaryTarget {
    pub(crate) manifest_id: ManifestId,
    pub(crate) governance_heads: GovernanceRefs,
}

struct CachedTarget {
    target: SummaryTarget,
    /// Whether the peer's earlier manifests this closure derives were installed.
    history_installed: bool,
    /// Monotonic "last used" tick for least-recently-used eviction.
    touched_at: u64,
}

#[derive(Default)]
struct CachedTargets {
    entries: BTreeMap<PeerGovernanceEvidenceSetHash, CachedTarget>,
    next_tick: u64,
}

impl CachedTargets {
    fn bump_tick(&mut self) -> u64 {
        self.next_tick = self.next_tick.wrapping_add(1);
        self.next_tick
    }
}

/// One app's cache of summary targets, held by `HubApp`.
pub(crate) struct SummaryTargetCache {
    targets: Mutex<CachedTargets>,
    /// Test-only: how many lookups built a target rather than finding it cached.
    #[cfg(test)]
    builds: std::sync::atomic::AtomicU64,
}

impl Default for SummaryTargetCache {
    fn default() -> Self {
        Self {
            targets: Mutex::new(CachedTargets::default()),
            #[cfg(test)]
            builds: std::sync::atomic::AtomicU64::new(0),
        }
    }
}

impl SummaryTargetCache {
    fn lock(&self) -> MutexGuard<'_, CachedTargets> {
        self.targets.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The target of the closure `hash` names: the cached one, else whatever `build` reduces,
    /// cached under `hash`.
    pub(crate) fn target<E>(
        &self,
        hash: PeerGovernanceEvidenceSetHash,
        build: impl FnOnce() -> Result<SummaryTarget, E>,
    ) -> Result<SummaryTarget, E> {
        {
            let mut targets = self.lock();
            let tick = targets.bump_tick();
            if let Some(entry) = targets.entries.get_mut(&hash) {
                entry.touched_at = tick;
                return Ok(entry.target.clone());
            }
        }
        #[cfg(test)]
        self.builds
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let target = build()?;
        let mut targets = self.lock();
        while targets.entries.len() >= MAX_CACHED_SUMMARY_TARGETS {
            let Some(oldest) = targets
                .entries
                .iter()
                .min_by_key(|(_, entry)| entry.touched_at)
                .map(|(candidate, _)| *candidate)
            else {
                break;
            };
            targets.entries.remove(&oldest);
        }
        let touched_at = targets.bump_tick();
        targets.entries.insert(
            hash,
            CachedTarget {
                target: target.clone(),
                history_installed: false,
                touched_at,
            },
        );
        Ok(target)
    }

    /// Whether the earlier manifests the closure `hash` names were installed. They are a pure
    /// function of the closure, so an install of the same closure again is skipped.
    pub(crate) fn history_installed(&self, hash: PeerGovernanceEvidenceSetHash) -> bool {
        self.lock()
            .entries
            .get(&hash)
            .is_some_and(|entry| entry.history_installed)
    }

    /// Records that the closure `hash` names had its earlier manifests installed. A closure
    /// not cached is not recorded; its next install runs again.
    pub(crate) fn mark_history_installed(&self, hash: PeerGovernanceEvidenceSetHash) {
        if let Some(entry) = self.lock().entries.get_mut(&hash) {
            entry.history_installed = true;
        }
    }

    /// Test-only: how many lookups have built a target so far.
    #[cfg(test)]
    pub(crate) fn builds(&self) -> u64 {
        self.builds.load(std::sync::atomic::Ordering::Relaxed)
    }
}
