//! Process-local reuse of schema extraction, never a peer authority grant.
use super::{DocumentActor, DocumentLimits, SignedOpDocument};
use hub_store::DocumentSummary;
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, AtomicU64, Ordering},
};

const MAX_ENTRIES: usize = 4;
const MAX_CHARGE: usize = 128 * 1024 * 1024;

#[derive(Clone, PartialEq, Eq)]
struct Key {
    summary: DocumentSummary,
    actor: DocumentActor,
    limits: DocumentLimits,
}
// The parsed document and the exact stored summary it represents, checked
// under the slot lock: an in-place update re-keys or discards it atomically.
struct Slot {
    summary: Option<DocumentSummary>,
    document: SignedOpDocument,
}
struct Entry {
    key: Key,
    slot: Arc<Mutex<Slot>>,
    charge: usize,
    used: u64,
}
#[derive(Default)]
struct State {
    entries: Vec<Entry>,
    clock: u64,
    charge: usize,
}

/// How an in-place update left a cached document.
pub(crate) enum CachedUpdate {
    /// No document change: the entry still represents its summary.
    Unchanged,
    /// The store committed the document at this summary.
    Committed(DocumentSummary),
    /// The document may hold changes the store does not: never reuse it.
    Discard,
}

/// Four entries and a conservative charge ceiling bound retention of parsed
/// history. Charge includes change/operation cardinality, not just saved bytes;
/// it is accounting, not a claim to measure the allocator's exact heap usage.
pub(crate) struct VerifiedDocumentCache {
    state: Mutex<State>,
    enabled: AtomicBool,
    hits: AtomicU64,
    loads: AtomicU64,
    changes: AtomicU64,
    copied_bytes: AtomicU64,
    candidate_extractions: AtomicU64,
    candidate_changes: AtomicU64,
    serialized_bytes: AtomicU64,
    full_saves: AtomicU64,
    validation_delta: AtomicU64,
    validation_fallbacks: AtomicU64,
    validation_decoded_changes: AtomicU64,
    validation_decoded_operations: AtomicU64,
    validation_touched_values: AtomicU64,
}
impl Default for VerifiedDocumentCache {
    fn default() -> Self {
        Self {
            state: Mutex::new(State::default()),
            enabled: AtomicBool::new(true),
            hits: AtomicU64::new(0),
            loads: AtomicU64::new(0),
            changes: AtomicU64::new(0),
            copied_bytes: AtomicU64::new(0),
            candidate_extractions: AtomicU64::new(0),
            candidate_changes: AtomicU64::new(0),
            serialized_bytes: AtomicU64::new(0),
            full_saves: AtomicU64::new(0),
            validation_delta: AtomicU64::new(0),
            validation_fallbacks: AtomicU64::new(0),
            validation_decoded_changes: AtomicU64::new(0),
            validation_decoded_operations: AtomicU64::new(0),
            validation_touched_values: AtomicU64::new(0),
        }
    }
}
#[cfg(feature = "scale-lab")]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DocumentSchemaCacheWork {
    pub hits: u64,
    pub full_loads: u64,
    pub load_decoded_changes: u64,
    pub copied_document_bytes: u64,
    pub successful_candidate_extractions: u64,
    pub successful_candidate_decoded_changes: u64,
    /// Bytes encoded for persistence: appended deltas plus full saves.
    pub successful_candidate_serialized_bytes: u64,
    /// Whole-document saves: first persistence, compaction or an unknown delta.
    pub successful_candidate_full_saves: u64,
    /// Actual attempted schema work, including rejected deltas.
    pub candidate_delta_validations: u64,
    pub candidate_full_fallbacks: u64,
    pub candidate_decoded_changes: u64,
    pub candidate_decoded_operations: u64,
    pub candidate_touched_values: u64,
}
impl VerifiedDocumentCache {
    pub(crate) fn with_document<T>(
        &self,
        summary: &DocumentSummary,
        actor: &DocumentActor,
        limits: DocumentLimits,
        run: impl FnOnce(&mut SignedOpDocument) -> T,
    ) -> Option<T> {
        self.update(summary, actor, limits, |document| {
            (run(document), CachedUpdate::Unchanged)
        })
    }

