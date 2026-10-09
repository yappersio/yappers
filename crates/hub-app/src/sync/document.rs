use automerge::{
    ActorId, AutoCommit, ChangeHash, ROOT, ReadDoc, ScalarValue,
    legacy::{Key, ObjectId, OpType},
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
    DocumentCatalog, account_document::extract_account_document_history_with_catalog,
    account_document_operation_key, extract_account_document_history,
    extract_saved_account_document,
};

use hub_viewbase::account_document::{
    AccountDocumentSchemaCounts, AccountDocumentValidationWork, VerifiedAccountDocumentSchema,
    validate_account_document_delta, verify_account_document_schema,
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

pub struct SignedOpDocument {
    descriptor: AccountDocumentDescriptor,
    actor: DocumentActor,
    limits: DocumentLimits,
    document: AutoCommit,
    metrics: DocumentMetrics,
    // Explicit preparation only; ordinary load/create/registry paths remain legacy.
    origin_catalog: Option<DocumentCatalog>,
    schema_stamp: Option<VerifiedAccountDocumentSchema>,
    last_validation_work: AccountDocumentValidationWork,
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
        })
    }

    pub fn load(
        descriptor: AccountDocumentDescriptor,
        actor: DocumentActor,
        bytes: &[u8],
        limits: DocumentLimits,
    ) -> Result<Self, DocumentError> {
        Self::load_inner(descriptor, actor, bytes, limits, None)
    }

    /// Shape validation only, for an in-memory staged generation. This grants no
    /// authority; rotation_preparation must accept its signed checkpoint before use.
    #[allow(dead_code)]
    pub(crate) fn create_with_catalog(
        descriptor: AccountDocumentDescriptor,
        actor: DocumentActor,
        limits: DocumentLimits,
        catalog: DocumentCatalog,
    ) -> Result<Self, DocumentError> {
        validate_rotation_catalog(&descriptor, &catalog)?;
        let mut staged = Self::create(descriptor, actor, limits)?;
        staged.origin_catalog = Some(catalog);
        Ok(staged)
    }

    #[allow(dead_code)]
    pub(crate) fn load_with_catalog(
        descriptor: AccountDocumentDescriptor,
        actor: DocumentActor,
        bytes: &[u8],
        limits: DocumentLimits,
        catalog: DocumentCatalog,
    ) -> Result<Self, DocumentError> {
        validate_rotation_catalog(&descriptor, &catalog)?;
        Self::load_inner(descriptor, actor, bytes, limits, Some(catalog))
    }

    fn load_inner(
        descriptor: AccountDocumentDescriptor,
        actor: DocumentActor,
        bytes: &[u8],
        limits: DocumentLimits,
        origin_catalog: Option<DocumentCatalog>,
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
            origin_catalog,
            schema_stamp: None,
            last_validation_work: AccountDocumentValidationWork::default(),
        };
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

    pub(super) const fn limits(&self) -> DocumentLimits {
        self.limits
    }

    pub fn heads(&mut self) -> Vec<ChangeHash> {
        self.document.get_heads()
    }

    pub fn save(&mut self) -> Result<Vec<u8>, DocumentError> {
        let bytes = self.document.save_nocompress();
        if bytes.len() > self.limits.max_document_bytes() {
            return Err(DocumentError::DocumentBytesLimit {
                actual: bytes.len(),
                limit: self.limits.max_document_bytes(),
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
        self.last_validation_work = AccountDocumentValidationWork::default();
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
        self.validate_candidate(candidate)?;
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

    pub(super) fn cache_actor_count(&mut self) -> usize {
        self.document
            .get_changes_meta(&[])
            .iter()
            .map(|change| change.actor.as_ref())
            .collect::<std::collections::BTreeSet<_>>()
            .len()
    }

    pub(super) fn fork_candidate(&mut self) -> Self {
        Self {
            descriptor: self.descriptor.clone(),
            actor: self.actor.clone(),
            limits: self.limits,
            document: self.fork_document(),
            metrics: self.metrics,
            origin_catalog: self.origin_catalog.clone(),
            schema_stamp: self.schema_stamp.clone(),
            last_validation_work: AccountDocumentValidationWork::default(),
        }
    }

    pub(super) fn generate_sync_message(&mut self, state: &mut State) -> Option<Message> {
        self.document.sync().generate_sync_message(state)
    }

    pub(super) fn receive_sync_message(
        &mut self,
        state: &mut State,
        message: Message,
        allow_state_only: bool,
    ) -> Result<CandidateReceive, CandidateReceiveError> {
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
                document_changed: false,
                metrics: self.metrics,
                bytes: Vec::new(),
                serialized_bytes: 0,
                full_extracted_changes: None,
                validation_work: AccountDocumentValidationWork::default(),
            });
        }
        let before_bytes = self.document.save_nocompress();
        let mut candidate = self.fork_document();
        let before_heads = self.document.get_heads();
        let received = candidate.sync().receive_sync_message(state, message);
        let processed_changes = candidate.get_changes_meta(&before_heads).len();
        if let Err(error) = received {
            return Err(CandidateReceiveError {
                processed_changes,
                validation_work: AccountDocumentValidationWork::default(),
                error: Box::new(DocumentError::Automerge(error)),
            });
        }
        let validated =
            self.validate_candidate(candidate)
                .map_err(|error| CandidateReceiveError {
                    processed_changes,
                    validation_work: self.last_validation_work,
                    error: Box::new(error),
                })?;
        Ok(CandidateReceive {
            processed_changes,
            document_changed: before_bytes != validated.bytes,
            serialized_bytes: before_bytes.len().saturating_add(validated.bytes.len()),
            full_extracted_changes: (self.last_validation_work.full_extractions > 0)
                .then_some(self.last_validation_work.decoded_changes as usize),
            validation_work: self.last_validation_work,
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
        let mut work = AccountDocumentValidationWork::default();
        let validated = match self.schema_stamp.as_ref() {
            Some(schema) => validate_account_document_delta(
                schema,
                &mut self.document,
                &mut candidate,
                &self.descriptor,
                self.limits,
                self.origin_catalog.as_ref(),
                &mut work,
            ),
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
        let bytes = candidate.save_nocompress();
        if bytes.len() > self.limits.max_document_bytes() {
            return Err(DocumentError::DocumentBytesLimit {
                actual: bytes.len(),
                limit: self.limits.max_document_bytes(),
            });
        }
        let metrics = DocumentMetrics::from_schema(bytes.len(), schema.counts());
        self.document = candidate;
        self.metrics = metrics;
        self.schema_stamp = Some(schema);
        Ok(ValidatedCandidate { metrics, bytes })
    }

    fn validate_operation_descriptor(&self, operation: &SignedOp) -> Result<(), DocumentError> {
        let body = &operation.unsigned.id_body;
        let carried = self.origin_catalog.as_ref().is_some_and(|catalog| {
            catalog.descriptor(body.document_id).is_some_and(|origin| {
                origin.document_kind == hub_core::wire::DocumentKind::ACCOUNT_CORE
                    && origin.partition == 0
                    && origin.scope_id == self.descriptor.body.scope_id
                    && origin.generation > 0
                    && origin.generation <= self.descriptor.body.generation
            })
        });
        if body.account_id != self.descriptor.account_id
            || (body.document_id != self.descriptor.document_id && !carried)
            || body.scope_id != self.descriptor.body.scope_id
        {
            return Err(DocumentError::OperationDescriptorMismatch);
        }
        Ok(())
    }
}

fn validate_rotation_catalog(
    descriptor: &AccountDocumentDescriptor,
    catalog: &DocumentCatalog,
) -> Result<(), DocumentError> {
    descriptor.validate()?;
    if descriptor.body.document_kind != hub_core::wire::DocumentKind::ACCOUNT_CORE
        || descriptor.body.partition != 0
        || descriptor.body.generation < 2
        || catalog.account_id() != descriptor.account_id
        || catalog.descriptor(descriptor.document_id) != Some(&descriptor.body)
    {
        return Err(DocumentError::OperationDescriptorMismatch);
    }
    Ok(())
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
    pub(super) serialized_bytes: usize,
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
    // The authenticated session matrix below separately covers real signed peers.
    fn r03_seed_schema(count: usize) -> (SignedOpDocument, Vec<ChangeHash>) {
        let desc = descriptor();
        let mut raw = AutoCommit::new();
        raw.set_actor(actor(3).automerge_id(&desc));
        let mut first = Vec::new();
        for index in 0..count {
            let signed = r03_schema_operation(&desc, 3, index as u64 + 1);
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

    fn r03_schema_operation(desc: &AccountDocumentDescriptor, marker: u8, time: u64) -> SignedOp {
        let mut signed = operation(desc, marker);
        signed.unsigned.id_body.account_id = desc.account_id;
        signed.unsigned.id_body.created_at_ms = time;
        signed.unsigned.operation_id = derive_operation_id(&signed.unsigned.id_body).unwrap();
        signed
    }

    fn r03_schema_message(doc: &mut AutoCommit, changes: Vec<automerge::Change>) -> Message {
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

    fn r03_cold_oracle(doc: &mut SignedOpDocument) {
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
    fn r03_actual_receive_delta_visits_only_new_changes_for_one_and_four_siblings() {
        for siblings in [1_u8, 4] {
            let (mut receiver, _) = r03_seed_schema(1_000);
            let baseline = receiver.save().unwrap();
            for sibling in 0..siblings {
                let mut sender = SignedOpDocument::load(
                    descriptor(),
                    actor(20 + sibling),
                    &baseline,
                    DocumentLimits::production(),
                )
                .unwrap();
                let signed =
                    r03_schema_operation(&descriptor(), 20 + sibling, 2_000 + sibling as u64);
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
                let message = r03_schema_message(&mut sender.document, vec![delta]);
                let received = receiver
                    .receive_sync_message(&mut State::new(), message, true)
                    .map_err(|error| error.error)
                    .unwrap();
                assert_eq!(received.validation_work.full_extractions, 0);
                assert_eq!(received.validation_work.delta_validations, 1);
                assert_eq!(received.validation_work.decoded_changes, 1);
                assert_eq!(received.validation_work.decoded_operations, 1);
                assert_eq!(received.processed_changes, 1);
                r03_cold_oracle(&mut receiver);
            }
            let noop = r03_schema_message(&mut receiver.document, Vec::new());
            let received = receiver
                .receive_sync_message(&mut State::new(), noop, true)
                .map_err(|error| error.error)
                .unwrap();
            assert_eq!(
                received.validation_work,
                AccountDocumentValidationWork::default()
            );
            assert_eq!(received.serialized_bytes, 0);
        }
    }

    #[test]
    fn r03_counter_gap_and_same_id_variants_match_independent_full_history_oracle() {
        let (mut receiver, first_heads) = r03_seed_schema(1_000);
        let baseline = receiver.save().unwrap();
        let mut lagged = receiver.document.fork_at(&first_heads).unwrap();
        lagged.set_actor(actor(44).automerge_id(&descriptor()));
        let low = r03_schema_operation(&descriptor(), 44, 3_000);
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
        let high = r03_schema_operation(&descriptor(), 45, 3_001);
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
        r03_cold_oracle(&mut receiver);
        let mut variant = low.clone();
        variant.device_signature = Ed25519Signature::from_bytes([99; 64]);
        receiver.append(&variant).unwrap();
        assert_eq!(receiver.last_validation_work.decoded_operations, 1);
        r03_cold_oracle(&mut receiver);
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
    fn r03_delta_rejects_delete_overwrite_nested_and_nonbytes_without_replacing_baseline() {
        for mode in 0..4 {
            let (mut receiver, _) = r03_seed_schema(32);
            let bytes = receiver.save().unwrap();
            let heads = receiver.heads();
            let signed = r03_schema_operation(&descriptor(), 3, 1);
            let key = operation_key(signed.unsigned.operation_id);
            let mut hostile = receiver.fork_candidate();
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
    fn r03_new_dependency_validates_previously_queued_malicious_orphan() {
        let (mut receiver, _) = r03_seed_schema(32);
        let mut sender = receiver.fork_document();
        sender.set_actor(actor(55).automerge_id(&descriptor()));
        let added = r03_schema_operation(&descriptor(), 55, 4_000);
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
                operation_key(
                    r03_schema_operation(&descriptor(), 3, 1)
                        .unsigned
                        .operation_id,
                ),
            )
            .unwrap();
        sender.commit();
        let malicious = sender.get_last_local_change().unwrap();
        let orphan = r03_schema_message(&mut sender, vec![malicious]);
        let queued = receiver
            .receive_sync_message(&mut State::new(), orphan, true)
            .map_err(|error| error.error)
            .unwrap();
        assert_eq!(queued.processed_changes, 0);
        assert_eq!(queued.validation_work.decoded_operations, 0);
        let before_heads = receiver.heads();
        let ancestor = r03_schema_message(&mut sender, vec![dependency]);
        let error = receiver
            .receive_sync_message(&mut State::new(), ancestor, true)
            .err()
            .unwrap();
        assert!(matches!(
            *error.error,
            DocumentError::SchemaViolations { count: 1 }
        ));
        assert_eq!(error.validation_work.decoded_changes, 2);
        assert_eq!(error.validation_work.decoded_operations, 2);
        assert_eq!(receiver.heads(), before_heads);
        assert_eq!(receiver.metrics.change_count, 32);
    }

    #[test]
    fn r03_descriptor_change_cannot_reuse_an_old_schema_certificate() {
        let (mut receiver, _) = r03_seed_schema(4);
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
    fn r03_heads_catalog_and_limits_drift_recheck_the_entire_candidate() {
        let (mut receiver, _) = r03_seed_schema(32);
        receiver.origin_catalog = Some(DocumentCatalog::new(descriptor().account_id, &[]).unwrap());
        receiver
            .append(&r03_schema_operation(&descriptor(), 61, 5_000))
            .unwrap();
        assert_eq!(receiver.last_validation_work.full_fallbacks, 1);
        assert_eq!(receiver.last_validation_work.decoded_operations, 33);
        let direct = r03_schema_operation(&descriptor(), 62, 5_001);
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
            .append(&r03_schema_operation(&descriptor(), 63, 5_002))
            .unwrap();
        assert_eq!(receiver.last_validation_work.full_fallbacks, 1);
        assert_eq!(receiver.last_validation_work.decoded_operations, 35);
        r03_cold_oracle(&mut receiver);
        receiver.limits =
            DocumentLimits::bounded(16 * 1024 * 1024, 35, 262_144, 16 * 1024 * 1024, 65_536)
                .unwrap();
        assert!(matches!(
            receiver.append(&r03_schema_operation(&descriptor(), 64, 5_003)),
            Err(DocumentError::ChangesLimit {
                actual: 36,
                limit: 35
            })
        ));
        assert_eq!(receiver.last_validation_work.full_fallbacks, 1);
        assert_eq!(receiver.metrics.change_count, 35);
    }
}
