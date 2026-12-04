//! Explicit V1 governance and device source-chain wire bodies.

mod authorization;
pub use authorization::{AuthorizationExtensions, DeviceAuthorizedPayload};
mod checkpoint;
pub use checkpoint::{
    CheckpointAuthorizationBytes, CheckpointDevice, CheckpointFreeze, CheckpointGeneration,
    CheckpointRestatement, GOVERNANCE_AUTHORIZATION_BYTES, GOVERNANCE_CHECKPOINT_SEEN_BYTES,
    GovernanceCheckpointPayload, GovernanceCheckpointSeenPayload,
};
mod current;
pub use current::{
    GovernanceActionKind, GovernanceEnvelope, GovernanceOpIdBody, GovernanceSemantics,
    GovernanceUnsigned, derive_governance_op_id,
};

use crate::codec::canonical_body;
use serde::{Deserialize, Serialize};

use crate::{
    bounded::{BoundedBytes, BoundedVec},
    codec::{CanonicalWireError, WireBody},
    domains::IdentifierDomain,
    ids::{AccountId, DeviceId, DocumentId, GovernanceOpId, ManifestId, OperationId, ScopeId},
    limits::{
        GOVERNANCE_ACTION_PAYLOAD_BYTES, GOVERNANCE_CHECKPOINT_PART_BYTES,
        GOVERNANCE_HEADS_PARENTS, GOVERNANCE_SIGNED_OP_BODY_BYTES, SIGNED_OP_DOMAIN_PAYLOAD_BYTES,
    },
    message::MessageType,
    validation::require_nonzero,
    wire::{
        DeviceOperationKind, Ed25519PublicKey, Ed25519Signature, ScopeKind, SparseMerkleRoot,
        WireVersion,
    },
};

pub type GovernanceRefs = BoundedVec<GovernanceOpId, GOVERNANCE_HEADS_PARENTS>;
pub type DomainOperationPayload = BoundedBytes<SIGNED_OP_DOMAIN_PAYLOAD_BYTES>;
/// Bounded by the largest action, a checkpoint part; every other action is held to
/// [`GOVERNANCE_ACTION_PAYLOAD_BYTES`] by `GovernanceOpIdBody::validate_shape`.
pub type GovernanceActionPayload = BoundedBytes<GOVERNANCE_CHECKPOINT_PART_BYTES>;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeviceRevokedWithLanesPayload {
    pub version: WireVersion,
    pub device_id: DeviceId,
    pub device_generation: u32,
    pub frozen_seq: u64,
    pub frozen_head: Option<OperationId>,
    pub relationship_lane_map_root: SparseMerkleRoot,
    pub room_lane_map_root: Option<SparseMerkleRoot>,
    /// ADR 0062 R5: the removal's instant, mandatory and nonzero.
    pub revoked_at_ms: u64,
    pub ext: crate::codec::OpaqueExtensions,
}

impl DeviceRevokedWithLanesPayload {
    /// ADR 0062: the instant from which the removed device's Space records are refused. Every
    /// removal names it: one without it is not a valid removal ([`Self::validate_freeze_point`]).
    #[must_use]
    pub fn revoked_at_ms(&self) -> u64 {
        self.revoked_at_ms
    }
}

/// Who signed a governance operation. On the wire an open u16 code, then the key the code
/// implies: Device=0 is followed by its 32-byte key and Root=1 by nothing (the account key), so
/// both keep their v1 bytes. Any other code is followed by an optional key and decodes as
/// [`GovernanceSigner::Unknown`]: its signature cannot be checked here, so the operation needs a
/// newer app ([`GovernanceSemantics::NeedsNewerApp`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GovernanceSigner {
    Device {
        signing_public_key: Ed25519PublicKey,
    },
    Root,
    /// A signer this build does not know, kept byte for byte. Its code is never 0 or 1.
    Unknown {
        code: u16,
        key: Option<Ed25519PublicKey>,
    },
}

