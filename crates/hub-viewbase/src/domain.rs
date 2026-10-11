use std::collections::{BTreeMap, BTreeSet};

use hub_core::{
    codec::decode_canonical_body,
    domain::{
        AccountCheckpoint, AccountContactBlocked, AccountContactUnblocked, AccountOperationPayload,
        AccountRequestExpired, AccountRequestIgnored, ContactAccepted, ContactRemoved,
        ContactRequested, DeviceFeatures, ProfileSet, RequestWithdrawn, SpaceDirectoryJoined,
        SpaceDirectoryLeft,
    },
    governance::{DocumentIdBody, ScopeIdBody, derive_document_id, derive_scope_id},
    ids::{AccountId, DeviceId, DocumentId, OperationId, ScopeId},
    wire::{AccountOperationKind, DeviceOperationKind, DocumentKind, WireVersion},
};

use crate::source::AcceptedSourceOperation;

pub const MAX_DOCUMENT_DESCRIPTORS: usize = 4_096;

/// The account's document descriptors. Its newest account-core generation also stands for every
/// earlier one (P-ACCOUNT-LOG AL6 B1): a rotated generation carries original operations that
/// name earlier generations, whose documents may be detached. Those descriptors follow from the
/// account alone and are derived on first use.
#[derive(Clone, Debug)]
pub struct DocumentCatalog {
    account_id: AccountId,
    scope_id: ScopeId,
    descriptors: BTreeMap<DocumentId, DocumentIdBody>,
    newest_core: u32,
    earlier_cores: Option<std::sync::OnceLock<BTreeMap<DocumentId, DocumentIdBody>>>,
}

impl PartialEq for DocumentCatalog {
    fn eq(&self, other: &Self) -> bool {
        self.account_id == other.account_id
            && self.descriptors == other.descriptors
            && self.earlier_cores.is_some() == other.earlier_cores.is_some()
    }
}

impl Eq for DocumentCatalog {}

impl DocumentCatalog {
    pub fn new(
        account_id: AccountId,
        descriptors: &[DocumentIdBody],
    ) -> Result<Self, DocumentCatalogError> {
        enforce_descriptor_limit(descriptors.len())?;
        let expected_scope = derive_scope_id(&ScopeIdBody::account(account_id))
            .map_err(|_| DocumentCatalogError::Encoding)?;
        let mut catalog = BTreeMap::new();
        let mut newest_core = 1;
        for descriptor in descriptors {
            if descriptor.scope_id != expected_scope || descriptor.generation == 0 {
                return Err(DocumentCatalogError::WrongAccountOrGeneration);
            }
            let document_id =
                derive_document_id(descriptor).map_err(|_| DocumentCatalogError::Encoding)?;
            if let Some(existing) = catalog.insert(document_id, descriptor.clone())
                && existing != *descriptor
            {
                return Err(DocumentCatalogError::IdentifierCollision);
            }
            if descriptor.document_kind == DocumentKind::ACCOUNT_CORE && descriptor.partition == 0 {
                newest_core = newest_core.max(descriptor.generation);
            }
        }
        Ok(Self {
            account_id,
            scope_id: expected_scope,
            descriptors: catalog,
            newest_core,
            earlier_cores: Some(std::sync::OnceLock::new()),
        })
    }

    /// A bounded catalog of explicit descriptors only. In particular, a sparse core generation
    /// never infers any preceding generations. Backup validation uses this after validating
    /// each descriptor against its account and matching the original signed document identity.
    pub fn new_without_inferred_generations(
        account_id: AccountId,
        descriptors: &[DocumentIdBody],
    ) -> Result<Self, DocumentCatalogError> {
        enforce_descriptor_limit(descriptors.len())?;
        for body in descriptors {
            crate::account_document::AccountDocumentDescriptor::new(account_id, body.clone())
                .map_err(|_| DocumentCatalogError::InvalidDescriptor)?;
        }
        let mut catalog = Self::new(account_id, descriptors)?;
        catalog.earlier_cores = None;
        Ok(catalog)
    }

    #[must_use]
    pub fn account_id(&self) -> AccountId {
        self.account_id
    }

