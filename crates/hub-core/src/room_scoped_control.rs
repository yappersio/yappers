//! Selected access/denial/unban/cutoff payloads carried by scoped signed operations.
//! These checks bind canonical shape and partition, not effective authority.

use serde::{Deserialize, Deserializer, Serialize, Serializer, de};

use crate::{
    bounded::{BoundedBytes, BoundedVec},
    codec::{
        CanonicalBody, CanonicalShapeError, CanonicalWireError, decode_canonical_body,
        encode_canonical_body, private,
    },
    ids::{AccountId, RoomOperationId},
    limits::{ROOM_LANE_MAP_HEADS, ROOM_SCOPED_CONTROL_BODY_BYTES, ROOM_SCOPED_OBSERVED_BANS},
    room_operation::RoomOperationKind,
    room_permissions::RoomHistoryEntitlement,
    room_scope::RoomScopeKind,
    room_scoped_operation::SignedRoomScopedOperation,
    wire::{SparseMerkleRoot, WireVersion},
};

macro_rules! closed_kind {
    ($name:ident, $($variant:ident = $code:literal),+ $(,)?) => {
        #[derive(Clone, Copy, Debug, PartialEq, Eq)]
        pub struct $name(u16);
        impl $name {
            $(pub const $variant: Self = Self($code);)+
            pub const fn code(self) -> u16 { self.0 }
            pub const fn from_code(code: u16) -> Result<Self, RoomScopedControlShapeError> {
                match code { $($code => Ok(Self::$variant),)+ _ => Err(RoomScopedControlShapeError::UnknownKind) }
            }
        }
        impl Serialize for $name {
            fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> { serializer.serialize_u16(self.0) }
        }
        impl<'de> Deserialize<'de> for $name {
            fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
                Self::from_code(u16::deserialize(deserializer)?).map_err(de::Error::custom)
            }
        }
    };
}

