//! Scoped signed-operation carriers for ADR 0055, before production cutover.
//!
//! Shape/integrity checks do not authenticate a proof, authorize a grant, or
//! validate a payload. Admission must replay exact scoped signed closure.

use serde::{Deserialize, Deserializer, Serialize, Serializer, de};

use crate::{
    bounded::BoundedVec,
    codec::{
        CanonicalBody, CanonicalShapeError, CanonicalWireError, encode_canonical_body, private,
    },
    domains::IdentifierDomain,
    ids::{AccountId, DeviceId, ManifestId, RoomOperationId},
    limits::{
        ROOM_SCOPE_PROOF_REF_BYTES, ROOM_SCOPED_ANCHOR_BYTES, ROOM_SCOPED_ANCHOR_HEADS,
        ROOM_SCOPED_AUTHORITY_BYTES, SIGNED_ROOM_OPERATION_BYTES,
    },
    room_operation::{RoomOperationBody, RoomOperationCausalParents, RoomOperationKind},
    room_scope::{RoomScopeGenerationIdBody, RoomScopeIdBody, RoomScopeKind, derive_room_scope_id},
    wire::{Ed25519Signature, WireVersion},
};

/// References partition state, not an actor's permission to act in it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoomScopeProofReference {
    pub scope: RoomScopeIdBody,
    pub generation: RoomScopeGenerationIdBody,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RoomScopedGrantKind(u16);

impl RoomScopedGrantKind {
    pub const PUBLIC_GENESIS: Self = Self(1);
    pub const PUBLIC_OPERATION: Self = Self(2);
    pub const CHANNEL_OPERATION: Self = Self(3);

    #[must_use]
    pub const fn code(self) -> u16 {
        self.0
    }

    pub const fn from_code(code: u16) -> Result<Self, RoomScopedOperationShapeError> {
        match code {
            1..=3 => Ok(Self(code)),
            _ => Err(RoomScopedOperationShapeError::InvalidGrant),
        }
    }
}

impl Serialize for RoomScopedGrantKind {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_u16(self.0)
    }
}

impl<'de> Deserialize<'de> for RoomScopedGrantKind {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        Self::from_code(u16::deserialize(deserializer)?).map_err(de::Error::custom)
    }
}

/// The operation must belong to the selected proof's scope and retained closure.
/// Genesis is only the still-current public genesis owner's authority. A
/// writer lane names its author's membership incarnation as a public
/// operation (ADR 0055 owner decision 31).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoomScopedGrantReference {
    pub kind: RoomScopedGrantKind,
    pub operation_id: Option<RoomOperationId>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoomScopedOperationAuthority {
    pub space_proof: RoomScopeProofReference,
    pub channel_proof: Option<RoomScopeProofReference>,
    pub authorizing_grant: RoomScopedGrantReference,
}

/// The governance an operation was written under (P-SPACE-AUTHZ section 1):
/// the Space-scope heads its author had admitted and, for a writer lane, its
/// channel's authority-scope heads, each the newest
/// [`ROOM_SCOPED_ANCHOR_HEADS`] when there are more, strictly ascending. A
/// loss that does not state its subject's cut takes from an operation
/// exactly when it lies in its anchor's causal past. A channel-scope record
/// names its channel's heads as parents already, so its anchor names the
/// Space's alone.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoomScopedAnchor {
    pub space: BoundedVec<RoomOperationId, ROOM_SCOPED_ANCHOR_HEADS>,
    pub channel: BoundedVec<RoomOperationId, ROOM_SCOPED_ANCHOR_HEADS>,
}