    #[must_use]
    pub fn descriptor(&self, document_id: DocumentId) -> Option<&DocumentIdBody> {
        self.descriptors
            .get(&document_id)
            .or_else(|| self.earlier_cores()?.get(&document_id))
    }

    /// The newest account-core generation the catalog lists, or one.
    #[must_use]
    pub fn newest_core_generation(&self) -> u32 {
        self.newest_core
    }

    fn earlier_cores(&self) -> Option<&BTreeMap<DocumentId, DocumentIdBody>> {
        Some(self.earlier_cores.as_ref()?.get_or_init(|| {
            (1..=self.newest_core)
                .filter_map(|generation| {
                    let body = DocumentIdBody {
                        version: WireVersion::new(),
                        scope_id: self.scope_id,
                        document_kind: DocumentKind::ACCOUNT_CORE,
                        partition: 0,
                        generation,
                    };
                    let document_id = derive_document_id(&body).ok()?;
                    (!self.descriptors.contains_key(&document_id)).then_some((document_id, body))
                })
                .collect()
        }))
    }
}

fn enforce_descriptor_limit(actual: usize) -> Result<(), DocumentCatalogError> {
    if actual > MAX_DOCUMENT_DESCRIPTORS {
        return Err(DocumentCatalogError::QuotaExceeded {
            actual,
            limit: MAX_DOCUMENT_DESCRIPTORS,
        });
    }
    Ok(())
}

