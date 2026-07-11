//! Explicit V1 governance and device source-chain wire bodies.

use serde::{Deserialize, Serialize};

use crate::{
    bounded::{BoundedBytes, BoundedVec},
    codec::{CanonicalBodyV1, CanonicalShapeError, CanonicalWireError, WireBodyV1, private},
    domains::IdentifierDomain,
    ids::{
        AccountId, DeviceId, DocumentId, GovernanceOpId, MailboxInboxId, ManifestId, OperationId,
        ScopeId,
    },
    limits::{
        GOVERNANCE_HEADS_PARENTS, GOVERNANCE_SIGNED_OP_BODY_BYTES, SIGNED_OP_DOMAIN_PAYLOAD_BYTES,
    },
    manifest::TransportBindingV1,
    message::MessageType,
    wire::{
        DeviceOperationKindV1, Ed25519PublicKeyV1, Ed25519SignatureV1, GovernanceActionKindV1,
        ScopeKindV1, SparseMerkleRootV1, WireVersionV1, X25519PublicKeyV1,
    },
};

pub type GovernanceRefsV1 = BoundedVec<GovernanceOpId, GOVERNANCE_HEADS_PARENTS>;
pub type DomainOperationPayloadV1 = BoundedBytes<SIGNED_OP_DOMAIN_PAYLOAD_BYTES>;
pub type GovernanceActionPayloadV1 = BoundedBytes<SIGNED_OP_DOMAIN_PAYLOAD_BYTES>;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeviceAuthorizedPayloadV1 {
    pub version: WireVersionV1,
    pub device_id: DeviceId,
    pub device_generation: u32,
    pub signing_public_key: Ed25519PublicKeyV1,
    pub encryption_public_key: X25519PublicKeyV1,
    pub initial_transport_binding: TransportBindingV1,
    pub mailbox_inbox_id: MailboxInboxId,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeviceRevokedPayloadV1 {
    pub version: WireVersionV1,
    pub device_id: DeviceId,
    pub device_generation: u32,
    pub frozen_seq: u64,
    pub frozen_head: Option<OperationId>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeviceRevokedWithLanesPayloadV1 {
    pub version: WireVersionV1,
    pub device_id: DeviceId,
    pub device_generation: u32,
    pub frozen_seq: u64,
    pub frozen_head: Option<OperationId>,
    pub lane_map_root: SparseMerkleRootV1,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct GovernanceOpIdBodyV1 {
    pub version: WireVersionV1,
    pub account_id: AccountId,
    pub parents: GovernanceRefsV1,
    pub logical_height: u64,
    pub action_kind: GovernanceActionKindV1,
    pub action_schema_version: u16,
    pub action_payload: GovernanceActionPayloadV1,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RootGovernanceUnsignedV1 {
    pub version: WireVersionV1,
    pub governance_op_id: GovernanceOpId,
    pub id_body: GovernanceOpIdBodyV1,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RootGovernanceEnvelopeV1 {
    pub version: WireVersionV1,
    pub unsigned: RootGovernanceUnsignedV1,
    pub root_signature: Ed25519SignatureV1,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ScopeIdBodyV1 {
    pub version: WireVersionV1,
    pub scope_kind: ScopeKindV1,
    pub authority_id: [u8; 32],
    pub scope_nonce: [u8; 16],
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DocumentIdBodyV1 {
    pub version: WireVersionV1,
    pub scope_id: ScopeId,
    pub document_kind: crate::wire::DocumentKindV1,
    pub partition: u32,
    pub generation: u32,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct OperationIdBodyV1 {
    pub version: WireVersionV1,
    pub account_id: AccountId,
    pub scope_id: ScopeId,
    pub document_id: DocumentId,
    pub author_device_id: DeviceId,
    pub author_device_generation: u32,
    pub author_manifest_id: ManifestId,
    pub source_seq: u64,
    pub previous_operation_id: Option<OperationId>,
    pub created_at_ms: u64,
    pub carrier_kind: DeviceOperationKindV1,
    pub schema_version: u16,
    pub payload: DomainOperationPayloadV1,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SignedOpUnsignedV1 {
    pub version: WireVersionV1,
    pub operation_id: OperationId,
    pub id_body: OperationIdBodyV1,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SignedOpV1 {
    pub version: WireVersionV1,
    pub unsigned: SignedOpUnsignedV1,
    pub device_signature: Ed25519SignatureV1,
}

impl DeviceRevokedPayloadV1 {
    pub fn validate_freeze_point(&self) -> Result<(), GovernanceShapeError> {
        if self.device_generation == 0 {
            return Err(GovernanceShapeError::InvalidDeviceGeneration);
        }
        match (self.frozen_seq, self.frozen_head) {
            (0, None) | (1.., Some(_)) => Ok(()),
            _ => Err(GovernanceShapeError::InvalidFreezePoint),
        }
    }
}

impl DeviceRevokedWithLanesPayloadV1 {
    pub fn validate_freeze_point(&self) -> Result<(), GovernanceShapeError> {
        if self.device_generation == 0 {
            return Err(GovernanceShapeError::InvalidDeviceGeneration);
        }
        match (self.frozen_seq, self.frozen_head) {
            (0, None) | (1.., Some(_)) => Ok(()),
            _ => Err(GovernanceShapeError::InvalidFreezePoint),
        }
    }
}

impl DeviceAuthorizedPayloadV1 {
    pub fn validate_shape_without_account(&self) -> Result<(), GovernanceShapeError> {
        let binding = &self.initial_transport_binding.unsigned;
        if self.device_generation == 0 {
            return Err(GovernanceShapeError::InvalidDeviceGeneration);
        }
        if binding.device_id != self.device_id
            || binding.device_generation != self.device_generation
        {
            return Err(GovernanceShapeError::InitialBindingSelectorMismatch);
        }
        binding
            .validate_hint_order()
            .map_err(|_| GovernanceShapeError::InvalidInitialBinding)
    }

    pub fn validate_for_account(&self, account_id: AccountId) -> Result<(), GovernanceShapeError> {
        self.validate_shape_without_account()?;
        let binding = &self.initial_transport_binding.unsigned;
        if binding.account_id != account_id {
            return Err(GovernanceShapeError::InitialBindingSelectorMismatch);
        }
        Ok(())
    }
}

impl GovernanceOpIdBodyV1 {
    pub fn validate_shape(&self) -> Result<(), GovernanceShapeError> {
        if !is_strictly_sorted(self.parents.as_slice()) {
            return Err(GovernanceShapeError::GovernanceParentsNotSortedUnique);
        }
        if self.action_schema_version != 1 {
            return Err(GovernanceShapeError::UnsupportedActionSchema);
        }
        if (self.parents.is_empty() && self.logical_height != 0)
            || (!self.parents.is_empty() && self.logical_height == 0)
        {
            return Err(GovernanceShapeError::InvalidLogicalHeight);
        }
        if self.action_kind == GovernanceActionKindV1::AUTHORIZE {
            let payload = crate::codec::decode_canonical_body::<DeviceAuthorizedPayloadV1>(
                self.action_payload.as_slice(),
            )
            .map_err(|_| GovernanceShapeError::InvalidActionPayload)?;
            payload.validate_for_account(self.account_id)?;
        } else if self.action_kind == GovernanceActionKindV1::REVOKE {
            crate::codec::decode_canonical_body::<DeviceRevokedPayloadV1>(
                self.action_payload.as_slice(),
            )
            .map_err(|_| GovernanceShapeError::InvalidActionPayload)?;
        } else {
            crate::codec::decode_canonical_body::<DeviceRevokedWithLanesPayloadV1>(
                self.action_payload.as_slice(),
            )
            .map_err(|_| GovernanceShapeError::InvalidActionPayload)?;
        }
        Ok(())
    }
}

impl ScopeIdBodyV1 {
    #[must_use]
    pub fn account(account_id: AccountId) -> Self {
        Self {
            version: WireVersionV1::new(),
            scope_kind: ScopeKindV1::ACCOUNT,
            authority_id: account_id.into_bytes(),
            scope_nonce: [0; 16],
        }
    }

    pub fn validate_account_scope(&self) -> Result<(), GovernanceShapeError> {
        if self.scope_kind != ScopeKindV1::ACCOUNT || self.scope_nonce != [0; 16] {
            return Err(GovernanceShapeError::InvalidAccountScope);
        }
        Ok(())
    }
}

impl OperationIdBodyV1 {
    pub fn validate_source_link(&self) -> Result<(), GovernanceShapeError> {
        if self.author_device_generation == 0 {
            return Err(GovernanceShapeError::InvalidDeviceGeneration);
        }
        match (self.source_seq, self.previous_operation_id) {
            (1, None) | (2.., Some(_)) => Ok(()),
            _ => Err(GovernanceShapeError::InvalidSourceLink),
        }
    }
}

impl RootGovernanceUnsignedV1 {
    pub fn validate_integrity(&self) -> Result<(), GovernanceShapeError> {
        self.id_body.validate_shape()?;
        let derived = derive_governance_op_id(&self.id_body)
            .map_err(|_| GovernanceShapeError::IdentifierEncodingFailed)?;
        if derived != self.governance_op_id {
            return Err(GovernanceShapeError::IdentifierMismatch);
        }
        Ok(())
    }
}

impl RootGovernanceEnvelopeV1 {
    pub fn validate_integrity(&self) -> Result<(), GovernanceShapeError> {
        self.unsigned.validate_integrity()
    }
}

impl SignedOpUnsignedV1 {
    pub fn validate_integrity(&self) -> Result<(), GovernanceShapeError> {
        self.id_body.validate_source_link()?;
        let derived = derive_operation_id(&self.id_body)
            .map_err(|_| GovernanceShapeError::IdentifierEncodingFailed)?;
        if derived != self.operation_id {
            return Err(GovernanceShapeError::IdentifierMismatch);
        }
        Ok(())
    }
}

impl SignedOpV1 {
    pub fn validate_integrity(&self) -> Result<(), GovernanceShapeError> {
        self.unsigned.validate_integrity()
    }
}

fn is_strictly_sorted<T: Ord>(values: &[T]) -> bool {
    values.windows(2).all(|pair| pair[0] < pair[1])
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum GovernanceShapeError {
    #[error("governance parents must be strictly sorted and unique")]
    GovernanceParentsNotSortedUnique,
    #[error("device generation must be at least one")]
    InvalidDeviceGeneration,
    #[error("initial transport binding account/device selector does not match authorization")]
    InitialBindingSelectorMismatch,
    #[error("initial transport binding hints or generations are invalid")]
    InvalidInitialBinding,
    #[error("V1 governance action schema version must be one")]
    UnsupportedActionSchema,
    #[error("governance genesis height must be zero and non-genesis height must be nonzero")]
    InvalidLogicalHeight,
    #[error("governance action payload does not match its canonical kind/schema")]
    InvalidActionPayload,
    #[error("empty freeze must be (seq=0, head=None); non-empty freeze requires seq>=1 and a head")]
    InvalidFreezePoint,
    #[error(
        "first source operation must be (seq=1, previous=None); later operations require a previous id"
    )]
    InvalidSourceLink,
    #[error("account scope requires kind=account and an all-zero nonce")]
    InvalidAccountScope,
    #[error("derived identifier does not match its canonical id body")]
    IdentifierMismatch,
    #[error("canonical identifier body could not be encoded")]
    IdentifierEncodingFailed,
}

pub fn derive_governance_op_id(
    body: &GovernanceOpIdBodyV1,
) -> Result<GovernanceOpId, CanonicalWireError> {
    let canonical = crate::codec::encode_canonical_body(body)?;
    Ok(GovernanceOpId::from_bytes(blake3::derive_key(
        IdentifierDomain::GovernanceOperation.as_str(),
        &canonical,
    )))
}

pub fn derive_operation_id(body: &OperationIdBodyV1) -> Result<OperationId, CanonicalWireError> {
    let canonical = crate::codec::encode_canonical_body(body)?;
    Ok(OperationId::from_bytes(blake3::derive_key(
        IdentifierDomain::Operation.as_str(),
        &canonical,
    )))
}

pub fn derive_scope_id(body: &ScopeIdBodyV1) -> Result<ScopeId, CanonicalWireError> {
    let canonical = crate::codec::encode_canonical_body(body)?;
    Ok(ScopeId::from_bytes(blake3::derive_key(
        IdentifierDomain::Scope.as_str(),
        &canonical,
    )))
}

pub fn derive_document_id(body: &DocumentIdBodyV1) -> Result<DocumentId, CanonicalWireError> {
    let canonical = crate::codec::encode_canonical_body(body)?;
    Ok(DocumentId::from_bytes(blake3::derive_key(
        IdentifierDomain::Document.as_str(),
        &canonical,
    )))
}

macro_rules! canonical_body {
    ($type:ty, $name:literal, $max:expr) => {
        impl private::Sealed for $type {}

        impl CanonicalBodyV1 for $type {
            const BODY_NAME: &'static str = $name;
            const MAX_BODY_BYTES: usize = $max;
        }
    };
    ($type:ty, $name:literal, $max:expr, $validator:expr) => {
        impl private::Sealed for $type {}

        impl CanonicalBodyV1 for $type {
            const BODY_NAME: &'static str = $name;
            const MAX_BODY_BYTES: usize = $max;

            fn validate_shape(&self) -> Result<(), CanonicalShapeError> {
                ($validator)(self).map_err(|_| CanonicalShapeError::new(concat!("invalid ", $name)))
            }
        }
    };
}

canonical_body!(
    DeviceAuthorizedPayloadV1,
    "device-authorized-v1",
    SIGNED_OP_DOMAIN_PAYLOAD_BYTES,
    DeviceAuthorizedPayloadV1::validate_shape_without_account
);
canonical_body!(
    DeviceRevokedPayloadV1,
    "device-revoked-v1",
    SIGNED_OP_DOMAIN_PAYLOAD_BYTES,
    DeviceRevokedPayloadV1::validate_freeze_point
);
canonical_body!(
    DeviceRevokedWithLanesPayloadV1,
    "device-revoked-with-lanes-v1",
    SIGNED_OP_DOMAIN_PAYLOAD_BYTES,
    DeviceRevokedWithLanesPayloadV1::validate_freeze_point
);
canonical_body!(
    GovernanceOpIdBodyV1,
    "governance-op-id-body-v1",
    GOVERNANCE_SIGNED_OP_BODY_BYTES,
    GovernanceOpIdBodyV1::validate_shape
);
canonical_body!(
    RootGovernanceUnsignedV1,
    "root-governance-unsigned-v1",
    GOVERNANCE_SIGNED_OP_BODY_BYTES,
    RootGovernanceUnsignedV1::validate_integrity
);
canonical_body!(
    RootGovernanceEnvelopeV1,
    "root-governance-v1",
    GOVERNANCE_SIGNED_OP_BODY_BYTES,
    RootGovernanceEnvelopeV1::validate_integrity
);
canonical_body!(
    ScopeIdBodyV1,
    "scope-id-body-v1",
    128,
    ScopeIdBodyV1::validate_account_scope
);
canonical_body!(DocumentIdBodyV1, "document-id-body-v1", 128);
canonical_body!(
    OperationIdBodyV1,
    "operation-id-body-v1",
    GOVERNANCE_SIGNED_OP_BODY_BYTES,
    OperationIdBodyV1::validate_source_link
);
canonical_body!(
    SignedOpUnsignedV1,
    "signed-op-unsigned-v1",
    GOVERNANCE_SIGNED_OP_BODY_BYTES,
    SignedOpUnsignedV1::validate_integrity
);
canonical_body!(
    SignedOpV1,
    "signed-op-v1",
    GOVERNANCE_SIGNED_OP_BODY_BYTES,
    SignedOpV1::validate_integrity
);

impl WireBodyV1 for RootGovernanceEnvelopeV1 {
    const MESSAGE_TYPE: MessageType = MessageType::RootGovernance;
}

impl WireBodyV1 for SignedOpV1 {
    const MESSAGE_TYPE: MessageType = MessageType::DeviceOperation;
}
