use std::collections::BTreeMap;

use automerge::{
    AutoCommit, ScalarValue,
    legacy::{Key, ObjectId, OpType},
};
use data_encoding::HEXLOWER;
use hub_core::{
    codec::{decode_canonical_body, encode_canonical_body},
    governance::{DocumentIdBody, ScopeIdBody, SignedOp, derive_document_id, derive_scope_id},
    ids::{AccountId, DocumentId, OperationId},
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
        Self::account_core_generation(account_id, 1)
    }

    pub fn account_core_generation(
        account_id: AccountId,
        generation: u32,
    ) -> Result<Self, DocumentError> {
        Self::for_partition(account_id, DocumentKind::ACCOUNT_CORE, 0, generation)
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
        if self.body.document_kind == DocumentKind::ACCOUNT_CORE && self.body.partition != 0 {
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

    pub fn validate_hard_caps(self) -> Result<(), DocumentError> {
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

    #[must_use]
    pub const fn max_document_bytes(self) -> usize {
        self.max_document_bytes
    }
}

impl Default for DocumentLimits {
    fn default() -> Self {
        Self::production()
    }
}

pub fn extract_saved_account_document(
    descriptor: &AccountDocumentDescriptor,
    bytes: &[u8],
    limits: DocumentLimits,
) -> Result<(ExtractedDocument, Vec<[u8; 32]>), DocumentError> {
    extract_saved_account_document_inner(descriptor, bytes, limits, None)
}

/// Extracts signed carried operations only against explicitly known account descriptors.
/// Keep historical origin descriptors after detaching document bytes; missing origins reject.
pub fn extract_saved_account_document_with_catalog(
    descriptor: &AccountDocumentDescriptor,
    bytes: &[u8],
    limits: DocumentLimits,
    catalog: &crate::domain::DocumentCatalog,
) -> Result<(ExtractedDocument, Vec<[u8; 32]>), DocumentError> {
    extract_saved_account_document_inner(descriptor, bytes, limits, Some(catalog))
}

fn extract_saved_account_document_inner(
    descriptor: &AccountDocumentDescriptor,
    bytes: &[u8],
    limits: DocumentLimits,
    catalog: Option<&crate::domain::DocumentCatalog>,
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
    let extracted =
        extract_account_document_history_inner(&mut document, descriptor, limits, catalog)?;
    ensure_no_account_document_schema_rejections(&extracted)?;
    let mut heads = document
        .get_heads()
        .into_iter()
        .map(|head| head.0)
        .collect::<Vec<_>>();
    heads.sort_unstable();
    Ok((extracted, heads))
}

pub fn extract_account_document_history(
    document: &mut AutoCommit,
    descriptor: &AccountDocumentDescriptor,
    limits: DocumentLimits,
) -> Result<ExtractedDocument, DocumentError> {
    extract_account_document_history_inner(document, descriptor, limits, None)
}

pub fn extract_account_document_history_with_catalog(
    document: &mut AutoCommit,
    descriptor: &AccountDocumentDescriptor,
    limits: DocumentLimits,
    catalog: &crate::domain::DocumentCatalog,
) -> Result<ExtractedDocument, DocumentError> {
    extract_account_document_history_inner(document, descriptor, limits, Some(catalog))
}

fn extract_account_document_history_inner(
    document: &mut AutoCommit,
    descriptor: &AccountDocumentDescriptor,
    limits: DocumentLimits,
    catalog: Option<&crate::domain::DocumentCatalog>,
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
            match classify_operation(operation, descriptor, location, catalog) {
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
    catalog: Option<&crate::domain::DocumentCatalog>,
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
    let expected_id = match parse_account_document_operation_key(map_key) {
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
    let carried = descriptor.body.document_kind == DocumentKind::ACCOUNT_CORE
        && descriptor.body.partition == 0
        && catalog.is_some_and(|catalog| {
            catalog.account_id() == descriptor.account_id
                && catalog
                    .descriptor(id_body.document_id)
                    .is_some_and(|origin| {
                        origin.scope_id == descriptor.body.scope_id
                            && origin.document_kind == DocumentKind::ACCOUNT_CORE
                            && origin.partition == 0
                            && origin.generation > 0
                            && origin.generation <= descriptor.body.generation
                    })
        });
    if id_body.account_id != descriptor.account_id
        || (id_body.document_id != descriptor.document_id && !carried)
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

pub fn ensure_no_account_document_schema_rejections(
    extracted: &ExtractedDocument,
) -> Result<(), DocumentError> {
    if extracted.rejected.is_empty() {
        Ok(())
    } else {
        Err(DocumentError::SchemaViolations {
            count: extracted.rejected.len(),
        })
    }
}

#[must_use]
pub fn account_document_operation_key(operation_id: OperationId) -> String {
    let mut key = String::with_capacity(OPERATION_KEY_PREFIX.len() + OPERATION_KEY_HEX_BYTES);
    key.push_str(OPERATION_KEY_PREFIX);
    key.push_str(&HEXLOWER.encode(operation_id.as_bytes()));
    key
}

pub fn parse_account_document_operation_key(
    key: &str,
) -> Result<OperationId, RejectedDocumentOperationReason> {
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

#[derive(Debug, PartialEq, Eq)]
pub struct ExtractedDocument {
    pub operations: Vec<SignedOp>,
    pub rejected: Vec<RejectedDocumentOperation>,
    pub change_count: usize,
    pub operation_count: usize,
    pub canonical_bytes: usize,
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
