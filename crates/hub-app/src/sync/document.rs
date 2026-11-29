use automerge::{
    ActorId, AutoCommit, ChangeHash, ROOT, ReadDoc, ScalarValue,
    sync::{Message, State, SyncDoc},
    transaction::Transactable,
};
use hub_core::{
    codec::encode_canonical_body,
    governance::SignedOp,
    ids::{AccountId, DeviceId, DocumentId, OperationId},
};
pub use hub_viewbase::{
    AccountDocumentDescriptor, DocumentError, DocumentLimits, ExtractedDocument,
    RejectedDocumentOperation, RejectedDocumentOperationReason,
};
use hub_viewbase::{
    DocumentCatalog,
    account_document::{
        carried_account_document_operation_key, explicit_origins,
        extract_account_document_history_with_catalog,
    },
    account_document_operation_key, extract_account_document_history,
    extract_saved_account_document,
};

use hub_viewbase::account_document::{
    AccountDocumentSchemaCounts, AccountDocumentValidationWork, ValidatedAccountDocumentDelta,
    VerifiedAccountDocumentSchema, validate_account_document_delta, verify_account_document_schema,
};

#[cfg(test)]
use hub_core::governance::DocumentIdBody;
#[cfg(test)]
use hub_viewbase::parse_account_document_operation_key;

#[cfg(test)]
const OPERATION_KEY_PREFIX: &str = "v1/op/";
#[cfg(test)]
const MAX_DOCUMENT_BYTES: usize = 16 * 1024 * 1024;
#[cfg(test)]
const MAX_CHANGES: usize = 131_072;
#[cfg(test)]
const MAX_OPERATIONS: usize = 262_144;
#[cfg(test)]
const MAX_CANONICAL_BYTES: usize = MAX_DOCUMENT_BYTES;
#[cfg(test)]
const MAX_REJECTED_OPERATIONS: usize = 65_536;
/// Appended change chunks may grow to the larger of this floor and the leading
/// compact chunk before a full save compacts them: stored bytes stay within
/// twice the compact size plus the floor, and each compaction is paid for by
/// at least as many appended bytes as it rewrites.
const MIN_COMPACTION_TAIL_BYTES: usize = 64 * 1024;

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

