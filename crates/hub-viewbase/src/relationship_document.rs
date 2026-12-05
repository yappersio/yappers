use std::{
    collections::BTreeMap,
    sync::{Arc, Mutex, PoisonError},
};

use automerge::{
    ActorId, AutoCommit, Automerge, Change, ChangeHash, ROOT, ReadDoc, ScalarValue,
    sync::{Have, Message, State, SyncDoc},
    transaction::Transactable,
};
use data_encoding::HEXLOWER;
use hub_core::{
    document::RelationshipDocumentIdBody,
    relationship_publication::{
        RelationshipDocumentRecord, RelationshipDocumentRecordKind, RelationshipPublicationError,
    },
};

const EVENT_KEY_PREFIX: &str = "v1/rel/";
const FREEZE_KEY_PREFIX: &str = "v1/freeze/";
const RECORD_ID_HEX_LEN: usize = 64;
const RECORD_ACTOR_CONTEXT: &str = "hub.relationship-record-actor.v1";
mod request;
pub use request::latest_pending_inbound;
#[cfg(test)]
mod request_tests;

/// bound: live -- one pair's live lanes (newest two epochs each) and what live requests pin;
/// pruning drops settled epochs, superseded requests and frozen lanes of removed generations
/// whole (ADR 0065), so friend cycles and device removals never fill it.
pub const MAX_RELATIONSHIP_DOCUMENT_BYTES: usize = 16 * 1024 * 1024;
/// bound: live -- one pair's live lanes (newest two epochs each) and what live requests pin;
/// pruning drops settled epochs, superseded requests and frozen lanes of removed generations
/// whole (ADR 0065), so friend cycles and device removals never fill it.
pub const MAX_RELATIONSHIP_EVENTS: usize = 4_096;
/// bound: live -- one pair's live lanes (newest two epochs each) and what live requests pin;
/// pruning drops settled epochs, superseded requests and frozen lanes of removed generations
/// whole (ADR 0065), so friend cycles and device removals never fill it.
pub const MAX_RELATIONSHIP_EVENT_BYTES: usize = 4 * 1024 * 1024;
/// bound: object -- the size of one item; nothing accumulates.
pub const MAX_RELATIONSHIP_FREEZE_BYTES: usize = 2 * 1024 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RelationshipDocumentLimits {
    max_document_bytes: usize,
    max_events: usize,
    max_event_bytes: usize,
    max_freeze_bytes: usize,
}

impl RelationshipDocumentLimits {
    #[must_use]
    pub const fn production() -> Self {
        Self {
            max_document_bytes: MAX_RELATIONSHIP_DOCUMENT_BYTES,
            max_events: MAX_RELATIONSHIP_EVENTS,
            max_event_bytes: MAX_RELATIONSHIP_EVENT_BYTES,
            max_freeze_bytes: MAX_RELATIONSHIP_FREEZE_BYTES,
        }
    }

    #[cfg(test)]
    const fn bounded(
        max_document_bytes: usize,
        max_events: usize,
        max_event_bytes: usize,
        max_freeze_bytes: usize,
    ) -> Self {
        Self {
            max_document_bytes,
            max_events,
            max_event_bytes,
            max_freeze_bytes,
        }
    }

    fn validate(self) -> Result<(), RelationshipDocumentError> {
        for (name, actual, maximum) in [
            (
                "document bytes",
                self.max_document_bytes,
                MAX_RELATIONSHIP_DOCUMENT_BYTES,
            ),
            ("events", self.max_events, MAX_RELATIONSHIP_EVENTS),
            (
                "event bytes",
                self.max_event_bytes,
                MAX_RELATIONSHIP_EVENT_BYTES,
            ),
            (
                "freeze bytes",
                self.max_freeze_bytes,
                MAX_RELATIONSHIP_FREEZE_BYTES,
            ),
        ] {
            if actual > maximum {
                return Err(RelationshipDocumentError::LimitExceedsHardCap {
                    name,
                    actual,
                    maximum,
                });
            }
        }
        Ok(())
    }
}

impl Default for RelationshipDocumentLimits {
    fn default() -> Self {
        Self::production()
    }
}

/// M19 3.2: the most recently used relationship documents, loaded and validated, kept per
/// document. A loaded document is a function of its descriptor and heads alone (each head is
/// the hash of its change history), so an entry answers a reader only for exactly those heads,
/// and a newer revision validates only the changes past an entry whose heads it contains.
/// Readers and writers that hold a document at some heads leave it here. It is a memory cache:
/// dropping an entry costs one load from the stored bytes.
///
/// A document keeps a few revisions. A saved candidate that is never committed (a publication
/// prepared and dropped, a pending-inbound restart compared and discarded) takes a slot only
/// from another revision nobody read: a revision a reader loaded -- a stored one -- stays while
/// unread candidates come and go, so the next stored revision still validates only its own
/// changes.
static LOADED_DOCUMENTS: Mutex<LoadedDocuments> = Mutex::new(LoadedDocuments {
    used: 0,
    bytes: 0,
    entries: BTreeMap::new(),
    order: BTreeMap::new(),
});
/// The estimated memory of every revision held, in all; past it the least recently used
/// revisions leave first (review: bounded by bytes, never by a count of up to 16 MiB
/// documents). Phones hold a quarter of it.
///
/// bound: live -- an in-memory cache bounded by the memory it holds; the least recently used
/// revision leaves first.
#[cfg(not(any(target_os = "android", target_os = "ios")))]
const LOADED_DOCUMENTS_BYTES: usize = 256 * 1024 * 1024;
/// bound: live -- an in-memory cache bounded by the memory it holds; the least recently used
/// revision leaves first.
#[cfg(any(target_os = "android", target_os = "ios"))]
const LOADED_DOCUMENTS_BYTES: usize = 64 * 1024 * 1024;
/// Review of eaf8d5827: a loaded Automerge document, with its decoded records, takes several
/// times its saved (compressed) bytes in memory; a revision counts this estimate of it.
const LOADED_MEMORY_PER_SAVED_BYTE: usize = 8;
/// How many revisions of one document stay loaded.
///
/// bound: live -- an in-memory cache of one document's revisions; the oldest leaves first.
const LOADED_REVISIONS_PER_DOCUMENT: usize = 3;

struct LoadedDocuments {
    used: u64,
    /// The saved bytes of every revision held.
    bytes: usize,
    entries: BTreeMap<[u8; 68], Vec<LoadedDocument>>,
    /// Every revision held, by when it was last used: the first is the next to leave.
    order: BTreeMap<u64, [u8; 68]>,
}

struct LoadedDocument {
    used: u64,
    /// Whether a reader loaded this revision (it was stored), not only a writer saved it.
    read: bool,
    heads: Vec<[u8; 32]>,
    /// Shared with every reader of this revision; never changed in place.
    document: Arc<Automerge>,
    metrics: RelationshipDocumentMetrics,
    records: Arc<ValidatedRecordMap>,
}

impl LoadedDocument {
    fn weight(&self) -> usize {
        self.metrics
            .document_bytes
            .saturating_mul(LOADED_MEMORY_PER_SAVED_BYTE)
            .max(1)
    }
}

/// What a reader takes of a held revision, to use outside the lock.
struct HeldRevision {
    heads: Vec<[u8; 32]>,
    document: Arc<Automerge>,
    metrics: RelationshipDocumentMetrics,
    records: Arc<ValidatedRecordMap>,
}

impl LoadedDocuments {
    fn touch(&mut self) -> u64 {
        self.used += 1;
        self.used
    }

    /// The revision of `key` at exactly `heads`, marked used and, for a reader, read.
    fn revision(
        &mut self,
        key: &[u8; 68],
        heads: &[[u8; 32]],
        read: bool,
    ) -> Option<&mut LoadedDocument> {
        let used = self.touch();
        let loaded = self
            .entries
            .get_mut(key)?
            .iter_mut()
            .find(|loaded| loaded.heads == heads)?;
        self.order.remove(&loaded.used);
        self.order.insert(used, *key);
        loaded.used = used;
        loaded.read |= read;
        Some(loaded)
    }

    /// Removes the revision of `key` last used at `used`.
    fn remove(&mut self, key: &[u8; 68], used: u64) {
        self.order.remove(&used);
        let Some(revisions) = self.entries.get_mut(key) else {
            return;
        };
        if let Some(index) = revisions.iter().position(|revision| revision.used == used) {
            let removed = revisions.remove(index);
            self.bytes = self.bytes.saturating_sub(removed.weight());
        }
        if revisions.is_empty() {
            self.entries.remove(key);
        }
    }

    /// Keeps `loaded` as a revision of `key`. A full document gives up its least recently used
    /// unread revision, else its least recently used one; past the byte bound the least
    /// recently used revisions of all leave (each in O(log n)).
    fn insert(&mut self, key: [u8; 68], loaded: LoadedDocument) {
        let evicted = self.entries.get(&key).and_then(|revisions| {
            (revisions.len() >= LOADED_REVISIONS_PER_DOCUMENT)
                .then(|| {
                    revisions
                        .iter()
                        .min_by_key(|revision| (revision.read, revision.used))
                        .map(|revision| revision.used)
                })
                .flatten()
        });
        if let Some(used) = evicted {
            self.remove(&key, used);
        }
        let weight = loaded.weight();
        while self.bytes.saturating_add(weight) > LOADED_DOCUMENTS_BYTES {
            let Some((used, oldest)) = self.order.first_key_value().map(|(u, k)| (*u, *k)) else {
                break;
            };
            self.remove(&oldest, used);
        }
        if weight > LOADED_DOCUMENTS_BYTES {
            return;
        }
        self.order.insert(loaded.used, key);
        self.bytes += weight;
        self.entries.entry(key).or_default().push(loaded);
    }
}

