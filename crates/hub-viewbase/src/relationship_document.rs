use std::collections::BTreeMap;

use automerge::{
    ActorId, AutoCommit, Change, ROOT, ReadDoc, ScalarValue,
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

pub const MAX_RELATIONSHIP_DOCUMENT_BYTES: usize = 16 * 1024 * 1024;
pub const MAX_RELATIONSHIP_EVENTS: usize = 4_096;
pub const MAX_RELATIONSHIP_EVENT_BYTES: usize = 4 * 1024 * 1024;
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

static LOADED_DOCUMENTS: std::sync::Mutex<
    std::collections::BTreeMap<[u8; 32], (AutoCommit, RelationshipDocumentMetrics)>,
> = std::sync::Mutex::new(std::collections::BTreeMap::new());
const LOADED_DOCUMENTS_HELD: usize = 64;

pub struct RelationshipDocument {
    descriptor: RelationshipDocumentIdBody,
    limits: RelationshipDocumentLimits,
    document: AutoCommit,
    metrics: RelationshipDocumentMetrics,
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
        let mut document = AutoCommit::new();
        let bytes = document.save_nocompress();
        ensure_document_bytes(bytes.len(), limits)?;
        Ok(Self {
            descriptor,
            limits,
            document,
            metrics: RelationshipDocumentMetrics::empty(bytes.len()),
        })
    }

    pub fn load(
        descriptor: RelationshipDocumentIdBody,
        bytes: &[u8],
    ) -> Result<Self, RelationshipDocumentError> {
        // A document's bytes are immutable and many readers load the same revision; the parse
        // and per-record validation run once per exact bytes in this process.
        let mut hasher = blake3::Hasher::new();
        hasher.update(descriptor.owner_account.as_bytes());
        hasher.update(descriptor.peer_account.as_bytes());
        hasher.update(bytes);
        let digest = *hasher.finalize().as_bytes();
        if let Some((document, metrics)) = LOADED_DOCUMENTS
            .lock()
            .ok()
            .and_then(|held| held.get(&digest).cloned())
        {
            return Ok(Self {
                descriptor,
                limits: RelationshipDocumentLimits::production(),
                document,
                metrics,
            });
        }
        let loaded =
            Self::load_with_limits(descriptor, bytes, RelationshipDocumentLimits::production())?;
        if let Ok(mut held) = LOADED_DOCUMENTS.lock() {
            if held.len() >= LOADED_DOCUMENTS_HELD {
                held.clear();
            }
            held.insert(digest, (loaded.document.clone(), loaded.metrics));
        }
        Ok(loaded)
    }

    fn load_with_limits(
        descriptor: RelationshipDocumentIdBody,
        bytes: &[u8],
        limits: RelationshipDocumentLimits,
    ) -> Result<Self, RelationshipDocumentError> {
        validate_descriptor(&descriptor)?;
        limits.validate()?;
        ensure_document_bytes(bytes.len(), limits)?;
        let mut document = AutoCommit::load(bytes)
            .map_err(Box::new)
            .map_err(RelationshipDocumentError::Automerge)?;
        let metrics = validate_history(&mut document, &descriptor, limits, bytes.len())?;
        Ok(Self {
            descriptor,
            limits,
            document,
            metrics,
        })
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
        let mut candidate = self.document.fork();
        candidate
            .apply_changes([change])
            .map_err(Box::new)
            .map_err(RelationshipDocumentError::Automerge)?;
        let bytes = candidate.save_nocompress();
        ensure_document_bytes(bytes.len(), self.limits)?;
        let metrics = validate_history(&mut candidate, &self.descriptor, self.limits, bytes.len())?;
        self.document = candidate;
        self.metrics = metrics;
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

    /// The document's heads, sorted, without serializing it.
    pub fn heads(&mut self) -> Vec<[u8; 32]> {
        let mut heads = self
            .document
            .get_heads()
            .into_iter()
            .map(|head| head.0)
            .collect::<Vec<_>>();
        heads.sort_unstable();
        heads
    }

    pub fn save(&mut self) -> Result<RelationshipDocumentSnapshot, RelationshipDocumentError> {
        let bytes = self.document.save_nocompress();
        ensure_document_bytes(bytes.len(), self.limits)?;
        let mut heads = self
            .document
            .get_heads()
            .into_iter()
            .map(|head| head.0)
            .collect::<Vec<_>>();
        heads.sort_unstable();
        self.metrics.document_bytes = bytes.len();
        Ok(RelationshipDocumentSnapshot { bytes, heads })
    }

    pub fn records(
        &mut self,
    ) -> Result<Vec<RelationshipDocumentRecord>, RelationshipDocumentError> {
        let (_, records) = validate_records(&mut self.document, &self.descriptor)?;
        Ok(records.into_values().map(|(_, _, record)| record).collect())
    }

    pub fn generate_sync_message(&mut self, state: &mut State) -> Option<Message> {
        self.document.sync().generate_sync_message(state)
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
        let mut candidate = self.document.fork();
        let before = candidate.get_changes_meta(&[]).len();
        let received = candidate.sync().receive_sync_message(state, message);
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
        let metrics = validate_history(&mut candidate, &self.descriptor, self.limits, bytes.len())
            .map_err(|error| RelationshipSyncReceiveError {
                processed_changes,
                error: Box::new(error),
            })?;
        self.document = candidate;
        self.metrics = metrics;
        Ok(RelationshipSyncReceive {
            processed_changes,
            metrics,
        })
    }

    pub fn fork_candidate(&mut self) -> Self {
        Self {
            descriptor: self.descriptor.clone(),
            limits: self.limits,
            document: self.document.fork(),
            metrics: self.metrics,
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
            let mut document = RelationshipDocument::load(descriptor, baseline.bytes)?;
            let validated = document.save()?;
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

fn validate_history(
    document: &mut AutoCommit,
    descriptor: &RelationshipDocumentIdBody,
    limits: RelationshipDocumentLimits,
    document_bytes: usize,
) -> Result<RelationshipDocumentMetrics, RelationshipDocumentError> {
    let (change_count, records) = validate_records(document, descriptor)?;
    let mut metrics = RelationshipDocumentMetrics {
        document_bytes,
        change_count,
        ..RelationshipDocumentMetrics::empty(document_bytes)
    };
    for (identity, bytes, _) in records.values() {
        if identity.namespace == 1 {
            metrics.event_count += 1;
            metrics.event_bytes = checked_add(metrics.event_bytes, bytes.len())?;
        } else {
            metrics.freeze_count += 1;
            metrics.freeze_bytes = checked_add(metrics.freeze_bytes, bytes.len())?;
        }
    }
    validate_metrics(metrics, limits)?;
    Ok(metrics)
}

type ValidatedRecordMap = BTreeMap<String, (RecordIdentity, Vec<u8>, RelationshipDocumentRecord)>;

fn validate_records(
    document: &mut AutoCommit,
    descriptor: &RelationshipDocumentIdBody,
) -> Result<(usize, ValidatedRecordMap), RelationshipDocumentError> {
    let changes = document.get_changes(&[]);
    let mut records = ValidatedRecordMap::new();
    for change in &changes {
        let (key, identity, bytes, record) = incoming_record(change, descriptor)?;
        match records.get(&key) {
            Some((_, existing, _)) if existing.as_slice() != bytes.as_slice() => {
                return Err(RelationshipDocumentError::ConflictingRecord {
                    key: key.to_owned(),
                });
            }
            Some(_) => return Err(RelationshipDocumentError::InvalidChange),
            None => {
                records.insert(key, (identity, bytes, record));
            }
        }
    }
    Ok((changes.len(), records))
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
            ext: Default::default(),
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
                170, 227, 50, 155, 0, 162, 69, 243, 192, 65, 94, 163, 238, 24, 220, 244, 83, 80,
                100, 191, 141, 120, 103, 198, 125, 158, 131, 29, 118, 214, 241, 165
            ]
        );
        assert_eq!(
            change.change_hash,
            [
                209, 239, 246, 4, 120, 135, 153, 254, 174, 77, 196, 116, 78, 173, 57, 121, 83, 16,
                57, 170, 130, 209, 255, 59, 0, 204, 209, 101, 16, 22, 91, 45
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
        document
            .document
            .put(ROOT, identity.key(), ScalarValue::Bytes(vec![0xff]))
            .unwrap();
        document.document.commit();
        let heads = document.document.get_heads();
        assert!(matches!(
            document.apply_record(&record),
            Err(RelationshipDocumentError::ConflictingRecord { .. })
        ));
        assert_eq!(document.document.get_heads(), heads);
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
}
