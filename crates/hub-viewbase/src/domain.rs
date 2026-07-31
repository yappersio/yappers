use std::collections::BTreeMap;

use hub_core::{
    codec::decode_canonical_body,
    domain::{
        AccountContactBlocked, AccountContactUnblocked, AccountOperationPayload,
        AccountRequestExpired, AccountRequestIgnored, ActivityRetentionCheckpoint, ContactAccepted,
        ContactRemoved, ContactRequested, PacketActivity, ProfileSet, RequestWithdrawn,
        RoomMembershipCreated, RoomMembershipJoined, RoomMembershipReplaced,
    },
    governance::{DocumentIdBody, ScopeIdBody, derive_document_id, derive_scope_id},
    ids::{AccountId, DocumentId, OperationId},
    wire::{AccountOperationKind, DeviceOperationKind, DocumentKind},
};

use crate::source::AcceptedSourceOperation;

pub const MAX_DOCUMENT_DESCRIPTORS: usize = 4_096;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DocumentCatalog {
    account_id: AccountId,
    descriptors: BTreeMap<DocumentId, DocumentIdBody>,
}

impl DocumentCatalog {
    pub fn new(
        account_id: AccountId,
        descriptors: &[DocumentIdBody],
    ) -> Result<Self, DocumentCatalogError> {
        enforce_descriptor_limit(descriptors.len())?;
        let expected_scope = derive_scope_id(&ScopeIdBody::account(account_id))
            .map_err(|_| DocumentCatalogError::Encoding)?;
        let mut catalog = BTreeMap::new();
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
        }
        Ok(Self {
            account_id,
            descriptors: catalog,
        })
    }

    #[must_use]
    pub fn account_id(&self) -> AccountId {
        self.account_id
    }

    #[must_use]
    pub fn descriptor(&self, document_id: DocumentId) -> Option<&DocumentIdBody> {
        self.descriptors.get(&document_id)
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
    PacketActivity(PacketActivity),
    ActivityRetentionCheckpoint(ActivityRetentionCheckpoint),
    RoomMembershipJoined(RoomMembershipJoined),
    RoomMembershipCreated(RoomMembershipCreated),
    RoomMembershipReplaced(RoomMembershipReplaced),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DecodedDomainOperation {
    operation: hub_core::governance::SignedOp,
    payload: AccountOperationPayload,
    document_descriptor: DocumentIdBody,
    body: DecodedDomainBody,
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
            previous_operation_id: signed.unsigned.id_body.previous_operation_id,
            causal_parents: operation
                .payload()
                .causal_parents
                .as_slice()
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
}

impl DecodedDomainOperation {
    #[must_use]
    pub fn operation(&self) -> &hub_core::governance::SignedOp {
        &self.operation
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
pub struct BufferedDomainOperation {
    pub operation_id: OperationId,
    pub reason: DomainOperationBufferReason,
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
    pub buffered: Vec<BufferedDomainOperation>,
    pub rejected: Vec<RejectedDomainOperation>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DomainOperationBufferReason {
    MissingDocumentDescriptor { document_id: DocumentId },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DomainOperationRejectionReason {
    WrongAccount,
    WrongCarrier,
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
    let mut causal_nodes = Vec::new();
    let mut decoded = Vec::new();
    let mut buffered = Vec::new();
    let mut rejected = Vec::new();
    for accepted in accepted {
        let operation = accepted.operation();
        causal_nodes.push(causal_node(operation));
        let operation_id = operation.unsigned.operation_id;
        let id_body = &operation.unsigned.id_body;
        let outcome = if id_body.account_id != account_id || documents.account_id != account_id {
            Err(DecodeFailure::Rejected(
                DomainOperationRejectionReason::WrongAccount,
            ))
        } else if id_body.carrier_kind != DeviceOperationKind::DOMAIN_OPERATION
            || id_body.schema_version != 1
        {
            Err(DecodeFailure::Rejected(
                DomainOperationRejectionReason::WrongCarrier,
            ))
        } else {
            decode_one(operation, documents)
        };
        match outcome {
            Ok(operation) => decoded.push(operation),
            Err(DecodeFailure::Buffered(reason)) => buffered.push(BufferedDomainOperation {
                operation_id,
                reason,
            }),
            Err(DecodeFailure::Rejected(reason)) => rejected.push(RejectedDomainOperation {
                operation_id,
                reason,
            }),
        }
    }
    causal_nodes.sort_by_key(CausalDomainNode::operation_id);
    decoded.sort_by_key(|operation| operation.operation.unsigned.operation_id);
    buffered.sort_by_key(|operation| operation.operation_id);
    rejected.sort_by_key(|operation| operation.operation_id);
    DomainDecodeResult {
        account_id,
        causal_nodes,
        decoded,
        buffered,
        rejected,
    }
}

fn causal_node(operation: &hub_core::governance::SignedOp) -> CausalDomainNode {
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
        previous_operation_id: id_body.previous_operation_id,
        causal_parents,
    }
}

enum DecodeFailure {
    Buffered(DomainOperationBufferReason),
    Rejected(DomainOperationRejectionReason),
}

fn decode_one(
    operation: &hub_core::governance::SignedOp,
    documents: &DocumentCatalog,
) -> Result<DecodedDomainOperation, DecodeFailure> {
    let id_body = &operation.unsigned.id_body;
    let payload = decode_canonical_body::<AccountOperationPayload>(id_body.payload.as_slice())
        .map_err(|_| DecodeFailure::Rejected(DomainOperationRejectionReason::InvalidPayload))?;
    if payload
        .causal_parents
        .as_slice()
        .contains(&operation.unsigned.operation_id)
    {
        return Err(DecodeFailure::Rejected(
            DomainOperationRejectionReason::SelfCausalReference,
        ));
    }
    let expected_scope =
        derive_scope_id(&ScopeIdBody::account(documents.account_id)).map_err(|_| {
            DecodeFailure::Rejected(DomainOperationRejectionReason::WrongDocumentPlacement)
        })?;
    if id_body.scope_id != expected_scope {
        return Err(DecodeFailure::Rejected(
            DomainOperationRejectionReason::WrongDocumentPlacement,
        ));
    }
    let document_descriptor =
        validate_document_placement(id_body.document_id, payload.operation_kind, documents)?;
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
    } else if payload.operation_kind == AccountOperationKind::ACTIVITY_RETENTION_CHECKPOINT {
        DecodedDomainBody::ActivityRetentionCheckpoint(decode_selected(bytes)?)
    } else if payload.operation_kind == AccountOperationKind::ROOM_MEMBERSHIP_JOINED {
        DecodedDomainBody::RoomMembershipJoined(decode_selected(bytes)?)
    } else if payload.operation_kind == AccountOperationKind::ROOM_MEMBERSHIP_CREATED {
        DecodedDomainBody::RoomMembershipCreated(decode_selected(bytes)?)
    } else if payload.operation_kind == AccountOperationKind::ROOM_MEMBERSHIP_REPLACED {
        DecodedDomainBody::RoomMembershipReplaced(decode_selected(bytes)?)
    } else {
        DecodedDomainBody::PacketActivity(decode_selected(bytes)?)
    };
    Ok(DecodedDomainOperation {
        operation: operation.clone(),
        payload,
        document_descriptor,
        body,
    })
}

fn decode_selected<T: hub_core::codec::CanonicalBody>(bytes: &[u8]) -> Result<T, DecodeFailure> {
    decode_canonical_body(bytes)
        .map_err(|_| DecodeFailure::Rejected(DomainOperationRejectionReason::InvalidPayload))
}

fn validate_document_placement(
    document_id: DocumentId,
    kind: AccountOperationKind,
    documents: &DocumentCatalog,
) -> Result<DocumentIdBody, DecodeFailure> {
    let scope_id = derive_scope_id(&ScopeIdBody::account(documents.account_id)).map_err(|_| {
        DecodeFailure::Rejected(DomainOperationRejectionReason::WrongDocumentPlacement)
    })?;
    if kind == AccountOperationKind::ACTIVITY_PACKET {
        let descriptor = documents.descriptor(document_id).ok_or({
            DecodeFailure::Buffered(DomainOperationBufferReason::MissingDocumentDescriptor {
                document_id,
            })
        })?;
        if descriptor.scope_id != scope_id || descriptor.document_kind != DocumentKind::ACTIVITY {
            return Err(DecodeFailure::Rejected(
                DomainOperationRejectionReason::WrongDocumentPlacement,
            ));
        }
        Ok(descriptor.clone())
    } else {
        let account_core = DocumentIdBody {
            version: hub_core::wire::WireVersion::new(),
            scope_id,
            document_kind: DocumentKind::ACCOUNT_CORE,
            partition: 0,
            generation: 1,
        };
        let expected = derive_document_id(&account_core).map_err(|_| {
            DecodeFailure::Rejected(DomainOperationRejectionReason::WrongDocumentPlacement)
        })?;
        if document_id != expected {
            return Err(DecodeFailure::Rejected(
                DomainOperationRejectionReason::WrongDocumentPlacement,
            ));
        }
        Ok(account_core)
    }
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
        }
    }

    fn operation(
        document_id: DocumentId,
        kind: AccountOperationKind,
        body: Vec<u8>,
    ) -> AcceptedSourceOperation {
        let payload = AccountOperationPayload {
            version: WireVersion::new(),
            operation_kind: kind,
            causal_parents: OperationCausalParents::new(Vec::new()).unwrap(),
            operation_body: AccountOperationBody::new(body).unwrap(),
        };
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
            payload: DomainOperationPayload::new(encode_canonical_body(&payload).unwrap()).unwrap(),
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
    fn activity_waits_for_hash_committed_descriptor() {
        let activity = descriptor_with_generation(DocumentKind::ACTIVITY, 202607, 7);
        let document_id = derive_document_id(&activity).unwrap();
        let body = PacketActivity {
            version: WireVersion::new(),
            direction: hub_core::wire::ActivityDirection::SENT,
            peer_account: AccountId::from_bytes([9; 32]),
            delivery_id: hub_core::ids::DeliveryId::from_bytes([5; 16]),
            packet_id: hub_core::ids::PacketId::from_bytes([6; 32]),
            delivery_revision: 0,
            packet_kind: hub_core::wire::PacketKind::GENERIC,
            content_type: hub_core::wire::ContentType::new("application/octet-stream".to_owned())
                .unwrap(),
            byte_count: 42,
        };
        let accepted = operation(
            document_id,
            AccountOperationKind::ACTIVITY_PACKET,
            encode_canonical_body(&body).unwrap(),
        );
        let missing = decode_domain_operations(
            account(),
            std::slice::from_ref(&accepted),
            &DocumentCatalog::new(account(), &[]).unwrap(),
        );
        assert_eq!(
            missing.buffered[0].reason,
            DomainOperationBufferReason::MissingDocumentDescriptor { document_id }
        );
        let decoded = decode_domain_operations(
            account(),
            &[accepted],
            &DocumentCatalog::new(account(), std::slice::from_ref(&activity)).unwrap(),
        );
        assert_eq!(decoded.decoded.len(), 1);
        assert_eq!(decoded.decoded[0].document_descriptor(), &activity);
    }

    #[test]
    fn wrong_document_kind_cannot_carry_profile_or_activity() {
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