    /// Runs `run` on the cached document for this exact summary while holding
    /// its slot, so an in-place apply, store commit and re-key are atomic to
    /// every other reader of the entry.
    pub(crate) fn update<T>(
        &self,
        summary: &DocumentSummary,
        actor: &DocumentActor,
        limits: DocumentLimits,
        run: impl FnOnce(&mut SignedOpDocument) -> (T, CachedUpdate),
    ) -> Option<T> {
        if !self.enabled() {
            return None;
        }
        let slot = {
            let mut state = self.state.lock().ok()?;
            state.clock = state.clock.saturating_add(1);
            let clock = state.clock;
            let entry = state.entries.iter_mut().find(|entry| {
                entry.key.summary == *summary
                    && entry.key.actor == *actor
                    && entry.key.limits == limits
            })?;
            entry.used = clock;
            Arc::clone(&entry.slot)
        };
        // A poisoned parsed object is a cache miss, never trusted recovery.
        let mut guard = slot.lock().ok()?;
        if guard.summary.as_ref() != Some(summary) {
            return None;
        }
        self.hits.fetch_add(1, Ordering::Relaxed);
        let (value, update) = run(&mut guard.document);
        match update {
            CachedUpdate::Unchanged => {}
            CachedUpdate::Committed(next) => {
                let charge = admission_charge(&guard.document);
                let Ok(mut state) = self.state.lock() else {
                    guard.summary = None;
                    return Some(value);
                };
                let Some(index) = state
                    .entries
                    .iter()
                    .position(|entry| Arc::ptr_eq(&entry.slot, &slot))
                else {
                    guard.summary = None;
                    return Some(value);
                };
                match charge {
                    Some(charge) => {
                        guard.summary = Some(next.clone());
                        let entry = &mut state.entries[index];
                        entry.key.summary = next;
                        entry.charge = charge;
                        state.charge = state.entries.iter().map(|entry| entry.charge).sum();
                        evict_over_charge(&mut state);
                    }
                    None => {
                        guard.summary = None;
                        let removed = state.entries.remove(index);
                        state.charge -= removed.charge;
                    }
                }
            }
            CachedUpdate::Discard => {
                guard.summary = None;
                if let Ok(mut state) = self.state.lock()
                    && let Some(index) = state
                        .entries
                        .iter()
                        .position(|entry| Arc::ptr_eq(&entry.slot, &slot))
                {
                    let removed = state.entries.remove(index);
                    state.charge -= removed.charge;
                }
            }
        }
        Some(value)
    }
    /// Whether an entry is keyed by this exact summary: a hint that takes no
    /// document lock, so a later `update` may still miss.
    pub(crate) fn contains(
        &self,
        summary: &DocumentSummary,
        actor: &DocumentActor,
        limits: DocumentLimits,
    ) -> bool {
        self.enabled()
            && self.state.lock().is_ok_and(|state| {
                state.entries.iter().any(|entry| {
                    entry.key.summary == *summary
                        && entry.key.actor == *actor
                        && entry.key.limits == limits
                })
            })
    }
    pub(crate) fn enabled(&self) -> bool {
        self.enabled.load(Ordering::Relaxed)
    }
    pub(crate) fn cold_load(&self, changes: usize, bytes: usize) {
        self.loads.fetch_add(1, Ordering::Relaxed);
        self.changes.fetch_add(changes as u64, Ordering::Relaxed);
        self.copied_bytes.fetch_add(bytes as u64, Ordering::Relaxed);
    }
    pub(crate) fn candidate_work(
        &self,
        changes: Option<usize>,
        serialized_bytes: usize,
        full_save: bool,
    ) {
        if let Some(changes) = changes {
            self.candidate_extractions.fetch_add(1, Ordering::Relaxed);
            self.candidate_changes
                .fetch_add(changes as u64, Ordering::Relaxed);
        }
        self.serialized_bytes
            .fetch_add(serialized_bytes as u64, Ordering::Relaxed);
        if full_save {
            self.full_saves.fetch_add(1, Ordering::Relaxed);
        }
    }
    pub(crate) fn candidate_validation_work(
        &self,
        work: hub_viewbase::account_document::AccountDocumentValidationWork,
    ) {
        self.validation_delta
            .fetch_add(work.delta_validations, Ordering::Relaxed);
        self.validation_fallbacks
            .fetch_add(work.full_fallbacks, Ordering::Relaxed);
        self.validation_decoded_changes
            .fetch_add(work.decoded_changes, Ordering::Relaxed);
        self.validation_decoded_operations
            .fetch_add(work.decoded_operations, Ordering::Relaxed);
        self.validation_touched_values
            .fetch_add(work.touched_values, Ordering::Relaxed);
    }
    #[cfg(feature = "scale-lab")]
    fn work(&self) -> DocumentSchemaCacheWork {
        DocumentSchemaCacheWork {
            hits: self.hits.load(Ordering::Relaxed),
            full_loads: self.loads.load(Ordering::Relaxed),
            load_decoded_changes: self.changes.load(Ordering::Relaxed),
            copied_document_bytes: self.copied_bytes.load(Ordering::Relaxed),
            successful_candidate_extractions: self.candidate_extractions.load(Ordering::Relaxed),
            successful_candidate_decoded_changes: self.candidate_changes.load(Ordering::Relaxed),
            successful_candidate_serialized_bytes: self.serialized_bytes.load(Ordering::Relaxed),
            successful_candidate_full_saves: self.full_saves.load(Ordering::Relaxed),
            candidate_delta_validations: self.validation_delta.load(Ordering::Relaxed),
            candidate_full_fallbacks: self.validation_fallbacks.load(Ordering::Relaxed),
            candidate_decoded_changes: self.validation_decoded_changes.load(Ordering::Relaxed),
            candidate_decoded_operations: self
                .validation_decoded_operations
                .load(Ordering::Relaxed),
            candidate_touched_values: self.validation_touched_values.load(Ordering::Relaxed),
        }
    }

