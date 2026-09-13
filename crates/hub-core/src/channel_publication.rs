//! Immutable object publications in scoped operations, before authority admission.

use serde::{Deserialize, Deserializer, Serialize, Serializer, de};

use crate::{
    channel_object::{ChannelObjectCommitment, ChannelObjectKind},
    codec::{
        CanonicalBody, CanonicalShapeError, CanonicalWireError, decode_canonical_body, private,
    },
    ids::RoomOperationId,
    room_operation::RoomOperationKind,
    room_scoped_operation::SignedRoomScopedOperation,
    wire::WireVersion,
};

pub const CHANNEL_OBJECT_PUBLICATION_BYTES: usize = 481;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ChannelPublicationKind(u16);
impl ChannelPublicationKind {
    pub const METADATA: Self = Self(1);
    pub const MESSAGE_CREATED: Self = Self(2);
    pub const MESSAGE_EDITED: Self = Self(3);
    pub const ATTACHMENT: Self = Self(4);
    pub const fn code(self) -> u16 {
        self.0
    }
    pub const fn from_code(code: u16) -> Result<Self, ChannelPublicationError> {
        match code {
            1..=4 => Ok(Self(code)),
            _ => Err(ChannelPublicationError::InvalidShape),
        }
    }
}
impl Serialize for ChannelPublicationKind {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_u16(self.0)
    }
}
impl<'de> Deserialize<'de> for ChannelPublicationKind {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        Self::from_code(u16::deserialize(deserializer)?).map_err(de::Error::custom)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChannelObjectPublication {
    pub version: WireVersion,
    pub kind: ChannelPublicationKind,
    pub commitment: ChannelObjectCommitment,
    pub original_create_operation_id: Option<RoomOperationId>,
}
impl ChannelObjectPublication {
    pub fn validate_shape(&self) -> Result<(), ChannelPublicationError> {
        self.commitment
            .validate_shape()
            .map_err(|_| ChannelPublicationError::InvalidShape)?;
        let expected = match self.kind {
            ChannelPublicationKind::METADATA => ChannelObjectKind::CHANNEL_METADATA,
            ChannelPublicationKind::MESSAGE_CREATED | ChannelPublicationKind::MESSAGE_EDITED => {
                ChannelObjectKind::MESSAGE_REVISION
            }
            ChannelPublicationKind::ATTACHMENT => ChannelObjectKind::ATTACHMENT,
            _ => return Err(ChannelPublicationError::InvalidShape),
        };
        if self.commitment.identity.kind != expected {
            return Err(ChannelPublicationError::InvalidShape);
        }
        match (self.kind, self.original_create_operation_id) {
            (ChannelPublicationKind::MESSAGE_EDITED, Some(id)) if id.as_bytes() != &[0; 32] => {
                Ok(())
            }
            (ChannelPublicationKind::MESSAGE_EDITED, _) => {
                Err(ChannelPublicationError::InvalidShape)
            }
            (_, None) => Ok(()),
            _ => Err(ChannelPublicationError::InvalidShape),
        }
    }
}

impl private::Sealed for ChannelObjectPublication {}
impl CanonicalBody for ChannelObjectPublication {
    const BODY_NAME: &'static str = "channel-object-publication-v1";
    const MAX_BODY_BYTES: usize = CHANNEL_OBJECT_PUBLICATION_BYTES;
    fn validate_shape(&self) -> Result<(), CanonicalShapeError> {
        self.validate_shape()
            .map_err(|_| CanonicalShapeError::new("invalid channel object publication"))
    }
}

/// Binds the payload to its envelope. Does not verify signatures or permission.
pub fn decode_scoped_channel_publication(
    operation: &SignedRoomScopedOperation,
) -> Result<ChannelObjectPublication, ChannelPublicationError> {
    operation
        .validate_integrity()
        .map_err(|_| ChannelPublicationError::InvalidEnvelope)?;
    let envelope = &operation.unsigned.id_body;
    let publication: ChannelObjectPublication =
        decode_canonical_body(envelope.operation_body.as_slice())?;
    let expected_kind = if publication.kind == ChannelPublicationKind::METADATA {
        RoomOperationKind::METADATA
    } else {
        RoomOperationKind::MESSAGE
    };
    let identity = &publication.commitment.identity;
    if envelope.operation_kind != expected_kind
        || envelope.scope != identity.scope
        || envelope.author_account_id != identity.author_account_id
        || envelope.author_device_id != identity.author_device_id
        || envelope.author_device_generation != identity.author_device_generation
        || publication.original_create_operation_id == Some(operation.unsigned.operation_id)
    {
        return Err(ChannelPublicationError::InvalidEnvelope);
    }
    Ok(publication)
}

/// Resolves an edit's exact create candidate. Both operations still require
/// independent signature, authority, causal ancestry and tombstone admission.
pub fn validate_channel_message_edit_context(
    edit: &SignedRoomScopedOperation,
    original: &SignedRoomScopedOperation,
) -> Result<(), ChannelPublicationError> {
    let edit = decode_scoped_channel_publication(edit)?;
    let create = decode_scoped_channel_publication(original)?;
    if edit.kind != ChannelPublicationKind::MESSAGE_EDITED
        || create.kind != ChannelPublicationKind::MESSAGE_CREATED
        || edit.original_create_operation_id != Some(original.unsigned.operation_id)
        || edit.commitment.identity.message != create.commitment.identity.message
        || edit.commitment.binding.content_id == create.commitment.binding.content_id
    {
        return Err(ChannelPublicationError::InvalidCreateReference);
    }
    Ok(())
}

#[derive(Debug, thiserror::Error)]
pub enum ChannelPublicationError {
    #[error("invalid channel publication shape")]
    InvalidShape,
    #[error("channel publication does not match its scoped envelope")]
    InvalidEnvelope,
    #[error("channel edit does not bind the exact original create")]
    InvalidCreateReference,
    #[error(transparent)]
    Canonical(#[from] CanonicalWireError),
}
