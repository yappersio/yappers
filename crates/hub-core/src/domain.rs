//! Versioned account-domain operation bodies carried by signed device operations.

use serde::{Deserialize, Serialize};

use crate::{
    bounded::{BoundedBytes, BoundedString, BoundedVec},
    codec::{CanonicalBody, CanonicalShapeError, decode_canonical_body, private},
    ids::{AccountId, DeliveryId, FriendRequestId, OperationId, PacketId, RoomId},
    limits::{
        ABOUT_STATUS_BYTES, ACCOUNT_OPERATION_BODY_BYTES, ACCOUNT_OPERATION_CAUSAL_REFS,
        DISPLAY_NAME_BYTES, PROFILE_SMALL_AVATAR_BYTES, ROOM_MEMBERSHIP_FRONTIER_TIPS,
        SIGNED_OP_DOMAIN_PAYLOAD_BYTES,
    },
    room_join::RoomMembershipWitness,
    wire::{AccountOperationKind, ActivityDirection, ContentType, PacketKind, WireVersion},
};

pub type OperationCausalParents = BoundedVec<OperationId, ACCOUNT_OPERATION_CAUSAL_REFS>;
pub type AccountOperationBody = BoundedBytes<ACCOUNT_OPERATION_BODY_BYTES>;
pub type ProfileDisplayName = BoundedString<DISPLAY_NAME_BYTES>;
pub type ProfileText = BoundedString<ABOUT_STATUS_BYTES>;
pub type ProfileSmallAvatar = BoundedBytes<PROFILE_SMALL_AVATAR_BYTES>;
pub type RoomMembershipPredecessors = BoundedVec<OperationId, ROOM_MEMBERSHIP_FRONTIER_TIPS>;

// Every relationship `peer_account` is checked against the owning account by
// the reducer, which has the required owner context. Wire decoding cannot make
// that comparison without inventing authority context.

/// Explicit tagged carrier encoded inside `SignedOp.id_body.payload`.
///
/// The owning operation id is unavailable while this body is decoded, so the
/// reducer additionally verifies that `causal_parents` excludes that id.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AccountOperationPayload {
    pub version: WireVersion,
    pub operation_kind: AccountOperationKind,
    pub causal_parents: OperationCausalParents,
    pub operation_body: AccountOperationBody,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProfileSet {
    pub version: WireVersion,
    pub revision: u64,
    pub profile_parents: OperationCausalParents,
    pub display_name: ProfileDisplayName,
    pub about: Option<ProfileText>,
    pub status: Option<ProfileText>,
    pub small_avatar: Option<ProfileSmallAvatar>,
}

/// The reducer verifies that `peer_account` differs from the owning account.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ContactRequested {
    pub version: WireVersion,
    pub request_id: FriendRequestId,
    pub peer_account: AccountId,
}

/// The reducer validates every referenced operation's owner, peer, request and kind.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ContactAccepted {
    pub version: WireVersion,
    pub request_id: FriendRequestId,
    pub peer_account: AccountId,
    pub requested_operation_id: OperationId,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AccountRequestIgnored {
    pub version: WireVersion,
    pub request_id: FriendRequestId,
    pub peer_account: AccountId,
    pub requested_operation_id: OperationId,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AccountContactBlocked {
    pub version: WireVersion,
    pub peer_account: AccountId,
    pub request_id: Option<FriendRequestId>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AccountContactUnblocked {
    pub version: WireVersion,
    pub peer_account: AccountId,
    pub blocked_operation_id: OperationId,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RequestWithdrawn {
    pub version: WireVersion,
    pub request_id: FriendRequestId,
    pub peer_account: AccountId,
    pub requested_operation_id: OperationId,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AccountRequestExpired {
    pub version: WireVersion,
    pub request_id: FriendRequestId,
    pub peer_account: AccountId,
    pub requested_operation_id: OperationId,
    pub ignored_operation_id: Option<OperationId>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ContactRemoved {
    pub version: WireVersion,
    pub request_id: FriendRequestId,
    pub peer_account: AccountId,
    pub accepted_operation_id: OperationId,
}

/// Shared packet summary only; retry and delivery state remain store-owned.
/// The reducer verifies that `peer_account` differs from the owning account.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PacketActivity {
    pub version: WireVersion,
    pub direction: ActivityDirection,
    pub peer_account: AccountId,
    pub delivery_id: DeliveryId,
    pub packet_id: PacketId,
    pub delivery_revision: u32,
    pub packet_kind: PacketKind,
    pub content_type: ContentType,
    pub byte_count: u64,
}

/// Cumulative lower bound for retained activity document coordinates.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ActivityRetentionCheckpoint {
    pub version: WireVersion,
    pub minimum_partition: u32,
    pub minimum_generation: u32,
}

/// Personal-account navigation metadata. Room-core remains membership authority.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoomMembershipJoined {
    pub version: WireVersion,
    pub room_id: RoomId,
    pub membership_witness: RoomMembershipWitness,
    pub provider_account_id: AccountId,
}

/// Creator-account navigation metadata. The reducer validates the referenced
/// source operation as the accepted trusted `ROOM_GENESIS` for this room.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoomMembershipCreated {
    pub version: WireVersion,
    pub room_id: RoomId,
    pub creator_genesis_operation_id: OperationId,
}

/// A causally replacing joined-membership discovery tip.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoomMembershipReplaced {
    pub version: WireVersion,
    pub room_id: RoomId,
    pub membership_epoch: u32,
    pub predecessor_membership_operation_ids: RoomMembershipPredecessors,
    pub membership_witness: RoomMembershipWitness,
    pub provider_account_id: AccountId,
}

