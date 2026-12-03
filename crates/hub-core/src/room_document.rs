//! Canonical room channel identities.

use serde::{Deserialize, Serialize};

use crate::{
    codec::{
        CanonicalBody, CanonicalShapeError, CanonicalWireError, encode_canonical_body, private,
    },
    domains::IdentifierDomain,
    ids::{RoomChannelId, RoomId},
    limits::ROOM_DOCUMENT_ID_BODY_BYTES,
    wire::WireVersion,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoomChannelIdBody {
    pub version: WireVersion,
    pub room_id: RoomId,
    pub nonce: [u8; 32],
}

impl RoomChannelIdBody {
    pub fn validate_shape(self) -> Result<(), RoomDocumentShapeError> {
        if self.room_id.as_bytes() == &[0; 32] {
            return Err(RoomDocumentShapeError::ZeroRoomId);
        }
        if self.nonce == [0; 32] {
            return Err(RoomDocumentShapeError::ZeroChannelNonce);
        }
        Ok(())
    }
}

pub fn derive_room_channel_id(
    body: &RoomChannelIdBody,
) -> Result<RoomChannelId, CanonicalWireError> {
    let encoded = encode_canonical_body(body)?;
    Ok(RoomChannelId::from_bytes(blake3::derive_key(
        IdentifierDomain::RoomChannel.as_str(),
        &encoded,
    )))
}

impl private::Sealed for RoomChannelIdBody {}
impl CanonicalBody for RoomChannelIdBody {
    const BODY_NAME: &'static str = "room-channel-id-body-v1";
    /// bound: object -- the size of one item; nothing accumulates.
    const MAX_BODY_BYTES: usize = ROOM_DOCUMENT_ID_BODY_BYTES;

    fn validate_shape(&self) -> Result<(), CanonicalShapeError> {
        RoomChannelIdBody::validate_shape(*self)
            .map_err(|_| CanonicalShapeError::new("room channel id body is invalid"))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum RoomDocumentShapeError {
    #[error("room document room id must not be zero")]
    ZeroRoomId,
    #[error("room channel nonce must not be zero")]
    ZeroChannelNonce,
}
