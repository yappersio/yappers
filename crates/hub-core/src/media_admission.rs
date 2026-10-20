//! Server-issued media budget lease shape from ADR 0055.
//! Signatures, configured issuer trust and forwarding admission are separate checks.

use crate::codec::canonical_body;
use serde::{Deserialize, Serialize};

use crate::{
    audio::AudioParticipant,
    ids::{AudioSessionId, RoomChannelId, RoomId},
    limits::{
        MEDIA_ADMISSION_LEASE_LIFETIME_MS, MEDIA_ADMISSION_LEASE_SIGNED_BYTES,
        MEDIA_ADMISSION_LEASE_UNSIGNED_BYTES,
    },
    wire::{Ed25519PublicKey, Ed25519Signature, WireVersion},
};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct MediaAdmissionLeaseUnsigned {
    pub version: WireVersion,
    pub issuer_public_key: Ed25519PublicKey,
    pub subject: AudioParticipant,
    pub room_id: RoomId,
    pub channel_id: RoomChannelId,
    pub session_id: AudioSessionId,
    pub policy_revision: u64,
    pub issued_at_ms: u64,
    pub expires_at_ms: u64,
    pub byte_budget: u64,
    pub ext: crate::codec::OpaqueExtensions,
}

impl MediaAdmissionLeaseUnsigned {
    pub fn validate_shape(&self) -> Result<(), MediaAdmissionLeaseShapeError> {
        if self.issuer_public_key.as_bytes() == &[0; 32]
            || self.subject.account_id.as_bytes() == &[0; 32]
            || self.subject.device_id.as_bytes() == &[0; 32]
            || self.subject.device_generation == 0
            || self.subject.manifest_id.as_bytes() == &[0; 32]
            || self.room_id.as_bytes() == &[0; 32]
            || self.channel_id.as_bytes() == &[0; 32]
            || self.session_id.as_bytes() == &[0; 16]
        {
            return Err(MediaAdmissionLeaseShapeError::InvalidSelector);
        }
        if self
            .issued_at_ms
            .checked_add(MEDIA_ADMISSION_LEASE_LIFETIME_MS)
            != Some(self.expires_at_ms)
        {
            return Err(MediaAdmissionLeaseShapeError::InvalidLifetime);
        }
        if self.byte_budget == 0 {
            return Err(MediaAdmissionLeaseShapeError::EmptyBudget);
        }
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SignedMediaAdmissionLease {
    pub version: WireVersion,
    pub unsigned: MediaAdmissionLeaseUnsigned,
    pub server_signature: Ed25519Signature,
}

impl SignedMediaAdmissionLease {
    pub fn validate_shape(&self) -> Result<(), MediaAdmissionLeaseShapeError> {
        self.unsigned.validate_shape()
    }
}

canonical_body!(
    MediaAdmissionLeaseUnsigned,
    "media-admission-lease-unsigned-v1",
    MEDIA_ADMISSION_LEASE_UNSIGNED_BYTES,
    MediaAdmissionLeaseUnsigned::validate_shape;
    ext = crate::limits::SMALL_EXTENSION_BYTES
);
canonical_body!(
    SignedMediaAdmissionLease,
    "signed-media-admission-lease-v1",
    MEDIA_ADMISSION_LEASE_SIGNED_BYTES,
    SignedMediaAdmissionLease::validate_shape;
    nested = |value: &SignedMediaAdmissionLease| crate::codec::validate_nested_body(&value.unsigned)
);

#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum MediaAdmissionLeaseShapeError {
    #[error("media admission lease selector is invalid")]
    InvalidSelector,
    #[error("media admission lease lifetime is invalid")]
    InvalidLifetime,
    #[error("media admission lease byte budget is zero")]
    EmptyBudget,
}
