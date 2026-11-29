//! Public Space-avatar references and branding identities.

use crate::wire::open_u16_registry;
use serde::{Deserialize, Serialize};

use crate::{
    codec::{CanonicalBody, CanonicalShapeError, private},
    ids::{RoomBrandingBlobHash, RoomBrandingId},
    limits::{
        ROOM_AVATAR_ENCODED_BYTES, ROOM_AVATAR_MAX_DIMENSION, ROOM_AVATAR_MAX_PIXELS,
        ROOM_COVER_ENCODED_BYTES, ROOM_COVER_MAX_DIMENSION, ROOM_COVER_MAX_PIXELS,
        ROOM_METADATA_ACTION_BYTES,
    },
    wire::WireVersion,
};

const ROOM_BRANDING_ID_CONTEXT: &str = "hub.room-branding-id.v1";

open_u16_registry!(
    /// A Space avatar's image format. Open: a newer author's format decodes, and the reference
    /// naming it is unknown to this build.
    RoomAvatarMediaType {
        PNG = 1,
        JPEG = 2,
        WEBP = 3,
    }
);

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

/// The bounds an image reference is checked against: the Space avatar's, or
/// a channel cover's and Space banner's (2026-11-29 covers).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RoomImageBounds {
    pub encoded_bytes: usize,
    pub max_dimension: u16,
    pub max_pixels: u32,
    /// Whether the image must carry no metadata (EXIF, XMP, text chunks):
    /// a cover is always re-encoded by its author, so one that carries any
    /// is refused before it is signed.
    pub forbid_metadata: bool,
}

impl RoomImageBounds {
    pub const AVATAR: Self = Self {
        encoded_bytes: ROOM_AVATAR_ENCODED_BYTES,
        max_dimension: ROOM_AVATAR_MAX_DIMENSION,
        max_pixels: ROOM_AVATAR_MAX_PIXELS,
        forbid_metadata: false,
    };
    pub const COVER: Self = Self {
        encoded_bytes: ROOM_COVER_ENCODED_BYTES,
        max_dimension: ROOM_COVER_MAX_DIMENSION,
        max_pixels: ROOM_COVER_MAX_PIXELS,
        forbid_metadata: true,
    };
}

impl RoomAvatarContentRef {
    pub fn validate_shape(&self) -> Result<(), RoomMetadataShapeError> {
        self.validate_within(RoomImageBounds::AVATAR)
    }

    pub fn validate_within(&self, bounds: RoomImageBounds) -> Result<(), RoomMetadataShapeError> {
        if !self.media_type.is_known() {
            return Err(RoomMetadataShapeError::UnknownAvatarMediaType(
                self.media_type.code(),
            ));
        }
        if self.branding_id.as_bytes() == &[0; RoomBrandingId::BYTE_LEN] {
            return Err(RoomMetadataShapeError::ZeroBrandingId);
        }
        if self.blob_hash.as_bytes() == &[0; RoomBrandingBlobHash::BYTE_LEN] {
            return Err(RoomMetadataShapeError::ZeroBlobHash);
        }
        let max_bytes = u32::try_from(bounds.encoded_bytes)
            .map_err(|_| RoomMetadataShapeError::InvalidAvatarSize)?;
        if !(1..=max_bytes).contains(&self.encoded_bytes) {
            return Err(RoomMetadataShapeError::InvalidAvatarSize);
        }
        if !(1..=bounds.max_dimension).contains(&self.pixel_width)
            || !(1..=bounds.max_dimension).contains(&self.pixel_height)
            || u32::from(self.pixel_width)
                .checked_mul(u32::from(self.pixel_height))
                .is_none_or(|pixels| pixels > bounds.max_pixels)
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
        RoomAvatarContentRef::validate_shape(self).map_err(|error| match error {
            RoomMetadataShapeError::UnknownAvatarMediaType(code) => {
                CanonicalShapeError::unknown(code)
            }
            _ => CanonicalShapeError::new("invalid room avatar content reference"),
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum RoomMetadataShapeError {
    #[error("room avatar media type {0} is unknown to this build")]
    UnknownAvatarMediaType(u16),
    #[error("room branding id must not be zero")]
    ZeroBrandingId,
    #[error("room branding blob hash must not be zero")]
    ZeroBlobHash,
    #[error("room avatar encoded size is invalid")]
    InvalidAvatarSize,
    #[error("room avatar dimensions are invalid")]
    InvalidAvatarDimensions,
}