/// Drops every loaded relationship document, so nothing of an account that left stays in this
/// process (an account swap).
pub fn forget_loaded_relationship_documents() {
    *LOADED_DOCUMENTS
        .lock()
        .unwrap_or_else(PoisonError::into_inner) = LoadedDocuments {
        used: 0,
        bytes: 0,
        entries: BTreeMap::new(),
        order: BTreeMap::new(),
    };
}

/// Test-only: drops `descriptor`'s loaded document, so its next load validates every change.
#[cfg(test)]
fn forget_loaded(descriptor: &RelationshipDocumentIdBody) {
    let mut held = LOADED_DOCUMENTS
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    let key = loaded_document_key(descriptor);
    let used: Vec<_> = held
        .entries
        .get(&key)
        .map(|revisions| revisions.iter().map(|revision| revision.used).collect())
        .unwrap_or_default();
    for used in used {
        held.remove(&key, used);
    }
}

fn loaded_document_key(descriptor: &RelationshipDocumentIdBody) -> [u8; 68] {
    let mut key = [0_u8; 68];
    key[..32].copy_from_slice(descriptor.owner_account.as_bytes());
    key[32..64].copy_from_slice(descriptor.peer_account.as_bytes());
    key[64..].copy_from_slice(&descriptor.generation.to_be_bytes());
    key
}

