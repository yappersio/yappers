use std::collections::BTreeMap;

use automerge::{
    ActorId, AutoCommit, ChangeHash, ROOT, ReadDoc, ScalarValue,
    legacy::{Key, ObjectId, OpType},
    sync::{Message, State, SyncDoc},
    transaction::Transactable,
};
use data_encoding::HEXLOWER;
use hub_core::{
    codec::{decode_canonical_body, encode_canonical_body},
    governance::{DocumentIdBody, ScopeIdBody, SignedOp, derive_document_id, derive_scope_id},
    ids::{AccountId, DeviceId, DocumentId, OperationId},
    wire::{DocumentKind, WireVersion},
};

const OPERATION_KEY_PREFIX: &str = "v1/op/";
const OPERATION_KEY_HEX_BYTES: usize = 64;
const MAX_DOCUMENT_BYTES: usize = 16 * 1024 * 1024;
const MAX_CHANGES: usize = 131_072;
const MAX_OPERATIONS: usize = 262_144;
const MAX_CANONICAL_BYTES: usize = MAX_DOCUMENT_BYTES;
const MAX_REJECTED_OPERATIONS: usize = 65_536;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AccountDocumentDescriptor {
    pub account_id: AccountId,
    pub document_id: DocumentId,
    pub body: DocumentIdBody,
}

impl AccountDocumentDescriptor {
    pub fn account_core(account_id: AccountId) -> Result<Self, DocumentError> {
        Self::for_partition(account_id, DocumentKind::ACCOUNT_CORE, 0, 1)
    }

    pub fn note(
        account_id: AccountId,
        partition: u32,
        generation: u32,
    ) -> Result<Self, DocumentError> {
        Self::for_partition(account_id, DocumentKind::NOTE, partition, generation)
    }

    pub fn activity(account_id: AccountId, year: u16, month: u8) -> Result<Self, DocumentError> {
        Self::activity_generation(account_id, year, month, 1)
    }

    pub fn activity_generation(
        account_id: AccountId,
        year: u16,
        month: u8,
        generation: u32,
    ) -> Result<Self, DocumentError> {
        if !(2000..=9999).contains(&year) || !(1..=12).contains(&month) {
            return Err(DocumentError::InvalidActivityPartition);
        }
        Self::for_partition(
            account_id,
            DocumentKind::ACTIVITY,
            u32::from(year) * 100 + u32::from(month),
            generation,
        )
    }

    fn for_partition(
        account_id: AccountId,
        document_kind: DocumentKind,
        partition: u32,
        generation: u32,
    ) -> Result<Self, DocumentError> {
        let scope_id = derive_scope_id(&ScopeIdBody::account(account_id))
            .map_err(|_| DocumentError::InvalidDescriptor)?;
        Self::new(
            account_id,
            DocumentIdBody {
                version: WireVersion::new(),
                scope_id,
                document_kind,
                partition,
                generation,
            },
        )
    }

    pub fn new(account_id: AccountId, body: DocumentIdBody) -> Result<Self, DocumentError> {
        let document_id =
            derive_document_id(&body).map_err(|_| DocumentError::InvalidDescriptor)?;
        let descriptor = Self {
            account_id,
            document_id,
            body,
        };
        descriptor.validate()?;
        Ok(descriptor)
    }

