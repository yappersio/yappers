//! Bounded framed requests for an authorized account's immutable photo.

use serde::{Deserialize, Serialize};

use crate::{
    codec::{
        CanonicalBody, CanonicalShapeError, ExtensionRegion, OpaqueExtensions, WireBody, private,
    },
    domain::ProfileSmallAvatar,
    ids::AccountId,
    limits::{FRAME_EXTENSION_BYTES, PROFILE_SMALL_AVATAR_BYTES},
    message::MessageType,
    profile_avatar::{ProfileAvatarBlobRef, inspect_small_avatar},
    wire::WireVersion,
};

pub const PROFILE_PHOTO_REQUEST_BODY_BYTES: usize = 112 + FRAME_EXTENSION_BYTES;
pub const PROFILE_PHOTO_RESPONSE_BODY_BYTES: usize =
    PROFILE_SMALL_AVATAR_BYTES + 16 + FRAME_EXTENSION_BYTES;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProfilePhotoRequest {
    pub version: WireVersion,
    pub owner_account: AccountId,
    pub requester_account: AccountId,
    pub photo: ProfileAvatarBlobRef,
    pub ext: OpaqueExtensions,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProfilePhotoResponse {
    pub version: WireVersion,
    pub photo: Option<ProfileSmallAvatar>,
    pub ext: OpaqueExtensions,
}

impl private::Sealed for ProfilePhotoRequest {}
impl CanonicalBody for ProfilePhotoRequest {
    const BODY_NAME: &'static str = "profile-photo-request-v1";
    const MAX_BODY_BYTES: usize = PROFILE_PHOTO_REQUEST_BODY_BYTES;
    const MAX_EXTENSION_BYTES: usize = FRAME_EXTENSION_BYTES;
    fn extensions(&self) -> Option<&dyn ExtensionRegion> {
        Some(&self.ext)
    }
    fn validate_shape(&self) -> Result<(), CanonicalShapeError> {
        self.photo.validate_shape()
    }
}
impl WireBody for ProfilePhotoRequest {
    const MESSAGE_TYPE: MessageType = MessageType::ProfilePhotoRequest;
}

impl private::Sealed for ProfilePhotoResponse {}
impl CanonicalBody for ProfilePhotoResponse {
    const BODY_NAME: &'static str = "profile-photo-response-v1";
    const MAX_BODY_BYTES: usize = PROFILE_PHOTO_RESPONSE_BODY_BYTES;
    const MAX_EXTENSION_BYTES: usize = FRAME_EXTENSION_BYTES;
    fn extensions(&self) -> Option<&dyn ExtensionRegion> {
        Some(&self.ext)
    }
    fn validate_shape(&self) -> Result<(), CanonicalShapeError> {
        if self
            .photo
            .as_ref()
            .is_some_and(|photo| inspect_small_avatar(photo.as_slice()).is_err())
        {
            return Err(CanonicalShapeError::new("invalid profile photo image"));
        }
        Ok(())
    }
}
impl WireBody for ProfilePhotoResponse {
    const MESSAGE_TYPE: MessageType = MessageType::ProfilePhotoResponse;
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn optional_photo_response_is_canonical_and_uses_its_own_frame_type() {
        let response = ProfilePhotoResponse {
            version: WireVersion::new(),
            photo: None,
            ext: Default::default(),
        };
        let bytes = crate::codec::encode_canonical_body(&response).unwrap();
        assert_eq!(
            crate::codec::decode_canonical_body::<ProfilePhotoResponse>(&bytes).unwrap(),
            response
        );
        assert_eq!(ProfilePhotoResponse::MESSAGE_TYPE.code(), 0x0026);
        assert_eq!(ProfilePhotoRequest::MESSAGE_TYPE.code(), 0x0025);
    }
}
