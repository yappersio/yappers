//! Pre-encryption object identity and immutable ciphertext commitments.
//! No publication, reference, key-possession or authority proof is established here.

use crate::{
    codec::{
        CanonicalBody, CanonicalShapeError, CanonicalWireError, encode_canonical_body, private,
    },
    content::{CONTENT_AEAD_TAG_BYTES, CONTENT_CONTAINER_PREFIX_BYTES, ContentDescriptorBinding},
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
use serde::{Deserialize, Deserializer, Serialize, Serializer, de};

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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ChannelObjectKind(u16);
impl ChannelObjectKind {
    pub const CHANNEL_METADATA: Self = Self(1);
    pub const MESSAGE_REVISION: Self = Self(2);
    pub const ATTACHMENT: Self = Self(3);
    /// ADR 0055 plan slice S42a: one reaction's encrypted emoji and present
    /// flag, in its reactor's own writer lane like an attachment.
    pub const REACTION: Self = Self(4);
    pub const fn code(self) -> u16 {
        self.0
    }
    pub const fn from_code(code: u16) -> Result<Self, ChannelObjectShapeError> {
        match code {
            1..=4 => Ok(Self(code)),
            _ => Err(ChannelObjectShapeError::UnknownKind),
        }
    }
}
impl Serialize for ChannelObjectKind {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_u16(self.0)
    }
}
impl<'de> Deserialize<'de> for ChannelObjectKind {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        Self::from_code(u16::deserialize(deserializer)?).map_err(de::Error::custom)
    }
}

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
            | ChannelObjectKind::REACTION
                if self.scope.kind == RoomScopeKind::WRITER_LANE
                    && self.scope.subject_account_id == Some(self.author_account_id) =>
            {
                match (self.kind, self.message) {
                    (ChannelObjectKind::ATTACHMENT | ChannelObjectKind::REACTION, None) => {}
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
        self.binding
            .validate_shape()
            .map_err(|_| ChannelObjectShapeError::InvalidBinding)?;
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

macro_rules! canonical {
    ($ty:ty,$name:literal,$limit:expr) => {
        impl private::Sealed for $ty {}
        impl CanonicalBody for $ty {
            const BODY_NAME: &'static str = $name;
            const MAX_BODY_BYTES: usize = $limit;
            fn validate_shape(&self) -> Result<(), CanonicalShapeError> {
                self.validate_shape()
                    .map_err(|_| CanonicalShapeError::new("invalid channel object body"))
            }
        }
    };
}
canonical!(
    RoomScopedMessageIdBody,
    "room-scoped-message-id-body-v1",
    ROOM_SCOPED_MESSAGE_ID_BODY_BYTES
);
canonical!(
    ChannelObjectIdentity,
    "channel-object-identity-v1",
    CHANNEL_OBJECT_IDENTITY_BYTES
);
canonical!(
    ChannelObjectCommitment,
    "channel-object-commitment-v1",
    CHANNEL_OBJECT_COMMITMENT_BYTES
);

#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum ChannelObjectShapeError {
    #[error("unknown channel object kind")]
    UnknownKind,
    #[error("invalid channel object identity or creator scope")]
    InvalidIdentity,
    #[error("invalid immutable channel object ciphertext binding")]
    InvalidBinding,
}