pub(crate) fn activity_retention_coordinates_are_valid(
    minimum_partition: u32,
    minimum_generation: u32,
) -> bool {
    let year = minimum_partition / 100;
    let month = minimum_partition % 100;
    (2000..=9999).contains(&year) && (1..=12).contains(&month) && minimum_generation != 0
}

impl AccountOperationPayload {
    fn validate_selected_body(&self) -> Result<(), CanonicalShapeError> {
        let bytes = self.operation_body.as_slice();
        let valid = if self.operation_kind == AccountOperationKind::PROFILE_SET {
            decode_canonical_body::<ProfileSet>(bytes).map(|_| ())
        } else if self.operation_kind == AccountOperationKind::CONTACT_REQUESTED {
            decode_canonical_body::<ContactRequested>(bytes).map(|_| ())
        } else if self.operation_kind == AccountOperationKind::CONTACT_ACCEPTED {
            decode_canonical_body::<ContactAccepted>(bytes).map(|_| ())
        } else if self.operation_kind == AccountOperationKind::REQUEST_IGNORED {
            decode_canonical_body::<AccountRequestIgnored>(bytes).map(|_| ())
        } else if self.operation_kind == AccountOperationKind::CONTACT_BLOCKED {
            decode_canonical_body::<AccountContactBlocked>(bytes).map(|_| ())
        } else if self.operation_kind == AccountOperationKind::CONTACT_UNBLOCKED {
            decode_canonical_body::<AccountContactUnblocked>(bytes).map(|_| ())
        } else if self.operation_kind == AccountOperationKind::REQUEST_WITHDRAWN {
            decode_canonical_body::<RequestWithdrawn>(bytes).map(|_| ())
        } else if self.operation_kind == AccountOperationKind::REQUEST_EXPIRED {
            decode_canonical_body::<AccountRequestExpired>(bytes).map(|_| ())
        } else if self.operation_kind == AccountOperationKind::CONTACT_REMOVED {
            decode_canonical_body::<ContactRemoved>(bytes).map(|_| ())
        } else if self.operation_kind == AccountOperationKind::ACTIVITY_PACKET {
            decode_canonical_body::<PacketActivity>(bytes).map(|_| ())
        } else if self.operation_kind == AccountOperationKind::ACTIVITY_RETENTION_CHECKPOINT {
            decode_canonical_body::<ActivityRetentionCheckpoint>(bytes).map(|_| ())
        } else if self.operation_kind == AccountOperationKind::ROOM_MEMBERSHIP_JOINED {
            decode_canonical_body::<RoomMembershipJoined>(bytes).map(|_| ())
        } else if self.operation_kind == AccountOperationKind::ROOM_MEMBERSHIP_CREATED {
            decode_canonical_body::<RoomMembershipCreated>(bytes).map(|_| ())
        } else if self.operation_kind == AccountOperationKind::ROOM_MEMBERSHIP_REPLACED {
            decode_canonical_body::<RoomMembershipReplaced>(bytes).map(|_| ())
        } else {
            return Err(CanonicalShapeError::new("unknown account operation kind"));
        };
        valid.map_err(|_| CanonicalShapeError::new("operation body does not match its kind"))
    }
}

fn strictly_sorted<T: Ord>(values: &[T]) -> bool {
    values.windows(2).all(|pair| pair[0] < pair[1])
}

impl private::Sealed for AccountOperationPayload {}
impl CanonicalBody for AccountOperationPayload {
    const BODY_NAME: &'static str = "account-operation-payload-v1";
    const MAX_BODY_BYTES: usize = SIGNED_OP_DOMAIN_PAYLOAD_BYTES;

    fn validate_shape(&self) -> Result<(), CanonicalShapeError> {
        if !strictly_sorted(self.causal_parents.as_slice()) {
            return Err(CanonicalShapeError::new(
                "causal parents must be strictly sorted and unique",
            ));
        }
        self.validate_selected_body()
    }
}

impl private::Sealed for ProfileSet {}
impl CanonicalBody for ProfileSet {
    const BODY_NAME: &'static str = "profile-set-v1";
    const MAX_BODY_BYTES: usize = ACCOUNT_OPERATION_BODY_BYTES;