#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum DocumentCatalogError {
    #[error("document descriptor count exceeds limit: {actual} > {limit}")]
    QuotaExceeded { actual: usize, limit: usize },
    #[error("document descriptor belongs to another account or has zero generation")]
    WrongAccountOrGeneration,
    #[error("document descriptor identifier encoding failed")]
    Encoding,
    #[error("different document descriptors derived the same identifier")]
    IdentifierCollision,
    #[error("document descriptor is malformed")]
    InvalidDescriptor,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DecodedDomainBody {
    ProfileSet(ProfileSet),
    ContactRequested(ContactRequested),
    ContactAccepted(ContactAccepted),
    RequestIgnored(AccountRequestIgnored),
    ContactBlocked(AccountContactBlocked),
    ContactUnblocked(AccountContactUnblocked),
    RequestWithdrawn(RequestWithdrawn),
    RequestExpired(AccountRequestExpired),
    ContactRemoved(ContactRemoved),
    SpaceDirectoryJoined(SpaceDirectoryJoined),
    SpaceDirectoryLeft(SpaceDirectoryLeft),
    AccountCheckpoint(AccountCheckpoint),
    DeviceFeatures(DeviceFeatures),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DecodedDomainOperation {
    operation: hub_core::governance::SignedOp,
    /// The operation's chain predecessor among the accepted operations of its selector: its
    /// signed predecessor, or, over pruned activity operations, the nearest kept one below.
    chain_previous: Option<OperationId>,
    payload: AccountOperationPayload,
    document_descriptor: DocumentIdBody,
    body: DecodedDomainBody,
    /// Verified carried current nodes may omit covered, superseded ancestry.
    causal_anchor: Option<Box<[OperationId]>>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CausalDomainNode {
    operation_id: OperationId,
    account_id: AccountId,
    previous_operation_id: Option<OperationId>,
    causal_parents: Box<[OperationId]>,
}

impl CausalDomainNode {
    pub(crate) fn from_decoded(operation: &DecodedDomainOperation) -> Self {
        let signed = operation.operation();
        Self {
            operation_id: signed.unsigned.operation_id,
            account_id: signed.unsigned.id_body.account_id,
            previous_operation_id: operation.chain_previous,
            causal_parents: operation
                .causal_anchor
                .as_deref()
                .unwrap_or(operation.payload().causal_parents.as_slice())
                .to_vec()
                .into_boxed_slice(),
        }
    }

    #[must_use]
    pub fn operation_id(&self) -> OperationId {
        self.operation_id
    }

    #[must_use]
    pub fn account_id(&self) -> AccountId {
        self.account_id
    }

    #[must_use]
    pub fn previous_operation_id(&self) -> Option<OperationId> {
        self.previous_operation_id
    }

    #[must_use]
    pub fn causal_parents(&self) -> &[OperationId] {
        &self.causal_parents
    }

    pub fn edges(&self) -> impl Iterator<Item = OperationId> + '_ {
        self.previous_operation_id
            .into_iter()
            .chain(self.causal_parents.iter().copied())
    }
    pub(crate) fn anchor_at_checkpoint(&mut self, current: &BTreeSet<OperationId>) {
        self.previous_operation_id = self.previous_operation_id.filter(|id| current.contains(id));
        self.causal_parents = self
            .causal_parents
            .iter()
            .copied()
            .filter(|id| current.contains(id))
            .collect::<Vec<_>>()
            .into_boxed_slice();
    }
}

impl DecodedDomainOperation {
    pub(crate) fn anchor_at_checkpoint(&mut self, current: &BTreeSet<OperationId>) {
        self.chain_previous = self.chain_previous.filter(|id| current.contains(id));
        self.causal_anchor = Some(
            self.payload
                .causal_parents
                .as_slice()
                .iter()
                .copied()
                .filter(|id| current.contains(id))
                .collect::<Vec<_>>()
                .into_boxed_slice(),
        );
    }
    #[must_use]
    pub fn operation(&self) -> &hub_core::governance::SignedOp {
        &self.operation
    }

    /// The chain predecessor the folds walk: the signed predecessor, or over pruned activity
    /// operations the nearest kept operation of the selector below.
    #[must_use]
    pub fn chain_previous(&self) -> Option<OperationId> {
        self.chain_previous
    }

    #[must_use]
    pub fn payload(&self) -> &AccountOperationPayload {
        &self.payload
    }

    #[must_use]
    pub fn document_descriptor(&self) -> &DocumentIdBody {
        &self.document_descriptor
    }

    #[must_use]
    pub fn body(&self) -> &DecodedDomainBody {
        &self.body
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RejectedDomainOperation {
    pub operation_id: OperationId,
    pub reason: DomainOperationRejectionReason,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DomainDecodeResult {
    pub account_id: AccountId,
    pub causal_nodes: Vec<CausalDomainNode>,
    pub decoded: Vec<DecodedDomainOperation>,
    pub rejected: Vec<RejectedDomainOperation>,
}

/// Latest valid declaration of each source selector; unknown bits remain observable.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DeviceFeatureProjection {
    pub operation_id: OperationId,
    pub source_seq: u64,
    pub features: u64,
}

#[must_use]
pub fn latest_device_features(
    operations: &[DecodedDomainOperation],
) -> BTreeMap<(DeviceId, u32), DeviceFeatureProjection> {
    let mut latest = BTreeMap::<_, DeviceFeatureProjection>::new();
    for operation in operations {
        let DecodedDomainBody::DeviceFeatures(features) = operation.body() else {
            continue;
        };
        let unsigned = &operation.operation().unsigned;
        let body = &unsigned.id_body;
        let key = (body.author_device_id, body.author_device_generation);
        let candidate = DeviceFeatureProjection {
            operation_id: unsigned.operation_id,
            source_seq: body.source_seq,
            features: features.features,
        };
        if latest.get(&key).is_none_or(|previous| {
            (candidate.source_seq, candidate.operation_id)
                > (previous.source_seq, previous.operation_id)
        }) {
            latest.insert(key, candidate);
        }
    }
    latest
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DomainOperationRejectionReason {
    WrongAccount,
    WrongCarrier,
    /// The payload is malformed, or names a kind this build does not know, such as a retired one
    /// (P-FORWARD-COMPAT). Such an operation keeps its place in its chain but folds into nothing.
    InvalidPayload,
    SelfCausalReference,
    WrongDocumentPlacement,
}

pub fn decode_domain_operations(
    account_id: AccountId,
    accepted: &[AcceptedSourceOperation],
    documents: &DocumentCatalog,
) -> DomainDecodeResult {
    decode_domain_operation_iter(account_id, accepted.iter(), documents)
}

pub(crate) fn decode_domain_operation_iter<'a>(
    account_id: AccountId,
    accepted: impl IntoIterator<Item = &'a AcceptedSourceOperation>,
    documents: &DocumentCatalog,
) -> DomainDecodeResult {
    let accepted: Vec<_> = accepted.into_iter().collect();
    let chains = AcceptedChains::new(&accepted);
    let mut causal_nodes = Vec::new();
    let mut decoded = Vec::new();
    let mut rejected = Vec::new();
    for accepted in accepted {
        let operation = accepted.operation();
        let chain_previous = chains.chain_previous(operation);
        causal_nodes.push(causal_node(operation, chain_previous));
        let operation_id = operation.unsigned.operation_id;
        let id_body = &operation.unsigned.id_body;
        let outcome = if id_body.account_id != account_id || documents.account_id != account_id {
            Err(DomainOperationRejectionReason::WrongAccount)
        } else if id_body.carrier_kind != DeviceOperationKind::DOMAIN_OPERATION
            || id_body.schema_version != 1
        {
            Err(DomainOperationRejectionReason::WrongCarrier)
        } else {
            decode_one(operation, chain_previous, documents)
        };
        match outcome {
            Ok(operation) => decoded.push(operation),
            Err(reason) => rejected.push(RejectedDomainOperation {
                operation_id,
                reason,
            }),
        }
    }
    causal_nodes.sort_by_key(CausalDomainNode::operation_id);
    decoded.sort_by_key(|operation| operation.operation.unsigned.operation_id);
    rejected.sort_by_key(|operation| operation.operation_id);
    DomainDecodeResult {
        account_id,
        causal_nodes,
        decoded,
        rejected,
    }
}

/// The accepted operations of each source selector by sequence, to link an operation over the
/// pruned activity operations a checkpoint let go missing.
struct AcceptedChains {
    ids: BTreeSet<OperationId>,
    by_selector: BTreeMap<(DeviceId, u32), BTreeMap<u64, OperationId>>,
}

impl AcceptedChains {
    fn new(accepted: &[&AcceptedSourceOperation]) -> Self {
        let mut ids = BTreeSet::new();
        let mut by_selector = BTreeMap::<_, BTreeMap<u64, OperationId>>::new();
        for accepted in accepted {
            let unsigned = &accepted.operation().unsigned;
            let body = &unsigned.id_body;
            ids.insert(unsigned.operation_id);
            by_selector
                .entry((body.author_device_id, body.author_device_generation))
                .or_default()
                .insert(body.source_seq, unsigned.operation_id);
        }
        Self { ids, by_selector }
    }

    /// The signed predecessor when it is accepted, else the accepted operation of the same
    /// selector with the highest sequence below. Source reduction accepts a missing predecessor
    /// only inside a checkpoint's covered gap, where every missing operation was a pruned
    /// activity operation that carried no state and no causal parent, so the folds see the same
    /// ancestry with and without those operations.
    fn chain_previous(&self, operation: &hub_core::governance::SignedOp) -> Option<OperationId> {
        let body = &operation.unsigned.id_body;
        let previous = body.previous_operation_id?;
        if self.ids.contains(&previous) {
            return Some(previous);
        }
        self.by_selector
            .get(&(body.author_device_id, body.author_device_generation))?
            .range(..body.source_seq)
            .next_back()
            .map(|(_, operation_id)| *operation_id)
    }
}

fn causal_node(
    operation: &hub_core::governance::SignedOp,
    chain_previous: Option<OperationId>,
) -> CausalDomainNode {
    let id_body = &operation.unsigned.id_body;
    let causal_parents = if id_body.carrier_kind == DeviceOperationKind::DOMAIN_OPERATION
        && id_body.schema_version == 1
    {
        decode_canonical_body::<AccountOperationPayload>(id_body.payload.as_slice())
            .ok()
            .filter(|payload| {
                !payload
                    .causal_parents
                    .as_slice()
                    .contains(&operation.unsigned.operation_id)
            })
            .map(|payload| payload.causal_parents.into_inner().into_boxed_slice())
            .unwrap_or_default()
    } else {
        Box::default()
    };
    CausalDomainNode {
        operation_id: operation.unsigned.operation_id,
        account_id: id_body.account_id,
        previous_operation_id: chain_previous,
        causal_parents,
    }
}

fn decode_one(
    operation: &hub_core::governance::SignedOp,
    chain_previous: Option<OperationId>,
    documents: &DocumentCatalog,
) -> Result<DecodedDomainOperation, DomainOperationRejectionReason> {
    let id_body = &operation.unsigned.id_body;
    let payload = decode_canonical_body::<AccountOperationPayload>(id_body.payload.as_slice())
        .map_err(|_| DomainOperationRejectionReason::InvalidPayload)?;
    if payload
        .causal_parents
        .as_slice()
        .contains(&operation.unsigned.operation_id)
    {
        return Err(DomainOperationRejectionReason::SelfCausalReference);
    }
    let document_descriptor = validate_document_placement(id_body, documents)?;
    let bytes = payload.operation_body.as_slice();
    let body = if payload.operation_kind == AccountOperationKind::PROFILE_SET {
        DecodedDomainBody::ProfileSet(decode_selected(bytes)?)
    } else if payload.operation_kind == AccountOperationKind::CONTACT_REQUESTED {
        DecodedDomainBody::ContactRequested(decode_selected(bytes)?)
    } else if payload.operation_kind == AccountOperationKind::CONTACT_ACCEPTED {
        DecodedDomainBody::ContactAccepted(decode_selected(bytes)?)
    } else if payload.operation_kind == AccountOperationKind::REQUEST_IGNORED {
        DecodedDomainBody::RequestIgnored(decode_selected(bytes)?)
    } else if payload.operation_kind == AccountOperationKind::CONTACT_BLOCKED {
        DecodedDomainBody::ContactBlocked(decode_selected(bytes)?)
    } else if payload.operation_kind == AccountOperationKind::CONTACT_UNBLOCKED {
        DecodedDomainBody::ContactUnblocked(decode_selected(bytes)?)
    } else if payload.operation_kind == AccountOperationKind::REQUEST_WITHDRAWN {
        DecodedDomainBody::RequestWithdrawn(decode_selected(bytes)?)
    } else if payload.operation_kind == AccountOperationKind::REQUEST_EXPIRED {
        DecodedDomainBody::RequestExpired(decode_selected(bytes)?)
    } else if payload.operation_kind == AccountOperationKind::CONTACT_REMOVED {
        DecodedDomainBody::ContactRemoved(decode_selected(bytes)?)
    } else if payload.operation_kind == AccountOperationKind::SPACE_DIRECTORY_JOINED {
        DecodedDomainBody::SpaceDirectoryJoined(decode_selected(bytes)?)
    } else if payload.operation_kind == AccountOperationKind::SPACE_DIRECTORY_LEFT {
        DecodedDomainBody::SpaceDirectoryLeft(decode_selected(bytes)?)
    } else if payload.operation_kind == AccountOperationKind::ACCOUNT_CHECKPOINT {
        DecodedDomainBody::AccountCheckpoint(decode_selected(bytes)?)
    } else if payload.operation_kind == AccountOperationKind::DEVICE_FEATURES {
        DecodedDomainBody::DeviceFeatures(decode_selected(bytes)?)
    } else {
        return Err(DomainOperationRejectionReason::InvalidPayload);
    };
    Ok(DecodedDomainOperation {
        operation: operation.clone(),
        chain_previous,
        payload,
        document_descriptor,
        body,
        causal_anchor: None,
    })
}

fn decode_selected<T: hub_core::codec::CanonicalBody>(
    bytes: &[u8],
) -> Result<T, DomainOperationRejectionReason> {
    decode_canonical_body(bytes).map_err(|_| DomainOperationRejectionReason::InvalidPayload)
}

/// Every account operation a reducer folds lives in an account-core document of some generation.
fn validate_document_placement(
    id_body: &hub_core::governance::OperationIdBody,
    documents: &DocumentCatalog,
) -> Result<DocumentIdBody, DomainOperationRejectionReason> {
    // The catalog derives every core generation up to its newest, generation one included.
    let account_core = documents
        .descriptor(id_body.document_id)
        .ok_or(DomainOperationRejectionReason::WrongDocumentPlacement)?;
    if id_body.scope_id != documents.scope_id
        || account_core.scope_id != documents.scope_id
        || account_core.document_kind != DocumentKind::ACCOUNT_CORE
        || account_core.partition != 0
        || account_core.generation == 0
    {
        return Err(DomainOperationRejectionReason::WrongDocumentPlacement);
    }
    Ok(account_core.clone())
}

#[cfg(test)]
mod tests {
    use hub_core::{
        bounded::BoundedString,
        codec::encode_canonical_body,
        domain::{AccountOperationBody, OperationCausalParents},
        governance::{
            DomainOperationPayload, OperationIdBody, SignedOp, SignedOpUnsigned,
            derive_operation_id,
        },
        ids::{DeviceId, ManifestId, ScopeId},
        wire::{Ed25519Signature, WireVersion},
    };

    use super::*;

    #[test]
    fn explicit_catalog_checks_sparse_descriptors_without_inferring_generations() {
        let owner = AccountId::from_bytes([44; 32]);
        let core = crate::account_document::AccountDocumentDescriptor::account_core_generation(
            owner,
            u32::MAX,
        )
        .unwrap();
        let catalog = DocumentCatalog::new_without_inferred_generations(
            owner,
            std::slice::from_ref(&core.body),
        )
        .unwrap();
        assert_eq!(catalog.descriptor(core.document_id), Some(&core.body));
        assert!(
            catalog.earlier_cores.is_none(),
            "there is no generation-range cache"
        );
        let first =
            crate::account_document::AccountDocumentDescriptor::account_core(owner).unwrap();
        assert_eq!(catalog.descriptor(first.document_id), None);
        assert_ne!(
            catalog,
            DocumentCatalog::new(owner, &[core.body.clone()]).unwrap()
        );

        let mut malformed = core.body.clone();
        malformed.partition = 1;
        let foreign = crate::account_document::AccountDocumentDescriptor::account_core_generation(
            AccountId::from_bytes([45; 32]),
            u32::MAX,
        )
        .unwrap();
        for body in [malformed, foreign.body] {
            assert_eq!(
                DocumentCatalog::new_without_inferred_generations(owner, &[body]),
                Err(DocumentCatalogError::InvalidDescriptor),
            );
        }
        assert!(matches!(
            DocumentCatalog::new_without_inferred_generations(
                owner,
                &vec![core.body; MAX_DOCUMENT_DESCRIPTORS + 1],
            ),
            Err(DocumentCatalogError::QuotaExceeded { .. }),
        ));
    }

    #[test]
    fn document_descriptor_limit_accepts_boundary_and_rejects_plus_one() {
        assert_eq!(enforce_descriptor_limit(MAX_DOCUMENT_DESCRIPTORS), Ok(()));
        assert_eq!(
            enforce_descriptor_limit(MAX_DOCUMENT_DESCRIPTORS + 1),
            Err(DocumentCatalogError::QuotaExceeded {
                actual: MAX_DOCUMENT_DESCRIPTORS + 1,
                limit: MAX_DOCUMENT_DESCRIPTORS,
            })
        );
    }

    fn account() -> AccountId {
        AccountId::from_bytes([1; 32])
    }

    fn scope_id() -> ScopeId {
        derive_scope_id(&ScopeIdBody::account(account())).unwrap()
    }

    fn descriptor(kind: DocumentKind, partition: u32) -> DocumentIdBody {
        descriptor_with_generation(kind, partition, 1)
    }

    fn descriptor_with_generation(
        kind: DocumentKind,
        partition: u32,
        generation: u32,
    ) -> DocumentIdBody {
        DocumentIdBody {
            version: WireVersion::new(),
            scope_id: scope_id(),
            document_kind: kind,
            partition,
            generation,
        }
    }

    fn profile() -> ProfileSet {
        ProfileSet {
            version: WireVersion::new(),
            revision: 1,
            profile_parents: OperationCausalParents::new(Vec::new()).unwrap(),
            display_name: BoundedString::new("alice".to_owned()).unwrap(),
            about: None,
            status: None,
            small_avatar: None,
            banner: None,
            ext: Default::default(),
        }
    }

    fn payload(kind: AccountOperationKind, body: Vec<u8>) -> AccountOperationPayload {
        AccountOperationPayload {
            version: WireVersion::new(),
            operation_kind: kind,
            causal_parents: OperationCausalParents::new(Vec::new()).unwrap(),
            operation_body: AccountOperationBody::new(body).unwrap(),
        }
    }

    fn operation(
        document_id: DocumentId,
        kind: AccountOperationKind,
        body: Vec<u8>,
    ) -> AcceptedSourceOperation {
        operation_with_payload(
            document_id,
            encode_canonical_body(&payload(kind, body)).unwrap(),
        )
    }

    fn operation_with_payload(
        document_id: DocumentId,
        payload: Vec<u8>,
    ) -> AcceptedSourceOperation {
        let id_body = OperationIdBody {
            version: WireVersion::new(),
            account_id: account(),
            scope_id: scope_id(),
            document_id,
            author_device_id: DeviceId::from_bytes([2; 32]),
            author_device_generation: 1,
            author_manifest_id: ManifestId::from_bytes([3; 32]),
            source_seq: 1,
            previous_operation_id: None,
            created_at_ms: 99,
            carrier_kind: DeviceOperationKind::DOMAIN_OPERATION,
            schema_version: 1,
            payload: DomainOperationPayload::new(payload).unwrap(),
        };
        let operation_id = derive_operation_id(&id_body).unwrap();
        AcceptedSourceOperation::new(SignedOp {
            version: WireVersion::new(),
            unsigned: SignedOpUnsigned {
                version: WireVersion::new(),
                operation_id,
                id_body,
            },
            device_signature: Ed25519Signature::from_bytes([4; 64]),
        })
    }

    #[test]
    fn account_core_profile_decodes_without_descriptor() {
        let core = descriptor(DocumentKind::ACCOUNT_CORE, 0);
        let operation = operation(
            derive_document_id(&core).unwrap(),
            AccountOperationKind::PROFILE_SET,
            encode_canonical_body(&profile()).unwrap(),
        );
        let result = decode_domain_operations(
            account(),
            &[operation],
            &DocumentCatalog::new(account(), &[]).unwrap(),
        );
        assert_eq!(result.decoded.len(), 1);
        assert!(matches!(
            result.decoded[0].body(),
            DecodedDomainBody::ProfileSet(_)
        ));
    }

    #[test]
    fn retired_activity_kinds_fold_into_nothing() {
        let activity = descriptor_with_generation(DocumentKind::ACTIVITY, 202607, 7);
        let document_id = derive_document_id(&activity).unwrap();
        // Kinds 10 and 11, the retired signed packet activity and its retention checkpoint.
        let retired: Vec<_> = [10, 11]
            .into_iter()
            .map(|code| {
                let mut payload = encode_canonical_body(&payload(
                    AccountOperationKind::PROFILE_SET,
                    encode_canonical_body(&profile()).unwrap(),
                ))
                .unwrap();
                payload[1] = code;
                operation_with_payload(document_id, payload)
            })
            .collect();
        let result = decode_domain_operations(
            account(),
            &retired,
            &DocumentCatalog::new(account(), std::slice::from_ref(&activity)).unwrap(),
        );
        assert!(result.decoded.is_empty());
        assert_eq!(result.causal_nodes.len(), 2);
        assert!(
            result.rejected.iter().all(|rejected| {
                rejected.reason == DomainOperationRejectionReason::InvalidPayload
            })
        );
    }

    #[test]
    fn wrong_document_kind_cannot_carry_profile() {
        let note = descriptor(DocumentKind::NOTE, 1);
        let note_id = derive_document_id(&note).unwrap();
        let profile_operation = operation(
            note_id,
            AccountOperationKind::PROFILE_SET,
            encode_canonical_body(&profile()).unwrap(),
        );
        let result = decode_domain_operations(
            account(),
            &[profile_operation],
            &DocumentCatalog::new(account(), &[note]).unwrap(),
        );
        assert_eq!(
            result.rejected[0].reason,
            DomainOperationRejectionReason::WrongDocumentPlacement
        );
    }
}
