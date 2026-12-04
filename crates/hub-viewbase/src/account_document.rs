use std::collections::BTreeMap;

use automerge::{AutoCommit, Change, ReadDoc};
use data_encoding::HEXLOWER;
use hub_core::{
    codec::{decode_canonical_body, encode_canonical_body},
    governance::{DocumentIdBody, ScopeIdBody, SignedOp, derive_document_id, derive_scope_id},
    ids::{AccountId, DocumentId, OperationId},
    wire::{DocumentKind, WireVersion},
};

const OPERATION_KEY_PREFIX: &str = "v1/op/";
const OPERATION_KEY_HEX_BYTES: usize = 64;
/// bound: live -- the bytes of one account-core generation, which grow with its changes
/// ([`MAX_CHANGES`]); a rotation (D4) starts a new generation carrying only current state.
const MAX_DOCUMENT_BYTES: usize = 16 * 1024 * 1024;
/// bound: live -- changes of one account-core generation; a rotation (D4, on core growth) starts
/// a new generation carrying only current state.
const MAX_CHANGES: usize = 131_072;
/// bound: live -- changes of one account-core generation; a rotation (D4, on core growth) starts
/// a new generation carrying only current state.
const MAX_OPERATIONS: usize = 262_144;
/// bound: live -- as [`MAX_DOCUMENT_BYTES`]: one account-core generation, rotated (D4).
const MAX_CANONICAL_BYTES: usize = MAX_DOCUMENT_BYTES;
/// bound: live -- changes of one account-core generation; a rotation (D4, on core growth) starts
/// a new generation carrying only current state.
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
        if self.body.generation == 0 {
            return Err(DocumentError::InvalidDescriptor);
        }
        if self.body.document_kind == DocumentKind::ACCOUNT_CORE && self.body.partition != 0 {
            return Err(DocumentError::InvalidDescriptor);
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

/// [`extract_saved_account_document`] that also accepts carried operations naming a document
/// `catalog` lists. An account-core document accepts those of its earlier generations anyway.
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

/// Actual schema work, not estimates derived from document cardinality.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct AccountDocumentValidationWork {
    pub full_extractions: u64,
    pub full_fallbacks: u64,
    pub delta_validations: u64,
    pub decoded_changes: u64,
    pub decoded_operations: u64,
    pub touched_values: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AccountDocumentSchemaCounts {
    pub change_count: usize,
    pub operation_count: usize,
    pub signed_operation_count: usize,
    pub canonical_bytes: usize,
}

#[derive(Clone, PartialEq, Eq)]
struct SchemaContext {
    descriptor: AccountDocumentDescriptor,
    limits: DocumentLimits,
    catalog: Option<crate::domain::DocumentCatalog>,
}

// Applied actors only: pending orphan bytes are not a schema witness.
// Retain actor IDs to distinguish repeated actors from newly applied actors.
#[derive(Clone, Default)]
struct VerifiedActorMetadata {
    ids: std::collections::BTreeSet<automerge::ActorId>,
    retained_charge: usize,
}

impl VerifiedActorMetadata {
    fn insert(&mut self, actor: &automerge::ActorId) {
        if !self.ids.contains(actor) {
            self.ids.insert(actor.clone());
            // Extra retention introduced by this stamp: actor bytes and tree
            // bookkeeping. Saturation refuses admission rather than wrapping.
            self.retained_charge = self
                .retained_charge
                .saturating_add(actor.to_bytes().len().saturating_mul(2).saturating_add(256));
        }
    }
}

/// A process-local proof of append-only schema validity at exact heads/context.
/// This proves no signature, manifest or peer authority. Counts cannot be forged
/// through this API and never survive a cold reload without full verification.
#[derive(Clone)]
pub struct VerifiedAccountDocumentSchema {
    origins: std::sync::Arc<std::collections::BTreeSet<u32>>,
    actors: std::sync::Arc<VerifiedActorMetadata>,
    context: std::sync::Arc<SchemaContext>,
    heads: Vec<automerge::ChangeHash>,
    counts: AccountDocumentSchemaCounts,
}

impl VerifiedAccountDocumentSchema {
    /// Actual applied actors and added retention charge, derived only by schema validation.
    pub fn actor_metadata(&self) -> (usize, usize) {
        (self.actors.ids.len(), self.actors.retained_charge)
    }

    pub fn counts(&self) -> AccountDocumentSchemaCounts {
        self.counts
    }
}

pub fn verify_account_document_schema(
    document: &mut AutoCommit,
    descriptor: &AccountDocumentDescriptor,
    limits: DocumentLimits,
    catalog: Option<&crate::domain::DocumentCatalog>,
    work: &mut AccountDocumentValidationWork,
) -> Result<(VerifiedAccountDocumentSchema, ExtractedDocument), DocumentError> {
    descriptor.validate()?;
    limits.validate_hard_caps()?;
    work.full_extractions = work.full_extractions.saturating_add(1);
    let mut actors = VerifiedActorMetadata::default();
    let extracted = extract_account_document_history_with_work(
        document,
        descriptor,
        limits,
        catalog,
        work,
        Some(&mut actors),
    )?;
    ensure_no_account_document_schema_rejections(&extracted)?;
    let schema = VerifiedAccountDocumentSchema {
        origins: std::sync::Arc::new(
            extracted
                .origin_descriptors
                .iter()
                .map(|body| body.generation)
                .collect(),
        ),
        actors: std::sync::Arc::new(actors),
        context: std::sync::Arc::new(SchemaContext {
            descriptor: descriptor.clone(),
            limits,
            catalog: catalog.cloned(),
        }),
        heads: document.get_heads(),
        counts: AccountDocumentSchemaCounts {
            change_count: extracted.change_count,
            operation_count: extracted.operation_count,
            signed_operation_count: extracted.operations.len(),
            canonical_bytes: extracted.canonical_bytes,
        },
    };
    Ok((schema, extracted))
}

/// A schema certificate for the candidate plus the newly applied changes it
/// validated, reconstructed once and reusable for incremental persistence.
pub struct ValidatedAccountDocumentDelta {
    pub schema: VerifiedAccountDocumentSchema,
    /// `None` after a full-history fallback, which reconstructs no delta.
    pub applied: Option<Vec<automerge::Change>>,
}

/// Validate every newly APPLIED change, including old orphan changes released
/// by newly arrived dependencies. Wire change count is never a schema witness.
/// `candidate` may be the baseline document itself after applying in place:
/// `before_heads` are its heads before the delta. Baseline validity forbids
/// deletes/overwrites, so all prior canonical variants remain visible at their
/// root key at `before_heads`; exact touched-key reads preserve forks and
/// canonical-byte deduplication without retaining/copying a history-sized index.
pub fn validate_account_document_delta(
    schema: &VerifiedAccountDocumentSchema,
    before_heads: &[automerge::ChangeHash],
    candidate: &mut AutoCommit,
    descriptor: &AccountDocumentDescriptor,
    limits: DocumentLimits,
    catalog: Option<&crate::domain::DocumentCatalog>,
    work: &mut AccountDocumentValidationWork,
) -> Result<ValidatedAccountDocumentDelta, DocumentError> {
    let same_context = schema.context.descriptor == *descriptor
        && schema.context.limits == limits
        && schema.context.catalog.as_ref() == catalog;
    let same_heads = before_heads == schema.heads.as_slice();
    let has_baseline = schema
        .heads
        .iter()
        .all(|head| candidate.get_change_meta_by_hash(head).is_some());
    if !same_context || !same_heads || !has_baseline {
        work.full_fallbacks = work.full_fallbacks.saturating_add(1);
        return verify_account_document_schema(candidate, descriptor, limits, catalog, work).map(
            |(schema, _)| ValidatedAccountDocumentDelta {
                schema,
                applied: None,
            },
        );
    }
    work.delta_validations = work.delta_validations.saturating_add(1);
    let hashes: Vec<_> = candidate
        .get_changes_meta(&schema.heads)
        .into_iter()
        .map(|change| change.hash)
        .collect();
    let change_count = schema.counts.change_count.checked_add(hashes.len()).ok_or(
        DocumentError::ChangesLimit {
            actual: usize::MAX,
            limit: limits.max_changes,
        },
    )?;
    if change_count > limits.max_changes {
        return Err(DocumentError::ChangesLimit {
            actual: change_count,
            limit: limits.max_changes,
        });
    }
    // Bulk get_changes can reconstruct across a broad counter range when
    // lagged actors add widely spaced changes. Reconstruct EACH selected hash.
    let changes: Vec<_> = hashes
        .into_iter()
        .map(|hash| {
            candidate
                .get_change_by_hash(&hash)
                .ok_or(DocumentError::InvalidOperation)
        })
        .collect::<Result<_, _>>()?;
    let operation_count =
        changes
            .iter()
            .try_fold(schema.counts.operation_count, |total, change| {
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
    let mut canonical_bytes = schema.counts.canonical_bytes;
    let mut unique = BTreeMap::<String, std::collections::BTreeSet<Vec<u8>>>::new();
    let mut rejected = Vec::new();
    let mut origins = std::sync::Arc::clone(&schema.origins);

    for (change_index, change) in changes.iter().enumerate() {
        work.decoded_changes = work.decoded_changes.saturating_add(1);
        let operations = crate::change_ops::operations(change);
        for (operation_index, operation) in operations.into_iter().enumerate() {
            work.decoded_operations = work.decoded_operations.saturating_add(1);
            if let crate::change_ops::RootAction::PutBytes(bytes) = &operation.action {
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
                change_index: schema.counts.change_count + change_index,
                operation_index,
            };
            match classify_operation(operation, descriptor, location, catalog) {
                ClassifiedOperation::Candidate(candidate) => {
                    let candidate = *candidate;
                    if let Some(origin) = key_origin(&candidate.key, descriptor)
                        && !origins.contains(&origin.body.generation)
                    {
                        if origins.len() >= crate::domain::MAX_DOCUMENT_DESCRIPTORS {
                            return Err(DocumentError::InvalidDescriptor);
                        }
                        std::sync::Arc::make_mut(&mut origins).insert(origin.body.generation);
                    }
                    unique
                        .entry(candidate.key)
                        .or_default()
                        .insert(candidate.canonical_bytes);
                }
                ClassifiedOperation::Rejected(record) => {
                    push_rejected(&mut rejected, record, limits.max_rejected_operations)?
                }
            }
        }
    }
    if !rejected.is_empty() {
        return Err(DocumentError::SchemaViolations {
            count: rejected.len(),
        });
    }
    let mut signed_operation_count = schema.counts.signed_operation_count;
    for (key, variants) in unique {
        let prior = candidate
            .get_all_at(automerge::ROOT, key.as_str(), &schema.heads)
            .map_err(DocumentError::Automerge)?;
        for bytes in variants {
            let already_present = prior.iter().any(|(value, _)| {
                work.touched_values = work.touched_values.saturating_add(1);
                value.to_bytes() == Some(bytes.as_slice())
            });
            if !already_present {
                signed_operation_count = signed_operation_count.checked_add(1).ok_or(
                    DocumentError::OperationsLimit {
                        actual: usize::MAX,
                        limit: limits.max_operations,
                    },
                )?;
            }
        }
    }
    // Arc clones preserve fork isolation without copying actors on repeated-actor
    // deltas. A newly applied actor may copy the bounded actor set once via COW.
    let mut actors = std::sync::Arc::clone(&schema.actors);
    for change in &changes {
        if !actors.ids.contains(change.actor_id()) {
            std::sync::Arc::make_mut(&mut actors).insert(change.actor_id());
        }
    }
    Ok(ValidatedAccountDocumentDelta {
        schema: VerifiedAccountDocumentSchema {
            origins,
            actors,
            context: std::sync::Arc::clone(&schema.context),
            heads: candidate.get_heads(),
            counts: AccountDocumentSchemaCounts {
                change_count,
                operation_count,
                signed_operation_count,
                canonical_bytes,
            },
        },
        applied: Some(changes),
    })
}

fn extract_account_document_history_inner(
    document: &mut AutoCommit,
    descriptor: &AccountDocumentDescriptor,
    limits: DocumentLimits,
    catalog: Option<&crate::domain::DocumentCatalog>,
) -> Result<ExtractedDocument, DocumentError> {
    extract_account_document_history_with_work(
        document,
        descriptor,
        limits,
        catalog,
        &mut AccountDocumentValidationWork::default(),
        None,
    )
}

fn extract_account_document_history_with_work(
    document: &mut AutoCommit,
    descriptor: &AccountDocumentDescriptor,
    limits: DocumentLimits,
    catalog: Option<&crate::domain::DocumentCatalog>,
    work: &mut AccountDocumentValidationWork,
    actors: Option<&mut VerifiedActorMetadata>,
) -> Result<ExtractedDocument, DocumentError> {
    let change_count = document.get_changes_meta(&[]).len();
    if change_count > limits.max_changes {
        return Err(DocumentError::ChangesLimit {
            actual: change_count,
            limit: limits.max_changes,
        });
    }
    let changes = document.get_changes(&[]);
    if let Some(actors) = actors {
        for change in &changes {
            actors.insert(change.actor_id());
        }
    }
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
        work.decoded_changes = work.decoded_changes.saturating_add(1);
        let operations = crate::change_ops::operations(change);
        for (operation_index, operation) in operations.into_iter().enumerate() {
            work.decoded_operations = work.decoded_operations.saturating_add(1);
            if let crate::change_ops::RootAction::PutBytes(bytes) = &operation.action {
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

    let mut origin_descriptors = explicit_origins(document, descriptor)?;
    origin_descriptors.sort_by_key(|body| derive_document_id(body).ok());
    origin_descriptors.dedup();
    if origin_descriptors.len() > crate::domain::MAX_DOCUMENT_DESCRIPTORS {
        return Err(DocumentError::InvalidDescriptor);
    }
    Ok(ExtractedDocument {
        origin_descriptors,
        operations,
        rejected,
        change_count,
        operation_count,
        canonical_bytes,
    })
}

/// Collect descriptor hints without scanning a numeric generation range.
pub fn explicit_origins(
    document: &AutoCommit,
    container: &AccountDocumentDescriptor,
) -> Result<Vec<DocumentIdBody>, DocumentError> {
    if container.body.document_kind != DocumentKind::ACCOUNT_CORE || container.body.generation < 2 {
        return Ok(Vec::new());
    }
    let mut origins = BTreeMap::new();
    for key in document.keys(automerge::ROOT) {
        if let Some(origin) = key_origin(&key, container) {
            origins.insert(origin.document_id, origin.body);
            if origins.len() > crate::domain::MAX_DOCUMENT_DESCRIPTORS {
                return Err(DocumentError::InvalidDescriptor);
            }
        }
    }
    Ok(origins.into_values().collect())
}

/// An explicit origin hint in a carried operation key. It supplies only the
/// generation; account, scope, kind and partition are fixed by the container.
/// Its derived ID must match the original signed operation's document ID.
fn key_origin(
    key: &str,
    container: &AccountDocumentDescriptor,
) -> Option<AccountDocumentDescriptor> {
    let (_, generation) = key.strip_prefix(OPERATION_KEY_PREFIX)?.split_once('/')?;
    let parsed: u32 = generation.parse().ok()?;
    if parsed.to_string() != generation
        || parsed == 0
        || parsed >= container.body.generation
        || container.body.document_kind != DocumentKind::ACCOUNT_CORE
    {
        return None;
    }
    AccountDocumentDescriptor::account_core_generation(container.account_id, parsed).ok()
}

/// Key for an operation carried from an explicitly known earlier core descriptor.
pub fn carried_account_document_operation_key(
    operation: OperationId,
    origin: &AccountDocumentDescriptor,
) -> String {
    format!(
        "{}/{}",
        account_document_operation_key(operation),
        origin.body.generation
    )
}

/// Checks incoming changes' append-only schema and aggregate decode limits
/// before Automerge applies them, including changes with missing dependencies.
pub fn validate_account_document_changes(
    changes: &[Change],
    descriptor: &AccountDocumentDescriptor,
    limits: DocumentLimits,
    catalog: Option<&crate::domain::DocumentCatalog>,
    check_work: &impl Fn() -> Result<(), DocumentError>,
) -> Result<(), DocumentError> {
    if changes.len() > limits.max_changes {
        return Err(DocumentError::ChangesLimit {
            actual: changes.len(),
            limit: limits.max_changes,
        });
    }
    let operations = changes
        .iter()
        .fold(0_usize, |total, change| total.saturating_add(change.len()));
    if operations > limits.max_operations {
        return Err(DocumentError::OperationsLimit {
            actual: operations,
            limit: limits.max_operations,
        });
    }

    let mut canonical_bytes = 0_usize;
    for (change_index, change) in changes.iter().enumerate() {
        check_work()?;
        for (operation_index, operation) in crate::change_ops::operations(change)
            .into_iter()
            .enumerate()
        {
            check_work()?;
            if let crate::change_ops::RootAction::PutBytes(bytes) = &operation.action {
                canonical_bytes = canonical_bytes.saturating_add(bytes.len());
                if canonical_bytes > limits.max_canonical_bytes {
                    return Err(DocumentError::CanonicalBytesLimit {
                        actual: canonical_bytes,
                        limit: limits.max_canonical_bytes,
                    });
                }
            }
            if matches!(
                classify_operation(
                    operation,
                    descriptor,
                    OperationLocation {
                        change_index,
                        operation_index
                    },
                    catalog
                ),
                ClassifiedOperation::Rejected(_)
            ) {
                return Err(DocumentError::SchemaViolations { count: 1 });
            }
        }
    }
    Ok(())
}

fn classify_operation(
    operation: crate::change_ops::RootOperation,
    descriptor: &AccountDocumentDescriptor,
    location: OperationLocation,
    _catalog: Option<&crate::domain::DocumentCatalog>,
) -> ClassifiedOperation {
    let key = operation.key;
    let reject = |reason| {
        ClassifiedOperation::Rejected(RejectedDocumentOperation {
            change_index: location.change_index,
            operation_index: location.operation_index,
            key: key.clone(),
            reason,
        })
    };

    if !operation.at_root {
        return reject(RejectedDocumentOperationReason::NonRootObject);
    }
    let Some(map_key) = key.as_deref() else {
        return reject(RejectedDocumentOperationReason::NonMapKey);
    };
    let (operation_key, hint) = map_key
        .rsplit_once('/')
        .filter(|(key, _)| key.len() == OPERATION_KEY_PREFIX.len() + OPERATION_KEY_HEX_BYTES)
        .map_or((map_key, None), |(key, _)| {
            (key, key_origin(map_key, descriptor))
        });
    if operation_key != map_key && hint.is_none() {
        return reject(RejectedDocumentOperationReason::OperationDescriptorMismatch);
    }
    let expected_id = match parse_account_document_operation_key(operation_key) {
        Ok(id) => id,
        Err(reason) => return reject(reason),
    };
    if operation.insert {
        return reject(RejectedDocumentOperationReason::InsertOperation);
    }
    let bytes = match operation.action {
        crate::change_ops::RootAction::Delete => {
            return reject(RejectedDocumentOperationReason::Delete);
        }
        crate::change_ops::RootAction::PutBytes(bytes) => bytes,
        crate::change_ops::RootAction::PutOther => {
            return reject(RejectedDocumentOperationReason::NonBytesValue);
        }
        crate::change_ops::RootAction::Other => {
            return reject(RejectedDocumentOperationReason::UnsupportedAction);
        }
    };
    if operation.overwrites {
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
        && hint
            .as_ref()
            .is_some_and(|origin| origin.document_id == id_body.document_id);
    if hint
        .as_ref()
        .is_some_and(|origin| origin.document_id != id_body.document_id)
        || id_body.account_id != descriptor.account_id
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
    pub origin_descriptors: Vec<DocumentIdBody>,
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
    #[error("document worker deadline elapsed")]
    WorkDeadline,
    #[error("document descriptor cannot be canonically derived")]
    InvalidDescriptor,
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