#[cfg(test)]
thread_local! {
    /// Test-only: whole-document saves this thread made.
    pub(super) static FULL_SAVES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

pub struct SignedOpDocument {
    descriptor: AccountDocumentDescriptor,
    actor: DocumentActor,
    limits: DocumentLimits,
    document: AutoCommit,
    metrics: DocumentMetrics,
    // Extra carried-operation origins for schema validation; account-core documents derive
    // their earlier generations without one.
    origin_catalog: Option<DocumentCatalog>,
    schema_stamp: Option<VerifiedAccountDocumentSchema>,
    last_validation_work: AccountDocumentValidationWork,
    // Leading compact document chunk of the payload last loaded or saved;
    // incremental persistence appends change chunks after it.
    compact_bytes: usize,
    // The bytes an append's validation already saved, at the heads they hold, so persisting
    // that append saves the document once.
    appended_save: Option<(Vec<automerge::ChangeHash>, Vec<u8>)>,
}

impl SignedOpDocument {
    pub fn extract_saved(
        descriptor: AccountDocumentDescriptor,
        bytes: &[u8],
        limits: DocumentLimits,
    ) -> Result<(ExtractedDocument, Vec<[u8; 32]>), DocumentError> {
        extract_saved_account_document(&descriptor, bytes, limits)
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
            origin_catalog: None,
            schema_stamp: None,
            last_validation_work: AccountDocumentValidationWork::default(),
            compact_bytes: 0,
            appended_save: None,
        })
    }

    /// A new document holding `operations`, written as one change and validated once. A rotated
    /// account core starts this way: its checkpoint and the original operations it carries
    /// (P-ACCOUNT-LOG AL6), so building it costs the carried set, never one fork per record.
    pub(crate) fn create_with_operations(
        descriptor: AccountDocumentDescriptor,
        actor: DocumentActor,
        limits: DocumentLimits,
        operations: &[SignedOp],
        catalog: DocumentCatalog,
    ) -> Result<Self, DocumentError> {
        let mut created = Self::create(descriptor, actor, limits)?;
        created.origin_catalog = Some(catalog);
        let mut candidate = created.fork_document();
        let mut written = std::collections::BTreeSet::new();
        for operation in operations {
            created.validate_operation(operation)?;
            if !written.insert(operation.unsigned.operation_id) {
                continue;
            }
            let bytes =
                encode_canonical_body(operation).map_err(|_| DocumentError::InvalidOperation)?;
            candidate
                .put(
                    ROOT,
                    created.storage_key(operation)?,
                    ScalarValue::Bytes(bytes),
                )
                .map_err(DocumentError::Automerge)?;
        }
        candidate.commit();
        created.validate_candidate(candidate)?;
        Ok(created)
    }

    pub fn load(
        descriptor: AccountDocumentDescriptor,
        actor: DocumentActor,
        bytes: &[u8],
        limits: DocumentLimits,
    ) -> Result<Self, DocumentError> {
        descriptor.validate()?;
        limits.validate_hard_caps()?;
        if bytes.len() > limits.max_document_bytes() {
            return Err(DocumentError::DocumentBytesLimit {
                actual: bytes.len(),
                limit: limits.max_document_bytes(),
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
            origin_catalog: None,
            schema_stamp: None,
            last_validation_work: AccountDocumentValidationWork::default(),
            compact_bytes: leading_document_chunk_len(bytes),
            appended_save: None,
        };
        let origins = explicit_origins(&loaded.document, &loaded.descriptor)?;
        if !origins.is_empty() {
            loaded.origin_catalog = Some(
                DocumentCatalog::new(loaded.descriptor.account_id, &origins)
                    .map_err(|_| DocumentError::InvalidDescriptor)?,
            );
        }
        let (schema, extracted) = verify_account_document_schema(
            &mut loaded.document,
            &loaded.descriptor,
            loaded.limits,
            loaded.origin_catalog.as_ref(),
            &mut loaded.last_validation_work,
        )?;
        loaded.schema_stamp = Some(schema);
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
        let bytes = match self.appended_save.take() {
            Some((heads, bytes)) if heads == self.document.get_heads() => bytes,
            _ => {
                #[cfg(test)]
                FULL_SAVES.with(|saves| saves.set(saves.get() + 1));
                self.document.save_nocompress()
            }
        };
        if bytes.len() > self.limits.max_document_bytes() {
            return Err(DocumentError::DocumentBytesLimit {
                actual: bytes.len(),
                limit: self.limits.max_document_bytes(),
            });
        }
        self.metrics.document_bytes = bytes.len();
        self.compact_bytes = leading_document_chunk_len(&bytes);
        Ok(bytes)
    }

    pub fn validate_operation(&self, operation: &SignedOp) -> Result<(), DocumentError> {
        encode_canonical_body(operation).map_err(|_| DocumentError::InvalidOperation)?;
        self.validate_operation_descriptor(operation)
    }

    pub fn append(&mut self, operation: &SignedOp) -> Result<AppendOutcome, DocumentError> {
        self.last_validation_work = AccountDocumentValidationWork::default();
        let bytes =
            encode_canonical_body(operation).map_err(|_| DocumentError::InvalidOperation)?;
        self.validate_operation(operation)?;
        let key = self.storage_key(operation)?;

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
            // The branch keeps the fresh actor fork_at assigns: the device actor may already
            // own the next sequence number after these dependencies.
            let mut branch = self
                .document
                .fork_at(&dependencies)
                .map_err(DocumentError::Automerge)?;
            branch
                .put(ROOT, key, ScalarValue::Bytes(bytes))
                .map_err(DocumentError::Automerge)?;
            branch.commit();
            candidate
                .merge(&mut branch)
                .map_err(DocumentError::Automerge)?;
        }
        let bytes = self.validate_candidate(candidate)?;
        self.appended_save = Some((self.document.get_heads(), bytes));
        Ok(AppendOutcome::Inserted)
    }

    pub fn merge(&mut self, other: &mut Self) -> Result<(), DocumentError> {
        self.last_validation_work = AccountDocumentValidationWork::default();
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
        extract_with_catalog(
            &mut self.document,
            &self.descriptor,
            self.limits,
            self.origin_catalog.as_ref(),
        )
    }

    #[must_use]
    pub const fn metrics(&self) -> DocumentMetrics {
        self.metrics
    }

    pub(super) fn cache_actor_metadata(&self) -> Option<(usize, usize)> {
        self.schema_stamp
            .as_ref()
            .map(|schema| schema.actor_metadata())
    }

    pub(super) fn generate_sync_message(&mut self, state: &mut State) -> Option<Message> {
        self.document.sync().generate_sync_message(state)
    }

    /// Applies `message` to this document in place: per-message work follows
    /// the delta, not the history. `persisted_bytes` is the exact stored payload
    /// length this document was loaded from, or `None` before its first commit.
    /// After an error the document may hold unvalidated changes: callers own a
    /// private or exclusively locked copy and discard it, never cache or persist.
    pub(super) fn receive_sync_message(
        &mut self,
        state: &mut State,
        message: Message,
        persisted_bytes: Option<usize>,
        allow_state_only: bool,
    ) -> Result<CandidateReceive, CandidateReceiveError> {
        self.receive_sync_message_checked(state, message, persisted_bytes, allow_state_only, || {
            Ok(())
        })
    }

    pub(super) fn receive_sync_message_checked(
        &mut self,
        state: &mut State,
        mut message: Message,
        persisted_bytes: Option<usize>,
        allow_state_only: bool,
        check_work: impl Fn() -> Result<(), DocumentError>,
    ) -> Result<CandidateReceive, CandidateReceiveError> {
        let preflight_error = |error| CandidateReceiveError {
            processed_changes: 0,
            validation_work: AccountDocumentValidationWork::default(),
            error: Box::new(error),
        };
        check_work().map_err(preflight_error)?;
        self.last_validation_work = AccountDocumentValidationWork::default();
        // Pinned Automerge V1 applies document changes only when the change
        // list is nonempty. Head advertisements alone update peer state, not
        // retained orphan bytes. Never infer this merely from equal heads.
        if allow_state_only && message.changes.is_empty() {
            self.document
                .sync()
                .receive_sync_message(state, message)
                .map_err(|error| CandidateReceiveError {
                    processed_changes: 0,
                    validation_work: AccountDocumentValidationWork::default(),
                    error: Box::new(DocumentError::Automerge(error)),
                })?;
            return Ok(CandidateReceive {
                processed_changes: 0,
                metrics: self.metrics,
                document_changed: false,
                persist: None,
                serialized_bytes: 0,
                full_extracted_changes: None,
                validation_work: AccountDocumentValidationWork::default(),
            });
        }
        let wire = super::change_chunks::decode_changes(
            &mut message,
            self.limits.max_document_bytes(),
            &check_work,
        )
        .map_err(preflight_error)?;
        hub_viewbase::account_document::validate_account_document_changes(
            &wire,
            &self.descriptor,
            self.limits,
            self.origin_catalog.as_ref(),
            &check_work,
        )
        .map_err(preflight_error)?;
        check_work().map_err(preflight_error)?;
        let before_heads = self.document.get_heads();
        let received = self.document.sync().receive_sync_message(state, message);
        check_work().map_err(preflight_error)?;
        let processed_changes = self.document.get_changes_meta(&before_heads).len();
        if let Err(error) = received {
            return Err(CandidateReceiveError {
                processed_changes,
                validation_work: AccountDocumentValidationWork::default(),
                error: Box::new(DocumentError::Automerge(error)),
            });
        }
        let mut work = AccountDocumentValidationWork::default();
        let validated = match self.schema_stamp.as_ref() {
            Some(schema) => validate_account_document_delta(
                schema,
                &before_heads,
                &mut self.document,
                &self.descriptor,
                self.limits,
                self.origin_catalog.as_ref(),
                &mut work,
            ),
            None => verify_account_document_schema(
                &mut self.document,
                &self.descriptor,
                self.limits,
                self.origin_catalog.as_ref(),
                &mut work,
            )
            .map(|(schema, _)| ValidatedAccountDocumentDelta {
                schema,
                applied: None,
            }),
        };
        self.last_validation_work = work;
        let receive_error = |error| CandidateReceiveError {
            processed_changes,
            validation_work: work,
            error: Box::new(error),
        };
        let validated = validated.map_err(receive_error)?;
        check_work().map_err(receive_error)?;
        // Changes the store already holds as applied or orphan chunks may be
        // appended again; loading deduplicates them and compaction drops them.
        let orphans = wire
            .into_iter()
            .filter(|change| {
                self.document
                    .get_change_meta_by_hash(&change.hash())
                    .is_none()
            })
            .collect::<Vec<_>>();
        let document_changed = self.document.get_heads() != before_heads || !orphans.is_empty();
        // A document not stored yet is created even by a message without changes.
        let persist = if document_changed || persisted_bytes.is_none() {
            let appended = validated.applied.map(|applied| {
                applied
                    .iter()
                    .chain(&orphans)
                    .flat_map(|change| change.raw_bytes().iter().copied())
                    .collect::<Vec<_>>()
            });
            Some(
                self.persist_delta(persisted_bytes, appended)
                    .map_err(receive_error)?,
            )
        } else {
            None
        };
        let counts = validated.schema.counts();
        self.schema_stamp = Some(validated.schema);
        self.metrics = DocumentMetrics::from_schema(self.metrics.document_bytes, counts);
        Ok(CandidateReceive {
            processed_changes,
            serialized_bytes: persist.as_ref().map_or(0, DocumentPersist::len),
            full_extracted_changes: (work.full_extractions > 0)
                .then_some(work.decoded_changes as usize),
            validation_work: work,
            metrics: self.metrics,
            document_changed,
            persist,
        })
    }

    /// Appends the validated delta to the stored payload while the appended
    /// tail stays within the compaction bound; otherwise saves the whole
    /// document once. `appended` is `None` when the delta is unknown.
    fn persist_delta(
        &mut self,
        persisted_bytes: Option<usize>,
        appended: Option<Vec<u8>>,
    ) -> Result<DocumentPersist, DocumentError> {
        if let (Some(persisted), Some(appended)) = (persisted_bytes, appended)
            && self.compact_bytes > 0
            && persisted >= self.compact_bytes
        {
            let total = persisted.saturating_add(appended.len());
            let tail = total - self.compact_bytes;
            if tail <= self.compact_bytes.max(MIN_COMPACTION_TAIL_BYTES)
                && total <= self.limits.max_document_bytes()
            {
                self.metrics.document_bytes = total;
                return Ok(DocumentPersist::Append(appended));
            }
        }
        self.save().map(DocumentPersist::Replace)
    }

    fn fork_document(&mut self) -> AutoCommit {
        let mut document = self.document.fork();
        document.set_actor(self.actor.automerge_id(&self.descriptor));
        document
    }

    /// Validates `candidate` and adopts it, answering the bytes it saved to check its size.
    fn validate_candidate(&mut self, mut candidate: AutoCommit) -> Result<Vec<u8>, DocumentError> {
        let mut work = AccountDocumentValidationWork::default();
        let before_heads = self.document.get_heads();
        let validated = match self.schema_stamp.as_ref() {
            Some(schema) => validate_account_document_delta(
                schema,
                &before_heads,
                &mut candidate,
                &self.descriptor,
                self.limits,
                self.origin_catalog.as_ref(),
                &mut work,
            )
            .map(|validated| validated.schema),
            None => verify_account_document_schema(
                &mut candidate,
                &self.descriptor,
                self.limits,
                self.origin_catalog.as_ref(),
                &mut work,
            )
            .map(|(schema, _)| schema),
        };
        self.last_validation_work = work;
        let schema = validated?;
        self.appended_save = None;
        #[cfg(test)]
        FULL_SAVES.with(|saves| saves.set(saves.get() + 1));
        let bytes = candidate.save_nocompress();
        if bytes.len() > self.limits.max_document_bytes() {
            return Err(DocumentError::DocumentBytesLimit {
                actual: bytes.len(),
                limit: self.limits.max_document_bytes(),
            });
        }
        self.metrics = DocumentMetrics::from_schema(bytes.len(), schema.counts());
        self.document = candidate;
        self.schema_stamp = Some(schema);
        Ok(bytes)
    }

    pub(crate) fn set_origin_catalog(&mut self, catalog: DocumentCatalog) {
        self.origin_catalog = Some(catalog);
        self.schema_stamp = None;
    }

    fn storage_key(&self, operation: &SignedOp) -> Result<String, DocumentError> {
        if operation.unsigned.id_body.document_id == self.descriptor.document_id {
            return Ok(operation_key(operation.unsigned.operation_id));
        }
        let origin = self
            .origin_catalog
            .as_ref()
            .and_then(|catalog| catalog.descriptor(operation.unsigned.id_body.document_id))
            .ok_or(DocumentError::OperationDescriptorMismatch)?;
        let origin = AccountDocumentDescriptor::new(self.descriptor.account_id, origin.clone())?;
        Ok(carried_account_document_operation_key(
            operation.unsigned.operation_id,
            &origin,
        ))
    }

    /// An operation of this document, or, in an account-core document of generation two or
    /// more, an original operation it carries from an earlier core generation (AL6 B1).
    fn validate_operation_descriptor(&self, operation: &SignedOp) -> Result<(), DocumentError> {
        let body = &operation.unsigned.id_body;
        if body.account_id != self.descriptor.account_id
            || (body.document_id != self.descriptor.document_id
                && !self.origin_catalog.as_ref().is_some_and(|catalog| {
                    catalog.descriptor(body.document_id).is_some_and(|origin| {
                        origin.document_kind == hub_core::wire::DocumentKind::ACCOUNT_CORE
                            && self.descriptor.body.document_kind
                                == hub_core::wire::DocumentKind::ACCOUNT_CORE
                            && origin.scope_id == self.descriptor.body.scope_id
                            && origin.partition == 0
                            && origin.generation > 0
                            && origin.generation < self.descriptor.body.generation
                    })
                }))
            || body.scope_id != self.descriptor.body.scope_id
        {
            return Err(DocumentError::OperationDescriptorMismatch);
        }
        Ok(())
    }
}

