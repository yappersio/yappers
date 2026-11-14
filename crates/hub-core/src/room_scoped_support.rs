//! Immutable support operation records. Neither a record nor its scope
//! establishes authority.

use crate::codec::canonical_body;
use serde::{Deserialize, Serialize};

use crate::{
    codec::CanonicalWireError, ids::RoomOperationId, room_scope::RoomScopeIdBody, wire::WireVersion,
};

pub const ROOM_SCOPED_SUPPORT_OPERATION_BYTES: usize = 166;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoomScopedSupportOperation {
    pub version: WireVersion,
    pub scope: RoomScopeIdBody,
    pub operation_id: RoomOperationId,
}
impl RoomScopedSupportOperation {
    pub fn validate_shape(&self) -> Result<(), RoomScopedSupportError> {
        self.scope
            .validate_shape()
            .map_err(|_| RoomScopedSupportError::InvalidRecord)?;
        if self.operation_id.as_bytes() == &[0; 32] {
            return Err(RoomScopedSupportError::InvalidRecord);
        }
        Ok(())
    }
}

canonical_body!(
    RoomScopedSupportOperation,
    "room-scoped-support-operation-v1",
    ROOM_SCOPED_SUPPORT_OPERATION_BYTES,
    RoomScopedSupportOperation::validate_shape
);

#[derive(Debug, thiserror::Error)]
pub enum RoomScopedSupportError {
    #[error("invalid support record")]
    InvalidRecord,
    #[error(transparent)]
    Canonical(#[from] CanonicalWireError),
}
