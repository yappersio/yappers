//! Canonical source-anchored room genesis wire bodies.

use serde::{Deserialize, Deserializer, Serialize, Serializer, de};

use crate::{
    bounded::BoundedString,
    codec::{
        CanonicalBody, CanonicalShapeError, CanonicalWireError, WireBody, decode_canonical_body,
        encode_canonical_body, private,
    },
    domains::IdentifierDomain,
    governance::{DocumentIdBody, ScopeIdBody, SignedOp, derive_document_id, derive_scope_id},
    ids::RoomId,
    limits::{ROOM_GENESIS_BODY_BYTES, ROOM_NAME_BYTES},
    message::MessageType,
    wire::{DeviceOperationKind, DocumentKind, WireVersion},
};

pub type RoomName = BoundedString<ROOM_NAME_BYTES>;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct RoomVisibility(u16);

impl RoomVisibility {
    pub const PUBLIC: Self = Self(1);
    pub const UNLISTED: Self = Self(2);

    #[must_use]
    pub const fn code(self) -> u16 {
        self.0
    }

    pub const fn from_code(code: u16) -> Result<Self, RoomShapeError> {
        match code {
            1 => Ok(Self::PUBLIC),
            2 => Ok(Self::UNLISTED),
            _ => Err(RoomShapeError::UnknownVisibility),
        }
    }
}

impl Serialize for RoomVisibility {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        serializer.serialize_u16(self.0)
    }
}

impl<'de> Deserialize<'de> for RoomVisibility {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        Self::from_code(u16::deserialize(deserializer)?).map_err(de::Error::custom)
    }
}

/// Immutable membership-admission policy signed in room genesis.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct RoomJoinPolicy(u16);

impl RoomJoinPolicy {
    pub const OPEN: Self = Self(1);
    pub const APPROVAL_REQUIRED: Self = Self(2);

    #[must_use]
    pub const fn code(self) -> u16 {
        self.0
    }

    pub const fn from_code(code: u16) -> Result<Self, RoomShapeError> {
        match code {
            1 => Ok(Self::OPEN),
            2 => Ok(Self::APPROVAL_REQUIRED),
            _ => Err(RoomShapeError::UnknownJoinPolicy),
        }
    }
}

impl Serialize for RoomJoinPolicy {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        serializer.serialize_u16(self.0)
    }
}

impl<'de> Deserialize<'de> for RoomJoinPolicy {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        Self::from_code(u16::deserialize(deserializer)?).map_err(de::Error::custom)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoomLimitProfile {
    pub max_channels: u16,
    pub max_categories: u16,
    pub segment_max_operations: u32,
    pub segment_max_bytes: u32,
}

impl RoomLimitProfile {
    pub const MAX_CHANNELS: u16 = 500;
    pub const MAX_CATEGORIES: u16 = 500;
    pub const MAX_SEGMENT_OPERATIONS: u32 = 10_000;
    pub const MIN_SEGMENT_BYTES: u32 = 65_536;
    pub const MAX_SEGMENT_BYTES: u32 = 8_388_608;

    pub fn validate(self) -> Result<(), RoomShapeError> {
        if !(1..=Self::MAX_CHANNELS).contains(&self.max_channels) {
            return Err(RoomShapeError::InvalidChannelLimit);
        }
        if !(1..=Self::MAX_CATEGORIES).contains(&self.max_categories) {
            return Err(RoomShapeError::InvalidCategoryLimit);
        }
        if !(1..=Self::MAX_SEGMENT_OPERATIONS).contains(&self.segment_max_operations) {
            return Err(RoomShapeError::InvalidSegmentOperationLimit);
        }
        if !(Self::MIN_SEGMENT_BYTES..=Self::MAX_SEGMENT_BYTES).contains(&self.segment_max_bytes) {
            return Err(RoomShapeError::InvalidSegmentByteLimit);
        }
        Ok(())
    }
}

/// Product fields carried by the accepted creator source-chain operation.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoomGenesisIntent {
    pub version: WireVersion,
    pub nonce: [u8; 32],
    pub visibility: RoomVisibility,
    pub join_policy: RoomJoinPolicy,
    pub name: RoomName,
    pub limits: RoomLimitProfile,
}

/// Immutable room identity envelope. Its source operation is the creator proof.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoomGenesis {
    pub version: WireVersion,
    pub source_operation: SignedOp,
}

impl RoomGenesisIntent {
    pub fn validate_shape(&self) -> Result<(), RoomShapeError> {
        if self.nonce == [0; 32] {
            return Err(RoomShapeError::ZeroNonce);
        }
        let name = self.name.as_str();
        if name.is_empty() {
            return Err(RoomShapeError::EmptyName);
        }
        if name.trim() != name || name.chars().any(char::is_control) {
            return Err(RoomShapeError::InvalidName);
        }
        self.limits.validate()
    }
}