fn extract_with_catalog(
    document: &mut AutoCommit,
    descriptor: &AccountDocumentDescriptor,
    limits: DocumentLimits,
    catalog: Option<&DocumentCatalog>,
) -> Result<ExtractedDocument, DocumentError> {
    match catalog {
        Some(catalog) => {
            extract_account_document_history_with_catalog(document, descriptor, limits, catalog)
        }
        None => extract_account_document_history(document, descriptor, limits),
    }
}

pub(super) struct CandidateReceiveError {
    pub(super) processed_changes: usize,
    pub(super) validation_work: AccountDocumentValidationWork,
    pub(super) error: Box<DocumentError>,
}

pub(super) struct CandidateReceive {
    pub(super) full_extracted_changes: Option<usize>,
    pub(super) validation_work: AccountDocumentValidationWork,
    /// Bytes encoded for persistence: the appended delta or one full save.
    pub(super) serialized_bytes: usize,
    pub(super) processed_changes: usize,
    pub(super) metrics: DocumentMetrics,
    /// The heads or the queued orphans changed.
    pub(super) document_changed: bool,
    /// `None` when a stored document is unchanged.
    pub(super) persist: Option<DocumentPersist>,
}

/// Stored payload update: Automerge loads a compact document chunk followed by
/// change chunks, so a delta appends to the exact stored bytes it was built on.
pub(super) enum DocumentPersist {
    Append(Vec<u8>),
    Replace(Vec<u8>),
}

