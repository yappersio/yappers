//! Pre-encryption object identity and immutable ciphertext commitments.
//! No publication, reference, key-possession or authority proof is established here.

use crate::codec::canonical_body;
use crate::wire::open_u16_registry;
use crate::{
    codec::{CanonicalShapeError, CanonicalWireError, encode_canonical_body},
    content::{
        CONTENT_AEAD_TAG_BYTES, CONTENT_CONTAINER_PREFIX_BYTES, ContentDescriptorBinding,
        ContentShapeError,
    },
    domains::IdentifierDomain,
    ids::{
        AccountId, ChannelObjectCommitmentDigest, ContentId, DeviceId, RoomChannelId, RoomId,
        RoomMessageId,
    },
    limits::{
        CHANNEL_OBJECT_COMMITMENT_BYTES, CHANNEL_OBJECT_IDENTITY_BYTES,
        ROOM_SCOPED_MESSAGE_ID_BODY_BYTES,
    },
    room_scope::{RoomScopeIdBody, RoomScopeKind},
    wire::WireVersion,
};
use serde::{Deserialize, Serialize};

/// Account-owned logical message identity: sibling devices may author revisions.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoomScopedMessageIdBody {
    pub version: WireVersion,
    pub room_id: RoomId,
    pub channel_id: RoomChannelId,
    pub author_account_id: AccountId,
    pub nonce: [u8; 32],
}
impl RoomScopedMessageIdBody {
    pub fn validate_shape(&self) -> Result<(), ChannelObjectShapeError> {
        if self.room_id.as_bytes() == &[0; 32]
            || self.channel_id.as_bytes() == &[0; 32]
            || self.author_account_id.as_bytes() == &[0; 32]
            || self.nonce == [0; 32]
        {
            return Err(ChannelObjectShapeError::InvalidIdentity);
        }
        Ok(())
    }
}

open_u16_registry!(
    /// Code 4, the lane reaction's object retired by #51 (reactions are
    /// latest-state records now), is reserved. Open: a newer author's kind
    /// decodes, and the identity naming it is unknown to this build.
    ChannelObjectKind {
        CHANNEL_METADATA = 1,
        MESSAGE_REVISION = 2,
        ATTACHMENT = 3,
        /// A mini app state update (webxdc, note 33): one encrypted update
        /// body in its author's writer lane, naming the instance message's
        /// create through its publication.
        APP_UPDATE = 5,
        /// Yapps host mode: a client's sealed request to the instance's host
        /// (`crate::webxdc_records::AppRequest`).
        APP_REQUEST = 6,
        /// Yapps host mode: the host's sealed response (`AppResponse`).
        APP_RESPONSE = 7,
        /// Yapps host and ledger modes: the host secret wrapped for the authority's devices
        /// (`AppHostKey`).
        APP_HOST_KEY = 8,
        /// Yapps ledger mode: the keeper's signed order of entries (`AppSequence`).
        APP_SEQUENCE = 9,
        /// Yapps ledger mode: the keeper's state checkpoint (`AppCheckpoint`).
        APP_CHECKPOINT = 10,
    }
    reserved [4]
);

