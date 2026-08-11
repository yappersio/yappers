//! Canonical deterministic account-view checkpoint bodies.

use std::{cmp::Ordering, collections::BTreeSet};

use serde::{Deserialize, Serialize};

use crate::{
    bounded::{BoundedBytes, BoundedString, BoundedVec},
    codec::{
        CanonicalBody, CanonicalShapeError, CanonicalWireError, encode_canonical_body, private,
    },
    domain::{PacketActivity, activity_retention_coordinates_are_valid},
    domains::IdentifierDomain,
    ids::{
        AccountId, AccountViewId, DeviceId, FriendRequestId, GovernanceOpId, ManifestId,
        OperationId, RelationshipEventId, RoomId,
    },
    limits::{
        ABOUT_STATUS_BYTES, ACCOUNT_VIEW_SNAPSHOT_BYTES, ACTIVITY_VIEWS, CONTACT_VIEW_BYTES,
        CONTACT_VIEWS, DISPLAY_NAME_BYTES, GOVERNANCE_HEADS_PARENTS, PROFILE_SMALL_AVATAR_BYTES,
        RELATIONSHIP_EVENT_PROVENANCE_BYTES, RELATIONSHIP_FREEZE_OPENINGS,
        ROOM_MEMBERSHIP_ACCOUNT_TIPS, ROOM_MEMBERSHIP_CANONICAL_TIP_BYTES,
        ROOM_MEMBERSHIP_FRONTIER_TIPS, ROOM_MEMBERSHIP_VIEWS, TRUSTED_RELATIONSHIP_LANE_HEAD_BYTES,
        TRUSTED_SOURCE_HEADS,
    },
    manifest::DeviceManifest,
    room_join::RoomMembershipWitness,
    wire::{ContactState, ReducedContactState, WireVersion},
};