    fn validate_shape(&self) -> Result<(), CanonicalShapeError> {
        if self.revision == 0 {
            return Err(CanonicalShapeError::new("profile revision must be nonzero"));
        }
        if !strictly_sorted(self.profile_parents.as_slice()) {
            return Err(CanonicalShapeError::new(
                "profile parents must be strictly sorted and unique",
            ));
        }
        Ok(())
    }
}

macro_rules! canonical_domain_body {
    ($($type:ty => $name:literal),+ $(,)?) => {
        $(
            impl private::Sealed for $type {}
            impl CanonicalBody for $type {
                const BODY_NAME: &'static str = $name;
                const MAX_BODY_BYTES: usize = ACCOUNT_OPERATION_BODY_BYTES;
            }
        )+
    };
}

canonical_domain_body!(
    ContactRequested => "contact-requested-v1",
    ContactAccepted => "contact-accepted-v1",
    AccountRequestIgnored => "request-ignored-v1",
    AccountContactBlocked => "contact-blocked-v1",
    AccountContactUnblocked => "contact-unblocked-v1",
    RequestWithdrawn => "request-withdrawn-v1",
    AccountRequestExpired => "request-expired-v1",
    ContactRemoved => "contact-removed-v1",
);

impl private::Sealed for RoomMembershipJoined {}
impl CanonicalBody for RoomMembershipJoined {
    const BODY_NAME: &'static str = "room-membership-joined-v1";
    const MAX_BODY_BYTES: usize = ACCOUNT_OPERATION_BODY_BYTES;

    fn validate_shape(&self) -> Result<(), CanonicalShapeError> {
        if self.room_id.as_bytes() == &[0; 32] || self.provider_account_id.as_bytes() == &[0; 32] {
            return Err(CanonicalShapeError::new(
                "room membership selectors must be nonzero",
            ));
        }
        self.membership_witness
            .validate_shape()
            .map_err(|_| CanonicalShapeError::new("invalid room membership witness"))?;
        Ok(())
    }
}

impl private::Sealed for RoomMembershipCreated {}
impl CanonicalBody for RoomMembershipCreated {
    const BODY_NAME: &'static str = "room-membership-created-v1";
    const MAX_BODY_BYTES: usize = ACCOUNT_OPERATION_BODY_BYTES;

    fn validate_shape(&self) -> Result<(), CanonicalShapeError> {
        if self.room_id.as_bytes() == &[0; 32]
            || self.creator_genesis_operation_id.as_bytes() == &[0; 32]
        {
            return Err(CanonicalShapeError::new(
                "created room membership selectors must be nonzero",
            ));
        }
        Ok(())
    }
}

impl private::Sealed for RoomMembershipReplaced {}
impl CanonicalBody for RoomMembershipReplaced {
    const BODY_NAME: &'static str = "room-membership-replaced-v1";
    const MAX_BODY_BYTES: usize = ACCOUNT_OPERATION_BODY_BYTES;

    fn validate_shape(&self) -> Result<(), CanonicalShapeError> {
        if self.room_id.as_bytes() == &[0; 32] || self.provider_account_id.as_bytes() == &[0; 32] {
            return Err(CanonicalShapeError::new(
                "replaced room membership selectors must be nonzero",
            ));
        }
        self.membership_witness
            .validate_shape()
            .map_err(|_| CanonicalShapeError::new("invalid room membership witness"))?;
        if self.membership_epoch < 2 {
            return Err(CanonicalShapeError::new(
                "replacement membership epoch must be at least two",
            ));
        }
        let predecessors = self.predecessor_membership_operation_ids.as_slice();
        if predecessors.is_empty() || !strictly_sorted(predecessors) {
            return Err(CanonicalShapeError::new(
                "replacement predecessors must be nonempty, strictly sorted, and unique",
            ));
        }
        Ok(())
    }
}

impl private::Sealed for PacketActivity {}
impl CanonicalBody for PacketActivity {
    const BODY_NAME: &'static str = "packet-activity-v1";
    const MAX_BODY_BYTES: usize = ACCOUNT_OPERATION_BODY_BYTES;

    fn validate_shape(&self) -> Result<(), CanonicalShapeError> {
        if self.byte_count == 0 {
            return Err(CanonicalShapeError::new(
                "packet activity byte count must be nonzero",
            ));
        }
        Ok(())
    }
}

impl private::Sealed for ActivityRetentionCheckpoint {}
impl CanonicalBody for ActivityRetentionCheckpoint {
    const BODY_NAME: &'static str = "activity-retention-checkpoint-v1";
    const MAX_BODY_BYTES: usize = ACCOUNT_OPERATION_BODY_BYTES;

    fn validate_shape(&self) -> Result<(), CanonicalShapeError> {
        if !activity_retention_coordinates_are_valid(
            self.minimum_partition,
            self.minimum_generation,
        ) {
            return Err(CanonicalShapeError::new(
                "activity retention floor must use a valid YYYYMM from 2000 through 9999 and a nonzero generation",
            ));
        }
        Ok(())
    }
}