impl GovernanceSigner {
    /// The frozen wire code of a device signer.
    pub const DEVICE_CODE: u16 = 0;
    /// The frozen wire code of the account root signer.
    pub const ROOT_CODE: u16 = 1;

    /// The signer's wire code.
    #[must_use]
    pub const fn code(self) -> u16 {
        match self {
            Self::Device { .. } => Self::DEVICE_CODE,
            Self::Root => Self::ROOT_CODE,
            Self::Unknown { code, .. } => code,
        }
    }
}

impl Serialize for GovernanceSigner {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        use serde::ser::{Error, SerializeTuple};
        match self {
            Self::Device { signing_public_key } => {
                let mut tuple = serializer.serialize_tuple(2)?;
                tuple.serialize_element(&Self::DEVICE_CODE)?;
                tuple.serialize_element(signing_public_key)?;
                tuple.end()
            }
            Self::Root => {
                let mut tuple = serializer.serialize_tuple(1)?;
                tuple.serialize_element(&Self::ROOT_CODE)?;
                tuple.end()
            }
            Self::Unknown { code, .. } if matches!(*code, Self::DEVICE_CODE | Self::ROOT_CODE) => {
                Err(S::Error::custom(
                    "an unknown governance signer reuses a known code",
                ))
            }
            Self::Unknown { code, key } => {
                let mut tuple = serializer.serialize_tuple(2)?;
                tuple.serialize_element(code)?;
                tuple.serialize_element(key)?;
                tuple.end()
            }
        }
    }
}

impl<'de> Deserialize<'de> for GovernanceSigner {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct SignerVisitor;
        impl<'de> serde::de::Visitor<'de> for SignerVisitor {
            type Value = GovernanceSigner;

            fn expecting(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                formatter.write_str("a governance signer code and its key")
            }

            fn visit_seq<A: serde::de::SeqAccess<'de>>(
                self,
                mut sequence: A,
            ) -> Result<Self::Value, A::Error> {
                use serde::de::Error;
                let code: u16 = sequence
                    .next_element()?
                    .ok_or_else(|| A::Error::invalid_length(0, &self))?;
                let missing = || A::Error::invalid_length(1, &self);
                Ok(match code {
                    GovernanceSigner::DEVICE_CODE => GovernanceSigner::Device {
                        signing_public_key: sequence.next_element()?.ok_or_else(missing)?,
                    },
                    GovernanceSigner::ROOT_CODE => GovernanceSigner::Root,
                    code => GovernanceSigner::Unknown {
                        code,
                        key: sequence.next_element()?.ok_or_else(missing)?,
                    },
                })
            }
        }
        deserializer.deserialize_tuple(2, SignerVisitor)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeviceActivatedPayload {
    pub version: WireVersion,
    pub account_id: AccountId,
    pub device_id: DeviceId,
    pub device_generation: u32,
    pub authorization_op_id: GovernanceOpId,
    /// Installed pairing bootstrap commitment; word restore uses the
    /// separately domain-separated `derive_device_restore_install_hash`.
    pub bootstrap_hash: crate::pairing_bootstrap::PairingBootstrapHash,
    pub ext: crate::codec::OpaqueExtensions,
}

