//! Canonical signed per-room author-lane operations.

use serde::{Deserialize, Deserializer, Serialize, Serializer, de};

use crate::{
    bounded::{BoundedBytes, BoundedVec},
    codec::{
        CanonicalBody, CanonicalShapeError, CanonicalWireError, WireBody, encode_canonical_body,
        private,
    },
    domains::IdentifierDomain,
    ids::{AccountId, DeviceId, ManifestId, RoomId, RoomOperationId},
    limits::{
        ROOM_OPERATION_BODY_BYTES, ROOM_OPERATION_CAUSAL_PARENTS, SIGNED_ROOM_OPERATION_BYTES,
    },
    message::MessageType,
    wire::{Ed25519Signature, WireVersion},
};

pub type RoomOperationBody = BoundedBytes<ROOM_OPERATION_BODY_BYTES>;
pub type RoomOperationCausalParents = BoundedVec<RoomOperationId, ROOM_OPERATION_CAUSAL_PARENTS>;

/// Broad room document carrier. Typed payload validation belongs to `hub-room`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct RoomOperationKind(u16);

impl RoomOperationKind {
    pub const GOVERNANCE: Self = Self(1);
    pub const CHANNEL: Self = Self(2);
    pub const MESSAGE: Self = Self(3);
    pub const MODERATION: Self = Self(4);
    pub const METADATA: Self = Self(5);
    pub const CORE_CONTROL: Self = Self(6);
    pub const WRITER_LANE_CONTROL: Self = Self(7);
    pub const GENERATION_CHECKPOINT: Self = Self(8);

    #[must_use]
    pub const fn code(self) -> u16 {
        self.0
    }

    pub const fn from_code(code: u16) -> Result<Self, RoomOperationShapeError> {
        match code {
            1 => Ok(Self::GOVERNANCE),
            2 => Ok(Self::CHANNEL),
            3 => Ok(Self::MESSAGE),
            4 => Ok(Self::MODERATION),
            5 => Ok(Self::METADATA),
            6 => Ok(Self::CORE_CONTROL),
            7 => Ok(Self::WRITER_LANE_CONTROL),
            8 => Ok(Self::GENERATION_CHECKPOINT),
            _ => Err(RoomOperationShapeError::UnknownOperationKind),
        }
    }
}

impl Serialize for RoomOperationKind {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        serializer.serialize_u16(self.code())
    }
}

impl<'de> Deserialize<'de> for RoomOperationKind {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        Self::from_code(u16::deserialize(deserializer)?).map_err(de::Error::custom)
    }
}

