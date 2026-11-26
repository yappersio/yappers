//! Immutable object publications in scoped operations, before authority admission.

use serde::{Deserialize, Deserializer, Serialize, Serializer};

use crate::{
    channel_object::{ChannelObjectCommitment, ChannelObjectKind, ChannelObjectShapeError},
    codec::{
        CanonicalBody, CanonicalShapeError, CanonicalWireError, UnknownPart, decode_canonical_body,
        private,
    },
    ids::{ChannelKeyEpochId, RoomOperationId},
    limits::{CHANNEL_OBJECT_COMMITMENT_BYTES, ROOM_OPERATION_BODY_BYTES},
    room_operation::RoomOperationKind,
    room_scoped_operation::SignedRoomScopedOperation,
    wire::WireVersion,
};

/// Exact maximum canonical [`ChannelObjectPublication`]: V1 byte + closed
/// kind byte + a maximal [`ChannelObjectCommitment`] + Option tag and 32-byte
/// original-create operation id + 32-byte channel key epoch id (ADR 0055
/// plan slice S32) = 1 + 1 + 446 + 33 + 32 = 513.
pub const CHANNEL_OBJECT_PUBLICATION_BYTES: usize =
    1 + 1 + CHANNEL_OBJECT_COMMITMENT_BYTES + 33 + 32 + crate::limits::SMALL_EXTENSION_BYTES;
const _: () = assert!(
    CHANNEL_OBJECT_PUBLICATION_BYTES - crate::limits::SMALL_EXTENSION_BYTES == 513,
    "channel object publication core must stay the 513 bytes its vectors freeze"
);
const _: () = assert!(
    CHANNEL_OBJECT_PUBLICATION_BYTES <= ROOM_OPERATION_BODY_BYTES,
    "a channel object publication must fit one scoped operation body"
);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ChannelPublicationKind(u16);
impl ChannelPublicationKind {
    pub const METADATA: Self = Self(1);
    pub const MESSAGE_CREATED: Self = Self(2);
    pub const MESSAGE_EDITED: Self = Self(3);
    pub const ATTACHMENT: Self = Self(4);
    // 5 named a lane reaction, retired by #51 for the latest-state record
    // (`crate::room_scoped_reaction`): it decodes as a kind this build does
    // not know. Never reuse it.
    /// A mini app state update (webxdc, note 33): an `APP_UPDATE` object in
    /// its author's writer lane; `original_create_operation_id` names the
    /// `MESSAGE_CREATED` that carries the app instance.
    pub const APP_UPDATE: Self = Self(6);
    /// Yapps app records (contract section 4.3): each an object of the same name in its
    /// author's writer lane, encrypted under the channel epoch key like `APP_UPDATE`;
    /// `original_create_operation_id` names the instance (the app message's create, or the
    /// app room's epoch lane id).
    pub const APP_REQUEST: Self = Self(7);
    pub const APP_RESPONSE: Self = Self(8);
    pub const APP_HOST_KEY: Self = Self(9);
    pub const APP_SEQUENCE: Self = Self(10);
    pub const APP_CHECKPOINT: Self = Self(11);
    pub const fn code(self) -> u16 {
        self.0
    }
    pub const fn is_known(self) -> bool {
        matches!(self.0, 1..=4 | 6..=11)
    }
    /// The object kind a publication of this kind commits to.
    #[must_use]
    pub const fn object_kind(self) -> Option<ChannelObjectKind> {
        Some(match self {
            Self::METADATA => ChannelObjectKind::CHANNEL_METADATA,
            Self::MESSAGE_CREATED | Self::MESSAGE_EDITED => ChannelObjectKind::MESSAGE_REVISION,
            Self::ATTACHMENT => ChannelObjectKind::ATTACHMENT,
            Self::APP_UPDATE => ChannelObjectKind::APP_UPDATE,
            Self::APP_REQUEST => ChannelObjectKind::APP_REQUEST,
            Self::APP_RESPONSE => ChannelObjectKind::APP_RESPONSE,
            Self::APP_HOST_KEY => ChannelObjectKind::APP_HOST_KEY,
            Self::APP_SEQUENCE => ChannelObjectKind::APP_SEQUENCE,
            Self::APP_CHECKPOINT => ChannelObjectKind::APP_CHECKPOINT,
            _ => return None,
        })
    }
    /// Whether this is one of the Yapps app records beside `APP_UPDATE` (contract 4.3).
    #[must_use]
    pub const fn is_app_record(self) -> bool {
        matches!(self.0, 7..=11)
    }
    pub const fn from_code(code: u16) -> Result<Self, ChannelPublicationError> {
        if Self(code).is_known() {
            Ok(Self(code))
        } else {
            Err(ChannelPublicationError::InvalidShape)
        }
    }
}
impl Serialize for ChannelPublicationKind {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_u16(self.0)
    }
}
/// The kind is open (P-FORWARD-COMPAT D3): any code decodes, and a
/// publication of one this build does not know is unknown, never malformed
/// (see its `CanonicalBody`).
impl<'de> Deserialize<'de> for ChannelPublicationKind {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        u16::deserialize(deserializer).map(Self)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChannelObjectPublication {
    pub version: WireVersion,
    pub kind: ChannelPublicationKind,
    pub commitment: ChannelObjectCommitment,
    pub original_create_operation_id: Option<RoomOperationId>,
    /// The channel key epoch whose key encrypted the committed object (ADR
    /// 0055 plan slice S32): a reader derives the object's content key from
    /// that epoch's key, so the object stays readable to every device that
    /// holds that epoch after the channel rotates to a newer one. Signed with
    /// the rest of the publication, so nobody can rebind an object to another
    /// epoch; whether it names an admitted epoch of the object's own channel
    /// is the reducer's to decide.
    pub epoch_id: ChannelKeyEpochId,
    pub ext: crate::codec::OpaqueExtensions,
}
impl ChannelObjectPublication {
    pub fn validate_shape(&self) -> Result<(), ChannelPublicationError> {
        self.commitment
            .validate_shape()
            .map_err(|error| match error {
                ChannelObjectShapeError::Unknown(code) => ChannelPublicationError::Canonical(
                    CanonicalWireError::Unknown(UnknownPart::Kind(code)),
                ),
                _ => ChannelPublicationError::InvalidShape,
            })?;
        if self.epoch_id.as_bytes() == &[0; 32] {
            return Err(ChannelPublicationError::InvalidShape);
        }
        let expected = self
            .kind
            .object_kind()
            .ok_or(ChannelPublicationError::InvalidShape)?;
        if self.commitment.identity.kind != expected {
            return Err(ChannelPublicationError::InvalidShape);
        }
        let names_create = matches!(
            self.kind,
            ChannelPublicationKind::MESSAGE_EDITED | ChannelPublicationKind::APP_UPDATE
        ) || self.kind.is_app_record();
        match (names_create, self.original_create_operation_id) {
            (true, Some(id)) if id.as_bytes() != &[0; 32] => Ok(()),
            (false, None) => Ok(()),
            _ => Err(ChannelPublicationError::InvalidShape),
        }
    }
}

impl private::Sealed for ChannelObjectPublication {}
impl CanonicalBody for ChannelObjectPublication {
    const MAX_EXTENSION_BYTES: usize = crate::limits::SMALL_EXTENSION_BYTES;
    fn extensions(&self) -> Option<&dyn crate::codec::ExtensionRegion> {
        Some(&self.ext)
    }

