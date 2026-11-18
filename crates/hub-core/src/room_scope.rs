//! Public-MVP partition identities from ADR 0055.
//!
//! Shape validation and an identifier do not grant access or prove a frontier.
//! Production cutover requires scoped authority and complete proof validation.

use crate::codec::canonical_body;
use crate::wire::open_u16_registry;
use serde::{Deserialize, Serialize};

use crate::{
    codec::{CanonicalShapeError, CanonicalWireError, encode_canonical_body},
    domains::IdentifierDomain,
    ids::{
        AccountId, DeviceId, RoomChannelId, RoomId, RoomOperationId, RoomScopeGenerationId,
        RoomScopeId, RoomScopedWriterLaneId,
    },
    limits::{
        ROOM_SCOPE_BODY_BYTES, ROOM_SCOPE_GENERATION_BODY_BYTES, ROOM_SCOPED_WRITER_LANE_BODY_BYTES,
    },
    wire::WireVersion,
};

open_u16_registry!(
    /// The kinds of partition a room's operations live in. Open (P-FORWARD-COMPAT D3): a scope
    /// naming a kind this build does not know is unknown, never malformed, and grants nothing.
    RoomScopeKind {
        SPACE_GOVERNANCE = 1,
        CHANNEL_AUTHORITY = 2,
        ADMIN_CONTROL = 3,
        ACCOUNT_CATALOG = 4,
        WRITER_LANE = 5,
    }
);

/// Account means catalog recipient for ACCOUNT_CATALOG, writer for WRITER_LANE.
/// A writer scope binds its writer's membership incarnation, the operation that
/// founded it (ADR 0055 owner decision 31).
/// Public governance and admin control never encode channel or account selectors.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoomScopeIdBody {
    pub version: WireVersion,
    pub kind: RoomScopeKind,
    pub room_id: RoomId,
    pub channel_id: Option<RoomChannelId>,
    pub subject_account_id: Option<AccountId>,
    pub authority_grant_id: Option<RoomOperationId>,
}

impl RoomScopeIdBody {
    /// What every scope must satisfy whatever its kind: nonzero room and selector ids. A kind
    /// this build does not know is accepted here so a session hello can carry it and this build
    /// simply does not open that scope.
    pub fn validate_structural_shape(&self) -> Result<(), RoomScopeShapeError> {
        if self.room_id.as_bytes() == &[0; 32]
            || self.channel_id.is_some_and(|id| id.as_bytes() == &[0; 32])
            || self
                .subject_account_id
                .is_some_and(|id| id.as_bytes() == &[0; 32])
            || self
                .authority_grant_id
                .is_some_and(|id| id.as_bytes() == &[0; 32])
        {
            return Err(RoomScopeShapeError::ZeroIdentifier);
        }
        Ok(())
    }

    /// A canonical scope: a kind this build knows, its nonzero ids and the selectors that kind
    /// requires. A session hello uses [`Self::validate_session_shape`] instead, because an
    /// unknown kind must not close the whole session.
    pub fn validate_shape(&self) -> Result<(), RoomScopeShapeError> {
        if !self.kind.is_known() {
            return Err(RoomScopeShapeError::UnknownKind(self.kind.code()));
        }
        self.validate_structural_shape()?;
        let selectors = (
            self.channel_id.is_some(),
            self.subject_account_id.is_some(),
            self.authority_grant_id.is_some(),
        );
        let valid = match self.kind {
            RoomScopeKind::SPACE_GOVERNANCE | RoomScopeKind::ADMIN_CONTROL => {
                selectors == (false, false, false)
            }
            RoomScopeKind::CHANNEL_AUTHORITY => selectors == (true, false, false),
            RoomScopeKind::ACCOUNT_CATALOG => selectors == (false, true, false),
            RoomScopeKind::WRITER_LANE => selectors == (true, true, true),
            _ => false,
        };
        if !valid {
            return Err(RoomScopeShapeError::InvalidSelectors);
        }
        Ok(())
    }

    /// The shape a session hello requires of a requested scope: a known kind keeps its exact
    /// selector rules, an unknown kind only its structural ids, so this build opens the scopes it
    /// knows and leaves the rest to a newer build.
    pub fn validate_session_shape(&self) -> Result<(), RoomScopeShapeError> {
        if self.kind.is_known() {
            self.validate_shape()
        } else {
            self.validate_structural_shape()
        }
    }
}

