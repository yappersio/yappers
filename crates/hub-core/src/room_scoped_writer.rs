//! Scoped writer segment identities and the initial OPENED action.
//!
//! Shape and context validation do not authenticate signatures, permissions,
//! nonce entropy, document membership, or generation state.

use serde::{Deserialize, Deserializer, Serialize, Serializer, de};

use crate::{
    bounded::BoundedVec,
    codec::{
        CanonicalBody, CanonicalShapeError, CanonicalWireError, decode_canonical_body,
        encode_canonical_body, private,
    },
    domains::IdentifierDomain,
    ids::RoomSegmentId,
    room_operation::RoomOperationKind,
    room_scope::RoomScopedWriterLaneIdBody,
    room_scoped_operation::SignedRoomScopedOperation,
    wire::WireVersion,
};

pub const ROOM_SCOPED_SEGMENT_PREDECESSORS: usize = 8;
pub const ROOM_SCOPED_SEGMENT_ID_BODY_BYTES: usize = 480;
pub const ROOM_SCOPED_WRITER_OPENED_ACTION_BYTES: usize = 224;

pub type RoomScopedSegmentPredecessors =
    BoundedVec<RoomSegmentId, ROOM_SCOPED_SEGMENT_PREDECESSORS>;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoomScopedSegmentIdBody {
    pub version: WireVersion,
    pub writer_lane: RoomScopedWriterLaneIdBody,
    pub segment_sequence: u64,
    pub predecessor_segment_ids: RoomScopedSegmentPredecessors,
    pub branch_nonce: [u8; 32],
}

impl RoomScopedSegmentIdBody {
    pub fn validate_shape(&self) -> Result<(), RoomScopedWriterShapeError> {
        self.writer_lane
            .validate_shape()
            .map_err(|_| RoomScopedWriterShapeError::InvalidSegment)?;
        let predecessors = self.predecessor_segment_ids.as_slice();
        let sequence_shape = match self.segment_sequence {
            1 => predecessors.is_empty(),
            2.. => !predecessors.is_empty(),
            _ => false,
        };
        if self.version != WireVersion::new()
            || self.branch_nonce == [0; 32]
            || !sequence_shape
            || predecessors
                .iter()
                .any(|segment| segment.as_bytes() == &[0; 32])
            || !predecessors.windows(2).all(|pair| pair[0] < pair[1])
        {
            return Err(RoomScopedWriterShapeError::InvalidSegment);
        }
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct RoomScopedWriterActionKind(u16);

impl RoomScopedWriterActionKind {
    pub const OPENED: Self = Self(1);
    pub const ROLLED: Self = Self(2);
    pub const REPAIRED: Self = Self(3);

    #[must_use]
    pub const fn code(self) -> u16 {
        self.0
    }

    pub const fn from_code(code: u16) -> Result<Self, RoomScopedWriterShapeError> {
        match code {
            1 => Ok(Self::OPENED),
            2 => Ok(Self::ROLLED),
            3 => Ok(Self::REPAIRED),
            _ => Err(RoomScopedWriterShapeError::UnknownActionKind),
        }
    }
}

impl Serialize for RoomScopedWriterActionKind {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_u16(self.0)
    }
}

impl<'de> Deserialize<'de> for RoomScopedWriterActionKind {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        Self::from_code(u16::deserialize(deserializer)?).map_err(de::Error::custom)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoomScopedWriterOpenedAction {
    pub version: WireVersion,
    pub kind: RoomScopedWriterActionKind,
    pub next_segment: RoomScopedSegmentIdBody,
}

impl RoomScopedWriterOpenedAction {
    pub fn validate_shape(&self) -> Result<(), RoomScopedWriterShapeError> {
        self.next_segment.validate_shape()?;
        if self.version != WireVersion::new()
            || self.kind != RoomScopedWriterActionKind::OPENED
            || self.next_segment.segment_sequence != 1
            || !self.next_segment.predecessor_segment_ids.is_empty()
        {
            return Err(RoomScopedWriterShapeError::InvalidOpenedAction);
        }
        Ok(())
    }
}

pub fn derive_room_scoped_segment_id(
    body: &RoomScopedSegmentIdBody,
) -> Result<RoomSegmentId, CanonicalWireError> {
    Ok(RoomSegmentId::from_bytes(blake3::derive_key(
        IdentifierDomain::RoomScopedWriterSegment.as_str(),
        &encode_canonical_body(body)?,
    )))
}

/// Checks operation integrity and exact OPENED writer selectors only; it does
/// not authenticate a signature or admit the operation.
pub fn decode_room_scoped_writer_opened(
    operation: &SignedRoomScopedOperation,
) -> Result<RoomScopedWriterOpenedAction, RoomScopedWriterShapeError> {
    operation
        .validate_integrity()
        .map_err(|_| RoomScopedWriterShapeError::InvalidOperation)?;
    let operation_body = &operation.unsigned.id_body;
    if operation_body.operation_kind != RoomOperationKind::WRITER_LANE_CONTROL {
        return Err(RoomScopedWriterShapeError::WrongOperationKind);
    }
    let action: RoomScopedWriterOpenedAction =
        decode_canonical_body(operation_body.operation_body.as_slice())
            .map_err(|_| RoomScopedWriterShapeError::InvalidOpenedAction)?;
    let lane = &action.next_segment.writer_lane;
    if operation_body.scope != lane.scope
        || Some(operation_body.author_account_id) != lane.scope.subject_account_id
        || operation_body.author_device_id != lane.device_id
        || operation_body.author_device_generation != lane.device_generation
    {
        return Err(RoomScopedWriterShapeError::OperationContextMismatch);
    }
    Ok(action)
}

impl private::Sealed for RoomScopedSegmentIdBody {}
impl CanonicalBody for RoomScopedSegmentIdBody {
    const BODY_NAME: &'static str = "room-scoped-segment-id-body-v1";
    const MAX_BODY_BYTES: usize = ROOM_SCOPED_SEGMENT_ID_BODY_BYTES;

    fn validate_shape(&self) -> Result<(), CanonicalShapeError> {
        RoomScopedSegmentIdBody::validate_shape(self)
            .map_err(|_| CanonicalShapeError::new("room scoped segment id body is invalid"))
    }
}

impl private::Sealed for RoomScopedWriterOpenedAction {}
impl CanonicalBody for RoomScopedWriterOpenedAction {
    const BODY_NAME: &'static str = "room-scoped-writer-opened-action-v1";
    const MAX_BODY_BYTES: usize = ROOM_SCOPED_WRITER_OPENED_ACTION_BYTES;

    fn validate_shape(&self) -> Result<(), CanonicalShapeError> {
        RoomScopedWriterOpenedAction::validate_shape(self)
            .map_err(|_| CanonicalShapeError::new("room scoped writer opened action is invalid"))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum RoomScopedWriterShapeError {
    #[error("room scoped writer action kind is unknown")]
    UnknownActionKind,
    #[error("room scoped segment identity is invalid")]
    InvalidSegment,
    #[error("room scoped writer OPENED action is invalid")]
    InvalidOpenedAction,
    #[error("scoped room operation is invalid")]
    InvalidOperation,
    #[error("scoped room operation has the wrong broad kind")]
    WrongOperationKind,
    #[error("scoped room operation does not match the writer lane")]
    OperationContextMismatch,
}
