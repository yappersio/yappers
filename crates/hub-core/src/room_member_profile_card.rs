//! Device-signed, room-scoped redacted member-profile presentation.

use serde::{Deserialize, Serialize};

use crate::{
    codec::{CanonicalBody, CanonicalShapeError, private},
    domain::{ProfileDisplayName, ProfileSmallAvatar},
    ids::{AccountId, DeviceId, ManifestId, RoomId},
    limits::ROOM_MEMBER_PROFILE_CARD_BYTES,
    wire::{Ed25519PublicKey, Ed25519Signature, WireVersion},
};

/// Room-scoped presentation signed by one active account device.
///
/// Unlike [`crate::profile_card::ProfileCard`], this body intentionally omits
/// `about` and `status`. `room_id` is a signed privacy audience and replay
/// boundary.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoomMemberProfileCardUnsigned {
    pub version: WireVersion,
    pub room_id: RoomId,
    pub account_id: AccountId,
    pub manifest_id: ManifestId,
    pub manifest_generation: u32,
    pub signer_device_id: DeviceId,
    pub signer_device_generation: u32,
    pub signer_public_key: Ed25519PublicKey,
    pub profile_revision: u64,
    pub display_name: ProfileDisplayName,
    pub small_avatar: Option<ProfileSmallAvatar>,
    pub issued_at_ms: u64,
}

/// Signed room-scoped redacted member-profile presentation.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoomMemberProfileCard {
    pub version: WireVersion,
    pub unsigned: RoomMemberProfileCardUnsigned,
    pub device_signature: Ed25519Signature,
}

impl RoomMemberProfileCardUnsigned {
    pub fn validate_shape(&self) -> Result<(), RoomMemberProfileCardShapeError> {
        if self.room_id.as_bytes() == &[0; RoomId::BYTE_LEN] {
            return Err(RoomMemberProfileCardShapeError::ZeroRoomId);
        }
        if self.account_id.as_bytes() == &[0; AccountId::BYTE_LEN] {
            return Err(RoomMemberProfileCardShapeError::ZeroAccountId);
        }
        if self.manifest_id.as_bytes() == &[0; ManifestId::BYTE_LEN] {
            return Err(RoomMemberProfileCardShapeError::ZeroManifestId);
        }
        if self.signer_device_id.as_bytes() == &[0; DeviceId::BYTE_LEN] {
            return Err(RoomMemberProfileCardShapeError::ZeroSignerDeviceId);
        }
        if self.manifest_generation == 0 || self.signer_device_generation == 0 {
            return Err(RoomMemberProfileCardShapeError::InvalidGeneration);
        }
        if self.signer_public_key.as_bytes() == &[0; Ed25519PublicKey::BYTE_LEN] {
            return Err(RoomMemberProfileCardShapeError::ZeroSignerPublicKey);
        }
        if self.profile_revision == 0 {
            return Err(RoomMemberProfileCardShapeError::InvalidProfileRevision);
        }
        if self.issued_at_ms == 0 {
            return Err(RoomMemberProfileCardShapeError::InvalidIssueTime);
        }
        Ok(())
    }
}

impl RoomMemberProfileCard {
    pub fn validate_shape(&self) -> Result<(), RoomMemberProfileCardShapeError> {
        self.unsigned.validate_shape()?;
        if self.device_signature.as_bytes() == &[0; Ed25519Signature::BYTE_LEN] {
            return Err(RoomMemberProfileCardShapeError::ZeroSignature);
        }
        Ok(())
    }
}

impl private::Sealed for RoomMemberProfileCardUnsigned {}

impl CanonicalBody for RoomMemberProfileCardUnsigned {
    const BODY_NAME: &'static str = "room-member-profile-card-unsigned-v1";
    const MAX_BODY_BYTES: usize = ROOM_MEMBER_PROFILE_CARD_BYTES;

    fn validate_shape(&self) -> Result<(), CanonicalShapeError> {
        RoomMemberProfileCardUnsigned::validate_shape(self)
            .map_err(|_| CanonicalShapeError::new("invalid room member profile card unsigned body"))
    }
}

impl private::Sealed for RoomMemberProfileCard {}

impl CanonicalBody for RoomMemberProfileCard {
    const BODY_NAME: &'static str = "room-member-profile-card-v1";
    const MAX_BODY_BYTES: usize = ROOM_MEMBER_PROFILE_CARD_BYTES;

    fn validate_shape(&self) -> Result<(), CanonicalShapeError> {
        RoomMemberProfileCard::validate_shape(self)
            .map_err(|_| CanonicalShapeError::new("invalid room member profile card"))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum RoomMemberProfileCardShapeError {
    #[error("room member profile card room id must not be zero")]
    ZeroRoomId,
    #[error("room member profile card account id must not be zero")]
    ZeroAccountId,
    #[error("room member profile card manifest id must not be zero")]
    ZeroManifestId,
    #[error("room member profile card signer device id must not be zero")]
    ZeroSignerDeviceId,
    #[error("room member profile card generation must be nonzero")]
    InvalidGeneration,
    #[error("room member profile card signer public key must not be zero")]
    ZeroSignerPublicKey,
    #[error("room member profile card profile revision must be nonzero")]
    InvalidProfileRevision,
    #[error("room member profile card issue time must be nonzero")]
    InvalidIssueTime,
    #[error("room member profile card signature must not be zero")]
    ZeroSignature,
}