    /// Admits a verified document by moving it in; nothing is forked or copied.
    pub(crate) fn remember(
        &self,
        summary: DocumentSummary,
        actor: DocumentActor,
        limits: DocumentLimits,
        document: SignedOpDocument,
    ) {
        if !self.enabled() {
            return;
        }
        let Some(charge) = admission_charge(&document) else {
            return;
        };
        let Ok(mut state) = self.state.lock() else {
            return;
        };
        let same_document = |entry: &Entry| {
            entry.key.summary.descriptor.account_id == summary.descriptor.account_id
                && entry.key.summary.descriptor.document_id == summary.descriptor.document_id
        };
        // An older load completing after a newer one cannot replace it.
        if state
            .entries
            .iter()
            .any(|entry| same_document(entry) && entry.key.summary.revision > summary.revision)
        {
            return;
        }
        state.entries.retain(|entry| !same_document(entry));
        state.charge = state.entries.iter().map(|entry| entry.charge).sum();
        while !state.entries.is_empty()
            && (state.entries.len() >= MAX_ENTRIES
                || state.charge.saturating_add(charge) > MAX_CHARGE)
        {
            evict_oldest(&mut state);
        }
        state.clock = state.clock.saturating_add(1);
        let used = state.clock;
        state.entries.push(Entry {
            key: Key {
                summary: summary.clone(),
                actor,
                limits,
            },
            slot: Arc::new(Mutex::new(Slot {
                summary: Some(summary),
                document,
            })),
            charge,
            used,
        });
        state.charge += charge;
    }
}

/// Conservative retention charge, or `None` when the document is unstamped
/// or over the ceiling. An unstamped fresh document is a miss; never trust
/// caller cardinality or reconstruct full metadata on the admission path.
fn admission_charge(document: &SignedOpDocument) -> Option<usize> {
    let metrics = document.metrics();
    let (actors, actor_metadata_charge) = document.cache_actor_metadata()?;
    // Mutable Automerge sync queries memoize causal clocks. Charge their
    // worst actor cardinality as well as the baseline graph/operation data.
    let per_change = 512usize.saturating_add(actors.saturating_mul(64));
    let charge = metrics
        .document_bytes
        .saturating_mul(4)
        .saturating_add(metrics.canonical_bytes.saturating_mul(2))
        .saturating_add(metrics.change_count.saturating_mul(per_change))
        .saturating_add(metrics.automerge_operation_count.saturating_mul(1024))
        .saturating_add(actor_metadata_charge);
    (charge <= MAX_CHARGE).then_some(charge)
}

fn evict_oldest(state: &mut State) {
    let oldest = state
        .entries
        .iter()
        .enumerate()
        .min_by_key(|(_, entry)| entry.used)
        .map(|(index, _)| index)
        .unwrap();
    let removed = state.entries.remove(oldest);
    state.charge -= removed.charge;
}

fn evict_over_charge(state: &mut State) {
    while state.charge > MAX_CHARGE && !state.entries.is_empty() {
        evict_oldest(state);
    }
}

#[cfg(feature = "scale-lab")]
impl crate::HubApp {
    /// Measurement switch for schema-cache reuse only; all authority/CAS
    /// validation remains enabled in both modes.
    pub fn set_document_schema_cache_measurement_mode(&self, enabled: bool) {
        self.document_cache
            .enabled
            .store(enabled, Ordering::Relaxed);
    }
    pub fn document_schema_cache_work(&self) -> DocumentSchemaCacheWork {
        self.document_cache.work()
    }
}

#[cfg(test)]
mod actor_stamp_tests {
    use super::*;
    use crate::sync::AccountDocumentDescriptor;
    use automerge::{ActorId, AutoCommit, transaction::CommitOptions};
    use hub_core::ids::{AccountId, DeviceId};