impl DeviceActivatedPayload {
    pub fn validate_shape(&self) -> Result<(), GovernanceShapeError> {
        if self.device_generation == 0
            || !require_nonzero(self.account_id.as_bytes())
            || !require_nonzero(self.device_id.as_bytes())
            || !require_nonzero(self.authorization_op_id.as_bytes())
            || !require_nonzero(self.bootstrap_hash.as_bytes())
        {
            return Err(GovernanceShapeError::InvalidActionPayload);
        }
        Ok(())
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ScopeIdBody {
    pub version: WireVersion,
    pub scope_kind: ScopeKind,
    pub authority_id: [u8; 32],
    pub scope_nonce: [u8; 16],
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DocumentIdBody {
    pub version: WireVersion,
    pub scope_id: ScopeId,
    pub document_kind: crate::wire::DocumentKind,
    pub partition: u32,
    pub generation: u32,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct OperationIdBody {
    pub version: WireVersion,
    pub account_id: AccountId,
    pub scope_id: ScopeId,
    pub document_id: DocumentId,
    pub author_device_id: DeviceId,
    pub author_device_generation: u32,
    pub author_manifest_id: ManifestId,
    pub source_seq: u64,
    pub previous_operation_id: Option<OperationId>,
    pub created_at_ms: u64,
    pub carrier_kind: DeviceOperationKind,
    pub schema_version: u16,
    pub payload: DomainOperationPayload,
    pub ext: crate::codec::OpaqueExtensions,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SignedOpUnsigned {
    pub version: WireVersion,
    pub operation_id: OperationId,
    pub id_body: OperationIdBody,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SignedOp {
    pub version: WireVersion,
    pub unsigned: SignedOpUnsigned,
    pub device_signature: Ed25519Signature,
}

impl DeviceRevokedWithLanesPayload {
    pub fn validate_freeze_point(&self) -> Result<(), GovernanceShapeError> {
        // ADR 0062 R5: the removal's instant is mandatory and nonzero.
        if self.revoked_at_ms == 0 {
            return Err(GovernanceShapeError::InvalidFreezePoint);
        }
        validate_revoke_shape(
            self.device_id,
            self.device_generation,
            self.frozen_seq,
            self.frozen_head,
        )
    }
}

fn validate_revoke_shape(
    device_id: DeviceId,
    device_generation: u32,
    frozen_seq: u64,
    frozen_head: Option<OperationId>,
) -> Result<(), GovernanceShapeError> {
    if !require_nonzero(device_id.as_bytes()) {
        return Err(GovernanceShapeError::ZeroDeviceId);
    }
    if device_generation == 0 {
        return Err(GovernanceShapeError::InvalidDeviceGeneration);
    }
    match (frozen_seq, frozen_head) {
        (0, None) => Ok(()),
        (1.., Some(head)) if require_nonzero(head.as_bytes()) => Ok(()),
        (1.., Some(_)) => Err(GovernanceShapeError::ZeroOperationId),
        _ => Err(GovernanceShapeError::InvalidFreezePoint),
    }
}

impl ScopeIdBody {
    #[must_use]
    pub fn account(account_id: AccountId) -> Self {
        Self {
            version: WireVersion::new(),
            scope_kind: ScopeKind::ACCOUNT,
            authority_id: account_id.into_bytes(),
            scope_nonce: [0; 16],
        }
    }

    pub fn validate_account_scope(&self) -> Result<(), GovernanceShapeError> {
        if self.scope_kind != ScopeKind::ACCOUNT || self.scope_nonce != [0; 16] {
            return Err(GovernanceShapeError::InvalidAccountScope);
        }
        Ok(())
    }
}

impl OperationIdBody {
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

impl SignedOpUnsigned {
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

impl SignedOp {
    pub fn validate_integrity(&self) -> Result<(), GovernanceShapeError> {
        self.unsigned.validate_integrity()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum GovernanceShapeError {
    #[error("governance parents must be strictly sorted and unique")]
    GovernanceParentsNotSortedUnique,
    #[error("account id must not be zero")]
    ZeroAccountId,
    #[error("governance parent id must not be zero")]
    ZeroGovernanceParentId,
    #[error("device id must not be zero")]
    ZeroDeviceId,
    #[error("frozen operation id must not be zero")]
    ZeroOperationId,
    #[error("device generation must be at least one")]
    InvalidDeviceGeneration,
    #[error("device signing key must not be zero")]
    ZeroSigningKey,
    #[error("device encryption key must not be zero")]
    ZeroEncryptionKey,
    #[error("device EndpointId must not be zero")]
    ZeroEndpointId,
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

/// A word restore has no pairing bootstrap. Bind its self-activation to the
/// exact pending authorization and authenticated history being installed.
/// The opened vault provenance is checked by the Store's atomic installation.
pub fn derive_device_restore_install_hash(
    authorization: &GovernanceEnvelope,
    history: &crate::manifest_authority::ManifestAuthorityCommitment,
) -> Result<crate::pairing_bootstrap::PairingBootstrapHash, CanonicalWireError> {
    let authorization = crate::codec::encode_canonical_body(authorization)?;
    let history = crate::codec::encode_canonical_body(history)?;
    let mut hash = blake3::Hasher::new_derive_key("hub.device-restore-install.v1");
    hash.update(&(authorization.len() as u64).to_le_bytes());
    hash.update(&authorization);
    hash.update(&(history.len() as u64).to_le_bytes());
    hash.update(&history);
    Ok(crate::pairing_bootstrap::PairingBootstrapHash::from_bytes(
        *hash.finalize().as_bytes(),
    ))
}

pub fn derive_operation_id(body: &OperationIdBody) -> Result<OperationId, CanonicalWireError> {
    let canonical = crate::codec::encode_canonical_body(body)?;
    Ok(OperationId::from_bytes(blake3::derive_key(
        IdentifierDomain::Operation.as_str(),
        &canonical,
    )))
}

pub fn derive_scope_id(body: &ScopeIdBody) -> Result<ScopeId, CanonicalWireError> {
    let canonical = crate::codec::encode_canonical_body(body)?;
    Ok(ScopeId::from_bytes(blake3::derive_key(
        IdentifierDomain::Scope.as_str(),
        &canonical,
    )))
}

pub fn derive_document_id(body: &DocumentIdBody) -> Result<DocumentId, CanonicalWireError> {
    let canonical = crate::codec::encode_canonical_body(body)?;
    Ok(DocumentId::from_bytes(blake3::derive_key(
        IdentifierDomain::Document.as_str(),
        &canonical,
    )))
}

canonical_body!(
    DeviceActivatedPayload,
    "device-activated-v1",
    GOVERNANCE_ACTION_PAYLOAD_BYTES,
    DeviceActivatedPayload::validate_shape;
    ext = crate::limits::SMALL_EXTENSION_BYTES
);
canonical_body!(
    DeviceRevokedWithLanesPayload,
    "device-revoked-with-lanes-v1",
    GOVERNANCE_ACTION_PAYLOAD_BYTES,
    DeviceRevokedWithLanesPayload::validate_freeze_point;
    ext = crate::limits::SMALL_EXTENSION_BYTES
);
canonical_body!(
    ScopeIdBody,
    "scope-id-body-v1",
    128,
    ScopeIdBody::validate_account_scope
);
canonical_body!(DocumentIdBody, "document-id-body-v1", 128);
canonical_body!(
    OperationIdBody,
    "operation-id-body-v1",
    GOVERNANCE_SIGNED_OP_BODY_BYTES,
    OperationIdBody::validate_source_link;
    ext = crate::limits::SMALL_EXTENSION_BYTES
);
canonical_body!(
    SignedOpUnsigned,
    "signed-op-unsigned-v1",
    GOVERNANCE_SIGNED_OP_BODY_BYTES,
    SignedOpUnsigned::validate_integrity;
    forward_ext = id_body, crate::limits::SMALL_EXTENSION_BYTES
);
canonical_body!(
    SignedOp,
    "signed-op-v1",
    GOVERNANCE_SIGNED_OP_BODY_BYTES,
    SignedOp::validate_integrity;
    nested = |value: &SignedOp| crate::codec::validate_nested_body(&value.unsigned)
);

impl WireBody for GovernanceEnvelope {
    const MESSAGE_TYPE: MessageType = MessageType::RootGovernance;
}

impl WireBody for SignedOp {
    const MESSAGE_TYPE: MessageType = MessageType::DeviceOperation;
}
