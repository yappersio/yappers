//! Canonical room channel, segment, and document identities.

use serde::{Deserialize, Deserializer, Serialize, Serializer, de};

use crate::{
    codec::{
        CanonicalBody, CanonicalShapeError, CanonicalWireError, encode_canonical_body, private,
    },
    domains::IdentifierDomain,
    ids::{RoomChannelId, RoomDocumentId, RoomId, RoomSegmentId},
    limits::ROOM_DOCUMENT_ID_BODY_BYTES,
    wire::WireVersion,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct RoomDocumentKind(u16);

impl RoomDocumentKind {
    pub const ROOM_CORE: Self = Self(1);
    pub const CHANNEL_INDEX: Self = Self(2);
    pub const CHANNEL_SEGMENT: Self = Self(3);

    #[must_use]
    pub const fn code(self) -> u16 {
        self.0
    }

    pub const fn from_code(code: u16) -> Result<Self, RoomDocumentShapeError> {
        match code {
            1 => Ok(Self::ROOM_CORE),
            2 => Ok(Self::CHANNEL_INDEX),
            3 => Ok(Self::CHANNEL_SEGMENT),
            _ => Err(RoomDocumentShapeError::UnknownDocumentKind),
        }
    }
}

impl Serialize for RoomDocumentKind {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        serializer.serialize_u16(self.0)
    }
}

