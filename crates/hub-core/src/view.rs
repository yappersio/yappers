//! Canonical deterministic account-view checkpoint bodies.

use std::cmp::Ordering;

use serde::{Deserialize, Serialize};

use crate::{
    bounded::{BoundedBytes, BoundedString, BoundedVec},
    codec::{CanonicalBodyV1, CanonicalBodyV2, CanonicalShapeError, CanonicalWireError, private},
    domain::PacketActivityV1,
    domains::IdentifierDomain,
    ids::{
        AccountId, AccountViewId, DeviceId, FriendRequestId, GovernanceOpId, ManifestId,
        OperationId, RelationshipEventId,
    },
    limits::{
        ABOUT_STATUS_BYTES, ACCOUNT_VIEW_SNAPSHOT_BYTES, ACTIVITY_VIEWS, CONTACT_VIEW_V2_BYTES,
        CONTACT_VIEWS, DISPLAY_NAME_BYTES, GOVERNANCE_HEADS_PARENTS, PROFILE_SMALL_AVATAR_BYTES,
        RELATIONSHIP_EVENT_PROVENANCE_BYTES, RELATIONSHIP_FREEZE_OPENINGS,
        TRUSTED_RELATIONSHIP_LANE_HEAD_BYTES, TRUSTED_SOURCE_HEADS,
    },
    manifest::DeviceManifestV1,
    wire::{ContactStateV1, ContactStateV2, WireVersionV1, WireVersionV2},
};

