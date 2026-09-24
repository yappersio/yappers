//! Public Space-avatar references and branding identities.

use serde::{Deserialize, Deserializer, Serialize, Serializer, de};

use crate::{
    codec::{CanonicalBody, CanonicalShapeError, private},
    ids::{RoomBrandingBlobHash, RoomBrandingId},
    limits::{
        ROOM_AVATAR_ENCODED_BYTES, ROOM_AVATAR_MAX_DIMENSION, ROOM_AVATAR_MAX_PIXELS,
        ROOM_METADATA_ACTION_BYTES,
    },
    wire::WireVersion,
};

const ROOM_BRANDING_ID_CONTEXT: &str = "hub.room-branding-id.v1";

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct RoomAvatarMediaType(u16);

impl RoomAvatarMediaType {
    pub const PNG: Self = Self(1);
    pub const JPEG: Self = Self(2);
    pub const WEBP: Self = Self(3);

    #[must_use]
    pub const fn code(self) -> u16 {
        self.0
    }

    pub const fn from_code(code: u16) -> Result<Self, RoomMetadataShapeError> {
        match code {
            1 => Ok(Self::PNG),
            2 => Ok(Self::JPEG),
            3 => Ok(Self::WEBP),
            _ => Err(RoomMetadataShapeError::UnknownAvatarMediaType),
        }
    }
}

impl Serialize for RoomAvatarMediaType {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        serializer.serialize_u16(self.0)
    }
}

impl<'de> Deserialize<'de> for RoomAvatarMediaType {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        Self::from_code(u16::deserialize(deserializer)?).map_err(de::Error::custom)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoomAvatarContentRef {
    pub version: WireVersion,
    pub branding_id: RoomBrandingId,
    pub blob_hash: RoomBrandingBlobHash,
    pub encoded_bytes: u32,
    pub media_type: RoomAvatarMediaType,
    pub pixel_width: u16,
    pub pixel_height: u16,
}

impl RoomAvatarContentRef {
    pub fn validate_shape(&self) -> Result<(), RoomMetadataShapeError> {
        if self.branding_id.as_bytes() == &[0; RoomBrandingId::BYTE_LEN] {
            return Err(RoomMetadataShapeError::ZeroBrandingId);
        }
        if self.blob_hash.as_bytes() == &[0; RoomBrandingBlobHash::BYTE_LEN] {
            return Err(RoomMetadataShapeError::ZeroBlobHash);
        }
        let max_bytes = u32::try_from(ROOM_AVATAR_ENCODED_BYTES)
            .map_err(|_| RoomMetadataShapeError::InvalidAvatarSize)?;
        if !(1..=max_bytes).contains(&self.encoded_bytes) {
            return Err(RoomMetadataShapeError::InvalidAvatarSize);
        }
        if !(1..=ROOM_AVATAR_MAX_DIMENSION).contains(&self.pixel_width)
            || !(1..=ROOM_AVATAR_MAX_DIMENSION).contains(&self.pixel_height)
            || u32::from(self.pixel_width)
                .checked_mul(u32::from(self.pixel_height))
                .is_none_or(|pixels| pixels > ROOM_AVATAR_MAX_PIXELS)
        {
            return Err(RoomMetadataShapeError::InvalidAvatarDimensions);
        }
        Ok(())
    }
}

#[must_use]
pub fn derive_room_branding_id(encoded: &[u8]) -> RoomBrandingId {
    RoomBrandingId::from_bytes(blake3::derive_key(ROOM_BRANDING_ID_CONTEXT, encoded))
}

#[must_use]
pub fn derive_room_branding_blob_hash(encoded: &[u8]) -> RoomBrandingBlobHash {
    RoomBrandingBlobHash::from_bytes(*blake3::hash(encoded).as_bytes())
}

impl private::Sealed for RoomAvatarContentRef {}
impl CanonicalBody for RoomAvatarContentRef {
    const BODY_NAME: &'static str = "room-avatar-content-ref-v1";
    const MAX_BODY_BYTES: usize = ROOM_METADATA_ACTION_BYTES;

    fn validate_shape(&self) -> Result<(), CanonicalShapeError> {
        RoomAvatarContentRef::validate_shape(self)
            .map_err(|_| CanonicalShapeError::new("invalid room avatar content reference"))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum RoomMetadataShapeError {
    #[error("room avatar media type is unknown")]
    UnknownAvatarMediaType,
    #[error("room branding id must not be zero")]
    ZeroBrandingId,
    #[error("room branding blob hash must not be zero")]
    ZeroBlobHash,
    #[error("room avatar encoded size is invalid")]
    InvalidAvatarSize,
    #[error("room avatar dimensions are invalid")]
    InvalidAvatarDimensions,
}