impl DocumentPersist {
    pub(super) fn len(&self) -> usize {
        match self {
            Self::Append(bytes) | Self::Replace(bytes) => bytes.len(),
        }
    }
}

/// Length of the leading Automerge document chunk (magic, checksum, chunk type
/// 0, ULEB128 body length, body), or 0 when the payload starts otherwise. Only
/// a compaction hint: loading never depends on it.
fn leading_document_chunk_len(bytes: &[u8]) -> usize {
    const MAGIC: [u8; 4] = [0x85, 0x6f, 0x4a, 0x83];
    const DOCUMENT_CHUNK: u8 = 0;
    const LENGTH_OFFSET: usize = 9;
    if bytes.len() < LENGTH_OFFSET || bytes[..4] != MAGIC || bytes[8] != DOCUMENT_CHUNK {
        return 0;
    }
    let mut body = 0_u64;
    for (index, byte) in bytes[LENGTH_OFFSET..].iter().take(10).enumerate() {
        body |= u64::from(byte & 0x7f) << (7 * index);
        if byte & 0x80 == 0 {
            return usize::try_from(body)
                .ok()
                .and_then(|body| body.checked_add(LENGTH_OFFSET + index + 1))
                .filter(|end| *end <= bytes.len())
                .unwrap_or(0);
        }
    }
    0
}

fn initial_key_dependencies(
    document: &mut AutoCommit,
    expected_key: &str,
) -> Result<Option<Vec<ChangeHash>>, DocumentError> {
    for change in document.get_changes(&[]) {
        if hub_viewbase::change_ops::operations(&change)
            .iter()
            .any(|op| {
                op.at_root
                    && !op.insert
                    && !op.overwrites
                    && op.key.as_deref() == Some(expected_key)
                    && matches!(
                        &op.action,
                        hub_viewbase::change_ops::RootAction::PutBytes(_)
                            | hub_viewbase::change_ops::RootAction::PutOther
                    )
            })
        {
            return Ok(Some(change.deps().to_vec()));
        }
    }
    Ok(None)
}

fn operation_key(operation_id: OperationId) -> String {
    account_document_operation_key(operation_id)
}

