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
struct Entry {
    key: Key,
    document: Arc<Mutex<SignedOpDocument>>,
    charge: usize,
    used: u64,
}
#[derive(Default)]
struct State {
    entries: Vec<Entry>,
    clock: u64,
    charge: usize,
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
    pub successful_candidate_serialized_bytes: u64,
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
        if !self.enabled() {
            return None;
        }
        let document = {
            let mut state = self.state.lock().ok()?;
            state.clock = state.clock.saturating_add(1);
            let clock = state.clock;
            let entry = state.entries.iter_mut().find(|entry| {
                entry.key.summary == *summary
                    && entry.key.actor == *actor
                    && entry.key.limits == limits
            })?;
            entry.used = clock;
            Arc::clone(&entry.document)
        };
        let mut document = document.lock().ok()?;
        self.hits.fetch_add(1, Ordering::Relaxed);
        Some(run(&mut document))
    }
    pub(crate) fn enabled(&self) -> bool {
        self.enabled.load(Ordering::Relaxed)
    }
    pub(crate) fn cold_load(&self, changes: usize, bytes: usize) {
        self.loads.fetch_add(1, Ordering::Relaxed);
        self.changes.fetch_add(changes as u64, Ordering::Relaxed);
        self.copied_bytes.fetch_add(bytes as u64, Ordering::Relaxed);
    }
    pub(crate) fn candidate_work(&self, changes: Option<usize>, serialized_bytes: usize) {
        if let Some(changes) = changes {
            self.candidate_extractions.fetch_add(1, Ordering::Relaxed);
            self.candidate_changes
                .fetch_add(changes as u64, Ordering::Relaxed);
        }
        self.serialized_bytes
            .fetch_add(serialized_bytes as u64, Ordering::Relaxed);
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
            candidate_delta_validations: self.validation_delta.load(Ordering::Relaxed),
            candidate_full_fallbacks: self.validation_fallbacks.load(Ordering::Relaxed),
            candidate_decoded_changes: self.validation_decoded_changes.load(Ordering::Relaxed),
            candidate_decoded_operations: self
                .validation_decoded_operations
                .load(Ordering::Relaxed),
            candidate_touched_values: self.validation_touched_values.load(Ordering::Relaxed),
        }
    }
    pub(crate) fn get(
        &self,
        summary: &DocumentSummary,
        actor: &DocumentActor,
        limits: DocumentLimits,
    ) -> Option<SignedOpDocument> {
        if !self.enabled() {
            return None;
        }
        let document = {
            let mut state = self.state.lock().ok()?;
            state.clock = state.clock.saturating_add(1);
            let clock = state.clock;
            let entry = state.entries.iter_mut().find(|entry| {
                entry.key.summary == *summary
                    && entry.key.actor == *actor
                    && entry.key.limits == limits
            })?;
            entry.used = clock;
            Arc::clone(&entry.document)
        };
        // A poisoned parsed object is a cache miss, never trusted recovery.
        let mut document = document.lock().ok()?;
        self.hits.fetch_add(1, Ordering::Relaxed);
        Some(document.fork_candidate())
    }

    pub(crate) fn remember(
        &self,
        summary: DocumentSummary,
        actor: DocumentActor,
        limits: DocumentLimits,
        document: &mut SignedOpDocument,
    ) {
        if !self.enabled() {
            return;
        }
        let metrics = document.metrics();
        let actors = document.cache_actor_count();
        // Mutable Automerge sync queries memoize causal clocks. Charge their
        // worst actor cardinality as well as the baseline graph/operation data.
        let per_change = 512usize.saturating_add(actors.saturating_mul(64));
        let charge = metrics
            .document_bytes
            .saturating_mul(4)
            .saturating_add(metrics.canonical_bytes.saturating_mul(2))
            .saturating_add(metrics.change_count.saturating_mul(per_change))
            .saturating_add(metrics.automerge_operation_count.saturating_mul(1024));
        if charge > MAX_CHARGE {
            return;
        }
        let candidate = Arc::new(Mutex::new(document.fork_candidate()));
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
        state.clock = state.clock.saturating_add(1);
        let used = state.clock;
        state.entries.push(Entry {
            key: Key {
                summary,
                actor,
                limits,
            },
            document: candidate,
            charge,
            used,
        });
        state.charge += charge;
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
