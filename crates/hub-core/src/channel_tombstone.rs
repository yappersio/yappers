//! Exact message deletion targets. No authority or deletion effect is applied here.

use serde::{Deserialize, Serialize};

use crate::{
    channel_object::RoomScopedMessageIdBody,
    channel_publication::{ChannelPublicationKind, decode_scoped_channel_publication},
    codec::{
        CanonicalBody, CanonicalShapeError, CanonicalWireError, decode_canonical_body, private,
    },
    ids::RoomOperationId,
    room_operation::RoomOperationKind,
    room_scope::RoomScopeKind,
    room_scoped_operation::SignedRoomScopedOperation,
    wire::WireVersion,
};

pub const CHANNEL_MESSAGE_TOMBSTONE_BYTES: usize = 162 + crate::limits::SMALL_EXTENSION_BYTES;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChannelMessageTombstone {
    pub version: WireVersion,
    pub message: RoomScopedMessageIdBody,
    pub original_create_operation_id: RoomOperationId,
    pub ext: crate::codec::OpaqueExtensions,
}
impl ChannelMessageTombstone {
    pub fn validate_shape(&self) -> Result<(), ChannelTombstoneError> {
        self.message
            .validate_shape()
            .map_err(|_| ChannelTombstoneError::InvalidShape)?;
        if self.original_create_operation_id.as_bytes() == &[0; 32] {
            return Err(ChannelTombstoneError::InvalidShape);
        }
        Ok(())
    }
}
impl private::Sealed for ChannelMessageTombstone {}
impl CanonicalBody for ChannelMessageTombstone {
    /// bound: object -- the size of one item; nothing accumulates.
    const MAX_EXTENSION_BYTES: usize = crate::limits::SMALL_EXTENSION_BYTES;
    fn extensions(&self) -> Option<&dyn crate::codec::ExtensionRegion> {
        Some(&self.ext)
    }

    const BODY_NAME: &'static str = "channel-message-tombstone-v1";
    /// bound: object -- the size of one item; nothing accumulates.
    const MAX_BODY_BYTES: usize = CHANNEL_MESSAGE_TOMBSTONE_BYTES;
    fn validate_shape(&self) -> Result<(), CanonicalShapeError> {
        self.validate_shape()
            .map_err(|_| CanonicalShapeError::new("invalid channel message tombstone"))
    }
}

/// Checks operation-ID integrity and same-channel targeting. The actor can
/// differ from the message author; admission must validate deletion permission.
pub fn decode_scoped_channel_tombstone(
    operation: &SignedRoomScopedOperation,
) -> Result<ChannelMessageTombstone, ChannelTombstoneError> {
    operation
        .validate_integrity()
        .map_err(|_| ChannelTombstoneError::InvalidEnvelope)?;
    let body = &operation.unsigned.id_body;
    if body.operation_kind != RoomOperationKind::MODERATION
        || body.scope.kind != RoomScopeKind::WRITER_LANE
    {
        return Err(ChannelTombstoneError::InvalidEnvelope);
    }
    let tombstone: ChannelMessageTombstone = decode_canonical_body(body.operation_body.as_slice())?;
    if tombstone.message.room_id != body.scope.room_id
        || Some(tombstone.message.channel_id) != body.scope.channel_id
        || tombstone.original_create_operation_id == operation.unsigned.operation_id
    {
        return Err(ChannelTombstoneError::InvalidEnvelope);
    }
    Ok(tombstone)
}

/// Resolves only the exact create candidate, not accepted ancestry, actor
/// permission, signature validity or terminal deletion effects.
pub fn validate_channel_tombstone_context(
    operation: &SignedRoomScopedOperation,
    original: &SignedRoomScopedOperation,
) -> Result<(), ChannelTombstoneError> {
    let tombstone = decode_scoped_channel_tombstone(operation)?;
    let create = decode_scoped_channel_publication(original)
        .map_err(|_| ChannelTombstoneError::InvalidCreateReference)?;
    if create.kind != ChannelPublicationKind::MESSAGE_CREATED
        || tombstone.original_create_operation_id != original.unsigned.operation_id
        || create.commitment.identity.message != Some(tombstone.message)
    {
        return Err(ChannelTombstoneError::InvalidCreateReference);
    }
    // ADR 0066 section 7: a tombstone is never dated before the message it
    // deletes, beyond the clock skew.
    if crate::channel_publication::dated_before_target(
        operation.unsigned.id_body.created_at_ms,
        original,
    ) {
        return Err(ChannelTombstoneError::DatedBeforeTarget);
    }
    Ok(())
}

#[derive(Debug, thiserror::Error)]
pub enum ChannelTombstoneError {
    #[error("invalid channel tombstone shape")]
    InvalidShape,
    #[error("channel tombstone does not match its scoped envelope")]
    InvalidEnvelope,
    #[error("channel tombstone does not bind the exact original create")]
    InvalidCreateReference,
    #[error("channel tombstone is dated before the message it deletes")]
    DatedBeforeTarget,
    #[error(transparent)]
    Canonical(#[from] CanonicalWireError),
}
