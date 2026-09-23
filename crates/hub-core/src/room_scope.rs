//! Public-MVP partition identities from ADR 0055.
//!
//! Shape validation and an identifier do not grant access or prove a frontier.
//! Production cutover requires scoped authority and complete proof validation.

use serde::{Deserialize, Deserializer, Serialize, Serializer, de};

use crate::{
    codec::{
        CanonicalBody, CanonicalShapeError, CanonicalWireError, encode_canonical_body, private,
    },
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

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct RoomScopeKind(u16);

impl RoomScopeKind {
    pub const SPACE_GOVERNANCE: Self = Self(1);
    pub const CHANNEL_AUTHORITY: Self = Self(2);
    pub const ADMIN_CONTROL: Self = Self(3);
    pub const ACCOUNT_CATALOG: Self = Self(4);
    pub const WRITER_LANE: Self = Self(5);

    #[must_use]
    pub const fn code(self) -> u16 {
        self.0
    }

    pub const fn from_code(code: u16) -> Result<Self, RoomScopeShapeError> {
        match code {
            1..=5 => Ok(Self(code)),
            _ => Err(RoomScopeShapeError::UnknownKind),
        }
    }
}

impl Serialize for RoomScopeKind {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_u16(self.0)
    }
}

impl<'de> Deserialize<'de> for RoomScopeKind {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        Self::from_code(u16::deserialize(deserializer)?).map_err(de::Error::custom)
    }
}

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
    pub fn validate_shape(&self) -> Result<(), RoomScopeShapeError> {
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

macro_rules! scope_body {
    ($body:ty, $name:literal, $limit:ident) => {
        impl private::Sealed for $body {}
        impl CanonicalBody for $body {
            const BODY_NAME: &'static str = $name;
            const MAX_BODY_BYTES: usize = $limit;
            fn validate_shape(&self) -> Result<(), CanonicalShapeError> {
                <$body>::validate_shape(self)
                    .map_err(|_| CanonicalShapeError::new("room scope body is invalid"))
            }
        }
    };
}

scope_body!(
    RoomScopeIdBody,
    "room-scope-id-body-v1",
    ROOM_SCOPE_BODY_BYTES
);
scope_body!(
    RoomScopeGenerationIdBody,
    "room-scope-generation-id-body-v1",
    ROOM_SCOPE_GENERATION_BODY_BYTES
);
scope_body!(
    RoomScopedWriterLaneIdBody,
    "room-scoped-writer-lane-id-body-v1",
    ROOM_SCOPED_WRITER_LANE_BODY_BYTES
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
    #[error("room scope kind is unknown")]
    UnknownKind,
    #[error("room scope identifier or device generation is zero")]
    ZeroIdentifier,
    #[error("room scope selectors do not match the scope kind")]
    InvalidSelectors,
}