    fn descriptor() -> AccountDocumentDescriptor {
        AccountDocumentDescriptor::account_core(AccountId::from_bytes([1; 32])).unwrap()
    }

    fn actor() -> DocumentActor {
        DocumentActor::new(DeviceId::from_bytes([2; 32]), 1).unwrap()
    }

    fn fixture(changes: usize, unique_actors: bool) -> SignedOpDocument {
        let mut raw = AutoCommit::new();
        for index in 0..changes {
            let actor_index = if unique_actors { index } else { 0 };
            raw.set_actor(ActorId::from(actor_index.to_le_bytes().to_vec()));
            raw.empty_change(CommitOptions::default());
        }
        let bytes = raw.save_nocompress();
        SignedOpDocument::load(descriptor(), actor(), &bytes, DocumentLimits::production()).unwrap()
    }

    fn summary(document: &mut SignedOpDocument, revision: u64) -> DocumentSummary {
        let descriptor = document.descriptor().clone();
        DocumentSummary {
            descriptor: hub_store::DocumentDescriptor::new(descriptor.account_id, descriptor.body)
                .unwrap(),
            revision,
            heads: document.heads().into_iter().map(|head| head.0).collect(),
            byte_len: document.metrics().document_bytes,
        }
    }

    fn cached(cache: &VerifiedDocumentCache, summary: &DocumentSummary) -> bool {
        cache
            .with_document(summary, &actor(), DocumentLimits::production(), |_| ())
            .is_some()
    }

    #[test]
    fn actor_cardinality_charge_refuses_large_history_and_preserves_context_keys() {
        let cache = VerifiedDocumentCache::default();
        let limits = DocumentLimits::production();
        // Equal change counts; real actor diversity makes the existing per-change
        // clock bound exceed 128 MiB without manufacturing caller metrics.
        let mut diverse = fixture(1_500, true);
        assert_eq!(diverse.cache_actor_metadata().unwrap().0, 1_500);
        let diverse_summary = summary(&mut diverse, 1);
        cache.remember(diverse_summary.clone(), actor(), limits, diverse);
        assert!(!cached(&cache, &diverse_summary));
        assert!(cache.state.lock().unwrap().entries.is_empty());

        let mut repeated = fixture(1_500, false);
        assert_eq!(repeated.cache_actor_metadata().unwrap().0, 1);
        let repeated_summary = summary(&mut repeated, 1);
        cache.remember(repeated_summary.clone(), actor(), limits, repeated);
        assert!(cached(&cache, &repeated_summary));
        assert!(cache.state.lock().unwrap().charge <= MAX_CHARGE);
        let other_actor = DocumentActor::new(DeviceId::from_bytes([3; 32]), 1).unwrap();
        assert!(
            cache
                .with_document(&repeated_summary, &other_actor, limits, |_| ())
                .is_none()
        );
        let other_limits =
            DocumentLimits::bounded(16 * 1024 * 1024, 2_000, 262_144, 16 * 1024 * 1024, 65_536)
                .unwrap();
        assert!(
            cache
                .with_document(&repeated_summary, &actor(), other_limits, |_| ())
                .is_none()
        );
        let mut stale = repeated_summary.clone();
        stale.revision += 1;
        assert!(!cached(&cache, &stale));
    }

    #[test]
    fn unstamped_fresh_document_is_not_admitted() {
        let limits = DocumentLimits::production();
        let mut document = SignedOpDocument::create(descriptor(), actor(), limits).unwrap();
        assert!(document.cache_actor_metadata().is_none());
        let expected = summary(&mut document, 1);
        let cache = VerifiedDocumentCache::default();
        cache.remember(expected.clone(), actor(), limits, document);
        assert!(!cached(&cache, &expected));
    }

    #[test]
    fn in_place_update_rekeys_committed_documents_and_drops_discarded_ones() {
        let cache = VerifiedDocumentCache::default();
        let limits = DocumentLimits::production();
        let mut document = fixture(4, false);
        let first = summary(&mut document, 1);
        cache.remember(first.clone(), actor(), limits, document);
        let mut second = first.clone();
        second.revision = 2;
        assert_eq!(
            cache.update(&first, &actor(), limits, |_| {
                ((), CachedUpdate::Committed(second.clone()))
            }),
            Some(())
        );
        assert!(!cached(&cache, &first));
        assert!(cached(&cache, &second));
        assert_eq!(
            cache.update(&second, &actor(), limits, |_| ((), CachedUpdate::Discard)),
            Some(())
        );
        assert!(!cached(&cache, &second));
        let state = cache.state.lock().unwrap();
        assert!(state.entries.is_empty());
        assert_eq!(state.charge, 0);
    }
}