    pub fn validate(&self) -> Result<(), DocumentError> {
        encode_canonical_body(&self.body).map_err(|_| DocumentError::InvalidDescriptor)?;
        if self.body.version != WireVersion::new() || self.body.generation == 0 {
            return Err(DocumentError::InvalidDescriptor);
        }
        if self.body.document_kind == DocumentKind::ACCOUNT_CORE
            && (self.body.partition != 0 || self.body.generation != 1)
        {
            return Err(DocumentError::InvalidDescriptor);
        }
        if self.body.document_kind == DocumentKind::ACTIVITY {
            let year = self.body.partition / 100;
            let month = self.body.partition % 100;
            if !(2000..=9999).contains(&year) || !(1..=12).contains(&month) {
                return Err(DocumentError::InvalidActivityPartition);
            }
        }
        let derived =
            derive_document_id(&self.body).map_err(|_| DocumentError::InvalidDescriptor)?;
        if derived != self.document_id {
            return Err(DocumentError::DocumentIdMismatch);
        }
        let account_scope = derive_scope_id(&ScopeIdBody::account(self.account_id))
            .map_err(|_| DocumentError::InvalidDescriptor)?;
        if self.body.scope_id != account_scope {
            return Err(DocumentError::DescriptorScopeMismatch);
        }
        Ok(())
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DocumentActor {
    device_id: DeviceId,
    device_generation: u32,
}

impl DocumentActor {
    pub fn new(device_id: DeviceId, device_generation: u32) -> Result<Self, DocumentError> {
        if device_generation == 0 {
            return Err(DocumentError::InvalidActorGeneration);
        }
        Ok(Self {
            device_id,
            device_generation,
        })
    }

    fn automerge_id(&self, descriptor: &AccountDocumentDescriptor) -> ActorId {
        const DOMAIN: &[u8] = b"hub.automerge-actor.v1";
        let mut bytes = Vec::with_capacity(
            DOMAIN.len()
                + AccountId::BYTE_LEN
                + DocumentId::BYTE_LEN
                + DeviceId::BYTE_LEN
                + size_of::<u32>(),
        );
        bytes.extend_from_slice(DOMAIN);
        bytes.extend_from_slice(descriptor.account_id.as_bytes());
        bytes.extend_from_slice(descriptor.document_id.as_bytes());
        bytes.extend_from_slice(self.device_id.as_bytes());
        bytes.extend_from_slice(&self.device_generation.to_be_bytes());
        ActorId::from(bytes)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DocumentLimits {
    max_document_bytes: usize,
    max_changes: usize,
    max_operations: usize,
    max_canonical_bytes: usize,
    max_rejected_operations: usize,
}

impl DocumentLimits {
    #[must_use]
    pub const fn production() -> Self {
        Self {
            max_document_bytes: MAX_DOCUMENT_BYTES,
            max_changes: MAX_CHANGES,
            max_operations: MAX_OPERATIONS,
            max_canonical_bytes: MAX_CANONICAL_BYTES,
            max_rejected_operations: MAX_REJECTED_OPERATIONS,
        }
    }

    pub fn bounded(
        max_document_bytes: usize,
        max_changes: usize,
        max_operations: usize,
        max_canonical_bytes: usize,
        max_rejected_operations: usize,
    ) -> Result<Self, DocumentError> {
        let limits = Self {
            max_document_bytes,
            max_changes,
            max_operations,
            max_canonical_bytes,
            max_rejected_operations,
        };
        limits.validate_hard_caps()?;
        Ok(limits)
    }

    fn validate_hard_caps(self) -> Result<(), DocumentError> {
        for (name, actual, maximum) in [
            (
                "document bytes",
                self.max_document_bytes,
                MAX_DOCUMENT_BYTES,
            ),
            ("changes", self.max_changes, MAX_CHANGES),
            ("operations", self.max_operations, MAX_OPERATIONS),
            (
                "canonical bytes",
                self.max_canonical_bytes,
                MAX_CANONICAL_BYTES,
            ),
            (
                "rejected operations",
                self.max_rejected_operations,
                MAX_REJECTED_OPERATIONS,
            ),
        ] {
            if actual > maximum {
                return Err(DocumentError::LimitExceedsHardCap {
                    name,
                    actual,
                    maximum,
                });
            }
        }
        Ok(())
    }
}

impl Default for DocumentLimits {
    fn default() -> Self {
        Self::production()
    }
}

pub struct SignedOpDocument {
    descriptor: AccountDocumentDescriptor,
    actor: DocumentActor,
    limits: DocumentLimits,
    document: AutoCommit,
    metrics: DocumentMetrics,
}

impl SignedOpDocument {
    pub fn extract_saved(
        descriptor: AccountDocumentDescriptor,
        bytes: &[u8],
        limits: DocumentLimits,
    ) -> Result<(ExtractedDocument, Vec<[u8; 32]>), DocumentError> {
        descriptor.validate()?;
        limits.validate_hard_caps()?;
        if bytes.len() > limits.max_document_bytes {
            return Err(DocumentError::DocumentBytesLimit {
                actual: bytes.len(),
                limit: limits.max_document_bytes,
            });
        }
        let mut document = AutoCommit::load(bytes).map_err(DocumentError::Automerge)?;
        let extracted = extract_history(&mut document, &descriptor, limits)?;
        ensure_no_schema_rejections(&extracted)?;
        let mut heads = document
            .get_heads()
            .into_iter()
            .map(|head| head.0)
            .collect::<Vec<_>>();
        heads.sort_unstable();
        Ok((extracted, heads))
    }

    pub fn create(
        descriptor: AccountDocumentDescriptor,
        actor: DocumentActor,
        limits: DocumentLimits,
    ) -> Result<Self, DocumentError> {
        descriptor.validate()?;
        limits.validate_hard_caps()?;
        let mut document = AutoCommit::new();
        document.set_actor(actor.automerge_id(&descriptor));
        let document_bytes = document.save_nocompress().len();
        Ok(Self {
            descriptor,
            actor,
            limits,
            document,
            metrics: DocumentMetrics::empty(document_bytes),
        })
    }

    pub fn load(
        descriptor: AccountDocumentDescriptor,
        actor: DocumentActor,
        bytes: &[u8],
        limits: DocumentLimits,
    ) -> Result<Self, DocumentError> {
        descriptor.validate()?;
        limits.validate_hard_caps()?;
        if bytes.len() > limits.max_document_bytes {
            return Err(DocumentError::DocumentBytesLimit {
                actual: bytes.len(),
                limit: limits.max_document_bytes,
            });
        }
        let mut document = AutoCommit::load(bytes).map_err(DocumentError::Automerge)?;
        document.set_actor(actor.automerge_id(&descriptor));
        let mut loaded = Self {
            descriptor,
            actor,
            limits,
            document,
            metrics: DocumentMetrics::empty(bytes.len()),
        };
        let extracted = loaded.extract()?;
        ensure_no_schema_rejections(&extracted)?;
        loaded.metrics = DocumentMetrics::from_extracted(bytes.len(), &extracted);
        Ok(loaded)
    }

    #[must_use]
    pub fn descriptor(&self) -> &AccountDocumentDescriptor {
        &self.descriptor
    }

    #[must_use]
    pub fn actor(&self) -> &DocumentActor {
        &self.actor
    }

    pub fn heads(&mut self) -> Vec<ChangeHash> {
        self.document.get_heads()
    }

    pub fn save(&mut self) -> Result<Vec<u8>, DocumentError> {
        let bytes = self.document.save_nocompress();
        if bytes.len() > self.limits.max_document_bytes {
            return Err(DocumentError::DocumentBytesLimit {
                actual: bytes.len(),
                limit: self.limits.max_document_bytes,
            });
        }
        self.metrics.document_bytes = bytes.len();
        Ok(bytes)
    }

    pub fn validate_operation(&self, operation: &SignedOp) -> Result<(), DocumentError> {
        encode_canonical_body(operation).map_err(|_| DocumentError::InvalidOperation)?;
        self.validate_operation_descriptor(operation)
    }

    pub fn append(&mut self, operation: &SignedOp) -> Result<AppendOutcome, DocumentError> {
        let bytes =
            encode_canonical_body(operation).map_err(|_| DocumentError::InvalidOperation)?;
        self.validate_operation(operation)?;
        let key = operation_key(operation.unsigned.operation_id);

        let (visible_is_empty, exact_present) = {
            let visible = self
                .document
                .get_all(ROOT, key.as_str())
                .map_err(DocumentError::Automerge)?;
            (
                visible.is_empty(),
                visible
                    .iter()
                    .any(|(value, _)| value.to_bytes() == Some(bytes.as_slice())),
            )
        };
        if exact_present {
            return Ok(AppendOutcome::AlreadyPresent);
        }

        let mut candidate = self.fork_document();
        if visible_is_empty {
            candidate
                .put(ROOT, key, ScalarValue::Bytes(bytes))
                .map_err(DocumentError::Automerge)?;
            candidate.commit();
        } else {
            let dependencies = initial_key_dependencies(&mut self.document, key.as_str())?
                .ok_or_else(|| DocumentError::MissingInitialKeyEvidence { key: key.clone() })?;
            let mut branch = self
                .document
                .fork_at(&dependencies)
                .map_err(DocumentError::Automerge)?;
            branch.set_actor(self.actor.automerge_id(&self.descriptor));
            branch
                .put(ROOT, key, ScalarValue::Bytes(bytes))
                .map_err(DocumentError::Automerge)?;
            branch.commit();
            candidate
                .merge(&mut branch)
                .map_err(DocumentError::Automerge)?;
        }
        self.validate_candidate(candidate)?;
        Ok(AppendOutcome::Inserted)
    }

    pub fn merge(&mut self, other: &mut Self) -> Result<(), DocumentError> {
        if self.descriptor != other.descriptor {
            return Err(DocumentError::DescriptorMismatch);
        }
        let mut candidate = self.fork_document();
        let mut incoming = other.fork_document();
        candidate
            .merge(&mut incoming)
            .map_err(DocumentError::Automerge)?;
        self.validate_candidate(candidate).map(drop)
    }

    pub fn extract(&mut self) -> Result<ExtractedDocument, DocumentError> {
        extract_history(&mut self.document, &self.descriptor, self.limits)
    }

    #[must_use]
    pub const fn metrics(&self) -> DocumentMetrics {
        self.metrics
    }

    pub(super) fn fork_candidate(&mut self) -> Self {
        Self {
            descriptor: self.descriptor.clone(),
            actor: self.actor.clone(),
            limits: self.limits,
            document: self.fork_document(),
            metrics: self.metrics,
        }
    }

    pub(super) fn generate_sync_message(&mut self, state: &mut State) -> Option<Message> {
        self.document.sync().generate_sync_message(state)
    }

    pub(super) fn receive_sync_message(
        &mut self,
        state: &mut State,
        message: Message,
    ) -> Result<CandidateReceive, CandidateReceiveError> {
        let before_bytes = self.document.save_nocompress();
        let mut candidate = self.fork_document();
        let before_changes = candidate.get_changes_meta(&[]).len();
        let received = candidate.sync().receive_sync_message(state, message);
        let after = candidate.get_changes_meta(&[]).len();
        let processed_changes = after.saturating_sub(before_changes);
        if let Err(error) = received {
            return Err(CandidateReceiveError {
                processed_changes,
                error: Box::new(DocumentError::Automerge(error)),
            });
        }
        let validated =
            self.validate_candidate(candidate)
                .map_err(|error| CandidateReceiveError {
                    processed_changes,
                    error: Box::new(error),
                })?;
        Ok(CandidateReceive {
            processed_changes,
            document_changed: before_bytes != validated.bytes,
            metrics: validated.metrics,
            bytes: validated.bytes,
        })
    }

    fn fork_document(&mut self) -> AutoCommit {
        let mut document = self.document.fork();
        document.set_actor(self.actor.automerge_id(&self.descriptor));
        document
    }

    fn validate_candidate(
        &mut self,
        mut candidate: AutoCommit,
    ) -> Result<ValidatedCandidate, DocumentError> {
        let extracted = extract_history(&mut candidate, &self.descriptor, self.limits)?;
        ensure_no_schema_rejections(&extracted)?;
        let bytes = candidate.save_nocompress();
        if bytes.len() > self.limits.max_document_bytes {
            return Err(DocumentError::DocumentBytesLimit {
                actual: bytes.len(),
                limit: self.limits.max_document_bytes,
            });
        }
        let metrics = DocumentMetrics::from_extracted(bytes.len(), &extracted);
        self.document = candidate;
        self.metrics = metrics;
        Ok(ValidatedCandidate { metrics, bytes })
    }

    fn validate_operation_descriptor(&self, operation: &SignedOp) -> Result<(), DocumentError> {
        let body = &operation.unsigned.id_body;
        if body.account_id != self.descriptor.account_id
            || body.document_id != self.descriptor.document_id
            || body.scope_id != self.descriptor.body.scope_id
        {
            return Err(DocumentError::OperationDescriptorMismatch);
        }
        Ok(())
    }
}

pub(super) struct CandidateReceiveError {
    pub(super) processed_changes: usize,
    pub(super) error: Box<DocumentError>,
}

pub(super) struct CandidateReceive {
    pub(super) processed_changes: usize,
    pub(super) document_changed: bool,
    pub(super) metrics: DocumentMetrics,
    pub(super) bytes: Vec<u8>,
}

struct ValidatedCandidate {
    metrics: DocumentMetrics,
    bytes: Vec<u8>,
}

fn initial_key_dependencies(
    document: &mut AutoCommit,
    expected_key: &str,
) -> Result<Option<Vec<ChangeHash>>, DocumentError> {
    for change in document.get_changes(&[]) {
        let expanded = change.decode();
        if expanded.operations.iter().any(|operation| {
            operation.obj == ObjectId::Root
                && !operation.insert
                && operation.pred.is_empty()
                && matches!(&operation.key, Key::Map(key) if key.as_str() == expected_key)
                && matches!(operation.action, OpType::Put(_))
        }) {
            return Ok(Some(change.deps().to_vec()));
        }
    }
    Ok(None)
}

fn extract_history(
    document: &mut AutoCommit,
    descriptor: &AccountDocumentDescriptor,
    limits: DocumentLimits,
) -> Result<ExtractedDocument, DocumentError> {
    let change_count = document.get_changes_meta(&[]).len();
    if change_count > limits.max_changes {
        return Err(DocumentError::ChangesLimit {
            actual: change_count,
            limit: limits.max_changes,
        });
    }
    let changes = document.get_changes(&[]);

    let operation_count = changes.iter().try_fold(0_usize, |total, change| {
        total
            .checked_add(change.len())
            .ok_or(DocumentError::OperationsLimit {
                actual: usize::MAX,
                limit: limits.max_operations,
            })
    })?;
    if operation_count > limits.max_operations {
        return Err(DocumentError::OperationsLimit {
            actual: operation_count,
            limit: limits.max_operations,
        });
    }

    let mut canonical_bytes = 0_usize;
    let mut candidates: BTreeMap<String, Vec<Candidate>> = BTreeMap::new();
    let mut rejected = Vec::new();

    for (change_index, change) in changes.iter().enumerate() {
        let expanded = change.decode();
        for (operation_index, operation) in expanded.operations.into_iter().enumerate() {
            if let OpType::Put(ScalarValue::Bytes(bytes)) = &operation.action {
                canonical_bytes = canonical_bytes.checked_add(bytes.len()).ok_or(
                    DocumentError::CanonicalBytesLimit {
                        actual: usize::MAX,
                        limit: limits.max_canonical_bytes,
                    },
                )?;
                if canonical_bytes > limits.max_canonical_bytes {
                    return Err(DocumentError::CanonicalBytesLimit {
                        actual: canonical_bytes,
                        limit: limits.max_canonical_bytes,
                    });
                }
            }

            let location = OperationLocation {
                change_index,
                operation_index,
            };
            match classify_operation(operation, descriptor, location) {
                ClassifiedOperation::Candidate(candidate) => {
                    candidates
                        .entry(candidate.key.clone())
                        .or_default()
                        .push(*candidate);
                }
                ClassifiedOperation::Rejected(record) => {
                    push_rejected(&mut rejected, record, limits.max_rejected_operations)?
                }
            }
        }
    }

    let mut operations = Vec::new();
    for (_key, mut grouped) in candidates {
        grouped.sort_by(|left, right| left.canonical_bytes.cmp(&right.canonical_bytes));
        grouped.dedup_by(|left, right| left.canonical_bytes == right.canonical_bytes);
        for candidate in grouped {
            operations.push(candidate.operation);
        }
    }
    operations.sort_by(|left, right| {
        left.unsigned
            .operation_id
            .cmp(&right.unsigned.operation_id)
            .then_with(|| {
                encode_canonical_body(left)
                    .expect("extracted operation is canonical")
                    .cmp(&encode_canonical_body(right).expect("extracted operation is canonical"))
            })
    });
    rejected.sort_by_key(|record| (record.change_index, record.operation_index));

    Ok(ExtractedDocument {
        operations,
        rejected,
        change_count,
        operation_count,
        canonical_bytes,
    })
}

fn classify_operation(
    operation: automerge::legacy::Op,
    descriptor: &AccountDocumentDescriptor,
    location: OperationLocation,
) -> ClassifiedOperation {
    let key = match &operation.key {
        Key::Map(key) => Some(key.to_string()),
        Key::Seq(_) => None,
    };
    let reject = |reason| {
        ClassifiedOperation::Rejected(RejectedDocumentOperation {
            change_index: location.change_index,
            operation_index: location.operation_index,
            key: key.clone(),
            reason,
        })
    };

    if operation.obj != ObjectId::Root {
        return reject(RejectedDocumentOperationReason::NonRootObject);
    }
    let Some(map_key) = key.as_deref() else {
        return reject(RejectedDocumentOperationReason::NonMapKey);
    };
    let expected_id = match parse_operation_key(map_key) {
        Ok(id) => id,
        Err(reason) => return reject(reason),
    };
    if operation.insert {
        return reject(RejectedDocumentOperationReason::InsertOperation);
    }

    let bytes = match operation.action {
        OpType::Delete => return reject(RejectedDocumentOperationReason::Delete),
        OpType::Put(ScalarValue::Bytes(bytes)) => bytes,
        OpType::Put(_) => return reject(RejectedDocumentOperationReason::NonBytesValue),
        _ => return reject(RejectedDocumentOperationReason::UnsupportedAction),
    };
    if !operation.pred.is_empty() {
        return reject(RejectedDocumentOperationReason::CausalOverwrite);
    }

    let signed = match decode_canonical_body::<SignedOp>(&bytes) {
        Ok(signed) => signed,
        Err(_) => return reject(RejectedDocumentOperationReason::InvalidCanonicalSignedOp),
    };
    if signed.unsigned.operation_id != expected_id {
        return reject(RejectedDocumentOperationReason::KeyOperationIdMismatch);
    }
    let id_body = &signed.unsigned.id_body;
    if id_body.account_id != descriptor.account_id
        || id_body.document_id != descriptor.document_id
        || id_body.scope_id != descriptor.body.scope_id
    {
        return reject(RejectedDocumentOperationReason::OperationDescriptorMismatch);
    }

    ClassifiedOperation::Candidate(Box::new(Candidate {
        key: map_key.to_owned(),
        operation: signed,
        canonical_bytes: bytes,
    }))
}

fn push_rejected(
    rejected: &mut Vec<RejectedDocumentOperation>,
    record: RejectedDocumentOperation,
    limit: usize,
) -> Result<(), DocumentError> {
    if rejected.len() >= limit {
        return Err(DocumentError::RejectedOperationsLimit {
            actual: rejected.len().saturating_add(1),
            limit,
        });
    }
    rejected.push(record);
    Ok(())
}

fn ensure_no_schema_rejections(extracted: &ExtractedDocument) -> Result<(), DocumentError> {
    if extracted.rejected.is_empty() {
        Ok(())
    } else {
        Err(DocumentError::SchemaViolations {
            count: extracted.rejected.len(),
        })
    }
}

fn operation_key(operation_id: OperationId) -> String {
    let mut key = String::with_capacity(OPERATION_KEY_PREFIX.len() + OPERATION_KEY_HEX_BYTES);
    key.push_str(OPERATION_KEY_PREFIX);
    key.push_str(&HEXLOWER.encode(operation_id.as_bytes()));
    key
}

fn parse_operation_key(key: &str) -> Result<OperationId, RejectedDocumentOperationReason> {
    let Some(hex) = key.strip_prefix(OPERATION_KEY_PREFIX) else {
        return Err(RejectedDocumentOperationReason::UnknownRootKey);
    };
    if hex.len() != OPERATION_KEY_HEX_BYTES {
        return Err(RejectedDocumentOperationReason::MalformedOperationKey);
    }
    let bytes = HEXLOWER
        .decode(hex.as_bytes())
        .map_err(|_| RejectedDocumentOperationReason::MalformedOperationKey)?
        .try_into()
        .map_err(|_| RejectedDocumentOperationReason::MalformedOperationKey)?;
    Ok(OperationId::from_bytes(bytes))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AppendOutcome {
    Inserted,
    AlreadyPresent,
}

#[derive(Debug, PartialEq, Eq)]
pub struct ExtractedDocument {
    pub operations: Vec<SignedOp>,
    pub rejected: Vec<RejectedDocumentOperation>,
    pub change_count: usize,
    pub operation_count: usize,
    pub canonical_bytes: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DocumentMetrics {
    pub document_bytes: usize,
    pub change_count: usize,
    pub automerge_operation_count: usize,
    pub signed_operation_count: usize,
    pub canonical_bytes: usize,
}

impl DocumentMetrics {
    const fn empty(document_bytes: usize) -> Self {
        Self {
            document_bytes,
            change_count: 0,
            automerge_operation_count: 0,
            signed_operation_count: 0,
            canonical_bytes: 0,
        }
    }

    fn from_extracted(document_bytes: usize, extracted: &ExtractedDocument) -> Self {
        Self {
            document_bytes,
            change_count: extracted.change_count,
            automerge_operation_count: extracted.operation_count,
            signed_operation_count: extracted.operations.len(),
            canonical_bytes: extracted.canonical_bytes,
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
pub struct RejectedDocumentOperation {
    pub change_index: usize,
    pub operation_index: usize,
    pub key: Option<String>,
    pub reason: RejectedDocumentOperationReason,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RejectedDocumentOperationReason {
    NonRootObject,
    NonMapKey,
    UnknownRootKey,
    MalformedOperationKey,
    InsertOperation,
    Delete,
    NonBytesValue,
    UnsupportedAction,
    CausalOverwrite,
    InvalidCanonicalSignedOp,
    KeyOperationIdMismatch,
    OperationDescriptorMismatch,
}

#[derive(Debug, thiserror::Error)]
pub enum DocumentError {
    #[error("document descriptor cannot be canonically derived")]
    InvalidDescriptor,
    #[error("activity document partition must be YYYYMM with year 2000..9999 and month 01..12")]
    InvalidActivityPartition,
    #[error("document id does not match descriptor")]
    DocumentIdMismatch,
    #[error("document descriptor scope does not match account")]
    DescriptorScopeMismatch,
    #[error("document descriptors do not match")]
    DescriptorMismatch,
    #[error("document actor generation must be at least one")]
    InvalidActorGeneration,
    #[error("signed operation is not canonical or structurally valid")]
    InvalidOperation,
    #[error("signed operation scope/document does not match document descriptor")]
    OperationDescriptorMismatch,
    #[error("operation key has no initial append evidence: {key}")]
    MissingInitialKeyEvidence { key: String },
    #[error("saved document exceeds byte limit: {actual} > {limit}")]
    DocumentBytesLimit { actual: usize, limit: usize },
    #[error("document exceeds change limit: {actual} > {limit}")]
    ChangesLimit { actual: usize, limit: usize },
    #[error("document exceeds operation limit: {actual} > {limit}")]
    OperationsLimit { actual: usize, limit: usize },
    #[error("document exceeds canonical byte limit: {actual} > {limit}")]
    CanonicalBytesLimit { actual: usize, limit: usize },
    #[error("document exceeds rejected-operation limit: {actual} > {limit}")]
    RejectedOperationsLimit { actual: usize, limit: usize },
    #[error("document limit {name} exceeds hard cap: {actual} > {maximum}")]
    LimitExceedsHardCap {
        name: &'static str,
        actual: usize,
        maximum: usize,
    },
    #[error("document contains {count} schema violations")]
    SchemaViolations { count: usize },
    #[error("Automerge document error: {0}")]
    Automerge(automerge::AutomergeError),
}

#[derive(Clone, Copy)]
struct OperationLocation {
    change_index: usize,
    operation_index: usize,
}

struct Candidate {
    key: String,
    operation: SignedOp,
    canonical_bytes: Vec<u8>,
}

enum ClassifiedOperation {
    Candidate(Box<Candidate>),
    Rejected(RejectedDocumentOperation),
}

#[cfg(test)]
mod tests {
    use super::*;
    use hub_core::{
        bounded::BoundedBytes,
        governance::{
            OperationIdBody, ScopeIdBody, SignedOpUnsigned, derive_operation_id, derive_scope_id,
        },
        ids::{AccountId, ManifestId},
        wire::{DeviceOperationKind, DocumentKind, Ed25519Signature, WireVersion},
    };

    fn descriptor() -> AccountDocumentDescriptor {
        let account_id = AccountId::from_bytes([1; 32]);
        AccountDocumentDescriptor::new(
            account_id,
            DocumentIdBody {
                version: WireVersion::new(),
                scope_id: derive_scope_id(&ScopeIdBody::account(account_id)).unwrap(),
                document_kind: DocumentKind::ACCOUNT_CORE,
                partition: 0,
                generation: 1,
            },
        )
        .unwrap()
    }

    fn actor(byte: u8) -> DocumentActor {
        DocumentActor::new(DeviceId::from_bytes([byte; 32]), 1).unwrap()
    }

    fn operation(descriptor: &AccountDocumentDescriptor, byte: u8) -> SignedOp {
        let id_body = OperationIdBody {
            version: WireVersion::new(),
            account_id: AccountId::from_bytes([1; 32]),
            scope_id: descriptor.body.scope_id,
            document_id: descriptor.document_id,
            author_device_id: DeviceId::from_bytes([byte; 32]),
            author_device_generation: 1,
            author_manifest_id: ManifestId::from_bytes([2; 32]),
            source_seq: 1,
            previous_operation_id: None,
            created_at_ms: u64::from(byte),
            carrier_kind: DeviceOperationKind::DOMAIN_OPERATION,
            schema_version: 1,
            payload: BoundedBytes::new(vec![byte]).unwrap(),
        };
        let operation_id = derive_operation_id(&id_body).unwrap();
        SignedOp {
            version: WireVersion::new(),
            unsigned: SignedOpUnsigned {
                version: WireVersion::new(),
                operation_id,
                id_body,
            },
            device_signature: Ed25519Signature::from_bytes([byte; 64]),
        }
    }

    fn document(actor_byte: u8) -> SignedOpDocument {
        SignedOpDocument::create(
            descriptor(),
            actor(actor_byte),
            DocumentLimits::production(),
        )
        .unwrap()
    }

    #[test]
    fn operation_keys_are_canonical_lowercase_and_strictly_parsed() {
        let operation_id = OperationId::from_bytes([0xab; OperationId::BYTE_LEN]);
        let key = operation_key(operation_id);
        assert_eq!(key, format!("{OPERATION_KEY_PREFIX}{}", "ab".repeat(32)));
        assert_eq!(parse_operation_key(&key), Ok(operation_id));

        for malformed in [
            format!("{OPERATION_KEY_PREFIX}{}", "AB".repeat(32)),
            format!("{OPERATION_KEY_PREFIX}{}", "gg".repeat(32)),
            format!("{OPERATION_KEY_PREFIX}{}", "a".repeat(63)),
            format!("{OPERATION_KEY_PREFIX}{}", "aa".repeat(33)),
        ] {
            assert_eq!(
                parse_operation_key(&malformed),
                Err(RejectedDocumentOperationReason::MalformedOperationKey)
            );
        }
    }

    #[test]
    fn save_load_preserves_heads_and_operations() {
        let mut original = document(3);
        let operation = operation(original.descriptor(), 3);
        original.append(&operation).unwrap();
        let heads = original.heads();
        let bytes = original.save().unwrap();

        let mut loaded =
            SignedOpDocument::load(descriptor(), actor(3), &bytes, Default::default()).unwrap();
        assert_eq!(loaded.heads(), heads);
        assert_eq!(loaded.extract().unwrap().operations, vec![operation]);
    }

    #[test]
    fn concurrent_merge_converges() {
        let mut left = document(4);
        let mut right = document(5);
        left.append(&operation(left.descriptor(), 4)).unwrap();
        right.append(&operation(right.descriptor(), 5)).unwrap();

        let left_before = left.save().unwrap();
        let right_before = right.save().unwrap();
        let mut left_peer =
            SignedOpDocument::load(descriptor(), actor(4), &left_before, Default::default())
                .unwrap();
        let mut right_peer =
            SignedOpDocument::load(descriptor(), actor(5), &right_before, Default::default())
                .unwrap();
        left.merge(&mut right_peer).unwrap();
        right.merge(&mut left_peer).unwrap();

        assert_eq!(left.heads(), right.heads());
        assert_eq!(left.extract().unwrap(), right.extract().unwrap());
    }

    #[test]
    fn duplicate_append_is_idempotent() {
        let mut document = document(6);
        let operation = operation(document.descriptor(), 6);
        assert_eq!(
            document.append(&operation).unwrap(),
            AppendOutcome::Inserted
        );
        let heads = document.heads();
        assert_eq!(
            document.append(&operation).unwrap(),
            AppendOutcome::AlreadyPresent
        );
        assert_eq!(document.heads(), heads);
    }

    #[test]
    fn malformed_unknown_and_non_bytes_changes_do_not_hide_valid_put() {
        let mut valid = document(7);
        let signed = operation(valid.descriptor(), 7);
        valid.append(&signed).unwrap();

        let mut hostile = document(8);
        hostile
            .document
            .put(ROOT, "future/key", ScalarValue::Bytes(vec![1]))
            .unwrap();
        hostile
            .document
            .put(ROOT, "v1/op/not-hex", ScalarValue::Bytes(vec![2]))
            .unwrap();
        hostile
            .document
            .put(ROOT, operation_key(signed.unsigned.operation_id), "text")
            .unwrap();
        hostile.document.commit();
        let hostile_evidence = hostile.extract().unwrap();
        assert!(
            hostile_evidence
                .rejected
                .iter()
                .any(|record| record.reason == RejectedDocumentOperationReason::UnknownRootKey)
        );
        assert!(
            hostile_evidence
                .rejected
                .iter()
                .any(|record| record.reason
                    == RejectedDocumentOperationReason::MalformedOperationKey)
        );
        assert!(
            hostile_evidence
                .rejected
                .iter()
                .any(|record| record.reason == RejectedDocumentOperationReason::NonBytesValue)
        );

        let heads = valid.heads();
        assert!(matches!(
            valid.merge(&mut hostile),
            Err(DocumentError::SchemaViolations { count: 3 })
        ));
        assert_eq!(valid.heads(), heads);
        let extracted = valid.extract().unwrap();
        assert_eq!(extracted.operations, vec![signed]);
        assert!(extracted.rejected.is_empty());
    }

    #[test]
    fn concurrent_identical_puts_deduplicate_to_one_operation() {
        let mut left = document(13);
        let mut right = document(14);
        let signed = operation(left.descriptor(), 13);
        left.append(&signed).unwrap();
        right.append(&signed).unwrap();

        left.merge(&mut right).unwrap();

        let extracted = left.extract().unwrap();
        assert_eq!(extracted.operations, vec![signed]);
        assert!(extracted.rejected.is_empty());
    }

    #[test]
    fn signature_variant_does_not_suppress_original_evidence() {
        let mut left = document(16);
        let mut right = document(17);
        let signed = operation(left.descriptor(), 16);
        let mut signature_variant = signed.clone();
        signature_variant.device_signature = Ed25519Signature::from_bytes([0xff; 64]);
        left.append(&signed).unwrap();
        right.append(&signature_variant).unwrap();

        left.merge(&mut right).unwrap();

        let extracted = left.extract().unwrap();
        assert_eq!(extracted.operations.len(), 2);
        assert!(extracted.operations.contains(&signed));
        assert!(extracted.operations.contains(&signature_variant));
        assert!(extracted.rejected.is_empty());
    }

    #[test]
    fn earlier_signature_variant_cannot_block_journal_republication() {
        let mut document = document(19);
        let signed = operation(document.descriptor(), 19);
        let mut signature_variant = signed.clone();
        signature_variant.device_signature = Ed25519Signature::from_bytes([0xee; 64]);
        document.append(&signature_variant).unwrap();

        assert_eq!(document.append(&signed).unwrap(), AppendOutcome::Inserted);

        let extracted = document.extract().unwrap();
        assert_eq!(extracted.operations.len(), 2);
        assert!(extracted.operations.contains(&signed));
        assert!(extracted.operations.contains(&signature_variant));
        assert!(extracted.rejected.is_empty());
    }

    #[test]
    fn actor_is_independent_from_persisted_evidence() {
        let mut first = document(9);
        let operation = operation(first.descriptor(), 9);
        first.append(&operation).unwrap();
        let bytes = first.save().unwrap();

        let mut second =
            SignedOpDocument::load(descriptor(), actor(10), &bytes, Default::default()).unwrap();
        assert_ne!(first.actor(), second.actor());
        assert_eq!(first.heads(), second.heads());
        assert_eq!(first.extract().unwrap(), second.extract().unwrap());
    }

    #[test]
    fn actor_id_binds_account_document_device_and_generation() {
        let document = document(15);
        let expected = document.actor.automerge_id(document.descriptor());
        assert_eq!(document.document.get_actor(), &expected);

        let other_descriptor = AccountDocumentDescriptor::new(
            AccountId::from_bytes([2; 32]),
            DocumentIdBody {
                version: WireVersion::new(),
                scope_id: derive_scope_id(&ScopeIdBody::account(AccountId::from_bytes([2; 32])))
                    .unwrap(),
                document_kind: DocumentKind::ACCOUNT_CORE,
                partition: 0,
                generation: 1,
            },
        )
        .unwrap();
        assert_ne!(expected, document.actor.automerge_id(&other_descriptor));
    }

    #[test]
    fn typed_account_partitions_are_canonical_and_bounded() {
        let account_id = AccountId::from_bytes([1; 32]);
        let core = AccountDocumentDescriptor::account_core(account_id).unwrap();
        assert_eq!(core.body.document_kind, DocumentKind::ACCOUNT_CORE);
        assert_eq!((core.body.partition, core.body.generation), (0, 1));

        let note = AccountDocumentDescriptor::note(account_id, u32::MAX, 7).unwrap();
        assert_eq!(note.body.document_kind, DocumentKind::NOTE);
        assert_eq!((note.body.partition, note.body.generation), (u32::MAX, 7));

        let activity = AccountDocumentDescriptor::activity(account_id, 2026, 7).unwrap();
        assert_eq!(activity.body.document_kind, DocumentKind::ACTIVITY);
        assert_eq!(
            (activity.body.partition, activity.body.generation),
            (202607, 1)
        );
        let rotated =
            AccountDocumentDescriptor::activity_generation(account_id, 2026, 7, 2).unwrap();
        assert_eq!(
            (rotated.body.partition, rotated.body.generation),
            (202607, 2)
        );
        for (year, month) in [(1999, 12), (2026, 0), (2026, 13), (10000, 1)] {
            assert!(matches!(
                AccountDocumentDescriptor::activity(account_id, year, month),
                Err(DocumentError::InvalidActivityPartition)
            ));
        }
        assert!(matches!(
            AccountDocumentDescriptor::note(account_id, 1, 0),
            Err(DocumentError::InvalidDescriptor)
        ));
        assert!(matches!(
            AccountDocumentDescriptor::activity_generation(account_id, 2026, 7, 0),
            Err(DocumentError::InvalidDescriptor)
        ));

        let mut invalid_core = core.body;
        invalid_core.partition = 1;
        assert!(matches!(
            AccountDocumentDescriptor::new(account_id, invalid_core),
            Err(DocumentError::InvalidDescriptor)
        ));
    }

    #[test]
    fn causal_overwrite_and_delete_keep_original_put_trusted() {
        let mut owner = document(11);
        let signed = operation(owner.descriptor(), 11);
        let key = operation_key(signed.unsigned.operation_id);
        owner.append(&signed).unwrap();
        let bytes = owner.save().unwrap();
        let owner_heads = owner.heads();
        let mut hostile =
            SignedOpDocument::load(descriptor(), actor(18), &bytes, Default::default()).unwrap();
        hostile
            .document
            .put(ROOT, key.as_str(), ScalarValue::Bytes(vec![0xff]))
            .unwrap();
        hostile.document.commit();
        hostile.document.delete(ROOT, key.as_str()).unwrap();
        hostile.document.commit();

        let extracted = hostile.extract().unwrap();
        assert_eq!(extracted.operations, vec![signed]);
        assert!(
            extracted
                .rejected
                .iter()
                .any(|record| record.reason == RejectedDocumentOperationReason::CausalOverwrite)
        );
        assert!(
            extracted
                .rejected
                .iter()
                .any(|record| record.reason == RejectedDocumentOperationReason::Delete)
        );
        assert!(matches!(
            owner.merge(&mut hostile),
            Err(DocumentError::SchemaViolations { count: 2 })
        ));
        assert_eq!(owner.heads(), owner_heads);
        assert!(owner.extract().unwrap().rejected.is_empty());
    }

    #[test]
    fn small_limits_fail_before_append_growth() {
        let limits = DocumentLimits {
            max_changes: 0,
            ..DocumentLimits::production()
        };
        let mut document = SignedOpDocument::create(descriptor(), actor(12), limits).unwrap();
        let signed = operation(document.descriptor(), 12);
        assert!(matches!(
            document.append(&signed),
            Err(DocumentError::ChangesLimit { .. })
        ));
        assert!(document.heads().is_empty());
    }

    #[test]
    fn cached_metrics_report_limit_gated_document_growth() {
        let mut document = document(20);
        let operation = operation(document.descriptor(), 20);
        document.append(&operation).unwrap();

        let metrics = document.metrics();
        assert!(metrics.document_bytes > 0);
        assert_eq!(metrics.change_count, 1);
        assert_eq!(metrics.automerge_operation_count, 1);
        assert_eq!(metrics.signed_operation_count, 1);
        assert_eq!(
            metrics.canonical_bytes,
            encode_canonical_body(&operation).unwrap().len()
        );
    }

    #[test]
    fn callers_cannot_raise_document_hard_caps() {
        assert!(matches!(
            DocumentLimits::bounded(
                MAX_DOCUMENT_BYTES + 1,
                MAX_CHANGES,
                MAX_OPERATIONS,
                MAX_CANONICAL_BYTES,
                MAX_REJECTED_OPERATIONS,
            ),
            Err(DocumentError::LimitExceedsHardCap {
                name: "document bytes",
                actual,
                maximum: MAX_DOCUMENT_BYTES,
            }) if actual == MAX_DOCUMENT_BYTES + 1
        ));
    }
}