pub type TrustedSourceHeadsV1 = BoundedVec<TrustedSourceHeadV1, TRUSTED_SOURCE_HEADS>;
pub type ContactViewsV1 = BoundedVec<ContactViewV1, CONTACT_VIEWS>;
pub type ActivityViewsV1 = BoundedVec<ActivityViewV1, ACTIVITY_VIEWS>;
pub type RelationshipGovernanceHeadsV2 = BoundedVec<GovernanceOpId, GOVERNANCE_HEADS_PARENTS>;
pub type RelationshipFreezeGovernanceIdsV2 =
    BoundedVec<GovernanceOpId, RELATIONSHIP_FREEZE_OPENINGS>;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TrustedSourceHeadV1 {
    pub device_id: DeviceId,
    pub device_generation: u32,
    pub source_seq: u64,
    pub operation_id: OperationId,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProfileViewV1 {
    pub operation_id: OperationId,
    pub revision: u64,
    pub display_name: BoundedString<DISPLAY_NAME_BYTES>,
    pub about: Option<BoundedString<ABOUT_STATUS_BYTES>>,
    pub status: Option<BoundedString<ABOUT_STATUS_BYTES>>,
    pub small_avatar: Option<BoundedBytes<PROFILE_SMALL_AVATAR_BYTES>>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ContactViewV1 {
    pub peer_account: AccountId,
    pub state: ContactStateV1,
    pub request_id: Option<FriendRequestId>,
    pub requested_operation_id: Option<OperationId>,
    pub accepted_operation_id: Option<OperationId>,
    pub decision_operation_id: Option<OperationId>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ActivityViewV1 {
    pub operation_id: OperationId,
    pub author_device_id: DeviceId,
    pub author_device_generation: u32,
    pub source_seq: u64,
    pub created_at_ms: u64,
    pub activity: PacketActivityV1,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TrustedRelationshipLaneHeadV1 {
    pub version: WireVersionV1,
    pub event_account: AccountId,
    pub peer_account: AccountId,
    pub device_id: DeviceId,
    pub device_generation: u32,
    pub lane_seq: u16,
    pub event_id: RelationshipEventId,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RelationshipEventProvenanceV2 {
    pub version: WireVersionV2,
    pub event_id: RelationshipEventId,
    pub event_account: AccountId,
    pub author_manifest_id: ManifestId,
    pub governance_heads: RelationshipGovernanceHeadsV2,
    pub freeze_governance_ids: RelationshipFreezeGovernanceIdsV2,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ContactViewV2 {
    pub version: WireVersionV2,
    pub peer_account: AccountId,
    pub state: ContactStateV2,
    pub request_id: Option<FriendRequestId>,
    pub requested: Option<RelationshipEventProvenanceV2>,
    pub accepted: Option<RelationshipEventProvenanceV2>,
    pub private_policy_operation_id: Option<OperationId>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AccountViewIdBodyV1 {
    pub version: WireVersionV1,
    pub account_id: AccountId,
    pub manifest: DeviceManifestV1,
    pub source_heads: TrustedSourceHeadsV1,
    pub profile: Option<ProfileViewV1>,
    pub contacts: ContactViewsV1,
    pub activity: ActivityViewsV1,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AccountViewSnapshotV1 {
    pub version: WireVersionV1,
    pub view_id: AccountViewId,
    pub id_body: AccountViewIdBodyV1,
}

impl TrustedSourceHeadV1 {
    pub(crate) fn validate_shape(&self) -> Result<(), ViewShapeError> {
        if self.device_generation == 0 || self.source_seq == 0 {
            return Err(ViewShapeError::InvalidSourceHead);
        }
        Ok(())
    }
}

impl ProfileViewV1 {
    pub(crate) fn validate_shape(&self) -> Result<(), ViewShapeError> {
        if self.revision == 0 {
            return Err(ViewShapeError::InvalidProfileRevision);
        }
        Ok(())
    }
}

impl ContactViewV1 {
    fn validate_shape(&self) -> Result<(), ViewShapeError> {
        let valid = if self.state == ContactStateV1::PENDING {
            self.request_id.is_some()
                && self.requested_operation_id.is_some()
                && self.accepted_operation_id.is_none()
                && self.decision_operation_id.is_none()
        } else if self.state == ContactStateV1::IGNORED {
            self.request_id.is_some()
                && self.requested_operation_id.is_some()
                && self.accepted_operation_id.is_none()
                && self.decision_operation_id.is_some()
        } else if self.state == ContactStateV1::ACCEPTED {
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

impl ActivityViewV1 {
    pub(crate) fn validate_shape(&self) -> Result<(), ViewShapeError> {
        if self.author_device_generation == 0 || self.source_seq == 0 {
            return Err(ViewShapeError::InvalidActivitySelector);
        }
        self.activity
            .validate_shape()
            .map_err(|_| ViewShapeError::InvalidActivity)
    }
}

impl TrustedRelationshipLaneHeadV1 {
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

impl RelationshipEventProvenanceV2 {
    pub fn validate_shape(&self) -> Result<(), ViewShapeError> {
        if !is_strictly_sorted(self.governance_heads.as_slice())
            || !is_strictly_sorted(self.freeze_governance_ids.as_slice())
        {
            return Err(ViewShapeError::InvalidRelationshipProvenance);
        }
        Ok(())
    }
}

impl ContactViewV2 {
    pub fn validate_shape(&self) -> Result<(), ViewShapeError> {
        let valid = if self.state == ContactStateV2::PENDING {
            self.request_id.is_some()
                && self.requested.is_some()
                && self.accepted.is_none()
                && self.private_policy_operation_id.is_none()
        } else if self.state == ContactStateV2::IGNORED {
            self.request_id.is_some()
                && self.requested.is_some()
                && self.accepted.is_none()
                && self.private_policy_operation_id.is_some()
        } else if self.state == ContactStateV2::ACCEPTED {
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
            return Err(ViewShapeError::InvalidV2Contact);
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

impl AccountViewIdBodyV1 {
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

impl AccountViewSnapshotV1 {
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

fn compare_activity(left: &ActivityViewV1, right: &ActivityViewV1) -> Ordering {
    left.author_device_id
        .cmp(&right.author_device_id)
        .then_with(|| {
            left.author_device_generation
                .cmp(&right.author_device_generation)
        })
        .then_with(|| right.source_seq.cmp(&left.source_seq))
        .then_with(|| left.operation_id.cmp(&right.operation_id))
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
    #[error("V2 contact evidence does not match its state")]
    InvalidV2Contact,
}

fn is_strictly_sorted<T: Ord>(values: &[T]) -> bool {
    values.windows(2).all(|pair| pair[0] < pair[1])
}

pub fn derive_account_view_id(
    body: &AccountViewIdBodyV1,
) -> Result<AccountViewId, CanonicalWireError> {
    let canonical = crate::codec::encode_canonical_body(body)?;
    Ok(AccountViewId::from_bytes(blake3::derive_key(
        IdentifierDomain::AccountView.as_str(),
        &canonical,
    )))
}

impl private::Sealed for AccountViewIdBodyV1 {}

impl CanonicalBodyV1 for AccountViewIdBodyV1 {
    const BODY_NAME: &'static str = "account-view-id-body-v1";
    const MAX_BODY_BYTES: usize = ACCOUNT_VIEW_SNAPSHOT_BYTES;

    fn validate_shape(&self) -> Result<(), CanonicalShapeError> {
        AccountViewIdBodyV1::validate_shape(self)
            .map_err(|_| CanonicalShapeError::new("invalid account-view-id-body-v1"))
    }
}

impl private::Sealed for AccountViewSnapshotV1 {}

impl CanonicalBodyV1 for AccountViewSnapshotV1 {
    const BODY_NAME: &'static str = "account-view-snapshot-v1";
    const MAX_BODY_BYTES: usize = ACCOUNT_VIEW_SNAPSHOT_BYTES;

    fn validate_shape(&self) -> Result<(), CanonicalShapeError> {
        self.validate_integrity()
            .map_err(|_| CanonicalShapeError::new("invalid account-view-snapshot-v1"))
    }
}

impl private::Sealed for TrustedRelationshipLaneHeadV1 {}

impl CanonicalBodyV1 for TrustedRelationshipLaneHeadV1 {
    const BODY_NAME: &'static str = "trusted-relationship-lane-head-v1";
    const MAX_BODY_BYTES: usize = TRUSTED_RELATIONSHIP_LANE_HEAD_BYTES;

    fn validate_shape(&self) -> Result<(), CanonicalShapeError> {
        TrustedRelationshipLaneHeadV1::validate_shape(self)
            .map_err(|_| CanonicalShapeError::new("invalid trusted-relationship-lane-head-v1"))
    }
}

impl private::SealedV2 for RelationshipEventProvenanceV2 {}

impl CanonicalBodyV2 for RelationshipEventProvenanceV2 {
    const BODY_NAME: &'static str = "relationship-event-provenance-v2";
    const MAX_BODY_BYTES: usize = RELATIONSHIP_EVENT_PROVENANCE_BYTES;

    fn validate_shape(&self) -> Result<(), CanonicalShapeError> {
        RelationshipEventProvenanceV2::validate_shape(self)
            .map_err(|_| CanonicalShapeError::new("invalid relationship-event-provenance-v2"))
    }
}

impl private::SealedV2 for ContactViewV2 {}

impl CanonicalBodyV2 for ContactViewV2 {
    const BODY_NAME: &'static str = "contact-view-v2";
    const MAX_BODY_BYTES: usize = CONTACT_VIEW_V2_BYTES;

    fn validate_shape(&self) -> Result<(), CanonicalShapeError> {
        ContactViewV2::validate_shape(self)
            .map_err(|_| CanonicalShapeError::new("invalid contact-view-v2"))
    }
}
