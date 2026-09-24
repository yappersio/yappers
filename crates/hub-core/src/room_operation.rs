//! Room operation kinds, bodies and causal parents shared by scoped operations.

use serde::{Deserialize, Deserializer, Serialize, Serializer, de};

use crate::{
    bounded::{BoundedBytes, BoundedVec},
    ids::RoomOperationId,
    limits::{ROOM_OPERATION_BODY_BYTES, ROOM_OPERATION_CAUSAL_PARENTS},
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

impl RoomAuthorityReference {
    pub fn validate_shape(&self) -> Result<(), RoomOperationShapeError> {
        match (self.epoch, self.governance_operation_id) {
            (0, None) => Ok(()),
            (1.., Some(operation_id)) if operation_id.as_bytes() != &[0; 32] => Ok(()),
            _ => Err(RoomOperationShapeError::InvalidAuthorityReference),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum RoomOperationShapeError {
    #[error("room operation kind is unknown")]
    UnknownOperationKind,
    #[error("room operation authority epoch/head pair is invalid")]
    InvalidAuthorityReference,
}
