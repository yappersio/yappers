//! Target-invite request context for ADR 0055, before production admission.
//! A nonmember request is not a scoped governance effect or a membership grant.

use serde::{Deserialize, Serialize};

use crate::{
    codec::{
        CanonicalBody, CanonicalShapeError, CanonicalWireError, encode_canonical_body, private,
    },
    domains::IdentifierDomain,
    ids::{AccountId, DeviceId, ManifestId, RoomId, RoomOperationId, RoomTargetJoinRequestDigest},
    limits::{
        ROOM_TARGET_JOIN_REQUEST_CLOCK_SKEW_MS, ROOM_TARGET_JOIN_REQUEST_SIGNED_BYTES,
        ROOM_TARGET_JOIN_REQUEST_UNSIGNED_BYTES,
    },
    wire::{Ed25519Signature, WireVersion},
};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoomTargetJoinRequestUnsigned {
    pub version: WireVersion,
    pub room_id: RoomId,
    pub invite_operation_id: RoomOperationId,
    pub requester_account_id: AccountId,
    pub requester_device_id: DeviceId,
    pub requester_device_generation: u32,
    pub requester_manifest_id: ManifestId,
    pub request_nonce: [u8; 32],
    pub requested_at_ms: u64,
    pub ext: crate::codec::OpaqueExtensions,
}

impl RoomTargetJoinRequestUnsigned {
    pub fn validate_shape(&self) -> Result<(), RoomTargetJoinRequestError> {
        if self.room_id.as_bytes() == &[0; 32]
            || self.invite_operation_id.as_bytes() == &[0; 32]
            || self.requester_account_id.as_bytes() == &[0; 32]
            || self.requester_device_id.as_bytes() == &[0; 32]
            || self.requester_manifest_id.as_bytes() == &[0; 32]
            || self.request_nonce == [0; 32]
        {
            return Err(RoomTargetJoinRequestError::ZeroSelector);
        }
        if self.requester_device_generation == 0 {
            return Err(RoomTargetJoinRequestError::InvalidGeneration);
        }
        Ok(())
    }

    /// Intake only: ClockSkew maps to Pending, not signature rejection.
    /// This does not verify the signature, device authority, or target invite.
    /// Late acceptance replay must use its signed acceptance time separately.
    pub fn validate_intake_time(
        &self,
        intake_at_ms: u64,
    ) -> Result<(), RoomTargetJoinRequestError> {
        self.validate_shape()?;
        if self.requested_at_ms.abs_diff(intake_at_ms) > ROOM_TARGET_JOIN_REQUEST_CLOCK_SKEW_MS {
            return Err(RoomTargetJoinRequestError::ClockSkew);
        }
        Ok(())
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SignedRoomTargetJoinRequest {
    pub version: WireVersion,
    pub unsigned: RoomTargetJoinRequestUnsigned,
    pub device_signature: Ed25519Signature,
}

impl SignedRoomTargetJoinRequest {
    pub fn validate_shape(&self) -> Result<(), RoomTargetJoinRequestError> {
        self.unsigned.validate_shape()
    }
}

/// Commits the unsigned request context, not a specific signature encoding.
pub fn derive_room_target_join_request_digest(
    request: &RoomTargetJoinRequestUnsigned,
) -> Result<RoomTargetJoinRequestDigest, CanonicalWireError> {
    Ok(RoomTargetJoinRequestDigest::from_bytes(blake3::derive_key(
        IdentifierDomain::RoomTargetJoinRequest.as_str(),
        &encode_canonical_body(request)?,
    )))
}

impl private::Sealed for RoomTargetJoinRequestUnsigned {}
impl CanonicalBody for RoomTargetJoinRequestUnsigned {
    /// bound: object -- the size of one item; nothing accumulates.
    const MAX_EXTENSION_BYTES: usize = crate::limits::SMALL_EXTENSION_BYTES;
    fn extensions(&self) -> Option<&dyn crate::codec::ExtensionRegion> {
        Some(&self.ext)
    }

    const BODY_NAME: &'static str = "room-target-join-request-unsigned-v1";
    /// bound: object -- the size of one item; nothing accumulates.
    const MAX_BODY_BYTES: usize = ROOM_TARGET_JOIN_REQUEST_UNSIGNED_BYTES;
    fn validate_shape(&self) -> Result<(), CanonicalShapeError> {
        self.validate_shape()
            .map_err(|_| CanonicalShapeError::new("invalid target join request"))
    }
}

impl private::Sealed for SignedRoomTargetJoinRequest {}
impl CanonicalBody for SignedRoomTargetJoinRequest {
    fn validate_nested_regions(&self) -> Result<(), crate::codec::CanonicalWireError> {
        let value = self;
        crate::codec::validate_nested_body(&value.unsigned)?;
        Ok(())
    }

    const BODY_NAME: &'static str = "signed-room-target-join-request-v1";
    /// bound: object -- the size of one item; nothing accumulates.
    const MAX_BODY_BYTES: usize = ROOM_TARGET_JOIN_REQUEST_SIGNED_BYTES;
    fn validate_shape(&self) -> Result<(), CanonicalShapeError> {
        self.validate_shape()
            .map_err(|_| CanonicalShapeError::new("invalid signed target join request"))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum RoomTargetJoinRequestError {
    #[error("target join request has a zero selector or nonce")]
    ZeroSelector,
    #[error("target join request device generation is zero")]
    InvalidGeneration,
    #[error("target join request is outside the intake clock-skew window")]
    ClockSkew,
}