/// Authority snapshot claimed by an operation.
///
/// Epoch zero is anchored directly to immutable room genesis. Later epochs
/// must name the exact governance operation that established them.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoomAuthorityReference {
    pub epoch: u64,
    pub governance_operation_id: Option<RoomOperationId>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoomOperationIdBody {
    pub version: WireVersion,
    pub room_id: RoomId,
    pub author_account_id: AccountId,
    pub author_device_id: DeviceId,
    pub author_device_generation: u32,
    pub author_manifest_id: ManifestId,
    pub author_seq: u64,
    pub previous_operation_id: Option<RoomOperationId>,
    pub causal_parents: RoomOperationCausalParents,
    pub authority: RoomAuthorityReference,
    pub created_at_ms: u64,
    pub operation_kind: RoomOperationKind,
    pub operation_body: RoomOperationBody,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoomOperationUnsigned {
    pub version: WireVersion,
    pub operation_id: RoomOperationId,
    pub id_body: RoomOperationIdBody,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SignedRoomOperation {
    pub version: WireVersion,
    pub unsigned: RoomOperationUnsigned,
    pub device_signature: Ed25519Signature,
}

impl RoomAuthorityReference {
    pub fn validate_shape(&self) -> Result<(), RoomOperationShapeError> {
        match (self.epoch, self.governance_operation_id) {
            (0, None) => Ok(()),
            (1.., Some(operation_id)) if operation_id.as_bytes() != &[0; 32] => Ok(()),
            _ => Err(RoomOperationShapeError::InvalidAuthorityReference),
        }
    }
}

impl RoomOperationIdBody {
    pub fn validate_shape(&self) -> Result<(), RoomOperationShapeError> {
        if self.room_id.as_bytes() == &[0; 32] {
            return Err(RoomOperationShapeError::ZeroRoomId);
        }
        if self.author_account_id.as_bytes() == &[0; 32] {
            return Err(RoomOperationShapeError::ZeroAccountId);
        }
        if self.author_device_id.as_bytes() == &[0; 32] {
            return Err(RoomOperationShapeError::ZeroDeviceId);
        }
        if self.author_device_generation == 0 {
            return Err(RoomOperationShapeError::InvalidDeviceGeneration);
        }
        if self.author_manifest_id.as_bytes() == &[0; 32] {
            return Err(RoomOperationShapeError::ZeroManifestId);
        }
        match (self.author_seq, self.previous_operation_id) {
            (1, None) | (2.., Some(_)) => {}
            (0, _) => return Err(RoomOperationShapeError::InvalidAuthorSequence),
            _ => return Err(RoomOperationShapeError::InvalidPreviousOperation),
        }
        if !self
            .causal_parents
            .as_slice()
            .windows(2)
            .all(|pair| pair[0] < pair[1])
        {
            return Err(RoomOperationShapeError::CausalParentsNotSortedUnique);
        }
        if self.created_at_ms == 0 {
            return Err(RoomOperationShapeError::ZeroCreatedAt);
        }
        if self.operation_body.is_empty() {
            return Err(RoomOperationShapeError::EmptyOperationBody);
        }
        self.authority.validate_shape()
    }
}

impl RoomOperationUnsigned {
    pub fn validate_integrity(&self) -> Result<(), RoomOperationShapeError> {
        self.id_body.validate_shape()?;
        let expected = derive_room_operation_id(&self.id_body)
            .map_err(|_| RoomOperationShapeError::IdentifierEncodingFailed)?;
        if self.operation_id != expected {
            return Err(RoomOperationShapeError::IdentifierMismatch);
        }
        Ok(())
    }
}

impl SignedRoomOperation {
    /// Validates canonical shape and identifier only, not signature or room authority.
    pub fn validate_integrity(&self) -> Result<(), RoomOperationShapeError> {
        self.unsigned.validate_integrity()
    }
}

pub fn derive_room_operation_id(
    body: &RoomOperationIdBody,
) -> Result<RoomOperationId, CanonicalWireError> {
    let canonical = encode_canonical_body(body)?;
    Ok(RoomOperationId::from_bytes(blake3::derive_key(
        IdentifierDomain::RoomOperation.as_str(),
        &canonical,
    )))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum RoomOperationShapeError {
    #[error("room operation kind is unknown")]
    UnknownOperationKind,
    #[error("room operation room id must not be zero")]
    ZeroRoomId,
    #[error("room operation author account id must not be zero")]
    ZeroAccountId,
    #[error("room operation author device id must not be zero")]
    ZeroDeviceId,
    #[error("room operation device generation must be at least one")]
    InvalidDeviceGeneration,
    #[error("room operation manifest id must not be zero")]
    ZeroManifestId,
    #[error("room operation author sequence must be at least one")]
    InvalidAuthorSequence,
    #[error("sequence one has no predecessor; later sequences require one")]
    InvalidPreviousOperation,
    #[error("room operation causal parents must be strictly sorted and unique")]
    CausalParentsNotSortedUnique,
    #[error("room operation authority epoch/head pair is invalid")]
    InvalidAuthorityReference,
    #[error("room operation display timestamp must be nonzero")]
    ZeroCreatedAt,
    #[error("room operation body must not be empty")]
    EmptyOperationBody,
    #[error("derived room operation id does not match id body")]
    IdentifierMismatch,
    #[error("canonical room operation id body could not be encoded")]
    IdentifierEncodingFailed,
}

macro_rules! canonical_body {
    ($type:ty, $name:literal, $validator:expr) => {
        impl private::Sealed for $type {}
        impl CanonicalBody for $type {
            const BODY_NAME: &'static str = $name;
            const MAX_BODY_BYTES: usize = SIGNED_ROOM_OPERATION_BYTES;

            fn validate_shape(&self) -> Result<(), CanonicalShapeError> {
                ($validator)(self).map_err(|_| CanonicalShapeError::new(concat!("invalid ", $name)))
            }
        }
    };
}

canonical_body!(
    RoomOperationIdBody,
    "room-operation-id-body-v1",
    RoomOperationIdBody::validate_shape
);
canonical_body!(
    RoomOperationUnsigned,
    "room-operation-unsigned-v1",
    RoomOperationUnsigned::validate_integrity
);
canonical_body!(
    SignedRoomOperation,
    "signed-room-operation-v1",
    SignedRoomOperation::validate_integrity
);

impl WireBody for SignedRoomOperation {
    const MESSAGE_TYPE: MessageType = MessageType::Room;
}