pub type TrustedSourceHeads = BoundedVec<TrustedSourceHead, TRUSTED_SOURCE_HEADS>;
pub type ReducedContactViews = BoundedVec<ReducedContactView, CONTACT_VIEWS>;
pub type ActivityViews = BoundedVec<ActivityView, ACTIVITY_VIEWS>;
pub type CreatedRoomViews = BoundedVec<CreatedRoomView, ROOM_MEMBERSHIP_VIEWS>;
pub type RoomMembershipViews = BoundedVec<RoomMembershipView, ROOM_MEMBERSHIP_ACCOUNT_TIPS>;
pub type RelationshipGovernanceHeads = BoundedVec<GovernanceOpId, GOVERNANCE_HEADS_PARENTS>;
pub type RelationshipFreezeGovernanceIds = BoundedVec<GovernanceOpId, RELATIONSHIP_FREEZE_OPENINGS>;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TrustedSourceHead {
    pub device_id: DeviceId,
    pub device_generation: u32,
    pub source_seq: u64,
    pub operation_id: OperationId,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProfileView {
    pub operation_id: OperationId,
    pub revision: u64,
    pub display_name: BoundedString<DISPLAY_NAME_BYTES>,
    pub about: Option<BoundedString<ABOUT_STATUS_BYTES>>,
    pub status: Option<BoundedString<ABOUT_STATUS_BYTES>>,
    pub small_avatar: Option<BoundedBytes<PROFILE_SMALL_AVATAR_BYTES>>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReducedContactView {
    pub peer_account: AccountId,
    pub state: ReducedContactState,
    pub request_id: Option<FriendRequestId>,
    pub requested_operation_id: Option<OperationId>,
    pub accepted_operation_id: Option<OperationId>,
    pub decision_operation_id: Option<OperationId>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ActivityView {
    pub operation_id: OperationId,
    pub author_device_id: DeviceId,
    pub author_device_generation: u32,
    pub source_seq: u64,
    pub created_at_ms: u64,
    pub activity: PacketActivity,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ActivityRetentionView {
    pub checkpoint_operation_id: OperationId,
    pub minimum_partition: u32,
    pub minimum_generation: u32,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CreatedRoomView {
    pub room_id: RoomId,
    pub creator_genesis_operation_id: OperationId,
    pub created_operation_id: OperationId,
    pub created_at_ms: u64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoomMembershipView {
    pub room_id: RoomId,
    pub membership_epoch: u32,
    pub membership_witness: RoomMembershipWitness,
    pub provider_account_id: AccountId,
    pub membership_operation_id: OperationId,
    pub authored_at_ms: u64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TrustedRelationshipLaneHead {
    pub version: WireVersion,
    pub event_account: AccountId,
    pub peer_account: AccountId,
    pub device_id: DeviceId,
    pub device_generation: u32,
    pub lane_seq: u16,
    pub event_id: RelationshipEventId,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RelationshipEventProvenance {
    pub version: WireVersion,
    pub event_id: RelationshipEventId,
    pub event_account: AccountId,
    pub author_manifest_id: ManifestId,
    pub governance_heads: RelationshipGovernanceHeads,
    pub freeze_governance_ids: RelationshipFreezeGovernanceIds,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ContactView {
    pub version: WireVersion,
    pub peer_account: AccountId,
    pub state: ContactState,
    pub request_id: Option<FriendRequestId>,
    pub requested: Option<RelationshipEventProvenance>,
    pub accepted: Option<RelationshipEventProvenance>,
    pub private_policy_operation_id: Option<OperationId>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AccountReductionIdBody {
    pub version: WireVersion,
    pub account_id: AccountId,
    pub manifest: DeviceManifest,
    pub source_heads: TrustedSourceHeads,
    pub profile: Option<ProfileView>,
    pub contacts: ReducedContactViews,
    pub created_rooms: CreatedRoomViews,
    pub room_memberships: RoomMembershipViews,
    pub activity_retention: Option<ActivityRetentionView>,
    pub activity: ActivityViews,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AccountReductionSnapshot {
    pub version: WireVersion,
    pub view_id: AccountViewId,
    pub id_body: AccountReductionIdBody,
}

impl TrustedSourceHead {
    pub(crate) fn validate_shape(&self) -> Result<(), ViewShapeError> {
        if self.device_generation == 0 || self.source_seq == 0 {
            return Err(ViewShapeError::InvalidSourceHead);
        }
        Ok(())
    }
}

impl ProfileView {
    pub(crate) fn validate_shape(&self) -> Result<(), ViewShapeError> {
        if self.revision == 0 {
            return Err(ViewShapeError::InvalidProfileRevision);
        }
        Ok(())
    }
}

impl ReducedContactView {
    fn validate_shape(&self) -> Result<(), ViewShapeError> {
        let valid = if self.state == ReducedContactState::PENDING {
            self.request_id.is_some()
                && self.requested_operation_id.is_some()
                && self.accepted_operation_id.is_none()
                && self.decision_operation_id.is_none()
        } else if self.state == ReducedContactState::IGNORED {
            self.request_id.is_some()
                && self.requested_operation_id.is_some()
                && self.accepted_operation_id.is_none()
                && self.decision_operation_id.is_some()
        } else if self.state == ReducedContactState::ACCEPTED {
            self.request_id.is_some()
                && self.requested_operation_id.is_some()
                && self.accepted_operation_id.is_some()
                && self.decision_operation_id.is_none()
        } else {
            self.requested_operation_id.is_none()
                && self.accepted_operation_id.is_none()
                && self.decision_operation_id.is_some()
        };
        valid.then_some(()).ok_or(ViewShapeError::InvalidContact)
    }
}

impl ActivityView {
    pub(crate) fn validate_shape(&self) -> Result<(), ViewShapeError> {
        if self.author_device_generation == 0 || self.source_seq == 0 {
            return Err(ViewShapeError::InvalidActivitySelector);
        }
        self.activity
            .validate_shape()
            .map_err(|_| ViewShapeError::InvalidActivity)
    }
}

impl ActivityRetentionView {
    pub fn validate_shape(&self) -> Result<(), ViewShapeError> {
        activity_retention_coordinates_are_valid(self.minimum_partition, self.minimum_generation)
            .then_some(())
            .ok_or(ViewShapeError::InvalidActivityRetention)
    }
}

impl RoomMembershipView {
    pub fn validate_shape(&self) -> Result<(), ViewShapeError> {
        if self.membership_epoch == 0
            || self.room_id.as_bytes() == &[0; 32]
            || self.provider_account_id.as_bytes() == &[0; 32]
            || self.membership_operation_id.as_bytes() == &[0; 32]
        {
            return Err(ViewShapeError::InvalidRoomMembership);
        }
        self.membership_witness
            .validate_shape()
            .map_err(|_| ViewShapeError::InvalidRoomMembership)?;
        Ok(())
    }
}

impl CreatedRoomView {
    pub fn validate_shape(&self) -> Result<(), ViewShapeError> {
        if self.room_id.as_bytes() == &[0; 32]
            || self.creator_genesis_operation_id.as_bytes() == &[0; 32]
            || self.created_operation_id.as_bytes() == &[0; 32]
        {
            return Err(ViewShapeError::InvalidCreatedRoom);
        }
        Ok(())
    }
}

impl TrustedRelationshipLaneHead {
    pub fn validate_shape(&self) -> Result<(), ViewShapeError> {
        if self.event_account == self.peer_account
            || self.device_generation == 0
            || !(1..=64).contains(&self.lane_seq)
        {
            return Err(ViewShapeError::InvalidRelationshipLaneHead);
        }
        Ok(())
    }
}

impl RelationshipEventProvenance {
    pub fn validate_shape(&self) -> Result<(), ViewShapeError> {
        if !is_strictly_sorted(self.governance_heads.as_slice())
            || !is_strictly_sorted(self.freeze_governance_ids.as_slice())
        {
            return Err(ViewShapeError::InvalidRelationshipProvenance);
        }
        Ok(())
    }
}

impl ContactView {
    pub fn validate_shape(&self) -> Result<(), ViewShapeError> {
        let valid = if self.state == ContactState::PENDING {
            self.request_id.is_some()
                && self.requested.is_some()
                && self.accepted.is_none()
                && self.private_policy_operation_id.is_none()
        } else if self.state == ContactState::IGNORED {
            self.request_id.is_some()
                && self.requested.is_some()
                && self.accepted.is_none()
                && self.private_policy_operation_id.is_some()
        } else if self.state == ContactState::ACCEPTED {
            self.request_id.is_some()
                && self.requested.is_some()
                && self.accepted.is_some()
                && self.private_policy_operation_id.is_none()
        } else {
            self.request_id.is_none()
                && self.requested.is_none()
                && self.accepted.is_none()
                && self.private_policy_operation_id.is_some()
        };
        if !valid {
            return Err(ViewShapeError::InvalidRelationshipContact);
        }
        if let Some(requested) = &self.requested {
            requested.validate_shape()?;
        }
        if let Some(accepted) = &self.accepted {
            accepted.validate_shape()?;
        }
        Ok(())
    }
}

impl AccountReductionIdBody {
    pub fn validate_shape(&self) -> Result<(), ViewShapeError> {
        self.manifest
            .validate_integrity()
            .map_err(|_| ViewShapeError::InvalidManifest)?;
        if self.manifest.id_body.account_id != self.account_id {
            return Err(ViewShapeError::ManifestAccountMismatch);
        }
        if !self.source_heads.as_slice().windows(2).all(|pair| {
            (pair[0].device_id, pair[0].device_generation)
                < (pair[1].device_id, pair[1].device_generation)
        }) {
            return Err(ViewShapeError::SourceHeadsNotSortedUnique);
        }
        for head in self.source_heads.as_slice() {
            head.validate_shape()?;
        }
        if let Some(profile) = &self.profile {
            profile.validate_shape()?;
        }
        if !self
            .contacts
            .as_slice()
            .windows(2)
            .all(|pair| pair[0].peer_account < pair[1].peer_account)
        {
            return Err(ViewShapeError::ContactsNotSortedUnique);
        }
        for contact in self.contacts.as_slice() {
            if contact.peer_account == self.account_id {
                return Err(ViewShapeError::SelfContact);
            }
            contact.validate_shape()?;
        }
        validate_created_room_views(&self.created_rooms)?;
        validate_room_membership_views(&self.room_memberships)?;
        if let Some(retention) = &self.activity_retention {
            retention.validate_shape()?;
        }
        if !self
            .activity
            .as_slice()
            .windows(2)
            .all(|pair| compare_activity(&pair[0], &pair[1]) == Ordering::Less)
        {
            return Err(ViewShapeError::ActivityNotSortedUnique);
        }
        for activity in self.activity.as_slice() {
            activity.validate_shape()?;
        }
        Ok(())
    }
}

impl AccountReductionSnapshot {
    pub fn validate_integrity(&self) -> Result<(), ViewShapeError> {
        self.id_body.validate_shape()?;
        let derived = derive_account_view_id(&self.id_body)
            .map_err(|_| ViewShapeError::IdentifierEncodingFailed)?;
        if derived != self.view_id {
            return Err(ViewShapeError::IdentifierMismatch);
        }
        Ok(())
    }
}

fn compare_activity(left: &ActivityView, right: &ActivityView) -> Ordering {
    left.author_device_id
        .cmp(&right.author_device_id)
        .then_with(|| {
            left.author_device_generation
                .cmp(&right.author_device_generation)
        })
        .then_with(|| right.source_seq.cmp(&left.source_seq))
        .then_with(|| left.operation_id.cmp(&right.operation_id))
}

pub(crate) fn validate_room_membership_views(
    memberships: &RoomMembershipViews,
) -> Result<(), ViewShapeError> {
    let memberships = memberships.as_slice();
    if !memberships.windows(2).all(|pair| {
        (pair[0].room_id, pair[0].membership_operation_id)
            < (pair[1].room_id, pair[1].membership_operation_id)
    }) {
        return Err(ViewShapeError::RoomMembershipsNotSortedUnique);
    }
    let mut room_id = None;
    let mut room_tips = 0_usize;
    let mut semantic_tips = BTreeSet::new();
    let mut canonical_bytes = 0_usize;
    for membership in memberships {
        membership.validate_shape()?;
        if room_id == Some(membership.room_id) {
            room_tips += 1;
        } else {
            room_id = Some(membership.room_id);
            room_tips = 1;
        }
        if room_tips > ROOM_MEMBERSHIP_FRONTIER_TIPS {
            return Err(ViewShapeError::RoomMembershipTipLimit);
        }
        if !semantic_tips.insert((
            membership.room_id,
            membership.membership_epoch,
            membership.membership_witness,
            membership.provider_account_id,
        )) {
            return Err(ViewShapeError::DuplicateRoomMembershipTip);
        }
        canonical_bytes = canonical_bytes
            .checked_add(
                encode_canonical_body(membership)
                    .map_err(|_| ViewShapeError::InvalidRoomMembership)?
                    .len(),
            )
            .ok_or(ViewShapeError::RoomMembershipByteLimit)?;
        if canonical_bytes > ROOM_MEMBERSHIP_CANONICAL_TIP_BYTES {
            return Err(ViewShapeError::RoomMembershipByteLimit);
        }
    }
    Ok(())
}

pub(crate) fn validate_created_room_views(
    created_rooms: &CreatedRoomViews,
) -> Result<(), ViewShapeError> {
    if !created_rooms
        .as_slice()
        .windows(2)
        .all(|pair| pair[0].room_id < pair[1].room_id)
    {
        return Err(ViewShapeError::CreatedRoomsNotSortedUnique);
    }
    for created_room in created_rooms.as_slice() {
        created_room.validate_shape()?;
    }
    Ok(())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum ViewShapeError {
    #[error("source head selector and sequence must be nonzero")]
    InvalidSourceHead,
    #[error("profile revision must be nonzero")]
    InvalidProfileRevision,
    #[error("contact evidence does not match its state")]
    InvalidContact,
    #[error("activity author selector and sequence must be nonzero")]
    InvalidActivitySelector,
    #[error("activity body is invalid")]
    InvalidActivity,
    #[error("activity retention floor is invalid")]
    InvalidActivityRetention,
    #[error("device manifest is invalid")]
    InvalidManifest,
    #[error("device manifest belongs to another account")]
    ManifestAccountMismatch,
    #[error("source heads are not sorted and unique by selector")]
    SourceHeadsNotSortedUnique,
    #[error("contacts are not sorted and unique by peer account")]
    ContactsNotSortedUnique,
    #[error("account cannot contain itself as a contact")]
    SelfContact,
    #[error("room membership metadata is invalid")]
    InvalidRoomMembership,
    #[error("created-room metadata is invalid")]
    InvalidCreatedRoom,
    #[error("created rooms are not sorted and unique by room id")]
    CreatedRoomsNotSortedUnique,
    #[error("room memberships are not sorted and unique by room id")]
    RoomMembershipsNotSortedUnique,
    #[error("a room membership frontier exceeds its tip limit")]
    RoomMembershipTipLimit,
    #[error("room membership projection contains a semantic duplicate tip")]
    DuplicateRoomMembershipTip,
    #[error("room membership projection exceeds its canonical byte limit")]
    RoomMembershipByteLimit,
    #[error("activity is not in canonical selector and descending-sequence order")]
    ActivityNotSortedUnique,
    #[error("derived account view id does not match its canonical body")]
    IdentifierMismatch,
    #[error("canonical account view id body could not be encoded")]
    IdentifierEncodingFailed,
    #[error("relationship lane head selector or sequence is invalid")]
    InvalidRelationshipLaneHead,
    #[error("relationship provenance governance ids are not sorted and unique")]
    InvalidRelationshipProvenance,
    #[error("relationship contact evidence does not match its state")]
    InvalidRelationshipContact,
}

fn is_strictly_sorted<T: Ord>(values: &[T]) -> bool {
    values.windows(2).all(|pair| pair[0] < pair[1])
}

pub fn derive_account_view_id(
    body: &AccountReductionIdBody,
) -> Result<AccountViewId, CanonicalWireError> {
    let canonical = crate::codec::encode_canonical_body(body)?;
    Ok(AccountViewId::from_bytes(blake3::derive_key(
        IdentifierDomain::AccountView.as_str(),
        &canonical,
    )))
}

impl private::Sealed for AccountReductionIdBody {}

impl private::Sealed for RoomMembershipView {}

impl private::Sealed for CreatedRoomView {}

impl CanonicalBody for CreatedRoomView {
    const BODY_NAME: &'static str = "created-room-view-v1";
    const MAX_BODY_BYTES: usize = ROOM_MEMBERSHIP_CANONICAL_TIP_BYTES;

    fn validate_shape(&self) -> Result<(), CanonicalShapeError> {
        CreatedRoomView::validate_shape(self)
            .map_err(|_| CanonicalShapeError::new("invalid created-room-view-v1"))
    }
}

impl CanonicalBody for RoomMembershipView {
    const BODY_NAME: &'static str = "room-membership-view-v1";
    const MAX_BODY_BYTES: usize = ROOM_MEMBERSHIP_CANONICAL_TIP_BYTES;

    fn validate_shape(&self) -> Result<(), CanonicalShapeError> {
        RoomMembershipView::validate_shape(self)
            .map_err(|_| CanonicalShapeError::new("invalid room-membership-view-v1"))
    }
}

impl CanonicalBody for AccountReductionIdBody {
    const BODY_NAME: &'static str = "account-view-id-body-v1";
    const MAX_BODY_BYTES: usize = ACCOUNT_VIEW_SNAPSHOT_BYTES;

    fn validate_shape(&self) -> Result<(), CanonicalShapeError> {
        AccountReductionIdBody::validate_shape(self)
            .map_err(|_| CanonicalShapeError::new("invalid account-view-id-body-v1"))
    }
}

impl private::Sealed for AccountReductionSnapshot {}

impl CanonicalBody for AccountReductionSnapshot {
    const BODY_NAME: &'static str = "account-view-snapshot-v1";
    const MAX_BODY_BYTES: usize = ACCOUNT_VIEW_SNAPSHOT_BYTES;

    fn validate_shape(&self) -> Result<(), CanonicalShapeError> {
        self.validate_integrity()
            .map_err(|_| CanonicalShapeError::new("invalid account-view-snapshot-v1"))
    }
}

impl private::Sealed for TrustedRelationshipLaneHead {}

impl CanonicalBody for TrustedRelationshipLaneHead {
    const BODY_NAME: &'static str = "trusted-relationship-lane-head-v1";
    const MAX_BODY_BYTES: usize = TRUSTED_RELATIONSHIP_LANE_HEAD_BYTES;

    fn validate_shape(&self) -> Result<(), CanonicalShapeError> {
        TrustedRelationshipLaneHead::validate_shape(self)
            .map_err(|_| CanonicalShapeError::new("invalid trusted-relationship-lane-head-v1"))
    }
}

impl private::Sealed for RelationshipEventProvenance {}

impl CanonicalBody for RelationshipEventProvenance {
    const BODY_NAME: &'static str = "relationship-event-provenance-v1";
    const MAX_BODY_BYTES: usize = RELATIONSHIP_EVENT_PROVENANCE_BYTES;

    fn validate_shape(&self) -> Result<(), CanonicalShapeError> {
        RelationshipEventProvenance::validate_shape(self)
            .map_err(|_| CanonicalShapeError::new("invalid relationship-event-provenance-v1"))
    }
}

impl private::Sealed for ContactView {}

impl CanonicalBody for ContactView {
    const BODY_NAME: &'static str = "contact-view-v1";
    const MAX_BODY_BYTES: usize = CONTACT_VIEW_BYTES;

    fn validate_shape(&self) -> Result<(), CanonicalShapeError> {
        ContactView::validate_shape(self)
            .map_err(|_| CanonicalShapeError::new("invalid contact-view-v1"))
    }
}