closed_kind!(
    RoomScopedControlKind,
    DENIAL = 1,
    OBSERVED_UNBAN = 2,
    PUBLIC_DENIAL_CUTOFF = 3,
    CHANNEL_ACCESS_GRANTED = 4
);
closed_kind!(RoomScopedDenialKind, GRANT_REVOKED = 1, ACCOUNT_BANNED = 2);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoomScopedCutoffCommitment {
    pub lane_count: u32,
    pub lane_map_root: SparseMerkleRoot,
    /// Complete paged historical-head and predecessor proof; not the enclosing
    /// operation ID, which would introduce a hash cycle.
    pub witness_manifest: [u8; 32],
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoomScopedDenialAction {
    pub version: WireVersion,
    pub kind: RoomScopedDenialKind,
    pub subject_account_id: AccountId,
    pub grant_operation_id: Option<RoomOperationId>,
    pub cutoff: RoomScopedCutoffCommitment,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoomObservedUnbanAction {
    pub version: WireVersion,
    pub subject_account_id: AccountId,
    pub observed_ban_ids: BoundedVec<RoomOperationId, ROOM_SCOPED_OBSERVED_BANS>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoomPublicDenialCutoffAction {
    pub version: WireVersion,
    pub public_denial_id: RoomOperationId,
    pub subject_account_id: AccountId,
    pub cutoff: RoomScopedCutoffCommitment,
}

/// Immutable access/history incarnation, conditional on full authority replay.
/// This payload does not assign role permissions or exempt its subject from bans.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoomChannelAccessGrantedAction {
    pub version: WireVersion,
    pub subject_account_id: AccountId,
    /// Exact public membership incarnation for this subject in this Space.
    pub subject_membership_operation_id: RoomOperationId,
    pub history: RoomHistoryEntitlement,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoomScopedControlAction {
    pub version: WireVersion,
    pub kind: RoomScopedControlKind,
    pub body: BoundedBytes<ROOM_SCOPED_CONTROL_BODY_BYTES>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DecodedRoomScopedControlAction {
    Denial(RoomScopedDenialAction),
    ObservedUnban(RoomObservedUnbanAction),
    PublicDenialCutoff(RoomPublicDenialCutoffAction),
    ChannelAccessGranted(RoomChannelAccessGrantedAction),
}

impl RoomChannelAccessGrantedAction {
    pub fn validate_shape(&self) -> Result<(), RoomScopedControlShapeError> {
        if self.subject_account_id.as_bytes() == &[0; 32]
            || self.subject_membership_operation_id.as_bytes() == &[0; 32]
        {
            return Err(RoomScopedControlShapeError::ZeroIdentifier);
        }
        Ok(())
    }
}

impl RoomScopedCutoffCommitment {
    pub fn validate_shape(&self) -> Result<(), RoomScopedControlShapeError> {
        if self.lane_count as usize > ROOM_LANE_MAP_HEADS
            || self.witness_manifest == [0; 32]
            || (self.lane_count == 0) != (self.lane_map_root.as_bytes() == &[0; 32])
        {
            return Err(RoomScopedControlShapeError::InvalidCutoff);
        }
        Ok(())
    }
}

impl RoomScopedDenialAction {
    pub fn validate_shape(&self) -> Result<(), RoomScopedControlShapeError> {
        if self.subject_account_id.as_bytes() == &[0; 32] {
            return Err(RoomScopedControlShapeError::ZeroIdentifier);
        }
        match (self.kind, self.grant_operation_id) {
            (RoomScopedDenialKind::GRANT_REVOKED, Some(id)) if id.as_bytes() != &[0; 32] => {}
            (RoomScopedDenialKind::ACCOUNT_BANNED, None) => {}
            _ => return Err(RoomScopedControlShapeError::InvalidGrant),
        }
        self.cutoff.validate_shape()
    }
}

impl RoomObservedUnbanAction {
    pub fn validate_shape(&self) -> Result<(), RoomScopedControlShapeError> {
        if self.subject_account_id.as_bytes() == &[0; 32] {
            return Err(RoomScopedControlShapeError::ZeroIdentifier);
        }
        if self.observed_ban_ids.is_empty()
            || self
                .observed_ban_ids
                .as_slice()
                .iter()
                .any(|id| id.as_bytes() == &[0; 32])
            || self
                .observed_ban_ids
                .as_slice()
                .windows(2)
                .any(|pair| pair[0] >= pair[1])
        {
            return Err(RoomScopedControlShapeError::InvalidObservedBans);
        }
        Ok(())
    }
}

impl RoomPublicDenialCutoffAction {
    pub fn validate_shape(&self) -> Result<(), RoomScopedControlShapeError> {
        if self.public_denial_id.as_bytes() == &[0; 32]
            || self.subject_account_id.as_bytes() == &[0; 32]
        {
            return Err(RoomScopedControlShapeError::ZeroIdentifier);
        }
        self.cutoff.validate_shape()
    }
}

impl RoomScopedControlAction {
    pub fn channel_access_granted(
        body: &RoomChannelAccessGrantedAction,
    ) -> Result<Self, CanonicalWireError> {
        Self::encode(RoomScopedControlKind::CHANNEL_ACCESS_GRANTED, body)
    }
    pub fn denial(body: &RoomScopedDenialAction) -> Result<Self, CanonicalWireError> {
        Self::encode(RoomScopedControlKind::DENIAL, body)
    }
    pub fn observed_unban(body: &RoomObservedUnbanAction) -> Result<Self, CanonicalWireError> {
        Self::encode(RoomScopedControlKind::OBSERVED_UNBAN, body)
    }
    pub fn public_denial_cutoff(
        body: &RoomPublicDenialCutoffAction,
    ) -> Result<Self, CanonicalWireError> {
        Self::encode(RoomScopedControlKind::PUBLIC_DENIAL_CUTOFF, body)
    }

    fn encode<T: CanonicalBody>(
        kind: RoomScopedControlKind,
        body: &T,
    ) -> Result<Self, CanonicalWireError> {
        let bytes = encode_canonical_body(body)?;
        let len = bytes.len();
        Ok(Self {
            version: WireVersion::new(),
            kind,
            body: BoundedBytes::new(bytes).map_err(|_| CanonicalWireError::BodyTooLarge {
                body_name: "room-scoped-control-body-v1",
                actual: len,
                max: ROOM_SCOPED_CONTROL_BODY_BYTES,
            })?,
        })
    }

    pub fn decode(&self) -> Result<DecodedRoomScopedControlAction, CanonicalWireError> {
        match self.kind {
            RoomScopedControlKind::DENIAL => decode_canonical_body(self.body.as_slice())
                .map(DecodedRoomScopedControlAction::Denial),
            RoomScopedControlKind::OBSERVED_UNBAN => decode_canonical_body(self.body.as_slice())
                .map(DecodedRoomScopedControlAction::ObservedUnban),
            RoomScopedControlKind::PUBLIC_DENIAL_CUTOFF => {
                decode_canonical_body(self.body.as_slice())
                    .map(DecodedRoomScopedControlAction::PublicDenialCutoff)
            }
            RoomScopedControlKind::CHANNEL_ACCESS_GRANTED => {
                decode_canonical_body(self.body.as_slice())
                    .map(DecodedRoomScopedControlAction::ChannelAccessGranted)
            }
            _ => unreachable!("closed control kind"),
        }
    }
}

/// Does not verify the device signature, issuer permission, referenced grant,
/// observed-ban causality, witness completeness, current effective denial,
/// subject membership, permission-source dependencies, or history eligibility.
pub fn decode_room_scoped_control_action(
    operation: &SignedRoomScopedOperation,
) -> Result<DecodedRoomScopedControlAction, RoomScopedControlDecodeError> {
    operation
        .validate_integrity()
        .map_err(|_| RoomScopedControlDecodeError::InvalidEnvelope)?;
    let operation = &operation.unsigned.id_body;
    if operation.operation_kind != RoomOperationKind::GOVERNANCE {
        return Err(RoomScopedControlDecodeError::InvalidEnvelope);
    }
    let wrapper =
        decode_canonical_body::<RoomScopedControlAction>(operation.operation_body.as_slice())?;
    let decoded = wrapper.decode()?;
    let public = operation.scope.kind == RoomScopeKind::SPACE_GOVERNANCE;
    let channel = operation.scope.kind == RoomScopeKind::CHANNEL_AUTHORITY
        && operation.authority.channel_proof.is_some();
    let allowed = match &decoded {
        DecodedRoomScopedControlAction::Denial(body) => {
            public || (channel && body.kind == RoomScopedDenialKind::GRANT_REVOKED)
        }
        DecodedRoomScopedControlAction::ObservedUnban(_) => public,
        DecodedRoomScopedControlAction::PublicDenialCutoff(_) => channel,
        DecodedRoomScopedControlAction::ChannelAccessGranted(_) => channel,
    };
    if !allowed {
        return Err(RoomScopedControlDecodeError::WrongScope);
    }
    Ok(decoded)
}

macro_rules! canonical {
    ($body:ty, $name:literal) => {
        impl private::Sealed for $body {}
        impl CanonicalBody for $body {
            const BODY_NAME: &'static str = $name;
            const MAX_BODY_BYTES: usize = ROOM_SCOPED_CONTROL_BODY_BYTES;
            fn validate_shape(&self) -> Result<(), CanonicalShapeError> {
                <$body>::validate_shape(self)
                    .map_err(|_| CanonicalShapeError::new("invalid scoped control body"))
            }
        }
    };
}
canonical!(RoomScopedDenialAction, "room-scoped-denial-action-v1");
canonical!(RoomObservedUnbanAction, "room-observed-unban-action-v1");
impl private::Sealed for RoomChannelAccessGrantedAction {}
impl CanonicalBody for RoomChannelAccessGrantedAction {
    const BODY_NAME: &'static str = "room-channel-access-granted-action-v1";
    const MAX_BODY_BYTES: usize = 66; // V1 and both closed history tags encode in one byte.
    fn validate_shape(&self) -> Result<(), CanonicalShapeError> {
        self.validate_shape()
            .map_err(|_| CanonicalShapeError::new("invalid channel access grant"))
    }
}
canonical!(
    RoomPublicDenialCutoffAction,
    "room-public-denial-cutoff-action-v1"
);
impl private::Sealed for RoomScopedControlAction {}
impl CanonicalBody for RoomScopedControlAction {
    const BODY_NAME: &'static str = "room-scoped-control-action-v1";
    const MAX_BODY_BYTES: usize = ROOM_SCOPED_CONTROL_BODY_BYTES + 8;
    fn validate_shape(&self) -> Result<(), CanonicalShapeError> {
        self.decode()
            .map(|_| ())
            .map_err(|_| CanonicalShapeError::new("invalid scoped control wrapper"))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum RoomScopedControlShapeError {
    #[error("unknown scoped control kind")]
    UnknownKind,
    #[error("zero scoped control identifier")]
    ZeroIdentifier,
    #[error("denial grant does not match its kind")]
    InvalidGrant,
    #[error("invalid cutoff count/root/manifest")]
    InvalidCutoff,
    #[error("observed bans must be nonempty, sorted, unique and nonzero")]
    InvalidObservedBans,
}

#[derive(Debug, thiserror::Error)]
pub enum RoomScopedControlDecodeError {
    #[error("invalid scoped governance envelope")]
    InvalidEnvelope,
    #[error("scoped control action cannot appear in this partition")]
    WrongScope,
    #[error(transparent)]
    Canonical(#[from] CanonicalWireError),
}