/// Entirely available before encryption: no ciphertext or publication hash.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChannelObjectIdentity {
    pub version: WireVersion,
    pub scope: RoomScopeIdBody,
    pub kind: ChannelObjectKind,
    pub author_account_id: AccountId,
    pub author_device_id: DeviceId,
    pub author_device_generation: u32,
    pub object_nonce: [u8; 32],
    pub message: Option<RoomScopedMessageIdBody>,
}
impl ChannelObjectIdentity {
    pub fn validate_shape(&self) -> Result<(), ChannelObjectShapeError> {
        if !self.kind.is_known() {
            return Err(ChannelObjectShapeError::Unknown(self.kind.code()));
        }
        self.scope
            .validate_shape()
            .map_err(|_| ChannelObjectShapeError::InvalidIdentity)?;
        if self.author_account_id.as_bytes() == &[0; 32]
            || self.author_device_id.as_bytes() == &[0; 32]
            || self.author_device_generation == 0
            || self.object_nonce == [0; 32]
        {
            return Err(ChannelObjectShapeError::InvalidIdentity);
        }
        match self.kind {
            ChannelObjectKind::CHANNEL_METADATA
                if self.scope.kind == RoomScopeKind::CHANNEL_AUTHORITY
                    && self.message.is_none() => {}
            ChannelObjectKind::MESSAGE_REVISION
            | ChannelObjectKind::ATTACHMENT
            | ChannelObjectKind::APP_UPDATE
            | ChannelObjectKind::APP_REQUEST
            | ChannelObjectKind::APP_RESPONSE
            | ChannelObjectKind::APP_HOST_KEY
            | ChannelObjectKind::APP_SEQUENCE
            | ChannelObjectKind::APP_CHECKPOINT
                if self.scope.kind == RoomScopeKind::WRITER_LANE
                    && self.scope.subject_account_id == Some(self.author_account_id) =>
            {
                match (self.kind, self.message) {
                    (
                        ChannelObjectKind::ATTACHMENT
                        | ChannelObjectKind::APP_UPDATE
                        | ChannelObjectKind::APP_REQUEST
                        | ChannelObjectKind::APP_RESPONSE
                        | ChannelObjectKind::APP_HOST_KEY
                        | ChannelObjectKind::APP_SEQUENCE
                        | ChannelObjectKind::APP_CHECKPOINT,
                        None,
                    ) => {}
                    (ChannelObjectKind::MESSAGE_REVISION, Some(message)) => {
                        message.validate_shape()?;
                        if message.room_id != self.scope.room_id
                            || Some(message.channel_id) != self.scope.channel_id
                            || message.author_account_id != self.author_account_id
                        {
                            return Err(ChannelObjectShapeError::InvalidIdentity);
                        }
                    }
                    _ => return Err(ChannelObjectShapeError::InvalidIdentity),
                }
            }
            _ => return Err(ChannelObjectShapeError::InvalidIdentity),
        }
        Ok(())
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChannelObjectCommitment {
    pub version: WireVersion,
    pub identity: ChannelObjectIdentity,
    /// FILE denotes the unchanged ADR 0027 encrypted byte container, not an
    /// application file offer. ChannelObjectKind owns payload semantics.
    pub binding: ContentDescriptorBinding,
}
impl ChannelObjectCommitment {
    pub fn validate_shape(&self) -> Result<(), ChannelObjectShapeError> {
        self.identity.validate_shape()?;
        self.binding.validate_shape().map_err(|error| match error {
            ContentShapeError::Unknown(code) => ChannelObjectShapeError::Unknown(code),
            _ => ChannelObjectShapeError::InvalidBinding,
        })?;
        let identity_bytes = encode_canonical_body(&self.identity)
            .map_err(|_| ChannelObjectShapeError::InvalidIdentity)?;
        let minimum =
            (CONTENT_CONTAINER_PREFIX_BYTES + CONTENT_AEAD_TAG_BYTES + identity_bytes.len()) as u64;
        if self.binding.content_id
            != derive_channel_object_id(&self.identity)
                .map_err(|_| ChannelObjectShapeError::InvalidIdentity)?
            || self.binding.revision != 1
            || self.binding.expires_at_ms.is_some()
            || self.binding.ciphertext_blob_hash.as_bytes() == &[0; 32]
            || self.binding.ciphertext_bytes < minimum
        {
            return Err(ChannelObjectShapeError::InvalidBinding);
        }
        Ok(())
    }
}

pub fn derive_room_scoped_message_id(
    body: &RoomScopedMessageIdBody,
) -> Result<RoomMessageId, CanonicalWireError> {
    Ok(RoomMessageId::from_bytes(blake3::derive_key(
        IdentifierDomain::RoomScopedMessage.as_str(),
        &encode_canonical_body(body)?,
    )))
}
pub fn derive_channel_object_id(
    identity: &ChannelObjectIdentity,
) -> Result<ContentId, CanonicalWireError> {
    Ok(ContentId::from_bytes(blake3::derive_key(
        IdentifierDomain::ChannelObject.as_str(),
        &encode_canonical_body(identity)?,
    )))
}
pub fn derive_channel_object_commitment_digest(
    commitment: &ChannelObjectCommitment,
) -> Result<ChannelObjectCommitmentDigest, CanonicalWireError> {
    Ok(ChannelObjectCommitmentDigest::from_bytes(
        blake3::derive_key(
            IdentifierDomain::ChannelObjectCommitment.as_str(),
            &encode_canonical_body(commitment)?,
        ),
    ))
}

canonical_body!(
    RoomScopedMessageIdBody,
    "room-scoped-message-id-body-v1",
    ROOM_SCOPED_MESSAGE_ID_BODY_BYTES,
    RoomScopedMessageIdBody::validate_shape
);
canonical_body!(
    ChannelObjectIdentity,
    "channel-object-identity-v1",
    CHANNEL_OBJECT_IDENTITY_BYTES,
    ChannelObjectIdentity::validate_shape => |error| error.into_canonical(
        "invalid channel-object-identity-v1"
    )
);
canonical_body!(
    ChannelObjectCommitment,
    "channel-object-commitment-v1",
    CHANNEL_OBJECT_COMMITMENT_BYTES,
    ChannelObjectCommitment::validate_shape => |error| error.into_canonical(
        "invalid channel-object-commitment-v1"
    )
);

#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum ChannelObjectShapeError {
    /// The object names a kind, or its binding a content kind or suite, this build does not
    /// know.
    #[error("channel object names code {0} this build does not know")]
    Unknown(u16),
    #[error("invalid channel object identity or creator scope")]
    InvalidIdentity,
    #[error("invalid immutable channel object ciphertext binding")]
    InvalidBinding,
}

impl ChannelObjectShapeError {
    /// This error at a canonical boundary: an unknown code stays unknown, anything else is
    /// `invalid`.
    #[must_use]
    pub const fn into_canonical(self, invalid: &'static str) -> CanonicalShapeError {
        match self {
            Self::Unknown(code) => CanonicalShapeError::unknown(code),
            _ => CanonicalShapeError::new(invalid),
        }
    }
}