impl RoomScopedAnchor {
    /// At least one Space head; every id nonzero, each part strictly
    /// ascending.
    pub fn validate_shape(&self) -> Result<(), RoomScopedOperationShapeError> {
        if self.space.is_empty() {
            return Err(RoomScopedOperationShapeError::InvalidAnchor);
        }
        for part in [self.space.as_slice(), self.channel.as_slice()] {
            let ascending = part.windows(2).all(|pair| pair[0] < pair[1]);
            if !ascending || part.iter().any(|id| id.as_bytes() == &[0; 32]) {
                return Err(RoomScopedOperationShapeError::InvalidAnchor);
            }
        }
        Ok(())
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoomScopedOperationIdBody {
    pub version: WireVersion,
    pub scope: RoomScopeIdBody,
    pub author_account_id: AccountId,
    pub author_device_id: DeviceId,
    pub author_device_generation: u32,
    pub author_manifest_id: ManifestId,
    pub author_seq: u64,
    pub previous_operation_id: Option<RoomOperationId>,
    /// Same operation scope only. Cross-scope authority uses the typed references.
    pub causal_parents: RoomOperationCausalParents,
    pub authority: RoomScopedOperationAuthority,
    pub created_at_ms: u64,
    pub operation_kind: RoomOperationKind,
    pub operation_body: RoomOperationBody,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoomScopedOperationUnsigned {
    pub version: WireVersion,
    pub operation_id: RoomOperationId,
    pub id_body: RoomScopedOperationIdBody,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SignedRoomScopedOperation {
    pub version: WireVersion,
    pub unsigned: RoomScopedOperationUnsigned,
    pub device_signature: Ed25519Signature,
}

impl RoomScopeProofReference {
    pub fn validate_shape(&self) -> Result<(), RoomScopedOperationShapeError> {
        self.scope
            .validate_shape()
            .map_err(|_| RoomScopedOperationShapeError::InvalidScope)?;
        if !matches!(
            self.scope.kind,
            RoomScopeKind::SPACE_GOVERNANCE | RoomScopeKind::CHANNEL_AUTHORITY
        ) {
            return Err(RoomScopedOperationShapeError::InvalidScope);
        }
        self.generation
            .validate_shape()
            .map_err(|_| RoomScopedOperationShapeError::InvalidScope)?;
        if self.generation.scope_id
            != derive_room_scope_id(&self.scope)
                .map_err(|_| RoomScopedOperationShapeError::InvalidScope)?
        {
            return Err(RoomScopedOperationShapeError::InvalidScope);
        }
        Ok(())
    }
}

impl RoomScopedGrantReference {
    pub fn validate_shape(&self) -> Result<(), RoomScopedOperationShapeError> {
        match (self.kind, self.operation_id) {
            (RoomScopedGrantKind::PUBLIC_GENESIS, None) => Ok(()),
            (
                RoomScopedGrantKind::PUBLIC_OPERATION | RoomScopedGrantKind::CHANNEL_OPERATION,
                Some(id),
            ) if id.as_bytes() != &[0; 32] => Ok(()),
            _ => Err(RoomScopedOperationShapeError::InvalidGrant),
        }
    }
}

impl RoomScopedOperationAuthority {
    pub fn validate_shape(&self) -> Result<(), RoomScopedOperationShapeError> {
        self.space_proof.validate_shape()?;
        self.authorizing_grant.validate_shape()?;
        if self.space_proof.scope.kind != RoomScopeKind::SPACE_GOVERNANCE {
            return Err(RoomScopedOperationShapeError::InvalidScope);
        }
        if let Some(channel) = &self.channel_proof {
            channel.validate_shape()?;
            if channel.scope.kind != RoomScopeKind::CHANNEL_AUTHORITY
                || channel.scope.room_id != self.space_proof.scope.room_id
            {
                return Err(RoomScopedOperationShapeError::InvalidScope);
            }
        } else if self.authorizing_grant.kind == RoomScopedGrantKind::CHANNEL_OPERATION {
            return Err(RoomScopedOperationShapeError::InvalidGrant);
        }
        Ok(())
    }
}

impl RoomScopedOperationIdBody {
    pub fn validate_shape(&self) -> Result<(), RoomScopedOperationShapeError> {
        self.scope
            .validate_shape()
            .map_err(|_| RoomScopedOperationShapeError::InvalidScope)?;
        self.authority.validate_shape()?;
        if self.authority.space_proof.scope.room_id != self.scope.room_id {
            return Err(RoomScopedOperationShapeError::InvalidScope);
        }
        match self.scope.kind {
            RoomScopeKind::SPACE_GOVERNANCE
            | RoomScopeKind::ADMIN_CONTROL
            | RoomScopeKind::ACCOUNT_CATALOG => {
                if self.authority.channel_proof.is_some() {
                    return Err(RoomScopedOperationShapeError::InvalidScope);
                }
            }
            RoomScopeKind::CHANNEL_AUTHORITY | RoomScopeKind::WRITER_LANE => {
                if let Some(channel) = &self.authority.channel_proof
                    && channel.scope.channel_id != self.scope.channel_id
                {
                    return Err(RoomScopedOperationShapeError::InvalidScope);
                }
                // A writer lane belongs to its author's membership
                // incarnation (ADR 0055 owner decision 31): a Space-scope
                // operation, the Space genesis for the owner. It still writes
                // under its channel, so it carries that channel's proof.
                if self.scope.kind == RoomScopeKind::WRITER_LANE
                    && (self.scope.subject_account_id != Some(self.author_account_id)
                        || self.authority.channel_proof.is_none()
                        || self.authority.authorizing_grant.kind
                            != RoomScopedGrantKind::PUBLIC_OPERATION
                        || self.authority.authorizing_grant.operation_id
                            != self.scope.authority_grant_id)
                {
                    return Err(RoomScopedOperationShapeError::InvalidGrant);
                }
            }
            _ => return Err(RoomScopedOperationShapeError::InvalidScope),
        }
        if self.author_account_id.as_bytes() == &[0; 32]
            || self.author_device_id.as_bytes() == &[0; 32]
            || self.author_device_generation == 0
            || self.author_manifest_id.as_bytes() == &[0; 32]
        {
            return Err(RoomScopedOperationShapeError::InvalidAuthor);
        }
        match (self.author_seq, self.previous_operation_id) {
            (1, None) => {}
            (2.., Some(id)) if id.as_bytes() != &[0; 32] => {}
            _ => return Err(RoomScopedOperationShapeError::InvalidSequence),
        }
        if self
            .causal_parents
            .as_slice()
            .iter()
            .any(|id| id.as_bytes() == &[0; 32])
            || self
                .causal_parents
                .as_slice()
                .windows(2)
                .any(|pair| pair[0] >= pair[1])
        {
            return Err(RoomScopedOperationShapeError::InvalidParents);
        }
        if self.created_at_ms == 0 || self.operation_body.is_empty() {
            return Err(RoomScopedOperationShapeError::InvalidPayload);
        }
        Ok(())
    }
}

impl RoomScopedOperationUnsigned {
    pub fn validate_integrity(&self) -> Result<(), RoomScopedOperationShapeError> {
        self.id_body.validate_shape()?;
        if derive_room_scoped_operation_id(&self.id_body)
            .map_err(|_| RoomScopedOperationShapeError::IdentifierMismatch)?
            != self.operation_id
        {
            return Err(RoomScopedOperationShapeError::IdentifierMismatch);
        }
        Ok(())
    }
}

impl SignedRoomScopedOperation {
    /// Shape and identifier only; the supplied device signature is not checked here.
    pub fn validate_integrity(&self) -> Result<(), RoomScopedOperationShapeError> {
        self.unsigned.validate_integrity()
    }
}

pub fn derive_room_scoped_operation_id(
    body: &RoomScopedOperationIdBody,
) -> Result<RoomOperationId, CanonicalWireError> {
    Ok(RoomOperationId::from_bytes(blake3::derive_key(
        IdentifierDomain::RoomScopedOperation.as_str(),
        &encode_canonical_body(body)?,
    )))
}

/// The 16-byte digest of one (topic, account) pair's content-judging
/// governance inputs, as `hub-room`'s fingerprint module encodes them (ADR
/// 0055 plan slice S46b): local change detection that tells which lanes a
/// governance change can touch, stored per device and never sent.
#[must_use]
pub fn derive_room_scoped_content_fingerprint(inputs: &[u8]) -> [u8; 16] {
    let digest = blake3::derive_key(
        IdentifierDomain::RoomScopedContentFingerprint.as_str(),
        inputs,
    );
    let mut fingerprint = [0; 16];
    fingerprint.copy_from_slice(&digest[..16]);
    fingerprint
}

macro_rules! canonical {
    ($body:ty, $name:literal, $limit:ident, $validate:ident) => {
        impl private::Sealed for $body {}
        impl CanonicalBody for $body {
            const BODY_NAME: &'static str = $name;
            const MAX_BODY_BYTES: usize = $limit;
            fn validate_shape(&self) -> Result<(), CanonicalShapeError> {
                <$body>::$validate(self)
                    .map_err(|_| CanonicalShapeError::new("invalid scoped room operation"))
            }
        }
    };
}

canonical!(
    RoomScopedAnchor,
    "room-scoped-anchor-v1",
    ROOM_SCOPED_ANCHOR_BYTES,
    validate_shape
);
canonical!(
    RoomScopeProofReference,
    "room-scope-proof-reference-v1",
    ROOM_SCOPE_PROOF_REF_BYTES,
    validate_shape
);
canonical!(
    RoomScopedOperationAuthority,
    "room-scoped-operation-authority-v1",
    ROOM_SCOPED_AUTHORITY_BYTES,
    validate_shape
);
canonical!(
    RoomScopedOperationIdBody,
    "room-scoped-operation-id-body-v1",
    SIGNED_ROOM_OPERATION_BYTES,
    validate_shape
);
canonical!(
    RoomScopedOperationUnsigned,
    "room-scoped-operation-unsigned-v1",
    SIGNED_ROOM_OPERATION_BYTES,
    validate_integrity
);
canonical!(
    SignedRoomScopedOperation,
    "signed-room-scoped-operation-v1",
    SIGNED_ROOM_OPERATION_BYTES,
    validate_integrity
);

#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum RoomScopedOperationShapeError {
    #[error("invalid or mismatched authority scope")]
    InvalidScope,
    #[error("invalid scoped grant reference")]
    InvalidGrant,
    #[error("invalid account/device/manifest selector")]
    InvalidAuthor,
    #[error("invalid scoped author sequence or predecessor")]
    InvalidSequence,
    #[error("causal parents must be nonzero, sorted and unique")]
    InvalidParents,
    #[error("empty operation payload or zero display timestamp")]
    InvalidPayload,
    #[error("scoped operation identifier mismatch")]
    IdentifierMismatch,
    #[error("an anchor names no Space head, a zero id, or ids out of order")]
    InvalidAnchor,
}