/// The frontier commitment must be recomputed from complete canonical proof by
/// admission. This body neither proves completeness nor authorizes a checkpoint.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoomScopeGenerationIdBody {
    pub version: WireVersion,
    pub scope_id: RoomScopeId,
    pub frontier_commitment: [u8; 32],
}

impl RoomScopeGenerationIdBody {
    pub fn validate_shape(&self) -> Result<(), RoomScopeShapeError> {
        if self.scope_id.as_bytes() == &[0; 32] || self.frontier_commitment == [0; 32] {
            return Err(RoomScopeShapeError::ZeroIdentifier);
        }
        Ok(())
    }
}

/// Device branches remain distinct within an account-owned writer scope.
/// Manifest refresh is proof context, not a new lane identity; device generation
/// and the membership incarnation are identity inputs.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoomScopedWriterLaneIdBody {
    pub version: WireVersion,
    pub scope: RoomScopeIdBody,
    pub device_id: DeviceId,
    pub device_generation: u32,
}

impl RoomScopedWriterLaneIdBody {
    pub fn validate_shape(&self) -> Result<(), RoomScopeShapeError> {
        self.scope.validate_shape()?;
        if self.scope.kind != RoomScopeKind::WRITER_LANE {
            return Err(RoomScopeShapeError::InvalidSelectors);
        }
        if self.device_id.as_bytes() == &[0; 32] || self.device_generation == 0 {
            return Err(RoomScopeShapeError::ZeroIdentifier);
        }
        Ok(())
    }
}

/// A scope body's canonical shape error: unknown for a kind this build does not know, else
/// `reason`.
fn scope_shape_error(error: RoomScopeShapeError, reason: &'static str) -> CanonicalShapeError {
    match error {
        RoomScopeShapeError::UnknownKind(code) => CanonicalShapeError::unknown(code),
        _ => CanonicalShapeError::new(reason),
    }
}

canonical_body!(
    RoomScopeIdBody,
    "room-scope-id-body-v1",
    ROOM_SCOPE_BODY_BYTES,
    RoomScopeIdBody::validate_shape
        => |error| scope_shape_error(error, "invalid room-scope-id-body-v1")
);
canonical_body!(
    RoomScopeGenerationIdBody,
    "room-scope-generation-id-body-v1",
    ROOM_SCOPE_GENERATION_BODY_BYTES,
    RoomScopeGenerationIdBody::validate_shape
);
canonical_body!(
    RoomScopedWriterLaneIdBody,
    "room-scoped-writer-lane-id-body-v1",
    ROOM_SCOPED_WRITER_LANE_BODY_BYTES,
    RoomScopedWriterLaneIdBody::validate_shape
        => |error| scope_shape_error(error, "invalid room-scoped-writer-lane-id-body-v1")
);

pub fn derive_room_scope_id(body: &RoomScopeIdBody) -> Result<RoomScopeId, CanonicalWireError> {
    Ok(RoomScopeId::from_bytes(blake3::derive_key(
        IdentifierDomain::RoomAuthorityScope.as_str(),
        &encode_canonical_body(body)?,
    )))
}

pub fn derive_room_scope_generation_id(
    body: &RoomScopeGenerationIdBody,
) -> Result<RoomScopeGenerationId, CanonicalWireError> {
    Ok(RoomScopeGenerationId::from_bytes(blake3::derive_key(
        IdentifierDomain::RoomScopeGeneration.as_str(),
        &encode_canonical_body(body)?,
    )))
}

pub fn derive_room_scoped_writer_lane_id(
    body: &RoomScopedWriterLaneIdBody,
) -> Result<RoomScopedWriterLaneId, CanonicalWireError> {
    Ok(RoomScopedWriterLaneId::from_bytes(blake3::derive_key(
        IdentifierDomain::RoomScopedWriterLane.as_str(),
        &encode_canonical_body(body)?,
    )))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum RoomScopeShapeError {
    #[error("room scope kind {0} is unknown to this build")]
    UnknownKind(u16),
    #[error("room scope identifier or device generation is zero")]
    ZeroIdentifier,
    #[error("room scope selectors do not match the scope kind")]
    InvalidSelectors,
}