#[cfg(test)]
fn parse_operation_key(key: &str) -> Result<OperationId, RejectedDocumentOperationReason> {
    parse_account_document_operation_key(key)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AppendOutcome {
    Inserted,
    AlreadyPresent,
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

    fn from_schema(document_bytes: usize, counts: AccountDocumentSchemaCounts) -> Self {
        Self {
            document_bytes,
            change_count: counts.change_count,
            automerge_operation_count: counts.operation_count,
            signed_operation_count: counts.signed_operation_count,
            canonical_bytes: counts.canonical_bytes,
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

#[cfg(test)]
mod tests {
    use super::*;
    use hub_core::{
        bounded::BoundedBytes,
        governance::{
            OperationIdBody, ScopeIdBody, SignedOpUnsigned, derive_operation_id, derive_scope_id,
        },
        ids::{AccountId, ManifestId, OperationId},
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
            ext: Default::default(),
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

    /// #6: persisting an append reuses the bytes its validation saved: one whole save.
    #[test]
    fn an_append_and_its_save_serialize_the_document_once() {
        let mut document = document(1);
        let operation = operation(document.descriptor(), 9);
        let start = FULL_SAVES.with(std::cell::Cell::get);
        assert_eq!(
            document.append(&operation).unwrap(),
            AppendOutcome::Inserted
        );
        let bytes = document.save().unwrap();
        assert_eq!(FULL_SAVES.with(std::cell::Cell::get) - start, 1);
        assert_eq!(bytes, document.document.save_nocompress());
        // A later save without a new append serializes afresh.
        document.save().unwrap();
        assert_eq!(FULL_SAVES.with(std::cell::Cell::get) - start, 2);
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
    fn sparse_max_generation_receive_resolves_only_explicit_old_origin() {
        let origin = descriptor();
        let old = operation(&origin, 3);
        let sparse =
            AccountDocumentDescriptor::account_core_generation(origin.account_id, u32::MAX)
                .unwrap();
        for hinted in [false, true] {
            let mut wire = AutoCommit::new();
            let key = if hinted {
                carried_account_document_operation_key(old.unsigned.operation_id, &origin)
            } else {
                operation_key(old.unsigned.operation_id)
            };
            wire.put(
                ROOT,
                key,
                ScalarValue::Bytes(encode_canonical_body(&old).unwrap()),
            )
            .unwrap();
            let changes = wire.get_changes(&[]);
            let message = schema_message(&mut wire, changes);
            let mut receiver =
                SignedOpDocument::create(sparse.clone(), actor(4), DocumentLimits::production())
                    .unwrap();
            let received = receiver.receive_sync_message(&mut State::new(), message, None, false);
            if hinted {
                let received = received.map_err(|failure| failure.error).unwrap();
                assert!(received.validation_work.decoded_changes <= 2);
                assert_eq!(receiver.extract().unwrap().operations, vec![old.clone()]);
            } else {
                let rejected = received.err().unwrap();
                assert_eq!(rejected.processed_changes, 0);
                assert!(matches!(
                    *rejected.error,
                    DocumentError::SchemaViolations { .. }
                ));
            }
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

        assert!(matches!(
            AccountDocumentDescriptor::note(account_id, 1, 0),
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
        let limits =
            DocumentLimits::bounded(16 * 1024 * 1024, 0, 262_144, 16 * 1024 * 1024, 65_536)
                .unwrap();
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
    // These fixtures exercise schema validation, not peer/signature authority.
    // The authenticated sync session tests cover real signed peers.
    fn seed_schema(count: usize) -> (SignedOpDocument, Vec<ChangeHash>) {
        let desc = descriptor();
        let mut raw = AutoCommit::new();
        raw.set_actor(actor(3).automerge_id(&desc));
        let mut first = Vec::new();
        for index in 0..count {
            let signed = schema_operation(&desc, 3, index as u64 + 1);
            raw.put(
                ROOT,
                operation_key(signed.unsigned.operation_id),
                ScalarValue::Bytes(encode_canonical_body(&signed).unwrap()),
            )
            .unwrap();
            raw.commit();
            if index == 0 {
                first = raw.get_heads();
            }
        }
        let bytes = raw.save_nocompress();
        (
            SignedOpDocument::load(desc, actor(3), &bytes, DocumentLimits::production()).unwrap(),
            first,
        )
    }

    fn schema_operation(desc: &AccountDocumentDescriptor, marker: u8, time: u64) -> SignedOp {
        let mut signed = operation(desc, marker);
        signed.unsigned.id_body.account_id = desc.account_id;
        signed.unsigned.id_body.created_at_ms = time;
        signed.unsigned.operation_id = derive_operation_id(&signed.unsigned.id_body).unwrap();
        signed
    }

    fn schema_message(doc: &mut AutoCommit, changes: Vec<automerge::Change>) -> Message {
        Message {
            heads: doc.get_heads(),
            need: Vec::new(),
            have: Vec::new(),
            changes: changes
                .into_iter()
                .map(|change| change.raw_bytes().to_vec())
                .collect::<Vec<_>>()
                .into(),
            flags: None,
            version: automerge::sync::MessageVersion::V1,
        }
    }

    fn cold_oracle(doc: &mut SignedOpDocument) {
        let actors = doc
            .document
            .get_changes_meta(&[])
            .into_iter()
            .map(|change| change.actor.into_owned())
            .collect::<std::collections::BTreeSet<_>>();
        assert_eq!(doc.cache_actor_metadata().unwrap().0, actors.len());
        let extracted = extract_with_catalog(
            &mut doc.document,
            &doc.descriptor,
            doc.limits,
            doc.origin_catalog.as_ref(),
        )
        .unwrap();
        assert!(extracted.rejected.is_empty());
        assert_eq!(doc.metrics.change_count, extracted.change_count);
        assert_eq!(
            doc.metrics.automerge_operation_count,
            extracted.operation_count
        );
        assert_eq!(
            doc.metrics.signed_operation_count,
            extracted.operations.len()
        );
        assert_eq!(doc.metrics.canonical_bytes, extracted.canonical_bytes);
    }

    #[test]
    fn receive_delta_visits_only_new_changes_for_one_and_four_siblings() {
        for siblings in [1_u8, 4] {
            let (mut receiver, _) = seed_schema(1_000);
            let baseline = receiver.save().unwrap();
            for sibling in 0..siblings {
                let mut sender = SignedOpDocument::load(
                    descriptor(),
                    actor(20 + sibling),
                    &baseline,
                    DocumentLimits::production(),
                )
                .unwrap();
                let signed = schema_operation(&descriptor(), 20 + sibling, 2_000 + sibling as u64);
                sender
                    .document
                    .put(
                        ROOT,
                        operation_key(signed.unsigned.operation_id),
                        ScalarValue::Bytes(encode_canonical_body(&signed).unwrap()),
                    )
                    .unwrap();
                sender.document.commit();
                let delta = sender.document.get_last_local_change().unwrap();
                let delta_bytes = delta.raw_bytes().to_vec();
                let message = schema_message(&mut sender.document, vec![delta]);
                let persisted = receiver.metrics().document_bytes;
                let received = receiver
                    .receive_sync_message(&mut State::new(), message, Some(persisted), true)
                    .map_err(|error| error.error)
                    .unwrap();
                assert!(received.document_changed);
                assert!(matches!(
                    received.persist,
                    Some(DocumentPersist::Append(ref chunk))
                        if chunk.as_slice() == delta_bytes.as_slice()
                ));
                assert_eq!(received.serialized_bytes, delta_bytes.len());
                assert_eq!(received.validation_work.full_extractions, 0);
                assert_eq!(received.validation_work.delta_validations, 1);
                assert_eq!(received.validation_work.decoded_changes, 1);
                assert_eq!(received.validation_work.decoded_operations, 1);
                assert_eq!(received.processed_changes, 1);
                cold_oracle(&mut receiver);
            }
            let noop = schema_message(&mut receiver.document, Vec::new());
            let persisted = receiver.metrics().document_bytes;
            let received = receiver
                .receive_sync_message(&mut State::new(), noop, Some(persisted), true)
                .map_err(|error| error.error)
                .unwrap();
            assert!(received.persist.is_none());
            assert_eq!(
                received.validation_work,
                AccountDocumentValidationWork::default()
            );
            assert_eq!(received.serialized_bytes, 0);
        }
    }

    #[test]
    fn counter_gap_and_same_id_variants_match_independent_full_history_oracle() {
        let (mut receiver, first_heads) = seed_schema(1_000);
        let baseline = receiver.save().unwrap();
        let mut lagged = receiver.document.fork_at(&first_heads).unwrap();
        lagged.set_actor(actor(44).automerge_id(&descriptor()));
        let low = schema_operation(&descriptor(), 44, 3_000);
        lagged
            .put(
                ROOT,
                operation_key(low.unsigned.operation_id),
                ScalarValue::Bytes(encode_canonical_body(&low).unwrap()),
            )
            .unwrap();
        lagged.commit();
        let mut sender =
            SignedOpDocument::load(descriptor(), actor(45), &baseline, Default::default()).unwrap();
        sender.document.merge(&mut lagged).unwrap();
        let high = schema_operation(&descriptor(), 45, 3_001);
        sender
            .document
            .put(
                ROOT,
                operation_key(high.unsigned.operation_id),
                ScalarValue::Bytes(encode_canonical_body(&high).unwrap()),
            )
            .unwrap();
        sender.document.commit();
        receiver.merge(&mut sender).unwrap();
        assert_eq!(receiver.last_validation_work.decoded_changes, 2);
        assert_eq!(receiver.last_validation_work.decoded_operations, 2);
        assert_eq!(receiver.last_validation_work.full_extractions, 0);
        cold_oracle(&mut receiver);
        let mut variant = low.clone();
        variant.device_signature = Ed25519Signature::from_bytes([99; 64]);
        receiver.append(&variant).unwrap();
        assert_eq!(receiver.last_validation_work.decoded_operations, 1);
        cold_oracle(&mut receiver);
        assert_eq!(
            receiver
                .extract()
                .unwrap()
                .operations
                .iter()
                .filter(|op| op.unsigned.operation_id == low.unsigned.operation_id)
                .count(),
            2
        );
    }

    #[test]
    fn delta_rejects_delete_overwrite_nested_and_nonbytes_without_replacing_baseline() {
        for mode in 0..4 {
            let (mut receiver, _) = seed_schema(32);
            let bytes = receiver.save().unwrap();
            let heads = receiver.heads();
            let signed = schema_operation(&descriptor(), 3, 1);
            let key = operation_key(signed.unsigned.operation_id);
            let mut hostile =
                SignedOpDocument::load(descriptor(), actor(3), &bytes, Default::default()).unwrap();
            match mode {
                0 => {
                    hostile.document.delete(ROOT, key.as_str()).unwrap();
                }
                1 => {
                    // A byte-identical put is elided by Automerge. Keep the
                    // operation id/key but change its canonical signature bytes
                    // so this fixture really writes over an existing value.
                    let mut overwritten = signed.clone();
                    overwritten.device_signature = Ed25519Signature::from_bytes([98; 64]);
                    assert_ne!(overwritten.device_signature, signed.device_signature);
                    hostile
                        .document
                        .put(
                            ROOT,
                            key.as_str(),
                            ScalarValue::Bytes(encode_canonical_body(&overwritten).unwrap()),
                        )
                        .unwrap();
                }
                2 => {
                    let nested = hostile
                        .document
                        .put_object(ROOT, "nested", automerge::ObjType::Map)
                        .unwrap();
                    hostile
                        .document
                        .put(&nested, key.as_str(), ScalarValue::Bytes(vec![1]))
                        .unwrap();
                }
                _ => {
                    hostile
                        .document
                        .put(ROOT, key.as_str(), "wrong scalar type")
                        .unwrap();
                }
            }
            hostile.document.commit();
            let oracle = hostile.extract().unwrap();
            assert!(!oracle.rejected.is_empty());
            assert!(
                matches!(receiver.merge(&mut hostile), Err(DocumentError::SchemaViolations { count })
                if count == oracle.rejected.len())
            );
            assert_eq!(receiver.last_validation_work.full_extractions, 0);
            assert_eq!(
                receiver.last_validation_work.decoded_operations,
                if mode == 2 { 2 } else { 1 }
            );
            assert_eq!(receiver.heads(), heads);
            assert_eq!(receiver.save().unwrap(), bytes);
        }
    }

    #[test]
    fn aggregate_change_limits_and_deadline_are_checked_before_apply() {
        let (mut receiver, _) = seed_schema(1);
        let heads = receiver.heads();
        let mut sender = receiver.fork_document();
        let mut changes = Vec::new();
        for marker in [90, 91] {
            let signed = schema_operation(&descriptor(), marker, 5_000);
            sender
                .put(
                    ROOT,
                    operation_key(signed.unsigned.operation_id),
                    ScalarValue::Bytes(encode_canonical_body(&signed).unwrap()),
                )
                .unwrap();
            sender.commit();
            changes.push(sender.get_last_local_change().unwrap());
        }
        let message = schema_message(&mut sender, changes);
        let error = receiver
            .receive_sync_message_checked(&mut State::new(), message.clone(), None, false, || {
                Err(DocumentError::WorkDeadline)
            })
            .err()
            .unwrap();
        assert!(matches!(*error.error, DocumentError::WorkDeadline));
        receiver.limits = DocumentLimits::bounded(
            MAX_DOCUMENT_BYTES,
            MAX_CHANGES,
            1,
            MAX_CANONICAL_BYTES,
            MAX_REJECTED_OPERATIONS,
        )
        .unwrap();
        let error = receiver
            .receive_sync_message(&mut State::new(), message, None, false)
            .err()
            .unwrap();
        assert!(matches!(
            *error.error,
            DocumentError::OperationsLimit {
                actual: 2,
                limit: 1
            }
        ));
        assert_eq!(error.processed_changes, 0);
        assert_eq!(receiver.heads(), heads);
    }

    #[test]
    fn new_dependency_validates_previously_queued_malicious_orphan() {
        let (mut receiver, _) = seed_schema(32);
        let original_actors = receiver.cache_actor_metadata().unwrap();
        let mut sender = receiver.fork_document();
        sender.set_actor(actor(55).automerge_id(&descriptor()));
        let added = schema_operation(&descriptor(), 55, 4_000);
        sender
            .put(
                ROOT,
                operation_key(added.unsigned.operation_id),
                ScalarValue::Bytes(encode_canonical_body(&added).unwrap()),
            )
            .unwrap();
        sender.commit();
        let dependency = sender.get_last_local_change().unwrap();
        sender
            .delete(
                ROOT,
                operation_key(schema_operation(&descriptor(), 3, 1).unsigned.operation_id),
            )
            .unwrap();
        sender.commit();
        let malicious = sender.get_last_local_change().unwrap();
        let malicious_bytes = malicious.raw_bytes().to_vec();
        let orphan = schema_message(&mut sender, vec![malicious]);
        let persisted = receiver.save().unwrap();
        let before = receiver.heads();
        let error = receiver
            .receive_sync_message(
                &mut State::new(),
                orphan.clone(),
                Some(persisted.len()),
                true,
            )
            .err()
            .unwrap();
        assert!(matches!(
            *error.error,
            DocumentError::SchemaViolations { .. }
        ));
        assert_eq!(error.processed_changes, 0);
        assert_eq!(receiver.heads(), before);
        // Simulate an orphan persisted by an older build. Post-apply validation
        // must still reject it when its missing dependency arrives.
        receiver
            .document
            .sync()
            .receive_sync_message(&mut State::new(), orphan)
            .unwrap();
        let chunk = malicious_bytes;
        let mut stored = persisted;
        stored.extend_from_slice(&chunk);
        let mut reloaded =
            SignedOpDocument::load(descriptor(), actor(3), &stored, Default::default()).unwrap();
        assert_eq!(reloaded.heads(), receiver.heads());
        cold_oracle(&mut reloaded);
        assert_eq!(receiver.cache_actor_metadata().unwrap(), original_actors);
        let before_heads = receiver.heads();
        let ancestor = schema_message(&mut sender, vec![dependency]);
        let persisted = receiver.metrics().document_bytes;
        let error = receiver
            .receive_sync_message(&mut State::new(), ancestor, Some(persisted), true)
            .err()
            .unwrap();
        assert!(matches!(
            *error.error,
            DocumentError::SchemaViolations { count: 1 }
        ));
        assert_eq!(error.validation_work.decoded_changes, 2);
        assert_eq!(error.validation_work.decoded_operations, 2);
        assert_eq!(receiver.metrics.change_count, 32);
        assert_eq!(receiver.cache_actor_metadata().unwrap(), original_actors);
        // In-place receive leaves the rejected changes in the document, which
        // callers discard. The stale certificate cannot vouch for them: any
        // later validation of this object falls back to the full history.
        assert_ne!(receiver.heads(), before_heads);
        let polluted = receiver.fork_document();
        assert!(matches!(
            receiver.validate_candidate(polluted),
            Err(DocumentError::SchemaViolations { count: 1 })
        ));
        assert_eq!(receiver.last_validation_work.full_fallbacks, 1);
    }

    #[test]
    fn descriptor_change_cannot_reuse_an_old_schema_certificate() {
        let (mut receiver, _) = seed_schema(4);
        receiver.descriptor =
            AccountDocumentDescriptor::account_core(AccountId::from_bytes([2; 32])).unwrap();
        let candidate = receiver.fork_document();
        assert!(matches!(
            receiver.validate_candidate(candidate),
            Err(DocumentError::SchemaViolations { count: 4 })
        ));
        assert_eq!(receiver.last_validation_work.full_fallbacks, 1);
        assert_eq!(receiver.last_validation_work.decoded_operations, 4);
    }

    #[test]
    fn heads_catalog_and_limits_drift_recheck_the_entire_candidate() {
        let (mut receiver, _) = seed_schema(32);
        receiver.origin_catalog = Some(DocumentCatalog::new(descriptor().account_id, &[]).unwrap());
        receiver
            .append(&schema_operation(&descriptor(), 61, 5_000))
            .unwrap();
        assert_eq!(receiver.last_validation_work.full_fallbacks, 1);
        assert_eq!(receiver.last_validation_work.decoded_operations, 33);
        let direct = schema_operation(&descriptor(), 62, 5_001);
        receiver
            .document
            .put(
                ROOT,
                operation_key(direct.unsigned.operation_id),
                ScalarValue::Bytes(encode_canonical_body(&direct).unwrap()),
            )
            .unwrap();
        receiver.document.commit();
        receiver
            .append(&schema_operation(&descriptor(), 63, 5_002))
            .unwrap();
        assert_eq!(receiver.last_validation_work.full_fallbacks, 1);
        assert_eq!(receiver.last_validation_work.decoded_operations, 35);
        cold_oracle(&mut receiver);
        receiver.limits =
            DocumentLimits::bounded(16 * 1024 * 1024, 35, 262_144, 16 * 1024 * 1024, 65_536)
                .unwrap();
        assert!(matches!(
            receiver.append(&schema_operation(&descriptor(), 64, 5_003)),
            Err(DocumentError::ChangesLimit {
                actual: 36,
                limit: 35
            })
        ));
        assert_eq!(receiver.last_validation_work.full_fallbacks, 1);
        assert_eq!(receiver.metrics.change_count, 35);
    }

    fn sender_delta(sender: &mut SignedOpDocument, marker: u8, time: u64) -> (Message, Vec<u8>) {
        let signed = schema_operation(&descriptor(), marker, time);
        sender
            .document
            .put(
                ROOT,
                operation_key(signed.unsigned.operation_id),
                ScalarValue::Bytes(encode_canonical_body(&signed).unwrap()),
            )
            .unwrap();
        sender.document.commit();
        let delta = sender.document.get_last_local_change().unwrap();
        let bytes = delta.raw_bytes().to_vec();
        (schema_message(&mut sender.document, vec![delta]), bytes)
    }

    #[test]
    fn received_delta_persists_bytes_independent_of_history_and_reloads() {
        let mut serialized = Vec::new();
        for history in [1_000, 10_000] {
            let (mut receiver, _) = seed_schema(history);
            let baseline = receiver.save().unwrap();
            assert_eq!(leading_document_chunk_len(&baseline), baseline.len());
            let mut sender =
                SignedOpDocument::load(descriptor(), actor(70), &baseline, Default::default())
                    .unwrap();
            let (message, delta) = sender_delta(&mut sender, 70, 7_000);
            let received = receiver
                .receive_sync_message(&mut State::new(), message, Some(baseline.len()), true)
                .map_err(|error| error.error)
                .unwrap();
            assert_eq!(received.validation_work.decoded_changes, 1);
            assert_eq!(received.validation_work.full_extractions, 0);
            let Some(DocumentPersist::Append(chunk)) = received.persist else {
                panic!("a small delta appends to the stored payload");
            };
            assert_eq!(chunk, delta);
            assert_eq!(received.serialized_bytes, chunk.len());
            assert_eq!(
                receiver.metrics().document_bytes,
                baseline.len() + chunk.len()
            );
            serialized.push(received.serialized_bytes);
            let mut stored = baseline.clone();
            stored.extend_from_slice(&chunk);
            // Startup reads the appended layout like a full save.
            let mut reloaded =
                SignedOpDocument::load(descriptor(), actor(3), &stored, Default::default())
                    .unwrap();
            assert_eq!(reloaded.compact_bytes, baseline.len());
            assert_eq!(reloaded.heads(), receiver.heads());
            assert_eq!(reloaded.extract().unwrap(), receiver.extract().unwrap());
            cold_oracle(&mut reloaded);
            cold_oracle(&mut receiver);
        }
        assert_eq!(serialized[0], serialized[1]);
    }

    #[test]
    fn appended_tail_compacts_within_its_bound() {
        let (mut receiver, _) = seed_schema(32);
        let baseline = receiver.save().unwrap();
        let mut stored = baseline.clone();
        let mut sender =
            SignedOpDocument::load(descriptor(), actor(71), &baseline, Default::default()).unwrap();
        let mut appended = 0;
        let mut compacted = false;
        for time in 0..1_000 {
            let (message, delta) = sender_delta(&mut sender, 71, 8_000 + time);
            let received = receiver
                .receive_sync_message(&mut State::new(), message, Some(stored.len()), true)
                .map_err(|error| error.error)
                .unwrap();
            match received.persist {
                Some(DocumentPersist::Append(chunk)) => {
                    stored.extend_from_slice(&chunk);
                    appended += 1;
                    let tail = stored.len() - baseline.len();
                    assert!(tail <= baseline.len().max(MIN_COMPACTION_TAIL_BYTES));
                }
                Some(DocumentPersist::Replace(full)) => {
                    let tail = stored.len() + delta.len() - baseline.len();
                    assert!(tail > baseline.len().max(MIN_COMPACTION_TAIL_BYTES));
                    assert_eq!(leading_document_chunk_len(&full), full.len());
                    assert_eq!(receiver.compact_bytes, full.len());
                    assert_eq!(receiver.metrics().document_bytes, full.len());
                    assert!(full.len() < stored.len());
                    stored = full;
                    compacted = true;
                    break;
                }
                None => panic!("every delta changes the document"),
            }
        }
        assert!(compacted && appended > 1);
        let mut reloaded =
            SignedOpDocument::load(descriptor(), actor(3), &stored, Default::default()).unwrap();
        assert_eq!(reloaded.heads(), receiver.heads());
        cold_oracle(&mut reloaded);
    }

    #[test]
    fn malformed_delta_is_rejected_before_apply_and_unstored_document_is_saved() {
        let (mut receiver, _) = seed_schema(4);
        let baseline = receiver.save().unwrap();
        let mut sender =
            SignedOpDocument::load(descriptor(), actor(72), &baseline, Default::default()).unwrap();
        let (mut message, delta) = sender_delta(&mut sender, 72, 9_000);
        let before = receiver.heads();
        let mut chunks = vec![delta];
        chunks.push(vec![0xff; 8]);
        message.changes = chunks.into();
        assert!(
            receiver
                .receive_sync_message(&mut State::new(), message, Some(baseline.len()), true)
                .is_err()
        );
        assert_eq!(receiver.heads(), before);
        let (mut message, mut corrupt) = sender_delta(&mut sender, 72, 9_001);
        corrupt[4] ^= 0xff;
        message.changes = vec![corrupt].into();
        assert!(
            receiver
                .receive_sync_message(&mut State::new(), message, Some(baseline.len()), true)
                .is_err()
        );
        assert_eq!(receiver.heads(), before);

        let mut fresh = document(73);
        let empty = schema_message(&mut fresh.document, Vec::new());
        let created = fresh
            .receive_sync_message(&mut State::new(), empty, None, false)
            .map_err(|error| error.error)
            .unwrap();
        assert!(!created.document_changed);
        assert!(matches!(created.persist, Some(DocumentPersist::Replace(_))));
    }

    #[test]
    fn actor_stamp_tracks_new_empty_changes_and_preserves_fork_isolation() {
        let (mut receiver, _) = seed_schema(32);
        let original = receiver.schema_stamp.clone().unwrap();
        let original_metadata = original.actor_metadata();
        let added_actor = automerge::ActorId::from(vec![97; 4_096]);
        let mut candidate = receiver.fork_document();
        candidate.set_actor(added_actor.clone());
        candidate.empty_change(automerge::transaction::CommitOptions::default());
        receiver.validate_candidate(candidate).unwrap();
        let grown = receiver.cache_actor_metadata().unwrap();
        assert_eq!(grown.0, original_metadata.0 + 1);
        assert!(grown.1 >= original_metadata.1.saturating_add(8_192));
        assert_eq!(original.actor_metadata(), original_metadata);
        assert_eq!(receiver.last_validation_work.decoded_changes, 1);
        assert_eq!(receiver.last_validation_work.decoded_operations, 0);
        cold_oracle(&mut receiver);

        let mut same_actor = receiver.fork_document();
        same_actor.set_actor(added_actor);
        same_actor.empty_change(automerge::transaction::CommitOptions::default());
        receiver.validate_candidate(same_actor).unwrap();
        assert_eq!(receiver.cache_actor_metadata().unwrap(), grown);
        cold_oracle(&mut receiver);

        let mut rejected = receiver.fork_document();
        rejected.set_actor(automerge::ActorId::from(vec![96; 4_096]));
        rejected
            .put(ROOT, "invalid-root-schema", "not signed bytes")
            .unwrap();
        rejected.commit();
        assert!(matches!(
            receiver.validate_candidate(rejected),
            Err(DocumentError::SchemaViolations { .. })
        ));
        assert_eq!(receiver.cache_actor_metadata().unwrap(), grown);
        assert_eq!(original.actor_metadata(), original_metadata);
    }

    const SIGNED_OP_DOCUMENT_SAVE: &str =
        "0dc7bc23b12f57aa291bc274e81ee4d9158ce16743ae53b10fadc5976d4f8abe";

    struct FixedEntropy(u8);

    impl hub_crypto::EntropySource for FixedEntropy {
        fn fill(&mut self, destination: &mut [u8]) -> Result<(), hub_crypto::EntropyError> {
            destination.fill(self.0);
            self.0 = self.0.wrapping_add(1);
            Ok(())
        }
    }

    fn signed_operation(
        descriptor: &AccountDocumentDescriptor,
        device: &hub_crypto::DeviceKeyBundle,
        source_seq: u64,
        previous_operation_id: Option<OperationId>,
        marker: u8,
    ) -> SignedOp {
        let id_body = OperationIdBody {
            ext: Default::default(),
            version: WireVersion::new(),
            account_id: descriptor.account_id,
            scope_id: descriptor.body.scope_id,
            document_id: descriptor.document_id,
            author_device_id: device.device_id(),
            author_device_generation: device.generation(),
            author_manifest_id: ManifestId::from_bytes([2; 32]),
            source_seq,
            previous_operation_id,
            created_at_ms: u64::from(marker),
            carrier_kind: DeviceOperationKind::DOMAIN_OPERATION,
            schema_version: 1,
            payload: hub_core::governance::DomainOperationPayload::new(vec![marker]).unwrap(),
        };
        device
            .sign_operation(SignedOpUnsigned {
                version: WireVersion::new(),
                operation_id: derive_operation_id(&id_body).unwrap(),
                id_body,
            })
            .unwrap()
    }

    #[test]
    fn signed_op_document_save_is_pinned() {
        let device = hub_crypto::DeviceKeyBundle::generate(1, &mut FixedEntropy(40)).unwrap();
        let actor = DocumentActor::new(device.device_id(), device.generation()).unwrap();
        let descriptor = descriptor();
        let mut document =
            SignedOpDocument::create(descriptor.clone(), actor, DocumentLimits::production())
                .unwrap();
        let first = signed_operation(&descriptor, &device, 1, None, 41);
        let second = signed_operation(
            &descriptor,
            &device,
            2,
            Some(first.unsigned.operation_id),
            42,
        );
        for operation in [&first, &second] {
            document.append(operation).unwrap();
        }
        let bytes = document.save().unwrap();
        let actual = blake3::hash(&bytes).to_hex().to_string();
        println!("SIGNED_OP_DOCUMENT_SAVE={actual}");
        assert_eq!(actual, SIGNED_OP_DOCUMENT_SAVE);
    }
}
