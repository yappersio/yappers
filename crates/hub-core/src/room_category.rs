//! Canonical identities for shared room channel categories.

use serde::{Deserialize, Serialize};

use crate::{
    codec::{
        CanonicalBody, CanonicalShapeError, CanonicalWireError, encode_canonical_body, private,
    },
    domains::IdentifierDomain,
    ids::{RoomCategoryId, RoomId},
    limits::ROOM_DOCUMENT_ID_BODY_BYTES,
    wire::WireVersion,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoomCategoryIdBody {
    pub version: WireVersion,
    pub room_id: RoomId,
    pub nonce: [u8; 32],
}

impl RoomCategoryIdBody {
    pub fn validate_shape(self) -> Result<(), RoomCategoryShapeError> {
        if self.room_id.as_bytes() == &[0; RoomId::BYTE_LEN] {
            return Err(RoomCategoryShapeError::ZeroRoomId);
        }
        if self.nonce == [0; 32] {
            return Err(RoomCategoryShapeError::ZeroNonce);
        }
        Ok(())
    }
}

pub fn derive_room_category_id(
    body: &RoomCategoryIdBody,
) -> Result<RoomCategoryId, CanonicalWireError> {
    let encoded = encode_canonical_body(body)?;
    Ok(RoomCategoryId::from_bytes(blake3::derive_key(
        IdentifierDomain::RoomCategory.as_str(),
        &encoded,
    )))
}

impl private::Sealed for RoomCategoryIdBody {}
impl CanonicalBody for RoomCategoryIdBody {
    const BODY_NAME: &'static str = "room-category-id-body-v1";
    /// bound: object -- the size of one item; nothing accumulates.
    const MAX_BODY_BYTES: usize = ROOM_DOCUMENT_ID_BODY_BYTES;

    fn validate_shape(&self) -> Result<(), CanonicalShapeError> {
        RoomCategoryIdBody::validate_shape(*self)
            .map_err(|_| CanonicalShapeError::new("room category id body is invalid"))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum RoomCategoryShapeError {
    #[error("room category room id must not be zero")]
    ZeroRoomId,
    #[error("room category nonce must not be zero")]
    ZeroNonce,
}
