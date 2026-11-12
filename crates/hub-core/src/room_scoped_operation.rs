//! Scoped signed-operation carriers for ADR 0055, before production cutover.
//!
//! Shape/integrity checks do not authenticate a proof, authorize a grant, or
//! validate a payload. Admission must replay exact scoped signed closure.

use crate::codec::canonical_body;
use crate::wire::open_u16_registry;
use serde::{Deserialize, Serialize};

use crate::{
    bounded::BoundedVec,
    codec::{
        CanonicalBody, CanonicalShapeError, CanonicalWireError, UnknownPart, encode_canonical_body,
        encode_canonical_body_preserving_unknown, validate_nested_body,
    },
    domains::IdentifierDomain,
    ids::{AccountId, DeviceId, ManifestId, RoomOperationId},
    limits::{
        ROOM_SCOPE_PROOF_REF_BYTES, ROOM_SCOPED_ANCHOR_BYTES, ROOM_SCOPED_ANCHOR_HEADS,
        ROOM_SCOPED_AUTHORITY_BYTES, SIGNED_ROOM_OPERATION_BYTES,
    },
    room_operation::{RoomOperationBody, RoomOperationCausalParents, RoomOperationKind},
    room_scope::{
        RoomScopeGenerationIdBody, RoomScopeIdBody, RoomScopeKind, RoomScopeShapeError,
        derive_room_scope_id,
    },
    wire::{Ed25519Signature, WireVersion},
};

/// References partition state, not an actor's permission to act in it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoomScopeProofReference {
    pub scope: RoomScopeIdBody,
    pub generation: RoomScopeGenerationIdBody,
}

open_u16_registry!(
    /// What authorizes a scoped operation. Open (P-FORWARD-COMPAT D3): a grant of a kind this
    /// build does not know is unknown, never malformed, and authorizes nothing.
    RoomScopedGrantKind {
        PUBLIC_GENESIS = 1,
        PUBLIC_OPERATION = 2,
        CHANNEL_OPERATION = 3,
    }
);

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
    pub ext: crate::codec::OpaqueExtensions,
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

/// A scope's shape error as an operation reports it: a kind this build does not know stays
/// unknown.
fn scope_error(error: RoomScopeShapeError) -> RoomScopedOperationShapeError {
    match error {
        RoomScopeShapeError::UnknownKind(code) => RoomScopedOperationShapeError::UnknownKind(code),
        _ => RoomScopedOperationShapeError::InvalidScope,
    }
}

impl RoomScopeProofReference {
    pub fn validate_shape(&self) -> Result<(), RoomScopedOperationShapeError> {
        self.scope.validate_shape().map_err(scope_error)?;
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
        if !self.kind.is_known() {
            return Err(RoomScopedOperationShapeError::UnknownKind(self.kind.code()));
        }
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
        self.scope.validate_shape().map_err(scope_error)?;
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

    /// P-FORWARD-COMPAT: the part of this operation this build does not know -- a scope or
    /// grant kind, or a critical extension field -- or `None` when it knows the whole operation,
    /// whose integrity then holds. An unknown operation still carries its own id, the identifier
    /// of its id body's canonical bytes, so a reader can name what it left out; it is never
    /// admitted and confers nothing. A malformed operation, or an unknown one whose id does not
    /// match, is an error.
    pub fn unknown_part(&self) -> Result<Option<UnknownPart>, CanonicalWireError> {
        let malformed = || CanonicalWireError::InvalidShape {
            body_name: <Self as CanonicalBody>::BODY_NAME,
            error: CanonicalShapeError::new("invalid signed-room-scoped-operation-v1"),
        };
        let part = match validate_nested_body(self) {
            Ok(()) => match self.validate_integrity() {
                Ok(()) => return Ok(None),
                Err(RoomScopedOperationShapeError::UnknownKind(code)) => UnknownPart::Kind(code),
                Err(_) => return Err(malformed()),
            },
            Err(CanonicalWireError::Unknown(part)) => part,
            Err(error) => return Err(error),
        };
        let id_body = encode_canonical_body_preserving_unknown(&self.unsigned.id_body)?;
        if operation_id(&id_body) != self.unsigned.operation_id {
            return Err(malformed());
        }
        Ok(Some(part))
    }
}

/// The identifier of an operation whose id body encodes canonically as `id_body`.
fn operation_id(id_body: &[u8]) -> RoomOperationId {
    RoomOperationId::from_bytes(blake3::derive_key(
        IdentifierDomain::RoomScopedOperation.as_str(),
        id_body,
    ))
}

pub fn derive_room_scoped_operation_id(
    body: &RoomScopedOperationIdBody,
) -> Result<RoomOperationId, CanonicalWireError> {
    Ok(operation_id(&encode_canonical_body(body)?))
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

canonical_body!(
    RoomScopedAnchor,
    "room-scoped-anchor-v1",
    ROOM_SCOPED_ANCHOR_BYTES,
    RoomScopedAnchor::validate_shape
);
/// An operation body's canonical shape error: unknown for a kind this build does not know, else
/// `reason`.
fn operation_shape_error(
    error: RoomScopedOperationShapeError,
    reason: &'static str,
) -> CanonicalShapeError {
    match error {
        RoomScopedOperationShapeError::UnknownKind(code) => CanonicalShapeError::unknown(code),
        _ => CanonicalShapeError::new(reason),
    }
}

canonical_body!(
    RoomScopeProofReference,
    "room-scope-proof-reference-v1",
    ROOM_SCOPE_PROOF_REF_BYTES,
    RoomScopeProofReference::validate_shape
        => |error| operation_shape_error(error, "invalid room-scope-proof-reference-v1")
);
canonical_body!(
    RoomScopedOperationAuthority,
    "room-scoped-operation-authority-v1",
    ROOM_SCOPED_AUTHORITY_BYTES,
    RoomScopedOperationAuthority::validate_shape
        => |error| operation_shape_error(error, "invalid room-scoped-operation-authority-v1")
);
canonical_body!(
    RoomScopedOperationIdBody,
    "room-scoped-operation-id-body-v1",
    SIGNED_ROOM_OPERATION_BYTES,
    RoomScopedOperationIdBody::validate_shape
        => |error| operation_shape_error(error, "invalid room-scoped-operation-id-body-v1");
    ext = crate::limits::SMALL_EXTENSION_BYTES
);
canonical_body!(
    RoomScopedOperationUnsigned,
    "room-scoped-operation-unsigned-v1",
    SIGNED_ROOM_OPERATION_BYTES,
    RoomScopedOperationUnsigned::validate_integrity
        => |error| operation_shape_error(error, "invalid room-scoped-operation-unsigned-v1");
    forward_ext = id_body, crate::limits::SMALL_EXTENSION_BYTES
);
canonical_body!(
    SignedRoomScopedOperation,
    "signed-room-scoped-operation-v1",
    SIGNED_ROOM_OPERATION_BYTES,
    SignedRoomScopedOperation::validate_integrity
        => |error| operation_shape_error(error, "invalid signed-room-scoped-operation-v1");
    nested = |value: &SignedRoomScopedOperation| validate_nested_body(&value.unsigned)
);

#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum RoomScopedOperationShapeError {
    /// A scope or grant kind this build does not know (P-FORWARD-COMPAT D3).
    #[error("scope or grant kind {0} is unknown to this build")]
    UnknownKind(u16),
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