thread_local! {
    static RECORDS_VALIDATED: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

/// How many relationship document records this thread decoded and validated: each record of a
/// revision past what a loaded document already validated, never the whole history again.
#[must_use]
pub fn relationship_records_validated() -> u64 {
    RECORDS_VALIDATED.with(std::cell::Cell::get)
}

pub struct RelationshipDocument {
    descriptor: RelationshipDocumentIdBody,
    limits: RelationshipDocumentLimits,
    /// Shared with the loaded-document cache and its readers: a change makes a new document
    /// (fork, then replace), so a load never copies the whole document.
    document: Arc<Automerge>,
    metrics: RelationshipDocumentMetrics,
    /// Every record of `document`, validated, by its document key.
    records: Arc<ValidatedRecordMap>,
}

impl RelationshipDocument {
    pub fn new(descriptor: RelationshipDocumentIdBody) -> Result<Self, RelationshipDocumentError> {
        Self::new_with_limits(descriptor, RelationshipDocumentLimits::production())
    }

    fn new_with_limits(
        descriptor: RelationshipDocumentIdBody,
        limits: RelationshipDocumentLimits,
    ) -> Result<Self, RelationshipDocumentError> {
        validate_descriptor(&descriptor)?;
        limits.validate()?;
        let document = Automerge::new();
        let bytes = document.save_nocompress();
        ensure_document_bytes(bytes.len(), limits)?;
        Ok(Self {
            descriptor,
            limits,
            document: Arc::new(document),
            metrics: RelationshipDocumentMetrics::empty(bytes.len()),
            records: Arc::default(),
        })
    }

    /// Loads `bytes`. Only the changes past a loaded revision of the same document are decoded
    /// and validated; a revision already loaded is not validated again.
    pub fn load(
        descriptor: RelationshipDocumentIdBody,
        bytes: &[u8],
    ) -> Result<Self, RelationshipDocumentError> {
        let limits = RelationshipDocumentLimits::production();
        validate_descriptor(&descriptor)?;
        ensure_document_bytes(bytes.len(), limits)?;
        let document = Automerge::load(bytes)
            .map_err(Box::new)
            .map_err(RelationshipDocumentError::Automerge)?;
        let heads = sorted_heads(&document);
        let key = loaded_document_key(&descriptor);
        // The loaded revision sharing the most changes with this one: the fewest changes left to
        // validate. Every change is one standalone record with no dependencies, so the heads are
        // every change, and a revision rebuilt without some records (ADR 0065 pruning) keeps
        // the rest of a loaded revision: its records past the removed ones stay validated.
        let best = {
            let held = LOADED_DOCUMENTS
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            held.entries.get(&key).and_then(|revisions| {
                revisions
                    .iter()
                    .map(|loaded| {
                        let kept = loaded
                            .heads
                            .iter()
                            .filter(|head| heads.binary_search(head).is_ok())
                            .count();
                        (kept, loaded.used, loaded)
                    })
                    .filter(|(kept, _, _)| *kept > 0)
                    .max_by_key(|(kept, used, _)| (*kept, *used))
                    .map(|(_, _, loaded)| HeldRevision {
                        heads: loaded.heads.clone(),
                        document: Arc::clone(&loaded.document),
                        metrics: loaded.metrics,
                        records: Arc::clone(&loaded.records),
                    })
            })
        };
        let base = best.map(|held| shared_base(held, &heads)).transpose()?;
        let (metrics, records) = match base {
            Some((base_heads, records, metrics)) if base_heads == heads => (
                RelationshipDocumentMetrics {
                    document_bytes: bytes.len(),
                    ..metrics
                },
                records,
            ),
            base => validate_history(
                &document,
                &descriptor,
                limits,
                bytes.len(),
                base.as_ref().map(|(heads, records, metrics)| {
                    (heads.as_slice(), records.as_ref(), *metrics)
                }),
            )?,
        };
        let loaded = Self {
            descriptor,
            limits,
            document: Arc::new(document),
            metrics,
            records,
        };
        loaded.remember(heads, true);
        Ok(loaded)
    }

    /// [`Self::load`] without the loaded-document cache: every change validated, nothing kept.
    /// For an oracle that must not rest on what an earlier load left behind.
    pub fn load_uncached(
        descriptor: RelationshipDocumentIdBody,
        bytes: &[u8],
    ) -> Result<Self, RelationshipDocumentError> {
        let limits = RelationshipDocumentLimits::production();
        validate_descriptor(&descriptor)?;
        ensure_document_bytes(bytes.len(), limits)?;
        let document = Automerge::load(bytes)
            .map_err(Box::new)
            .map_err(RelationshipDocumentError::Automerge)?;
        // An oracle's work is not the per-action work `relationship_records_validated` counts.
        let counted = relationship_records_validated();
        let validated = validate_history(&document, &descriptor, limits, bytes.len(), None);
        RECORDS_VALIDATED.with(|count| count.set(counted));
        let (metrics, records) = validated?;
        Ok(Self {
            descriptor,
            limits,
            document: Arc::new(document),
            metrics,
            records,
        })
    }

    /// [`Self::load`] for a reader that knows the revision's heads: a document loaded at
    /// exactly `heads` is taken as it is, without parsing `bytes`. The caller checks the loaded
    /// document's [`Self::heads`] against what it expected.
    pub fn load_at(
        descriptor: RelationshipDocumentIdBody,
        heads: &[[u8; 32]],
        bytes: &[u8],
    ) -> Result<Self, RelationshipDocumentError> {
        let mut sorted = heads.to_vec();
        sorted.sort_unstable();
        let key = loaded_document_key(&descriptor);
        let held = LOADED_DOCUMENTS
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .revision(&key, &sorted, true)
            .map(|loaded| HeldRevision {
                heads: Vec::new(),
                document: Arc::clone(&loaded.document),
                metrics: loaded.metrics,
                records: Arc::clone(&loaded.records),
            });
        // Shared, never copied: a change makes a new document.
        if let Some(held) = held {
            return Ok(Self {
                descriptor,
                limits: RelationshipDocumentLimits::production(),
                document: held.document,
                metrics: RelationshipDocumentMetrics {
                    document_bytes: bytes.len(),
                    ..held.metrics
                },
                records: held.records,
            });
        }
        Self::load(descriptor, bytes)
    }

    /// Leaves this document, at `heads`, loaded for the next reader of the same revision;
    /// `read` when a reader loaded it from stored bytes rather than a writer saved it. Only a
    /// document under the production limits is kept: every reader loads under them.
    fn remember(&self, heads: Vec<[u8; 32]>, read: bool) {
        if self.limits != RelationshipDocumentLimits::production() {
            return;
        }
        let key = loaded_document_key(&self.descriptor);
        let document = Arc::clone(&self.document);
        let mut held = LOADED_DOCUMENTS
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if let Some(loaded) = held.revision(&key, &heads, read) {
            // Review: two instances at the same heads may save different bytes (dependency-free
            // changes in insertion order). A reader's instance, loaded from stored bytes,
            // replaces a held one, so the next writer saves the stored bytes.
            if read {
                loaded.document = document;
            }
            return;
        }
        let used = held.touch();
        held.insert(
            key,
            LoadedDocument {
                used,
                read,
                heads,
                document,
                metrics: self.metrics,
                records: Arc::clone(&self.records),
            },
        );
    }

    #[must_use]
    pub const fn descriptor(&self) -> &RelationshipDocumentIdBody {
        &self.descriptor
    }

    #[must_use]
    pub const fn metrics(&self) -> RelationshipDocumentMetrics {
        self.metrics
    }

    pub fn apply_record(
        &mut self,
        record: &RelationshipDocumentRecord,
    ) -> Result<RelationshipRecordApply, RelationshipDocumentError> {
        record
            .validate_for_descriptor(&self.descriptor)
            .map_err(RelationshipDocumentError::InvalidRecord)?;
        let identity = RecordIdentity::from_record(record)?;
        let key = identity.key();
        let value = record.value.as_slice();
        let visible = self
            .document
            .get_all(ROOT, key.as_str())
            .map_err(Box::new)
            .map_err(RelationshipDocumentError::Automerge)?;
        if visible
            .iter()
            .any(|(existing, _)| existing.to_bytes() != Some(value))
        {
            return Err(RelationshipDocumentError::ConflictingRecord { key });
        }
        if !visible.is_empty() {
            return Ok(RelationshipRecordApply::AlreadyPresent);
        }

        let (change, applied) = standalone_change(identity, value)?;
        let base_heads = sorted_heads(&self.document);
        let mut candidate = self.document.fork();
        candidate
            .apply_changes([change])
            .map_err(Box::new)
            .map_err(RelationshipDocumentError::Automerge)?;
        let bytes = candidate.save_nocompress();
        ensure_document_bytes(bytes.len(), self.limits)?;
        let (metrics, records) = validate_history(
            &candidate,
            &self.descriptor,
            self.limits,
            bytes.len(),
            Some((base_heads.as_slice(), self.records.as_ref(), self.metrics)),
        )?;
        self.document = Arc::new(candidate);
        self.metrics = metrics;
        self.records = records;
        Ok(RelationshipRecordApply::Inserted(applied))
    }

    pub fn apply_records(
        &mut self,
        records: &[RelationshipDocumentRecord],
    ) -> Result<Vec<RelationshipRecordApply>, RelationshipDocumentError> {
        let mut ordered = records.iter().collect::<Vec<_>>();
        ordered.sort_by_key(|record| RecordIdentity::sort_key(record));
        let mut candidate = self.fork_candidate();
        let mut outcomes = Vec::with_capacity(ordered.len());
        for record in ordered {
            outcomes.push(candidate.apply_record(record)?);
        }
        *self = candidate;
        Ok(outcomes)
    }

    /// This document with only the records `keep` accepts (ADR 0065 pruning). The kept changes
    /// are this document's own, already validated, so nothing is validated again; each record is
    /// one deterministic standalone change, so equal kept sets give equal heads on every holder.
    pub fn retain_records(
        &mut self,
        mut keep: impl FnMut(&RelationshipDocumentRecord) -> bool,
    ) -> Result<Self, RelationshipDocumentError> {
        let mut records = (*self.records).clone();
        let mut metrics = self.metrics;
        let mut kept = Vec::new();
        for change in self.document.get_changes(&[]) {
            let operations = crate::change_ops::operations(&change);
            let key = operations
                .first()
                .and_then(|operation| operation.key.clone())
                .ok_or(RelationshipDocumentError::InvalidChange)?;
            let record = records
                .get(&key)
                .ok_or(RelationshipDocumentError::InvalidChange)?;
            if keep(&record.2) {
                kept.push(change);
            } else {
                let removed = records
                    .remove(&key)
                    .ok_or(RelationshipDocumentError::InvalidChange)?;
                release_record(&mut metrics, &removed)?;
            }
        }
        let mut document = Automerge::new();
        document
            .apply_changes(kept)
            .map_err(Box::new)
            .map_err(RelationshipDocumentError::Automerge)?;
        let bytes = document.save_nocompress();
        ensure_document_bytes(bytes.len(), self.limits)?;
        metrics.document_bytes = bytes.len();
        validate_metrics(metrics, self.limits)?;
        Ok(Self {
            descriptor: self.descriptor.clone(),
            limits: self.limits,
            document: Arc::new(document),
            metrics,
            records: Arc::new(records),
        })
    }

    /// The document's heads, sorted, without serializing it.
    pub fn heads(&mut self) -> Vec<[u8; 32]> {
        sorted_heads(&self.document)
    }

    /// Serializes the document and leaves it loaded for the next reader of these heads (a
    /// writer's commit hands its document on this way).
    pub fn save(&mut self) -> Result<RelationshipDocumentSnapshot, RelationshipDocumentError> {
        let bytes = self.document.save_nocompress();
        ensure_document_bytes(bytes.len(), self.limits)?;
        let heads = sorted_heads(&self.document);
        self.metrics.document_bytes = bytes.len();
        self.remember(heads.clone(), false);
        Ok(RelationshipDocumentSnapshot { bytes, heads })
    }

    /// Every record, in document-key order, from the validated index: nothing is decoded.
    pub fn records(
        &mut self,
    ) -> Result<Vec<RelationshipDocumentRecord>, RelationshipDocumentError> {
        Ok(self
            .records
            .values()
            .map(|record| record.2.clone())
            .collect())
    }

    /// The records of this document's changes that `heads` lacks, each with its change hash,
    /// in document-key order. Every change is one standalone record with no dependencies, so
    /// the heads of a revision are all its changes: `heads` may name changes this document no
    /// longer holds (a revision ADR 0065 pruning rebuilt without them). Only the changes past
    /// the shared heads are read.
    pub fn records_since(
        &mut self,
        heads: &[[u8; 32]],
    ) -> Vec<([u8; 32], RelationshipDocumentRecord)> {
        let have = heads
            .iter()
            .map(|head| ChangeHash(*head))
            .filter(|head| self.document.get_change_by_hash(head).is_some())
            .collect::<Vec<_>>();
        let mut added = self
            .document
            .get_changes(&have)
            .iter()
            .filter_map(|change| {
                let operations = crate::change_ops::operations(change);
                let key = operations.first()?.key.clone()?;
                self.records
                    .get(&key)
                    .map(|record| (key, change.hash().0, record.2.clone()))
            })
            .collect::<Vec<_>>();
        added.sort_by(|left, right| left.0.cmp(&right.0));
        added
            .into_iter()
            .map(|(_, hash, record)| (hash, record))
            .collect()
    }

    pub fn generate_sync_message(&mut self, state: &mut State) -> Option<Message> {
        self.document.generate_sync_message(state)
    }

    pub fn receive_sync_message(
        &mut self,
        state: &mut State,
        message: Message,
    ) -> Result<RelationshipSyncReceive, RelationshipSyncReceiveError> {
        // A peer that restarted a stranger's pending pair no longer holds the point both last
        // shared and answers with an empty sync point. Start that point over: both sides then
        // offer everything by bloom, instead of resetting each other forever.
        let restarted_peer = message.have.first() == Some(&Have::default());
        let base_heads = sorted_heads(&self.document);
        let mut candidate = self.document.fork();
        let before = candidate.get_changes_meta(&[]).len();
        let received = candidate.receive_sync_message(state, message);
        if restarted_peer {
            state.shared_heads.clear();
        }
        let after = candidate.get_changes_meta(&[]).len();
        let processed_changes = after.saturating_sub(before);
        if let Err(error) = received {
            return Err(RelationshipSyncReceiveError {
                processed_changes,
                error: Box::new(RelationshipDocumentError::Automerge(Box::new(error))),
            });
        }
        let bytes = candidate.save_nocompress();
        ensure_document_bytes(bytes.len(), self.limits).map_err(|error| {
            RelationshipSyncReceiveError {
                processed_changes,
                error: Box::new(error),
            }
        })?;
        let (metrics, records) = validate_history(
            &candidate,
            &self.descriptor,
            self.limits,
            bytes.len(),
            Some((base_heads.as_slice(), self.records.as_ref(), self.metrics)),
        )
        .map_err(|error| RelationshipSyncReceiveError {
            processed_changes,
            error: Box::new(error),
        })?;
        self.document = Arc::new(candidate);
        self.metrics = metrics;
        self.records = records;
        Ok(RelationshipSyncReceive {
            processed_changes,
            metrics,
        })
    }

    pub fn fork_candidate(&mut self) -> Self {
        Self {
            descriptor: self.descriptor.clone(),
            limits: self.limits,
            // Shared: a change to either makes a new document.
            document: Arc::clone(&self.document),
            metrics: self.metrics,
            records: Arc::clone(&self.records),
        }
    }

    /// Restarts a pair that is only a stranger's pending inbound request at its latest request:
    /// a renewal replaces the request it supersedes, so the document holds one record however
    /// often the stranger renews. Record changes are standalone, so every device that restarts
    /// the same records holds byte-identical history, and an older request merged in later is
    /// dropped again. Any lane event, freeze or own request ends restarts: ordinary history.
    pub fn restart_pending_inbound(&mut self) -> Result<bool, RelationshipDocumentError> {
        let records = self.records()?;
        let Some(latest) = request::latest_pending_inbound(&records, &self.descriptor) else {
            return Ok(false);
        };
        let mut restarted = Self::new_with_limits(self.descriptor.clone(), self.limits)?;
        restarted.apply_record(&latest)?;
        if restarted.save()?.heads == self.save()?.heads {
            return Ok(false);
        }
        *self = restarted;
        Ok(true)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RelationshipSyncReceive {
    pub processed_changes: usize,
    pub metrics: RelationshipDocumentMetrics,
}

#[derive(Debug, thiserror::Error)]
#[error(
    "relationship sync message was rejected after {processed_changes} processed changes: {error}"
)]
pub struct RelationshipSyncReceiveError {
    pub processed_changes: usize,
    pub error: Box<RelationshipDocumentError>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RelationshipRecordApply {
    Inserted(RelationshipRecordChange),
    AlreadyPresent,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RelationshipRecordChange {
    pub key: String,
    pub change_hash: [u8; 32],
    pub change_bytes: Vec<u8>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RelationshipDocumentSnapshot {
    pub bytes: Vec<u8>,
    pub heads: Vec<[u8; 32]>,
}

#[derive(Clone, Copy, Debug)]
pub struct RelationshipDocumentBaseline<'a> {
    pub revision: u64,
    pub heads: &'a [[u8; 32]],
    pub bytes: &'a [u8],
}

#[derive(Clone, Debug)]
pub struct ValidatedRelationshipDocumentPublication {
    binding: [u8; 32],
    expected_document_revision: Option<u64>,
    previous_metrics: RelationshipDocumentMetrics,
    next_metrics: RelationshipDocumentMetrics,
    heads: Vec<[u8; 32]>,
    bytes: Vec<u8>,
    records: Vec<RelationshipDocumentRecord>,
}

impl ValidatedRelationshipDocumentPublication {
    pub fn matches(
        &self,
        descriptor: &RelationshipDocumentIdBody,
        baseline: Option<RelationshipDocumentBaseline<'_>>,
        records: &[RelationshipDocumentRecord],
    ) -> bool {
        publication_binding(descriptor, baseline, records).ok() == Some(self.binding)
    }

    #[must_use]
    pub const fn expected_document_revision(&self) -> Option<u64> {
        self.expected_document_revision
    }

    #[must_use]
    pub const fn previous_metrics(&self) -> RelationshipDocumentMetrics {
        self.previous_metrics
    }

    #[must_use]
    pub const fn next_metrics(&self) -> RelationshipDocumentMetrics {
        self.next_metrics
    }

    #[must_use]
    pub fn heads(&self) -> &[[u8; 32]] {
        &self.heads
    }

    #[must_use]
    pub fn bytes(&self) -> &[u8] {
        &self.bytes
    }

    #[must_use]
    pub fn records(&self) -> &[RelationshipDocumentRecord] {
        &self.records
    }
}

pub fn prepare_relationship_document_publication(
    descriptor: RelationshipDocumentIdBody,
    baseline: Option<RelationshipDocumentBaseline<'_>>,
    records: &[RelationshipDocumentRecord],
) -> Result<ValidatedRelationshipDocumentPublication, RelationshipDocumentError> {
    let binding = publication_binding(&descriptor, baseline, records)?;
    let (mut document, expected_document_revision, previous_metrics) =
        if let Some(baseline) = baseline {
            let mut document =
                RelationshipDocument::load_at(descriptor.clone(), baseline.heads, baseline.bytes)?;
            let mut validated = document.save()?;
            // Review: a held instance at the same heads may save other bytes (dependency-free
            // changes keep their insertion order). Load the stored bytes then; they replace the
            // held instance, and a stored row that really differs is still refused.
            if validated.bytes != baseline.bytes && validated.heads == baseline.heads {
                document = RelationshipDocument::load(descriptor, baseline.bytes)?;
                validated = document.save()?;
            }
            if validated.bytes != baseline.bytes || validated.heads != baseline.heads {
                return Err(RelationshipDocumentError::StoredDocumentMismatch);
            }
            let metrics = document.metrics();
            (document, Some(baseline.revision), metrics)
        } else {
            (
                RelationshipDocument::new(descriptor)?,
                None,
                RelationshipDocumentMetrics::empty(0),
            )
        };
    document.apply_records(records)?;
    document.restart_pending_inbound()?;
    let next_metrics = document.metrics();
    let records = document.records()?;
    let snapshot = document.save()?;
    Ok(ValidatedRelationshipDocumentPublication {
        binding,
        expected_document_revision,
        previous_metrics,
        next_metrics,
        heads: snapshot.heads,
        bytes: snapshot.bytes,
        records,
    })
}

fn publication_binding(
    descriptor: &RelationshipDocumentIdBody,
    baseline: Option<RelationshipDocumentBaseline<'_>>,
    records: &[RelationshipDocumentRecord],
) -> Result<[u8; 32], RelationshipDocumentError> {
    let mut hasher =
        blake3::Hasher::new_derive_key("hub.relationship-document-publication-capability.v1");
    let descriptor_bytes = postcard::to_allocvec(descriptor)
        .map_err(|_| RelationshipDocumentError::BindingEncoding)?;
    hasher.update(&(descriptor_bytes.len() as u64).to_be_bytes());
    hasher.update(&descriptor_bytes);
    if let Some(baseline) = baseline {
        hasher.update(&[1]);
        hasher.update(&baseline.revision.to_be_bytes());
        hasher.update(&(baseline.heads.len() as u64).to_be_bytes());
        for head in baseline.heads {
            hasher.update(head);
        }
        hasher.update(&(baseline.bytes.len() as u64).to_be_bytes());
        hasher.update(baseline.bytes);
    } else {
        hasher.update(&[0]);
    }
    hasher.update(&(records.len() as u64).to_be_bytes());
    for record in records {
        let bytes = postcard::to_allocvec(record)
            .map_err(|_| RelationshipDocumentError::BindingEncoding)?;
        hasher.update(&(bytes.len() as u64).to_be_bytes());
        hasher.update(&bytes);
    }
    Ok(*hasher.finalize().as_bytes())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RelationshipDocumentMetrics {
    pub document_bytes: usize,
    pub change_count: usize,
    pub event_count: usize,
    pub event_bytes: usize,
    pub freeze_count: usize,
    pub freeze_bytes: usize,
}

impl RelationshipDocumentMetrics {
    const fn empty(document_bytes: usize) -> Self {
        Self {
            document_bytes,
            change_count: 0,
            event_count: 0,
            event_bytes: 0,
            freeze_count: 0,
            freeze_bytes: 0,
        }
    }
}

#[derive(Debug, thiserror::Error)]
pub enum RelationshipDocumentError {
    #[error("relationship document descriptor is invalid")]
    InvalidDescriptor,
    #[error("relationship document record is invalid: {0}")]
    InvalidRecord(RelationshipPublicationError),
    #[error("relationship root key is malformed: {key}")]
    MalformedKey { key: String },
    #[error("relationship record conflicts with existing bytes at {key}")]
    ConflictingRecord { key: String },
    #[error("relationship Automerge change violates standalone record schema")]
    InvalidChange,
    #[error("relationship document exceeds byte limit: {actual} > {limit}")]
    DocumentBytesLimit { actual: usize, limit: usize },
    #[error("relationship document exceeds event count limit: {actual} > {limit}")]
    EventCountLimit { actual: usize, limit: usize },
    #[error("relationship document exceeds event byte limit: {actual} > {limit}")]
    EventBytesLimit { actual: usize, limit: usize },
    #[error("relationship document exceeds freeze byte limit: {actual} > {limit}")]
    FreezeBytesLimit { actual: usize, limit: usize },
    #[error("relationship document limit {name} exceeds hard cap: {actual} > {maximum}")]
    LimitExceedsHardCap {
        name: &'static str,
        actual: usize,
        maximum: usize,
    },
    #[error("stored relationship document bytes or heads mismatch validated Automerge history")]
    StoredDocumentMismatch,
    #[error("relationship document publication binding could not be encoded")]
    BindingEncoding,
    #[error("Automerge document error: {0}")]
    Automerge(Box<automerge::AutomergeError>),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
struct RecordIdentity {
    namespace: u8,
    id: [u8; 32],
}

impl RecordIdentity {
    fn from_record(record: &RelationshipDocumentRecord) -> Result<Self, RelationshipDocumentError> {
        if record.record_kind == RelationshipDocumentRecordKind::RELATIONSHIP_EVENT
            || record.record_kind == RelationshipDocumentRecordKind::MAILBOX_REQUEST
        {
            Ok(Self {
                namespace: 1,
                id: record
                    .event_id
                    .ok_or(RelationshipDocumentError::InvalidChange)?
                    .into_bytes(),
            })
        } else if record.record_kind == RelationshipDocumentRecordKind::FREEZE_OPENING {
            Ok(Self {
                namespace: 2,
                id: record
                    .freeze_evidence_id
                    .ok_or(RelationshipDocumentError::InvalidChange)?
                    .into_bytes(),
            })
        } else {
            Err(RelationshipDocumentError::InvalidChange)
        }
    }

    fn sort_key(record: &RelationshipDocumentRecord) -> (u8, [u8; 32]) {
        if record.record_kind == RelationshipDocumentRecordKind::RELATIONSHIP_EVENT
            || record.record_kind == RelationshipDocumentRecordKind::MAILBOX_REQUEST
        {
            (1, record.event_id.map_or([0; 32], |id| id.into_bytes()))
        } else {
            (
                2,
                record
                    .freeze_evidence_id
                    .map_or([0; 32], |id| id.into_bytes()),
            )
        }
    }

    fn key(self) -> String {
        let prefix = if self.namespace == 1 {
            EVENT_KEY_PREFIX
        } else {
            FREEZE_KEY_PREFIX
        };
        let mut key = String::with_capacity(prefix.len() + RECORD_ID_HEX_LEN);
        key.push_str(prefix);
        HEXLOWER.encode_append(&self.id, &mut key);
        key
    }

    fn actor(self) -> ActorId {
        let mut input = [0_u8; 33];
        input[0] = self.namespace;
        input[1..].copy_from_slice(&self.id);
        ActorId::from(blake3::derive_key(RECORD_ACTOR_CONTEXT, &input).to_vec())
    }
}

fn standalone_change(
    identity: RecordIdentity,
    value: &[u8],
) -> Result<(Change, RelationshipRecordChange), RelationshipDocumentError> {
    let key = identity.key();
    let mut standalone = AutoCommit::new();
    standalone.set_actor(identity.actor());
    standalone
        .put(ROOT, key.as_str(), ScalarValue::Bytes(value.to_vec()))
        .map_err(Box::new)
        .map_err(RelationshipDocumentError::Automerge)?;
    let hash = standalone
        .commit()
        .ok_or(RelationshipDocumentError::InvalidChange)?;
    let mut changes = standalone.get_changes(&[]);
    if changes.len() != 1 {
        return Err(RelationshipDocumentError::InvalidChange);
    }
    let change = changes.pop().expect("one standalone change");
    validate_change(&change, identity, key.as_str(), value)?;
    let applied = RelationshipRecordChange {
        key,
        change_hash: hash.0,
        change_bytes: change.raw_bytes().to_vec(),
    };
    Ok((change, applied))
}

/// A loaded revision's shared heads, records and metrics: the base a load validates past.
type SharedBase = (
    Vec<[u8; 32]>,
    Arc<ValidatedRecordMap>,
    RelationshipDocumentMetrics,
);

/// The part of `loaded` that a revision at `heads` (sorted) also holds: the heads both share,
/// and `loaded`'s records and metrics without the records of its changes `heads` lacks. Each
/// change is one standalone record, so a change missing from `heads` removes exactly its record.
fn shared_base(
    loaded: HeldRevision,
    heads: &[[u8; 32]],
) -> Result<SharedBase, RelationshipDocumentError> {
    let (shared, removed): (Vec<_>, Vec<_>) = loaded
        .heads
        .iter()
        .partition(|head| heads.binary_search(head).is_ok());
    if removed.is_empty() {
        return Ok((shared, Arc::clone(&loaded.records), loaded.metrics));
    }
    let mut records = (*loaded.records).clone();
    let mut metrics = loaded.metrics;
    for head in removed {
        let change = loaded
            .document
            .get_change_by_hash(&ChangeHash(head))
            .ok_or(RelationshipDocumentError::InvalidChange)?;
        let operations = crate::change_ops::operations(&change);
        let key = operations
            .first()
            .and_then(|operation| operation.key.as_deref())
            .ok_or(RelationshipDocumentError::InvalidChange)?;
        let removed = records
            .remove(key)
            .ok_or(RelationshipDocumentError::InvalidChange)?;
        release_record(&mut metrics, &removed)?;
    }
    Ok((shared, Arc::new(records), metrics))
}

/// Takes one validated record and its change out of `metrics`.
fn release_record(
    metrics: &mut RelationshipDocumentMetrics,
    record: &(RecordIdentity, Vec<u8>, RelationshipDocumentRecord),
) -> Result<(), RelationshipDocumentError> {
    let less = |total: usize, by: usize| {
        total
            .checked_sub(by)
            .ok_or(RelationshipDocumentError::InvalidChange)
    };
    if record.0.namespace == 1 {
        metrics.event_count = less(metrics.event_count, 1)?;
        metrics.event_bytes = less(metrics.event_bytes, record.1.len())?;
    } else {
        metrics.freeze_count = less(metrics.freeze_count, 1)?;
        metrics.freeze_bytes = less(metrics.freeze_bytes, record.1.len())?;
    }
    metrics.change_count = less(metrics.change_count, 1)?;
    Ok(())
}

/// A validated document's heads, its record index and its metrics: the base a newer revision
/// validates only its own changes against.
type ValidatedBase<'a> = (
    &'a [[u8; 32]],
    &'a ValidatedRecordMap,
    RelationshipDocumentMetrics,
);

/// Validates every change of `document` past `base` (every change without one) and returns the
/// document's metrics and record index. Each record is its own standalone change, so a change
/// past `base` adds exactly one record, and `base`'s records stay valid as they were.
fn validate_history(
    document: &Automerge,
    descriptor: &RelationshipDocumentIdBody,
    limits: RelationshipDocumentLimits,
    document_bytes: usize,
    base: Option<ValidatedBase<'_>>,
) -> Result<(RelationshipDocumentMetrics, Arc<ValidatedRecordMap>), RelationshipDocumentError> {
    let (have, mut records, mut metrics) = match base {
        Some((heads, records, metrics)) => (
            heads.iter().map(|head| ChangeHash(*head)).collect(),
            records.clone(),
            metrics,
        ),
        None => (
            Vec::new(),
            ValidatedRecordMap::new(),
            RelationshipDocumentMetrics::empty(document_bytes),
        ),
    };
    let changes = document.get_changes(&have);
    RECORDS_VALIDATED.with(|count| count.set(count.get() + changes.len() as u64));
    for change in &changes {
        let (key, identity, bytes, record) = incoming_record(change, descriptor)?;
        match records.get(&key) {
            Some(existing) if existing.1.as_slice() != bytes.as_slice() => {
                return Err(RelationshipDocumentError::ConflictingRecord {
                    key: key.to_owned(),
                });
            }
            Some(_) => return Err(RelationshipDocumentError::InvalidChange),
            None => {
                if identity.namespace == 1 {
                    metrics.event_count += 1;
                    metrics.event_bytes = checked_add(metrics.event_bytes, bytes.len())?;
                } else {
                    metrics.freeze_count += 1;
                    metrics.freeze_bytes = checked_add(metrics.freeze_bytes, bytes.len())?;
                }
                records.insert(key, Arc::new((identity, bytes, record)));
            }
        }
    }
    metrics.change_count = checked_add(metrics.change_count, changes.len())?;
    metrics.document_bytes = document_bytes;
    validate_metrics(metrics, limits)?;
    Ok((metrics, Arc::new(records)))
}

/// Every record of a document, validated, by its document key. Values are shared, so a newer
/// revision's index copies pointers, never record bytes.
type ValidatedRecordMap =
    BTreeMap<String, Arc<(RecordIdentity, Vec<u8>, RelationshipDocumentRecord)>>;

/// The heads of `document`, sorted.
fn sorted_heads(document: &Automerge) -> Vec<[u8; 32]> {
    let mut heads = document
        .get_heads()
        .into_iter()
        .map(|head| head.0)
        .collect::<Vec<_>>();
    heads.sort_unstable();
    heads
}

/// Validates the standalone relationship-record schema before sync application.
pub fn validate_relationship_document_change(
    change: &Change,
    descriptor: &RelationshipDocumentIdBody,
) -> Result<(), RelationshipDocumentError> {
    incoming_record(change, descriptor).map(drop)
}

type IncomingRecord = (String, RecordIdentity, Vec<u8>, RelationshipDocumentRecord);

fn incoming_record(
    change: &Change,
    descriptor: &RelationshipDocumentIdBody,
) -> Result<IncomingRecord, RelationshipDocumentError> {
    if change.len() != 1 {
        return Err(RelationshipDocumentError::InvalidChange);
    }
    let operations = crate::change_ops::operations(change);
    if operations.len() != 1 {
        return Err(RelationshipDocumentError::InvalidChange);
    }
    let operation = &operations[0];
    let Some(key) = operation.key.as_deref() else {
        return Err(RelationshipDocumentError::InvalidChange);
    };
    let identity = parse_key(key)?;
    let bytes = match &operation.action {
        crate::change_ops::RootAction::PutBytes(bytes) => bytes.as_slice(),
        _ => return Err(RelationshipDocumentError::InvalidChange),
    };
    validate_change(change, identity, key, bytes)?;
    let record = record_from_identity(identity, bytes, descriptor)?;
    record
        .validate_for_descriptor(descriptor)
        .map_err(RelationshipDocumentError::InvalidRecord)?;
    Ok((key.to_owned(), identity, bytes.to_vec(), record))
}

fn validate_change(
    change: &Change,
    identity: RecordIdentity,
    expected_key: &str,
    expected_value: &[u8],
) -> Result<(), RelationshipDocumentError> {
    let operations = crate::change_ops::operations(change);
    if change.actor_id() != &identity.actor()
        || change.seq() != 1
        || change.start_op().get() != 1
        || change.timestamp() != 0
        || change.message().is_some()
        || !change.deps().is_empty()
        || !change.other_actor_ids().is_empty()
        || !change.extra_bytes().is_empty()
        || change.len() != 1
        || operations.len() != 1
    {
        return Err(RelationshipDocumentError::InvalidChange);
    }
    let operation = &operations[0];
    if !operation.at_root
        || operation.insert
        || operation.overwrites
        || operation.key.as_deref() != Some(expected_key)
        || !matches!(&operation.action, crate::change_ops::RootAction::PutBytes(bytes) if bytes.as_slice() == expected_value)
    {
        return Err(RelationshipDocumentError::InvalidChange);
    }
    Ok(())
}

fn record_from_identity(
    identity: RecordIdentity,
    bytes: &[u8],
    descriptor: &RelationshipDocumentIdBody,
) -> Result<RelationshipDocumentRecord, RelationshipDocumentError> {
    use hub_core::{
        codec::decode_canonical_body, relationship::SignedRelationshipEvent,
        relationship_smt::RelationshipLaneFreezeOpening,
    };

    if identity.namespace == 1 {
        if let Some(record) = request::record(bytes, identity.id, descriptor) {
            return record;
        }
        let event = decode_canonical_body::<SignedRelationshipEvent>(bytes)
            .map_err(|_| RelationshipDocumentError::InvalidChange)?;
        let record = RelationshipDocumentRecord::relationship_event(&event)
            .map_err(|_| RelationshipDocumentError::InvalidChange)?;
        if record.event_id.map(|id| id.into_bytes()) != Some(identity.id) {
            return Err(RelationshipDocumentError::InvalidChange);
        }
        Ok(record)
    } else {
        let opening = decode_canonical_body::<RelationshipLaneFreezeOpening>(bytes)
            .map_err(|_| RelationshipDocumentError::InvalidChange)?;
        let record = RelationshipDocumentRecord::freeze_opening(descriptor, &opening)
            .map_err(|_| RelationshipDocumentError::InvalidChange)?;
        if record.freeze_evidence_id.map(|id| id.into_bytes()) != Some(identity.id) {
            return Err(RelationshipDocumentError::InvalidChange);
        }
        Ok(record)
    }
}

fn parse_key(key: &str) -> Result<RecordIdentity, RelationshipDocumentError> {
    let (namespace, hex) = if let Some(hex) = key.strip_prefix(EVENT_KEY_PREFIX) {
        (1, hex)
    } else if let Some(hex) = key.strip_prefix(FREEZE_KEY_PREFIX) {
        (2, hex)
    } else {
        return Err(RelationshipDocumentError::MalformedKey {
            key: key.to_owned(),
        });
    };
    let id = HEXLOWER
        .decode(hex.as_bytes())
        .ok()
        .and_then(|bytes| <[u8; 32]>::try_from(bytes).ok())
        .ok_or_else(|| RelationshipDocumentError::MalformedKey {
            key: key.to_owned(),
        })?;
    Ok(RecordIdentity { namespace, id })
}

fn validate_descriptor(
    descriptor: &RelationshipDocumentIdBody,
) -> Result<(), RelationshipDocumentError> {
    descriptor
        .validate_shape()
        .map_err(|_| RelationshipDocumentError::InvalidDescriptor)
}

fn ensure_document_bytes(
    actual: usize,
    limits: RelationshipDocumentLimits,
) -> Result<(), RelationshipDocumentError> {
    if actual > limits.max_document_bytes {
        Err(RelationshipDocumentError::DocumentBytesLimit {
            actual,
            limit: limits.max_document_bytes,
        })
    } else {
        Ok(())
    }
}

fn validate_metrics(
    metrics: RelationshipDocumentMetrics,
    limits: RelationshipDocumentLimits,
) -> Result<(), RelationshipDocumentError> {
    if metrics.event_count > limits.max_events {
        return Err(RelationshipDocumentError::EventCountLimit {
            actual: metrics.event_count,
            limit: limits.max_events,
        });
    }
    if metrics.event_bytes > limits.max_event_bytes {
        return Err(RelationshipDocumentError::EventBytesLimit {
            actual: metrics.event_bytes,
            limit: limits.max_event_bytes,
        });
    }
    if metrics.freeze_bytes > limits.max_freeze_bytes {
        return Err(RelationshipDocumentError::FreezeBytesLimit {
            actual: metrics.freeze_bytes,
            limit: limits.max_freeze_bytes,
        });
    }
    Ok(())
}

fn checked_add(left: usize, right: usize) -> Result<usize, RelationshipDocumentError> {
    left.checked_add(right)
        .ok_or(RelationshipDocumentError::InvalidChange)
}

#[cfg(test)]
mod tests {
    use super::*;
    use hub_core::{
        bounded::{BoundedBytes, BoundedVec},
        codec::encode_canonical_body,
        document::RelationshipDocumentIdBody,
        ids::{
            AccountId, DeviceId, FriendRequestId, GovernanceOpId, ManifestId, RelationshipEventId,
        },
        relationship::{
            RelationshipContactRemoved, RelationshipEventIdBody, RelationshipEventUnsigned,
            SignedRelationshipEvent, derive_relationship_event_id,
        },
        relationship_publication::RelationshipDocumentRecord,
        relationship_smt::{
            RelationshipLaneFreezeOpening, RelationshipLaneHead, RelationshipLaneMap,
            derive_relationship_lane_map_key,
        },
        wire::{Ed25519Signature, RelationshipEventKind, WireVersion},
    };

    fn descriptor() -> RelationshipDocumentIdBody {
        RelationshipDocumentIdBody {
            version: WireVersion::new(),
            owner_account: AccountId::from_bytes([1; 32]),
            peer_account: AccountId::from_bytes([2; 32]),
            generation: 1,
        }
    }

    fn event(sequence: u32) -> SignedRelationshipEvent {
        event_with_parents(sequence, 0)
    }

    #[test]
    fn record_keys_are_lowercase_hex_and_parse_back_strictly() {
        let mut id = [0_u8; 32];
        id[0] = 0x0f;
        id[1] = 0xa0;
        id[31] = 0xff;
        let hex = format!("0fa0{}ff", "00".repeat(29));
        for (namespace, prefix) in [(1, EVENT_KEY_PREFIX), (2, FREEZE_KEY_PREFIX)] {
            let identity = RecordIdentity { namespace, id };
            let key = identity.key();
            assert_eq!(key, format!("{prefix}{hex}"));
            assert_eq!(parse_key(&key).unwrap(), identity);
        }
        for malformed in [
            format!("{EVENT_KEY_PREFIX}{}", hex.to_uppercase()),
            format!("{EVENT_KEY_PREFIX}{}", &hex[2..]),
            format!("{EVENT_KEY_PREFIX}{}zz", &hex[2..]),
            format!("v1/other/{hex}"),
        ] {
            assert!(
                matches!(
                    parse_key(&malformed),
                    Err(RelationshipDocumentError::MalformedKey { .. })
                ),
                "{malformed}"
            );
        }
    }

    fn event_with_parents(sequence: u32, parent_count: usize) -> SignedRelationshipEvent {
        let descriptor = descriptor();
        let parents: Vec<_> = (0..parent_count.max(1))
            .map(|index| {
                let mut bytes = [0_u8; 32];
                bytes[..2].copy_from_slice(&sequence.to_be_bytes()[2..]);
                bytes[2..4].copy_from_slice(&(index as u16).to_be_bytes());
                RelationshipEventId::from_bytes(bytes)
            })
            .collect();
        let body = RelationshipContactRemoved {
            ext: Default::default(),
            version: WireVersion::new(),
            request_id: FriendRequestId::from_bytes([sequence as u8; 16]),
            peer_account: descriptor.peer_account,
            accepted_event_id: parents[0],
        };
        let id_body = RelationshipEventIdBody {
            ext: hub_core::relationship::RelationshipEventIdExtensions::at(
                hub_core::ids::RelationshipEventId::from_bytes([0x1c; 32]),
                0,
                None,
            ),
            version: WireVersion::new(),
            account_id: descriptor.owner_account,
            peer_account: descriptor.peer_account,
            author_device_id: DeviceId::from_bytes([3; 32]),
            author_device_generation: 1,
            author_manifest_id: ManifestId::from_bytes([4; 32]),
            lane_seq: 1,
            previous_event_id: None,
            causal_parents: BoundedVec::new(parents).unwrap(),
            created_at_ms: u64::from(sequence),
            event_kind: RelationshipEventKind::CONTACT_REMOVED,
            event_body: BoundedBytes::new(encode_canonical_body(&body).unwrap()).unwrap(),
        };
        let event_id = derive_relationship_event_id(&id_body).unwrap();
        SignedRelationshipEvent {
            version: WireVersion::new(),
            unsigned: RelationshipEventUnsigned {
                version: WireVersion::new(),
                event_id,
                id_body,
            },
            device_signature: Ed25519Signature::from_bytes([5; 64]),
        }
    }

    fn record(sequence: u32) -> RelationshipDocumentRecord {
        RelationshipDocumentRecord::relationship_event(&event(sequence)).unwrap()
    }

    fn freeze_record(sequence: u32) -> RelationshipDocumentRecord {
        let event = event(sequence);
        let body = &event.unsigned.id_body;
        let head = RelationshipLaneHead {
            version: WireVersion::new(),
            account_id: body.account_id,
            device_id: body.author_device_id,
            device_generation: body.author_device_generation,
            incarnation: hub_core::ids::RelationshipEventId::from_bytes([0x1c; 32]),
            peer_account: body.peer_account,
            lane_seq: body.lane_seq,
            event_id: event.unsigned.event_id,
        };
        let key = derive_relationship_lane_map_key(&head.key_body()).unwrap();
        let map = RelationshipLaneMap::from_heads(std::slice::from_ref(&head)).unwrap();
        let opening = RelationshipLaneFreezeOpening {
            version: WireVersion::new(),
            revoke_governance_op_id: GovernanceOpId::from_bytes([6; 32]),
            map_key: key,
            lane_head: head,
            proof: map.opening(key).unwrap(),
        };
        RelationshipDocumentRecord::freeze_opening(&descriptor(), &opening).unwrap()
    }

    #[test]
    fn standalone_record_is_deterministic_and_metadata_exact() {
        let record = record(7);
        let mut first = RelationshipDocument::new(descriptor()).unwrap();
        let mut second = RelationshipDocument::new(descriptor()).unwrap();
        let first_change = first.apply_record(&record).unwrap();
        let second_change = second.apply_record(&record).unwrap();
        assert_eq!(first_change, second_change);
        assert_eq!(first.save().unwrap(), second.save().unwrap());

        let RelationshipRecordApply::Inserted(change) = first_change else {
            panic!("record should be inserted");
        };
        assert_eq!(
            RecordIdentity::from_record(&record)
                .unwrap()
                .actor()
                .to_bytes(),
            [
                56, 82, 130, 154, 70, 129, 123, 83, 188, 109, 226, 186, 59, 90, 5, 33, 136, 146,
                73, 69, 15, 218, 222, 132, 100, 94, 210, 231, 12, 250, 72, 101
            ]
        );
        assert_eq!(
            change.change_hash,
            [
                137, 75, 103, 202, 155, 206, 120, 148, 179, 24, 218, 46, 5, 20, 43, 0, 213, 137,
                91, 44, 81, 107, 2, 136, 62, 36, 245, 62, 162, 53, 186, 172
            ]
        );
        assert!(change.key.starts_with(EVENT_KEY_PREFIX));
        assert_eq!(change.key.len(), EVENT_KEY_PREFIX.len() + 64);
        assert!(change.key.bytes().all(|byte| !byte.is_ascii_uppercase()));
        let decoded = Change::from_bytes(change.change_bytes).unwrap();
        assert_eq!(decoded.seq(), 1);
        assert_eq!(decoded.start_op().get(), 1);
        assert_eq!(decoded.timestamp(), 0);
        assert!(decoded.message().is_none());
        assert!(decoded.deps().is_empty());
    }

    #[test]
    fn automerge_sync_converges_valid_relationship_records() {
        let mut sender = RelationshipDocument::new(descriptor()).unwrap();
        let mut receiver = RelationshipDocument::new(descriptor()).unwrap();
        sender.apply_record(&record(1)).unwrap();
        let mut sender_state = State::new();
        let mut receiver_state = State::new();
        for _ in 0..8 {
            if let Some(message) = sender.generate_sync_message(&mut sender_state) {
                receiver
                    .receive_sync_message(&mut receiver_state, message)
                    .unwrap();
            }
            if let Some(message) = receiver.generate_sync_message(&mut receiver_state) {
                sender
                    .receive_sync_message(&mut sender_state, message)
                    .unwrap();
            }
        }
        assert_eq!(receiver.records().unwrap(), sender.records().unwrap());
    }

    #[test]
    fn automerge_sync_rejects_malformed_change_without_mutating_document() {
        let mut target = RelationshipDocument::new(descriptor()).unwrap();
        let before = target.save().unwrap();
        let mut malicious = AutoCommit::new();
        malicious.put(ROOT, "not-a-hub-record", 1_u64).unwrap();
        malicious.commit();
        let mut sender_state = State::new();
        let mut receiver_state = State::new();
        let mut rejected = false;
        for _ in 0..4 {
            if let Some(message) = malicious.sync().generate_sync_message(&mut sender_state)
                && target
                    .receive_sync_message(&mut receiver_state, message)
                    .is_err()
            {
                rejected = true;
                break;
            }
            if let Some(message) = target.generate_sync_message(&mut receiver_state) {
                malicious
                    .sync()
                    .receive_sync_message(&mut sender_state, message)
                    .unwrap();
            }
        }
        assert!(rejected);
        assert_eq!(target.save().unwrap(), before);
    }

    #[test]
    fn order_independent_merge_load_and_exact_dedup() {
        let records = [record(9), record(4), record(7)];
        let mut first = RelationshipDocument::new(descriptor()).unwrap();
        let mut second = RelationshipDocument::new(descriptor()).unwrap();
        first.apply_records(&records).unwrap();
        second
            .apply_records(&[records[2].clone(), records[0].clone(), records[1].clone()])
            .unwrap();
        assert_eq!(first.save().unwrap(), second.save().unwrap());
        assert_eq!(
            first.apply_record(&records[0]).unwrap(),
            RelationshipRecordApply::AlreadyPresent
        );

        let saved = first.save().unwrap();
        let mut loaded = RelationshipDocument::load(descriptor(), &saved.bytes).unwrap();
        assert_eq!(loaded.save().unwrap(), saved);
        assert_eq!(loaded.metrics().event_count, 3);
    }

    #[test]
    fn conflicting_visible_bytes_are_rejected_without_mutation() {
        let record = record(3);
        let identity = RecordIdentity::from_record(&record).unwrap();
        let mut document = RelationshipDocument::new(descriptor()).unwrap();
        let mut conflicting = AutoCommit::new();
        conflicting
            .put(ROOT, identity.key(), ScalarValue::Bytes(vec![0xff]))
            .unwrap();
        conflicting.commit();
        Arc::make_mut(&mut document.document)
            .apply_changes(conflicting.get_changes(&[]))
            .unwrap();
        let heads = document.document.get_heads();
        assert!(matches!(
            document.apply_record(&record),
            Err(RelationshipDocumentError::ConflictingRecord { .. })
        ));
        assert_eq!(document.document.get_heads(), heads);
    }

    /// M19 3.2: a revision past a loaded one validates only its own changes, a loaded revision
    /// validates none, and either gives exactly what a load from nothing gives.
    #[test]
    fn a_newer_revision_validates_only_its_own_changes() {
        // The same pair seen from the other account: its own loaded-document entry, which no
        // other test of this module touches.
        let descriptor = RelationshipDocumentIdBody {
            owner_account: descriptor().peer_account,
            peer_account: descriptor().owner_account,
            ..descriptor()
        };
        let mut document = RelationshipDocument::new(descriptor.clone()).unwrap();
        document.apply_record(&record(1)).unwrap();
        let first = document.save().unwrap();
        document.apply_record(&record(2)).unwrap();
        document.apply_record(&record(3)).unwrap();
        let second = document.save().unwrap();

        forget_loaded(&descriptor);
        RelationshipDocument::load(descriptor.clone(), &first.bytes).unwrap();
        let before = relationship_records_validated();
        let mut incremental =
            RelationshipDocument::load(descriptor.clone(), &second.bytes).unwrap();
        assert_eq!(relationship_records_validated() - before, 2);

        let before = relationship_records_validated();
        let mut hit =
            RelationshipDocument::load_at(descriptor.clone(), &second.heads, &second.bytes)
                .unwrap();
        assert_eq!(relationship_records_validated() - before, 0);
        assert_eq!(hit.heads(), second.heads);

        forget_loaded(&descriptor);
        let before = relationship_records_validated();
        let mut full = RelationshipDocument::load(descriptor.clone(), &second.bytes).unwrap();
        assert_eq!(relationship_records_validated() - before, 3);
        assert_eq!(incremental.records().unwrap(), full.records().unwrap());
        assert_eq!(hit.records().unwrap(), full.records().unwrap());
        assert_eq!(incremental.metrics(), full.metrics());
        let mut added = full
            .records_since(&first.heads)
            .into_iter()
            .map(|(_, record)| record)
            .collect::<Vec<_>>();
        added.sort_by_key(|added| added.event_id);
        let mut expected = vec![record(2), record(3)];
        expected.sort_by_key(|expected| expected.event_id);
        assert_eq!(added, expected);
        // A head the document does not hold (pruned away) is only absent: every record of the
        // document is past it.
        assert_eq!(full.records_since(&[[9; 32]]).len(), 3);

        // Saved candidates that are never stored (another history each) leave the revision a
        // reader loaded in place: the next stored revision still validates only its own change.
        for sequence in 20..24 {
            let mut candidate = RelationshipDocument::new(descriptor.clone()).unwrap();
            candidate.apply_record(&record(sequence)).unwrap();
            candidate.save().unwrap();
        }
        full.apply_record(&record(4)).unwrap();
        let third = full.document.save_nocompress();
        let before = relationship_records_validated();
        RelationshipDocument::load(descriptor.clone(), &third).unwrap();
        assert_eq!(relationship_records_validated() - before, 1);
    }

    /// ADR 0065 pruning rebuilds a document without some records: a load of the rebuilt
    /// revision keeps the loaded revision's other records and validates only its new changes,
    /// with the same records and metrics a full load gives.
    #[test]
    fn a_pruned_revision_validates_only_its_new_changes() {
        let descriptor = descriptor();
        let mut stored = RelationshipDocument::new(descriptor.clone()).unwrap();
        stored
            .apply_records(&[record(1), record(2), record(3)])
            .unwrap();
        let stored = stored.save().unwrap();
        let mut rebuilt = RelationshipDocument::new(descriptor.clone()).unwrap();
        rebuilt
            .apply_records(&[record(1), record(3), record(4)])
            .unwrap();
        let rebuilt = rebuilt.document.save_nocompress();

        forget_loaded(&descriptor);
        RelationshipDocument::load(descriptor.clone(), &stored.bytes).unwrap();
        let before = relationship_records_validated();
        let mut incremental = RelationshipDocument::load(descriptor.clone(), &rebuilt).unwrap();
        assert_eq!(relationship_records_validated() - before, 1);
        let added = incremental
            .records_since(&stored.heads)
            .into_iter()
            .map(|(_, record)| record)
            .collect::<Vec<_>>();
        assert_eq!(added, vec![record(4)]);

        forget_loaded(&descriptor);
        let mut full = RelationshipDocument::load(descriptor.clone(), &rebuilt).unwrap();
        assert_eq!(incremental.records().unwrap(), full.records().unwrap());
        assert_eq!(incremental.metrics(), full.metrics());

        // Retaining records validates nothing and gives the heads, records and metrics of the
        // document built from the kept records alone.
        let before = relationship_records_validated();
        let mut retained = full
            .retain_records(|kept| kept.event_id != record(4).event_id)
            .unwrap();
        assert_eq!(relationship_records_validated() - before, 0);
        let mut built = RelationshipDocument::new(descriptor.clone()).unwrap();
        built.apply_records(&[record(1), record(3)]).unwrap();
        assert_eq!(retained.heads(), built.heads());
        assert_eq!(retained.records().unwrap(), built.records().unwrap());
        assert_eq!(retained.metrics(), built.metrics());
    }

    #[test]
    fn event_count_and_byte_bounds_fail_before_commit() {
        let first_record = record(1);
        let record_bytes = first_record.value.as_slice().len();
        let limits = RelationshipDocumentLimits::bounded(
            MAX_RELATIONSHIP_DOCUMENT_BYTES,
            1,
            record_bytes,
            MAX_RELATIONSHIP_FREEZE_BYTES,
        );
        let mut document = RelationshipDocument::new_with_limits(descriptor(), limits).unwrap();
        document.apply_record(&first_record).unwrap();
        let before = document.save().unwrap();
        assert!(matches!(
            document.apply_record(&record(2)),
            Err(RelationshipDocumentError::EventCountLimit {
                actual: 2,
                limit: 1
            }) | Err(RelationshipDocumentError::EventBytesLimit { .. })
        ));
        assert_eq!(document.save().unwrap(), before);

        let small_bytes = RelationshipDocumentLimits::bounded(
            MAX_RELATIONSHIP_DOCUMENT_BYTES,
            MAX_RELATIONSHIP_EVENTS,
            record_bytes - 1,
            MAX_RELATIONSHIP_FREEZE_BYTES,
        );
        let mut document =
            RelationshipDocument::new_with_limits(descriptor(), small_bytes).unwrap();
        assert!(matches!(
            document.apply_record(&first_record),
            Err(RelationshipDocumentError::EventBytesLimit { .. })
        ));
        assert!(document.document.get_heads().is_empty());
    }

    #[test]
    fn freeze_and_document_byte_bounds_fail_before_commit() {
        let freeze = freeze_record(1);
        let freeze_limit = RelationshipDocumentLimits::bounded(
            MAX_RELATIONSHIP_DOCUMENT_BYTES,
            MAX_RELATIONSHIP_EVENTS,
            MAX_RELATIONSHIP_EVENT_BYTES,
            freeze.value.as_slice().len() - 1,
        );
        let mut document =
            RelationshipDocument::new_with_limits(descriptor(), freeze_limit).unwrap();
        assert!(matches!(
            document.apply_record(&freeze),
            Err(RelationshipDocumentError::FreezeBytesLimit { .. })
        ));
        assert!(document.document.get_heads().is_empty());

        let empty_bytes = RelationshipDocument::new(descriptor())
            .unwrap()
            .metrics()
            .document_bytes;
        let document_limit = RelationshipDocumentLimits::bounded(
            empty_bytes,
            MAX_RELATIONSHIP_EVENTS,
            MAX_RELATIONSHIP_EVENT_BYTES,
            MAX_RELATIONSHIP_FREEZE_BYTES,
        );
        let mut document =
            RelationshipDocument::new_with_limits(descriptor(), document_limit).unwrap();
        assert!(matches!(
            document.apply_record(&record(1)),
            Err(RelationshipDocumentError::DocumentBytesLimit { .. })
        ));
        assert!(document.document.get_heads().is_empty());
    }

    #[test]
    fn malformed_or_non_standalone_loaded_history_is_rejected() {
        let record = record(11);
        let identity = RecordIdentity::from_record(&record).unwrap();
        let mut hostile = AutoCommit::new();
        hostile.set_actor(identity.actor());
        hostile
            .put(
                ROOT,
                identity.key(),
                ScalarValue::Bytes(record.value.as_slice().to_vec()),
            )
            .unwrap();
        hostile
            .put(ROOT, "v1/op/not-allowed", ScalarValue::Bytes(vec![1]))
            .unwrap();
        hostile.commit();
        let bytes = hostile.save_nocompress();
        assert!(matches!(
            RelationshipDocument::load(descriptor(), &bytes),
            Err(RelationshipDocumentError::InvalidChange)
        ));
    }

    #[test]
    fn worst_case_union_save_stays_below_document_ceiling() {
        let mut parent_count = 0_usize;
        for candidate in 1..=64 {
            let sample =
                RelationshipDocumentRecord::relationship_event(&event_with_parents(1, candidate))
                    .unwrap();
            if sample.value.as_slice().len() * MAX_RELATIONSHIP_EVENTS
                <= MAX_RELATIONSHIP_EVENT_BYTES * 99 / 100
            {
                parent_count = candidate;
            } else {
                break;
            }
        }

        let mut records = (0..MAX_RELATIONSHIP_EVENTS)
            .map(|sequence| {
                RelationshipDocumentRecord::relationship_event(&event_with_parents(
                    u32::try_from(sequence).unwrap(),
                    parent_count,
                ))
                .unwrap()
            })
            .collect::<Vec<_>>();
        let event_bytes = records
            .iter()
            .map(|record| record.value.as_slice().len())
            .sum::<usize>();
        assert!(event_bytes <= MAX_RELATIONSHIP_EVENT_BYTES);
        assert!(event_bytes >= MAX_RELATIONSHIP_EVENT_BYTES * 9 / 10);

        let mut freeze_bytes = 0_usize;
        for sequence in 0..=u32::MAX {
            let freeze = freeze_record(sequence);
            let next = freeze_bytes + freeze.value.as_slice().len();
            if next > MAX_RELATIONSHIP_FREEZE_BYTES {
                break;
            }
            freeze_bytes = next;
            records.push(freeze);
        }
        assert!(freeze_bytes >= MAX_RELATIONSHIP_FREEZE_BYTES * 9 / 10);

        let changes = records
            .iter()
            .map(|record| {
                let identity = RecordIdentity::from_record(record).unwrap();
                standalone_change(identity, record.value.as_slice())
                    .unwrap()
                    .0
            })
            .collect::<Vec<_>>();
        let mut raw = AutoCommit::new();
        raw.apply_changes(changes).unwrap();
        let bytes = raw.save_nocompress();
        assert!(bytes.len() < MAX_RELATIONSHIP_DOCUMENT_BYTES);

        let loaded = RelationshipDocument::load(descriptor(), &bytes).unwrap();
        assert_eq!(loaded.metrics().event_count, MAX_RELATIONSHIP_EVENTS);
        assert_eq!(loaded.metrics().event_bytes, event_bytes);
        assert_eq!(loaded.metrics().freeze_bytes, freeze_bytes);
    }

    /// Review (relationship caches, MAJOR 2): the loaded documents are bounded by the bytes
    /// they hold, not a count: a revision past the bound evicts the least recently used ones,
    /// and the bytes held never pass it.
    #[test]
    fn loaded_documents_are_bounded_by_bytes() {
        let mut held = LoadedDocuments {
            used: 0,
            bytes: 0,
            entries: BTreeMap::new(),
            order: BTreeMap::new(),
        };
        let half = LOADED_DOCUMENTS_BYTES / 2 / LOADED_MEMORY_PER_SAVED_BYTE;
        for index in 0_u8..5 {
            let used = held.touch();
            held.insert(
                [index; 68],
                LoadedDocument {
                    used,
                    read: true,
                    heads: vec![[index; 32]],
                    document: Arc::new(Automerge::new()),
                    metrics: RelationshipDocumentMetrics::empty(half),
                    records: Arc::default(),
                },
            );
            assert!(held.bytes <= LOADED_DOCUMENTS_BYTES);
        }
        assert_eq!(held.entries.len(), 2);
        assert!(held.entries.contains_key(&[4; 68]) && held.entries.contains_key(&[3; 68]));
        assert_eq!(held.order.len(), 2);
    }
}
