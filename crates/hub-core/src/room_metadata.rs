//! Canonical mutable room metadata and public Space-avatar references.

use serde::{Deserialize, Deserializer, Serialize, Serializer, de};

use crate::{
    codec::{CanonicalBody, CanonicalShapeError, decode_canonical_body, private},
    ids::{RoomBrandingBlobHash, RoomBrandingId, RoomOperationId},
    limits::{
        ROOM_AVATAR_ENCODED_BYTES, ROOM_AVATAR_MAX_DIMENSION, ROOM_AVATAR_MAX_PIXELS,
        ROOM_METADATA_ACTION_BYTES,
    },
    room::RoomName,
    room_operation::{RoomOperationKind, SignedRoomOperation},
    wire::WireVersion,
};

const ROOM_BRANDING_ID_CONTEXT: &str = "hub.room-branding-id.v1";

macro_rules! closed_code {
    ($name:ident, $error:ident, {$($constant:ident = $code:literal),+ $(,)?}) => {
        #[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
        pub struct $name(u16);

        impl $name {
            $(pub const $constant: Self = Self($code);)+

            #[must_use]
            pub const fn code(self) -> u16 {
                self.0
            }

            pub const fn from_code(code: u16) -> Result<Self, RoomMetadataShapeError> {
                match code {
                    $($code => Ok(Self::$constant),)+
                    _ => Err(RoomMetadataShapeError::$error),
                }
            }
        }

        impl Serialize for $name {
            fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
            where
                S: Serializer,
            {
                serializer.serialize_u16(self.0)
            }
        }

        impl<'de> Deserialize<'de> for $name {
            fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
            where
                D: Deserializer<'de>,
            {
                Self::from_code(u16::deserialize(deserializer)?).map_err(de::Error::custom)
            }
        }
    };
}

closed_code!(RoomMetadataActionKind, UnknownActionKind, { UPDATED = 1 });
closed_code!(RoomMetadataNameChangeKind, UnknownNameChangeKind, {
    UNCHANGED = 1,
    SET = 2,
});
closed_code!(RoomMetadataAvatarChangeKind, UnknownAvatarChangeKind, {
    UNCHANGED = 1,
    REMOVE = 2,
    SET = 3,
});
closed_code!(RoomAvatarMediaType, UnknownAvatarMediaType, {
    PNG = 1,
    JPEG = 2,
    WEBP = 3,
});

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

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoomMetadataAction {
    pub version: WireVersion,
    pub action_kind: RoomMetadataActionKind,
    pub metadata_parent: Option<RoomOperationId>,
    pub display_name_kind: RoomMetadataNameChangeKind,
    pub display_name: Option<RoomName>,
    pub avatar_kind: RoomMetadataAvatarChangeKind,
    pub avatar: Option<RoomAvatarContentRef>,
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

impl RoomMetadataAction {
    pub fn validate_shape(&self) -> Result<(), RoomMetadataShapeError> {
        if self.action_kind != RoomMetadataActionKind::UPDATED {
            return Err(RoomMetadataShapeError::UnknownActionKind);
        }
        match (self.display_name_kind, self.display_name.as_ref()) {
            (kind, None) if kind == RoomMetadataNameChangeKind::UNCHANGED => {}
            (kind, Some(name)) if kind == RoomMetadataNameChangeKind::SET => {
                let name = name.as_str();
                if name.is_empty() || name.trim() != name || name.chars().any(char::is_control) {
                    return Err(RoomMetadataShapeError::InvalidDisplayName);
                }
            }
            _ => return Err(RoomMetadataShapeError::InvalidDisplayNameChange),
        }
        match (self.avatar_kind, self.avatar.as_ref()) {
            (kind, None)
                if kind == RoomMetadataAvatarChangeKind::UNCHANGED
                    || kind == RoomMetadataAvatarChangeKind::REMOVE => {}
            (kind, Some(avatar)) if kind == RoomMetadataAvatarChangeKind::SET => {
                avatar.validate_shape()?;
            }
            _ => return Err(RoomMetadataShapeError::InvalidAvatarChange),
        }
        if self.display_name_kind == RoomMetadataNameChangeKind::UNCHANGED
            && self.avatar_kind == RoomMetadataAvatarChangeKind::UNCHANGED
        {
            return Err(RoomMetadataShapeError::EmptyChange);
        }
        if self
            .metadata_parent
            .is_some_and(|operation_id| operation_id.as_bytes() == &[0; RoomOperationId::BYTE_LEN])
        {
            return Err(RoomMetadataShapeError::ZeroMetadataParent);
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

pub fn decode_room_metadata_action(
    operation: &SignedRoomOperation,
) -> Result<RoomMetadataAction, RoomMetadataShapeError> {
    operation
        .validate_integrity()
        .map_err(|_| RoomMetadataShapeError::InvalidOperation)?;
    if operation.unsigned.id_body.operation_kind != RoomOperationKind::METADATA {
        return Err(RoomMetadataShapeError::WrongOperationKind);
    }
    decode_canonical_body(operation.unsigned.id_body.operation_body.as_slice())
        .map_err(|_| RoomMetadataShapeError::InvalidActionBody)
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

impl private::Sealed for RoomMetadataAction {}
impl CanonicalBody for RoomMetadataAction {
    const BODY_NAME: &'static str = "room-metadata-action-v1";
    const MAX_BODY_BYTES: usize = ROOM_METADATA_ACTION_BYTES;

    fn validate_shape(&self) -> Result<(), CanonicalShapeError> {
        RoomMetadataAction::validate_shape(self)
            .map_err(|_| CanonicalShapeError::new("invalid room metadata action"))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum RoomMetadataShapeError {
    #[error("room metadata action kind is unknown")]
    UnknownActionKind,
    #[error("room metadata name change kind is unknown")]
    UnknownNameChangeKind,
    #[error("room metadata avatar change kind is unknown")]
    UnknownAvatarChangeKind,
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
    #[error("room metadata display name is invalid")]
    InvalidDisplayName,
    #[error("room metadata display-name change is invalid")]
    InvalidDisplayNameChange,
    #[error("room metadata avatar change is invalid")]
    InvalidAvatarChange,
    #[error("room metadata action must change at least one field")]
    EmptyChange,
    #[error("room metadata parent must not be zero")]
    ZeroMetadataParent,
    #[error("room metadata operation is invalid")]
    InvalidOperation,
    #[error("room metadata operation kind is invalid")]
    WrongOperationKind,
    #[error("room metadata action body is invalid")]
    InvalidActionBody,
}
