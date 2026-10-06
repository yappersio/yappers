//! Room operation kinds, bodies and causal parents shared by scoped operations.

use serde::{Deserialize, Deserializer, Serialize, Serializer};

use crate::{
    bounded::{BoundedBytes, BoundedVec},
    ids::RoomOperationId,
    limits::{ROOM_OPERATION_BODY_BYTES, ROOM_OPERATION_CAUSAL_PARENTS},
};

pub type RoomOperationBody = BoundedBytes<ROOM_OPERATION_BODY_BYTES>;
pub type RoomOperationCausalParents = BoundedVec<RoomOperationId, ROOM_OPERATION_CAUSAL_PARENTS>;

/// Broad room document carrier. Typed payload validation belongs to `hub-room`.
///
/// Open (P-FORWARD-COMPAT D3): any code decodes, and an operation of a kind this
/// build does not know is judged by its consumer, never refused as malformed.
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

    /// Whether this build knows the kind.
    #[must_use]
    pub const fn is_known(self) -> bool {
        matches!(self.0, 1..=8)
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
        u16::deserialize(deserializer).map(Self)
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
    #[error("room operation authority epoch/head pair is invalid")]
    InvalidAuthorityReference,
}
