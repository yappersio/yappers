//! Server-issued media budget lease shape from ADR 0055.
//! Signatures, configured issuer trust and forwarding admission are separate checks.

use serde::{Deserialize, Serialize};

use crate::{
    audio::AudioParticipant,
    codec::{CanonicalBody, CanonicalShapeError, private},
    ids::{AudioSessionId, RoomChannelId, RoomId},
    limits::{
        MEDIA_ADMISSION_LEASE_LIFETIME_MS, MEDIA_ADMISSION_LEASE_SIGNED_BYTES,
        MEDIA_ADMISSION_LEASE_UNSIGNED_BYTES,
    },
    wire::{Ed25519PublicKey, Ed25519Signature, WireVersion},
};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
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

macro_rules! lease_body {
    ($body:ty, $name:literal, $limit:ident) => {
        impl private::Sealed for $body {}
        impl CanonicalBody for $body {
            const BODY_NAME: &'static str = $name;
            const MAX_BODY_BYTES: usize = $limit;
            fn validate_shape(&self) -> Result<(), CanonicalShapeError> {
                self.validate_shape()
                    .map_err(|_| CanonicalShapeError::new("media admission lease is invalid"))
            }
        }
    };
}
lease_body!(
    MediaAdmissionLeaseUnsigned,
    "media-admission-lease-unsigned-v1",
    MEDIA_ADMISSION_LEASE_UNSIGNED_BYTES
);
lease_body!(
    SignedMediaAdmissionLease,
    "signed-media-admission-lease-v1",
    MEDIA_ADMISSION_LEASE_SIGNED_BYTES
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