    const BODY_NAME: &'static str = "channel-object-publication-v1";
    const MAX_BODY_BYTES: usize = CHANNEL_OBJECT_PUBLICATION_BYTES;
    fn validate_shape(&self) -> Result<(), CanonicalShapeError> {
        if !self.kind.is_known() {
            return Err(CanonicalShapeError::unknown(self.kind.code()));
        }
        self.validate_shape().map_err(|error| match error {
            ChannelPublicationError::Canonical(CanonicalWireError::Unknown(part)) => {
                CanonicalShapeError::from_unknown(part)
            }
            _ => CanonicalShapeError::new("invalid channel object publication"),
        })
    }
}

/// Binds the payload to its envelope. Does not verify signatures or permission,
/// nor that the bound epoch is an admitted epoch of the object's own channel.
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
    let edited_at_ms = edit.unsigned.id_body.created_at_ms;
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
    // ADR 0066 section 7: an edit is never dated before the message it
    // edits, beyond the clock skew, so a stale device cannot date one back
    // to before a loss.
    if dated_before_target(edited_at_ms, original) {
        return Err(ChannelPublicationError::DatedBeforeTarget);
    }
    Ok(())
}

/// ADR 0066 section 7: whether an operation signed at `touched_at_ms` that
/// acts on `target` -- an edit, a tombstone, a pin -- is dated before it,
/// beyond [`crate::limits::ALLOWED_CLOCK_SKEW_MS`].
#[must_use]
pub fn dated_before_target(touched_at_ms: u64, target: &SignedRoomScopedOperation) -> bool {
    touched_at_ms.saturating_add(crate::limits::ALLOWED_CLOCK_SKEW_MS)
        < target.unsigned.id_body.created_at_ms
}

#[derive(Debug, thiserror::Error)]
pub enum ChannelPublicationError {
    #[error("invalid channel publication shape")]
    InvalidShape,
    #[error("channel publication does not match its scoped envelope")]
    InvalidEnvelope,
    #[error("channel edit does not bind the exact original create")]
    InvalidCreateReference,
    #[error("channel edit is dated before the message it edits")]
    DatedBeforeTarget,
    #[error(transparent)]
    Canonical(#[from] CanonicalWireError),
}