impl<'de> Deserialize<'de> for RoomDocumentKind {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        Self::from_code(u16::deserialize(deserializer)?).map_err(de::Error::custom)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoomChannelIdBody {
    pub version: WireVersion,
    pub room_id: RoomId,
    pub nonce: [u8; 32],
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoomSegmentIdBody {
    pub version: WireVersion,
    pub room_id: RoomId,
    pub channel_id: RoomChannelId,
    pub segment_sequence: u64,
    pub previous_segment_id: Option<RoomSegmentId>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoomDocumentIdBody {
    pub version: WireVersion,
    pub room_id: RoomId,
    pub document_kind: RoomDocumentKind,
    pub generation: u32,
    pub channel_id: Option<RoomChannelId>,
    pub segment_id: Option<RoomSegmentId>,
}

impl RoomChannelIdBody {
    pub fn validate_shape(self) -> Result<(), RoomDocumentShapeError> {
        validate_room_id(self.room_id)?;
        if self.nonce == [0; 32] {
            return Err(RoomDocumentShapeError::ZeroChannelNonce);
        }
        Ok(())
    }
}

impl RoomSegmentIdBody {
    pub fn validate_shape(self) -> Result<(), RoomDocumentShapeError> {
        validate_room_id(self.room_id)?;
        if self.channel_id.as_bytes() == &[0; 32] {
            return Err(RoomDocumentShapeError::ZeroChannelId);
        }
        match (self.segment_sequence, self.previous_segment_id) {
            (1, None) => Ok(()),
            (2.., Some(previous)) if previous.as_bytes() != &[0; 32] => Ok(()),
            _ => Err(RoomDocumentShapeError::InvalidSegmentChain),
        }
    }
}

impl RoomDocumentIdBody {
    pub fn validate_shape(self) -> Result<(), RoomDocumentShapeError> {
        validate_room_id(self.room_id)?;
        match (
            self.document_kind,
            self.generation,
            self.channel_id,
            self.segment_id,
        ) {
            (RoomDocumentKind::ROOM_CORE, 1.., None, None) => Ok(()),
            (RoomDocumentKind::CHANNEL_INDEX, 1.., Some(channel), None)
                if channel.as_bytes() != &[0; 32] =>
            {
                Ok(())
            }
            (RoomDocumentKind::CHANNEL_SEGMENT, 1, Some(channel), Some(segment))
                if channel.as_bytes() != &[0; 32] && segment.as_bytes() != &[0; 32] =>
            {
                Ok(())
            }
            _ => Err(RoomDocumentShapeError::InvalidDocumentSelector),
        }
    }

    #[must_use]
    pub const fn room_core(room_id: RoomId) -> Self {
        Self::room_core_generation(room_id, 1)
    }

    #[must_use]
    pub const fn room_core_generation(room_id: RoomId, generation: u32) -> Self {
        Self {
            version: WireVersion::new(),
            room_id,
            document_kind: RoomDocumentKind::ROOM_CORE,
            generation,
            channel_id: None,
            segment_id: None,
        }
    }

    #[must_use]
    pub const fn channel_index(room_id: RoomId, channel_id: RoomChannelId) -> Self {
        Self::channel_index_generation(room_id, channel_id, 1)
    }

    #[must_use]
    pub const fn channel_index_generation(
        room_id: RoomId,
        channel_id: RoomChannelId,
        generation: u32,
    ) -> Self {
        Self {
            version: WireVersion::new(),
            room_id,
            document_kind: RoomDocumentKind::CHANNEL_INDEX,
            generation,
            channel_id: Some(channel_id),
            segment_id: None,
        }
    }

    #[must_use]
    pub const fn channel_segment(
        room_id: RoomId,
        channel_id: RoomChannelId,
        segment_id: RoomSegmentId,
    ) -> Self {
        Self {
            version: WireVersion::new(),
            room_id,
            document_kind: RoomDocumentKind::CHANNEL_SEGMENT,
            generation: 1,
            channel_id: Some(channel_id),
            segment_id: Some(segment_id),
        }
    }
}

pub fn derive_room_channel_id(
    body: &RoomChannelIdBody,
) -> Result<RoomChannelId, CanonicalWireError> {
    derive_id(
        body,
        IdentifierDomain::RoomChannel,
        RoomChannelId::from_bytes,
    )
}

pub fn derive_room_segment_id(
    body: &RoomSegmentIdBody,
) -> Result<RoomSegmentId, CanonicalWireError> {
    derive_id(
        body,
        IdentifierDomain::RoomSegment,
        RoomSegmentId::from_bytes,
    )
}

pub fn derive_room_document_id(
    body: &RoomDocumentIdBody,
) -> Result<RoomDocumentId, CanonicalWireError> {
    derive_id(
        body,
        IdentifierDomain::RoomDocument,
        RoomDocumentId::from_bytes,
    )
}

fn derive_id<T: CanonicalBody, I>(
    body: &T,
    domain: IdentifierDomain,
    from_bytes: impl FnOnce([u8; 32]) -> I,
) -> Result<I, CanonicalWireError> {
    let encoded = encode_canonical_body(body)?;
    Ok(from_bytes(blake3::derive_key(domain.as_str(), &encoded)))
}

fn validate_room_id(room_id: RoomId) -> Result<(), RoomDocumentShapeError> {
    if room_id.as_bytes() == &[0; 32] {
        return Err(RoomDocumentShapeError::ZeroRoomId);
    }
    Ok(())
}

impl private::Sealed for RoomChannelIdBody {}
impl CanonicalBody for RoomChannelIdBody {
    const BODY_NAME: &'static str = "room-channel-id-body-v1";
    const MAX_BODY_BYTES: usize = ROOM_DOCUMENT_ID_BODY_BYTES;

    fn validate_shape(&self) -> Result<(), CanonicalShapeError> {
        RoomChannelIdBody::validate_shape(*self)
            .map_err(|_| CanonicalShapeError::new("room channel id body is invalid"))
    }
}

impl private::Sealed for RoomSegmentIdBody {}
impl CanonicalBody for RoomSegmentIdBody {
    const BODY_NAME: &'static str = "room-segment-id-body-v1";
    const MAX_BODY_BYTES: usize = ROOM_DOCUMENT_ID_BODY_BYTES;

    fn validate_shape(&self) -> Result<(), CanonicalShapeError> {
        RoomSegmentIdBody::validate_shape(*self)
            .map_err(|_| CanonicalShapeError::new("room segment id body is invalid"))
    }
}

impl private::Sealed for RoomDocumentIdBody {}
impl CanonicalBody for RoomDocumentIdBody {
    const BODY_NAME: &'static str = "room-document-id-body-v1";
    const MAX_BODY_BYTES: usize = ROOM_DOCUMENT_ID_BODY_BYTES;

    fn validate_shape(&self) -> Result<(), CanonicalShapeError> {
        RoomDocumentIdBody::validate_shape(*self)
            .map_err(|_| CanonicalShapeError::new("room document id body is invalid"))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum RoomDocumentShapeError {
    #[error("room document kind is unknown")]
    UnknownDocumentKind,
    #[error("room document room id must not be zero")]
    ZeroRoomId,
    #[error("room channel nonce must not be zero")]
    ZeroChannelNonce,
    #[error("room channel id must not be zero")]
    ZeroChannelId,
    #[error("room segment sequence and predecessor do not form a chain")]
    InvalidSegmentChain,
    #[error("room document selector does not match its kind")]
    InvalidDocumentSelector,
}