impl RoomGenesis {
    pub fn intent(&self) -> Result<RoomGenesisIntent, RoomShapeError> {
        decode_canonical_body(self.source_operation.unsigned.id_body.payload.as_slice())
            .map_err(|_| RoomShapeError::InvalidIntent)
    }

    pub fn validate_shape(&self) -> Result<(), RoomShapeError> {
        self.source_operation
            .validate_integrity()
            .map_err(|_| RoomShapeError::InvalidSourceOperation)?;
        let body = &self.source_operation.unsigned.id_body;
        if body.carrier_kind != DeviceOperationKind::ROOM_GENESIS || body.schema_version != 1 {
            return Err(RoomShapeError::WrongCarrier);
        }
        if body.account_id.as_bytes() == &[0; 32] {
            return Err(RoomShapeError::ZeroAccountId);
        }
        if body.author_device_id.as_bytes() == &[0; 32] {
            return Err(RoomShapeError::ZeroDeviceId);
        }
        if body.author_manifest_id.as_bytes() == &[0; 32] {
            return Err(RoomShapeError::ZeroManifestId);
        }
        if body.created_at_ms == 0 {
            return Err(RoomShapeError::ZeroCreatedAt);
        }
        let expected_scope = derive_scope_id(&ScopeIdBody::account(body.account_id))
            .map_err(|_| RoomShapeError::InvalidPlacement)?;
        let expected_document = derive_document_id(&DocumentIdBody {
            version: WireVersion::new(),
            scope_id: expected_scope,
            document_kind: DocumentKind::ACCOUNT_CORE,
            partition: 0,
            generation: 1,
        })
        .map_err(|_| RoomShapeError::InvalidPlacement)?;
        if body.scope_id != expected_scope || body.document_id != expected_document {
            return Err(RoomShapeError::InvalidPlacement);
        }
        self.intent()?.validate_shape()
    }
}

pub fn derive_room_id(genesis: &RoomGenesis) -> Result<RoomId, CanonicalWireError> {
    let bytes = encode_canonical_body(genesis)?;
    Ok(RoomId::from_bytes(blake3::derive_key(
        IdentifierDomain::Room.as_str(),
        &bytes,
    )))
}

impl private::Sealed for RoomGenesisIntent {}
impl CanonicalBody for RoomGenesisIntent {
    const BODY_NAME: &'static str = "room-genesis-intent-v1";
    const MAX_BODY_BYTES: usize = ROOM_GENESIS_BODY_BYTES;

    fn validate_shape(&self) -> Result<(), CanonicalShapeError> {
        RoomGenesisIntent::validate_shape(self)
            .map_err(|_| CanonicalShapeError::new("room genesis intent is invalid"))
    }
}

impl private::Sealed for RoomGenesis {}
impl CanonicalBody for RoomGenesis {
    const BODY_NAME: &'static str = "room-genesis-v1";
    const MAX_BODY_BYTES: usize = ROOM_GENESIS_BODY_BYTES;

    fn validate_shape(&self) -> Result<(), CanonicalShapeError> {
        RoomGenesis::validate_shape(self)
            .map_err(|_| CanonicalShapeError::new("room genesis is invalid"))
    }
}

impl WireBody for RoomGenesis {
    const MESSAGE_TYPE: MessageType = MessageType::Room;
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum RoomShapeError {
    #[error("room visibility code is unknown")]
    UnknownVisibility,
    #[error("room join policy code is unknown")]
    UnknownJoinPolicy,
    #[error("room genesis nonce must not be all zero")]
    ZeroNonce,
    #[error("room name must not be empty")]
    EmptyName,
    #[error("room name must not have surrounding whitespace or control characters")]
    InvalidName,
    #[error("room channel limit is outside the supported range")]
    InvalidChannelLimit,
    #[error("room category limit is outside the supported range")]
    InvalidCategoryLimit,
    #[error("room segment operation limit is outside the supported range")]
    InvalidSegmentOperationLimit,
    #[error("room segment byte limit is outside the supported range")]
    InvalidSegmentByteLimit,
    #[error("room genesis source operation is malformed")]
    InvalidSourceOperation,
    #[error("room genesis source operation uses the wrong carrier or schema")]
    WrongCarrier,
    #[error("room creator account id must not be all zero")]
    ZeroAccountId,
    #[error("room creator device id must not be all zero")]
    ZeroDeviceId,
    #[error("room creator manifest id must not be all zero")]
    ZeroManifestId,
    #[error("room creation display timestamp must be nonzero")]
    ZeroCreatedAt,
    #[error("room genesis must be anchored in the creator account-core document")]
    InvalidPlacement,
    #[error("room genesis intent is malformed")]
    InvalidIntent,
}
