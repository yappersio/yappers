//! Explicit V1 governance and device source-chain wire bodies.

use serde::{Deserialize, Serialize};

use crate::{
    bounded::{BoundedBytes, BoundedVec},
    codec::{CanonicalBody, CanonicalShapeError, CanonicalWireError, WireBody, private},
    domains::IdentifierDomain,
    ids::{
        AccountId, DeviceId, DocumentId, GovernanceOpId, IrohEndpointId, MailboxInboxId,
        ManifestId, OperationId, ScopeId,
    },
    limits::{
        GOVERNANCE_HEADS_PARENTS, GOVERNANCE_SIGNED_OP_BODY_BYTES, SIGNED_OP_DOMAIN_PAYLOAD_BYTES,
    },
    message::MessageType,
    validation::{StableDeviceAuthorityIssue, require_nonzero, validate_stable_device_authority},
    wire::{
        DeviceOperationKind, Ed25519PublicKey, Ed25519Signature, GovernanceActionKind, ScopeKind,
        SparseMerkleRoot, WireVersion, X25519PublicKey,
    },
};

pub type GovernanceRefs = BoundedVec<GovernanceOpId, GOVERNANCE_HEADS_PARENTS>;
pub type DomainOperationPayload = BoundedBytes<SIGNED_OP_DOMAIN_PAYLOAD_BYTES>;
pub type GovernanceActionPayload = BoundedBytes<SIGNED_OP_DOMAIN_PAYLOAD_BYTES>;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeviceAuthorizedPayload {
    pub version: WireVersion,
    pub device_id: DeviceId,
    pub device_generation: u32,
    pub signing_public_key: Ed25519PublicKey,
    pub encryption_public_key: X25519PublicKey,
    pub iroh_endpoint_id: IrohEndpointId,
    pub mailbox_inbox_id: MailboxInboxId,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeviceRevokedPayload {
    pub version: WireVersion,
    pub device_id: DeviceId,
    pub device_generation: u32,
    pub frozen_seq: u64,
    pub frozen_head: Option<OperationId>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeviceRevokedWithLanesPayload {
    pub version: WireVersion,
    pub device_id: DeviceId,
    pub device_generation: u32,
    pub frozen_seq: u64,
    pub frozen_head: Option<OperationId>,
    pub relationship_lane_map_root: SparseMerkleRoot,
    pub room_lane_map_root: Option<SparseMerkleRoot>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct GovernanceOpIdBody {
    pub version: WireVersion,
    pub account_id: AccountId,
    pub parents: GovernanceRefs,
    pub logical_height: u64,
    pub action_kind: GovernanceActionKind,
    pub action_schema_version: u16,
    pub action_payload: GovernanceActionPayload,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RootGovernanceUnsigned {
    pub version: WireVersion,
    pub governance_op_id: GovernanceOpId,
    pub id_body: GovernanceOpIdBody,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GovernanceEnvelopeFields {
    pub version: WireVersion,
    pub unsigned: RootGovernanceUnsigned,
    pub root_signature: Ed25519Signature,
}

/// Root rows keep their original untagged encoding. Device nodes have an explicit
/// discriminator and an independently verified signing key. The reducer binds that
/// key to the selected root authorization; possession alone grants no authority.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum GovernanceEnvelope {
    Device { device: DeviceGovernanceEnvelope },
    Root(GovernanceEnvelopeFields),
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DeviceGovernanceEnvelope {
    pub signing_public_key: Ed25519PublicKey,
    pub envelope: GovernanceEnvelopeFields,
}

// Existing APIs retain their source name while carrying both explicit forms.
pub type RootGovernanceEnvelope = GovernanceEnvelope;

// Postcard has no deserialize_any. Dispatch on the first u16 directly: old root
// rows begin with wire version 1; 0 is reserved for the new device-only form.
// Each visitor consumes exactly its own fields even when nested in a vector.
impl Serialize for GovernanceEnvelope {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        use serde::ser::SerializeTuple;
        let mut tuple =
            serializer.serialize_tuple(if matches!(self, Self::Root(_)) { 3 } else { 4 })?;
        match self {
            Self::Root(envelope) => {
                tuple.serialize_element(&envelope.version)?;
                tuple.serialize_element(&envelope.unsigned)?;
                tuple.serialize_element(&envelope.root_signature)?;
            }
            Self::Device { device } => {
                tuple.serialize_element(&0_u16)?;
                tuple.serialize_element(&device.signing_public_key)?;
                tuple.serialize_element(&device.envelope.unsigned)?;
                tuple.serialize_element(&device.envelope.root_signature)?;
            }
        }
        tuple.end()
    }
}

impl<'de> Deserialize<'de> for GovernanceEnvelope {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct EnvelopeVisitor;
        impl<'de> serde::de::Visitor<'de> for EnvelopeVisitor {
            type Value = GovernanceEnvelope;
            fn expecting(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                formatter.write_str("a root or device governance envelope")
            }
            fn visit_seq<A: serde::de::SeqAccess<'de>>(
                self,
                mut seq: A,
            ) -> Result<Self::Value, A::Error> {
                use serde::de::Error;
                let code: u16 = seq
                    .next_element()?
                    .ok_or_else(|| A::Error::custom("missing governance discriminator"))?;
                let signing_public_key = match code {
                    0 => Some(
                        seq.next_element()?
                            .ok_or_else(|| A::Error::custom("missing device signing key"))?,
                    ),
                    1 => None,
                    _ => {
                        return Err(A::Error::custom(
                            "unknown governance envelope discriminator",
                        ));
                    }
                };
                let envelope = GovernanceEnvelopeFields {
                    version: WireVersion::new(),
                    unsigned: seq
                        .next_element()?
                        .ok_or_else(|| A::Error::custom("missing governance unsigned body"))?,
                    root_signature: seq
                        .next_element()?
                        .ok_or_else(|| A::Error::custom("missing governance signature"))?,
                };
                Ok(match signing_public_key {
                    Some(signing_public_key) => GovernanceEnvelope::Device {
                        device: DeviceGovernanceEnvelope {
                            signing_public_key,
                            envelope,
                        },
                    },
                    None => GovernanceEnvelope::Root(envelope),
                })
            }
        }
        deserializer.deserialize_tuple(4, EnvelopeVisitor)
    }
}

impl std::ops::Deref for GovernanceEnvelope {
    type Target = GovernanceEnvelopeFields;
    fn deref(&self) -> &Self::Target {
        match self {
            Self::Root(envelope) => envelope,
            Self::Device { device } => &device.envelope,
        }
    }
}

impl std::ops::DerefMut for GovernanceEnvelope {
    fn deref_mut(&mut self) -> &mut Self::Target {
        match self {
            Self::Root(envelope) => envelope,
            Self::Device { device } => &mut device.envelope,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeviceActivatedPayload {
    pub version: WireVersion,
    pub account_id: AccountId,
    pub device_id: DeviceId,
    pub device_generation: u32,
    pub authorization_op_id: GovernanceOpId,
    /// Commitment to the installed pairing bootstrap, or the separately
    /// domain-separated recovery installation when restoring from words.
    pub bootstrap_hash: crate::pairing_bootstrap::PairingBootstrapHash,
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

impl DeviceRevokedPayload {
    pub fn validate_freeze_point(&self) -> Result<(), GovernanceShapeError> {
        validate_revoke_shape(
            self.device_id,
            self.device_generation,
            self.frozen_seq,
            self.frozen_head,
        )
    }
}

impl DeviceRevokedWithLanesPayload {
    pub fn validate_freeze_point(&self) -> Result<(), GovernanceShapeError> {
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

impl DeviceAuthorizedPayload {
    pub fn validate_shape_without_account(&self) -> Result<(), GovernanceShapeError> {
        validate_stable_device_authority(
            self.device_id,
            self.device_generation,
            self.signing_public_key,
            self.encryption_public_key,
            self.iroh_endpoint_id,
        )
        .map_err(|issue| match issue {
            StableDeviceAuthorityIssue::DeviceId => GovernanceShapeError::ZeroDeviceId,
            StableDeviceAuthorityIssue::DeviceGeneration => {
                GovernanceShapeError::InvalidDeviceGeneration
            }
            StableDeviceAuthorityIssue::SigningPublicKey => GovernanceShapeError::ZeroSigningKey,
            StableDeviceAuthorityIssue::EncryptionPublicKey => {
                GovernanceShapeError::ZeroEncryptionKey
            }
            StableDeviceAuthorityIssue::IrohEndpointId => GovernanceShapeError::ZeroEndpointId,
        })?;
        if !require_nonzero(self.mailbox_inbox_id.as_bytes()) {
            return Err(GovernanceShapeError::ZeroMailboxInboxId);
        }
        Ok(())
    }
}

impl GovernanceOpIdBody {
    pub fn validate_shape(&self) -> Result<(), GovernanceShapeError> {
        if !require_nonzero(self.account_id.as_bytes()) {
            return Err(GovernanceShapeError::ZeroAccountId);
        }
        if self
            .parents
            .as_slice()
            .iter()
            .any(|parent| !require_nonzero(parent.as_bytes()))
        {
            return Err(GovernanceShapeError::ZeroGovernanceParentId);
        }
        if !is_strictly_sorted(self.parents.as_slice()) {
            return Err(GovernanceShapeError::GovernanceParentsNotSortedUnique);
        }
        if self.action_schema_version != 1
            && !(self.action_kind == GovernanceActionKind::AUTHORIZE
                && self.action_schema_version == 2)
        {
            return Err(GovernanceShapeError::UnsupportedActionSchema);
        }
        if (self.parents.is_empty() && self.logical_height != 0)
            || (!self.parents.is_empty() && self.logical_height == 0)
        {
            return Err(GovernanceShapeError::InvalidLogicalHeight);
        }
        match self.action_kind {
            GovernanceActionKind::AUTHORIZE => {
                let payload = crate::codec::decode_canonical_body::<DeviceAuthorizedPayload>(
                    self.action_payload.as_slice(),
                )
                .map_err(|_| GovernanceShapeError::InvalidActionPayload)?;
                payload.validate_shape_without_account()?;
            }
            GovernanceActionKind::REVOKE => {
                crate::codec::decode_canonical_body::<DeviceRevokedPayload>(
                    self.action_payload.as_slice(),
                )
                .map_err(|_| GovernanceShapeError::InvalidActionPayload)?;
            }
            GovernanceActionKind::REVOKE_WITH_LANES => {
                crate::codec::decode_canonical_body::<DeviceRevokedWithLanesPayload>(
                    self.action_payload.as_slice(),
                )
                .map_err(|_| GovernanceShapeError::InvalidActionPayload)?;
            }
            GovernanceActionKind::DEVICE_ACTIVATED => {
                let payload = crate::codec::decode_canonical_body::<DeviceActivatedPayload>(
                    self.action_payload.as_slice(),
                )
                .map_err(|_| GovernanceShapeError::InvalidActionPayload)?;
                if payload.account_id != self.account_id || self.parents.is_empty() {
                    return Err(GovernanceShapeError::InvalidActionPayload);
                }
            }
            _ => return Err(GovernanceShapeError::InvalidActionPayload),
        }
        Ok(())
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

impl RootGovernanceUnsigned {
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

impl RootGovernanceEnvelope {
    pub fn validate_integrity(&self) -> Result<(), GovernanceShapeError> {
        self.unsigned.validate_integrity()?;
        if matches!(self, Self::Device { .. })
            != (self.unsigned.id_body.action_kind == GovernanceActionKind::DEVICE_ACTIVATED)
        {
            return Err(GovernanceShapeError::InvalidActionPayload);
        }
        Ok(())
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

fn is_strictly_sorted<T: Ord>(values: &[T]) -> bool {
    values.windows(2).all(|pair| pair[0] < pair[1])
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
    #[error("mailbox inbox id must not be zero")]
    ZeroMailboxInboxId,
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
    body: &GovernanceOpIdBody,
) -> Result<GovernanceOpId, CanonicalWireError> {
    let canonical = crate::codec::encode_canonical_body(body)?;
    Ok(GovernanceOpId::from_bytes(blake3::derive_key(
        IdentifierDomain::GovernanceOperation.as_str(),
        &canonical,
    )))
}

/// A word restore has no pairing bootstrap. Bind its self-activation to the
/// exact pending authorization and authenticated history being installed.
/// The opened vault provenance is checked by the Store's atomic installation.
pub fn derive_device_restore_install_hash(
    authorization: &RootGovernanceEnvelope,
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

macro_rules! canonical_body {
    ($type:ty, $name:literal, $max:expr) => {
        impl private::Sealed for $type {}

        impl CanonicalBody for $type {
            const BODY_NAME: &'static str = $name;
            const MAX_BODY_BYTES: usize = $max;
        }
    };
    ($type:ty, $name:literal, $max:expr, $validator:expr) => {
        impl private::Sealed for $type {}

        impl CanonicalBody for $type {
            const BODY_NAME: &'static str = $name;
            const MAX_BODY_BYTES: usize = $max;

            fn validate_shape(&self) -> Result<(), CanonicalShapeError> {
                ($validator)(self).map_err(|_| CanonicalShapeError::new(concat!("invalid ", $name)))
            }
        }
    };
}

canonical_body!(
    DeviceActivatedPayload,
    "device-activated-v1",
    SIGNED_OP_DOMAIN_PAYLOAD_BYTES,
    DeviceActivatedPayload::validate_shape
);
canonical_body!(
    DeviceAuthorizedPayload,
    "device-authorized-v1",
    SIGNED_OP_DOMAIN_PAYLOAD_BYTES,
    DeviceAuthorizedPayload::validate_shape_without_account
);
canonical_body!(
    DeviceRevokedPayload,
    "device-revoked-v1",
    SIGNED_OP_DOMAIN_PAYLOAD_BYTES,
    DeviceRevokedPayload::validate_freeze_point
);
canonical_body!(
    DeviceRevokedWithLanesPayload,
    "device-revoked-with-lanes-v1",
    SIGNED_OP_DOMAIN_PAYLOAD_BYTES,
    DeviceRevokedWithLanesPayload::validate_freeze_point
);
canonical_body!(
    GovernanceOpIdBody,
    "governance-op-id-body-v1",
    GOVERNANCE_SIGNED_OP_BODY_BYTES,
    GovernanceOpIdBody::validate_shape
);
canonical_body!(
    RootGovernanceUnsigned,
    "root-governance-unsigned-v1",
    GOVERNANCE_SIGNED_OP_BODY_BYTES,
    RootGovernanceUnsigned::validate_integrity
);
canonical_body!(
    RootGovernanceEnvelope,
    "root-governance-v1",
    GOVERNANCE_SIGNED_OP_BODY_BYTES,
    RootGovernanceEnvelope::validate_integrity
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
    OperationIdBody::validate_source_link
);
canonical_body!(
    SignedOpUnsigned,
    "signed-op-unsigned-v1",
    GOVERNANCE_SIGNED_OP_BODY_BYTES,
    SignedOpUnsigned::validate_integrity
);
canonical_body!(
    SignedOp,
    "signed-op-v1",
    GOVERNANCE_SIGNED_OP_BODY_BYTES,
    SignedOp::validate_integrity
);

impl WireBody for RootGovernanceEnvelope {
    const MESSAGE_TYPE: MessageType = MessageType::RootGovernance;
}

impl WireBody for SignedOp {
    const MESSAGE_TYPE: MessageType = MessageType::DeviceOperation;
}
