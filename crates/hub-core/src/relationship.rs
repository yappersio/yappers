//! Canonical peer-scoped relationship events and active lane proofs.

use serde::{Deserialize, Serialize};

use crate::{
    bounded::{BoundedBytes, BoundedVec},
    codec::{
        CanonicalBodyV1, CanonicalShapeError, CanonicalWireError, decode_canonical_body,
        encode_canonical_body, private,
    },
    domains::IdentifierDomain,
    ids::{AccountId, DeviceId, FriendRequestId, ManifestId, RelationshipEventId},
    limits::{
        RELATIONSHIP_CAUSAL_PARENTS, RELATIONSHIP_EVENT_BODY_BYTES, RELATIONSHIP_LANE_EVENTS,
        RELATIONSHIP_LANE_PROOF_BYTES, SIGNED_RELATIONSHIP_EVENT_BYTES,
    },
    wire::{Ed25519SignatureV1, RelationshipEventKindV1, WireVersionV1},
};

pub type RelationshipCausalParentsV1 = BoundedVec<RelationshipEventId, RELATIONSHIP_CAUSAL_PARENTS>;
pub type RelationshipEventBodyV1 = BoundedBytes<RELATIONSHIP_EVENT_BODY_BYTES>;
pub type RelationshipLaneEventsV1 = BoundedVec<SignedRelationshipEventV1, RELATIONSHIP_LANE_EVENTS>;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RelationshipContactRequestedV1 {
    pub version: WireVersionV1,
    pub request_id: FriendRequestId,
    pub peer_account: AccountId,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RelationshipContactAcceptedV1 {
    pub version: WireVersionV1,
    pub request_id: FriendRequestId,
    pub peer_account: AccountId,
    pub requested_event_id: RelationshipEventId,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RelationshipRequestWithdrawnV1 {
    pub version: WireVersionV1,
    pub request_id: FriendRequestId,
    pub peer_account: AccountId,
    pub requested_event_id: RelationshipEventId,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RelationshipContactRemovedV1 {
    pub version: WireVersionV1,
    pub request_id: FriendRequestId,
    pub peer_account: AccountId,
    pub accepted_event_id: RelationshipEventId,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RelationshipEventIdBodyV1 {
    pub version: WireVersionV1,
    pub account_id: AccountId,
    pub peer_account: AccountId,
    pub author_device_id: DeviceId,
    pub author_device_generation: u32,
    pub author_manifest_id: ManifestId,
    pub lane_seq: u16,
    pub previous_event_id: Option<RelationshipEventId>,
    pub causal_parents: RelationshipCausalParentsV1,
    pub created_at_ms: u64,
    pub event_kind: RelationshipEventKindV1,
    pub event_body: RelationshipEventBodyV1,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RelationshipEventUnsignedV1 {
    pub version: WireVersionV1,
    pub event_id: RelationshipEventId,
    pub id_body: RelationshipEventIdBodyV1,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SignedRelationshipEventV1 {
    pub version: WireVersionV1,
    pub unsigned: RelationshipEventUnsignedV1,
    pub device_signature: Ed25519SignatureV1,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RelationshipLaneProofV1 {
    pub version: WireVersionV1,
    pub target_event_id: RelationshipEventId,
    pub events: RelationshipLaneEventsV1,
}

impl RelationshipEventIdBodyV1 {
    pub fn validate_shape(&self) -> Result<(), RelationshipShapeError> {
        if self.account_id == self.peer_account {
            return Err(RelationshipShapeError::OwnerEqualsPeer);
        }
        if self.author_device_generation == 0 {
            return Err(RelationshipShapeError::InvalidDeviceGeneration);
        }
        match (self.lane_seq, self.previous_event_id) {
            (1, None) | (2..=RELATIONSHIP_LANE_EVENTS_U16, Some(_)) => {}
            (0, _) | (RELATIONSHIP_LANE_EVENTS_PLUS_ONE..=u16::MAX, _) => {
                return Err(RelationshipShapeError::InvalidLaneSequence);
            }
            _ => return Err(RelationshipShapeError::InvalidPreviousEvent),
        }
        if !is_strictly_sorted(self.causal_parents.as_slice()) {
            return Err(RelationshipShapeError::CausalParentsNotSortedUnique);
        }
        self.validate_selected_body()
    }

    fn validate_selected_body(&self) -> Result<(), RelationshipShapeError> {
        if self.event_kind == RelationshipEventKindV1::CONTACT_REQUESTED {
            let body = decode_selected::<RelationshipContactRequestedV1>(&self.event_body)?;
            self.validate_nested_peer(body.peer_account)
        } else if self.event_kind == RelationshipEventKindV1::CONTACT_ACCEPTED {
            let body = decode_selected::<RelationshipContactAcceptedV1>(&self.event_body)?;
            self.validate_nested_peer(body.peer_account)?;
            self.validate_parent_reference(body.requested_event_id)
        } else if self.event_kind == RelationshipEventKindV1::REQUEST_WITHDRAWN {
            let body = decode_selected::<RelationshipRequestWithdrawnV1>(&self.event_body)?;
            self.validate_nested_peer(body.peer_account)?;
            self.validate_parent_reference(body.requested_event_id)
        } else {
            let body = decode_selected::<RelationshipContactRemovedV1>(&self.event_body)?;
            self.validate_nested_peer(body.peer_account)?;
            self.validate_parent_reference(body.accepted_event_id)
        }
    }

    fn validate_nested_peer(&self, nested_peer: AccountId) -> Result<(), RelationshipShapeError> {
        if nested_peer != self.peer_account {
            return Err(RelationshipShapeError::SelectedBodyPeerMismatch);
        }
        Ok(())
    }

    fn validate_parent_reference(
        &self,
        referenced: RelationshipEventId,
    ) -> Result<(), RelationshipShapeError> {
        if self
            .causal_parents
            .as_slice()
            .binary_search(&referenced)
            .is_err()
        {
            return Err(RelationshipShapeError::ReferencedEventNotCausalParent);
        }
        Ok(())
    }
}

impl RelationshipEventUnsignedV1 {
    pub fn validate_integrity(&self) -> Result<(), RelationshipShapeError> {
        self.id_body.validate_shape()?;
        let derived = derive_relationship_event_id(&self.id_body)
            .map_err(|_| RelationshipShapeError::IdentifierEncodingFailed)?;
        if derived != self.event_id {
            return Err(RelationshipShapeError::IdentifierMismatch);
        }
        Ok(())
    }
}

impl SignedRelationshipEventV1 {
    /// Validates canonical ids and event shape, but not signature authority.
    ///
    /// Callers must verify the signature and manifest/governance authorization
    /// before treating this event as relationship authority.
    pub fn validate_integrity(&self) -> Result<(), RelationshipShapeError> {
        self.unsigned.validate_integrity()
    }
}

impl RelationshipLaneProofV1 {
    /// Validates canonical carrier shape and predecessor completeness only.
    ///
    /// Forks remain in this evidence carrier by design. Signature verification,
    /// manifest authorization, and common-prefix reduction are separate trust
    /// boundaries and must pass before the target event gains authority.
    pub fn validate_shape(&self) -> Result<(), RelationshipShapeError> {
        let events = self.events.as_slice();
        if !events
            .windows(2)
            .all(|pair| event_sort_key(&pair[0]) < event_sort_key(&pair[1]))
        {
            return Err(RelationshipShapeError::ProofEventsNotSortedUnique);
        }

        for event in events {
            event.validate_integrity()?;
        }

        let target = events
            .iter()
            .find(|event| event.unsigned.event_id == self.target_event_id)
            .ok_or(RelationshipShapeError::TargetEventMissing)?;
        let selector = lane_selector(target);
        let manifest_id = target.unsigned.id_body.author_manifest_id;

        for event in events {
            if lane_selector(event) != selector {
                return Err(RelationshipShapeError::MixedLaneSelector);
            }
            if event.unsigned.id_body.author_manifest_id != manifest_id {
                return Err(RelationshipShapeError::ChangedAuthorizationAnchor);
            }
            let body = &event.unsigned.id_body;
            if let Some(previous_id) = body.previous_event_id {
                let previous = events
                    .iter()
                    .find(|candidate| candidate.unsigned.event_id == previous_id)
                    .ok_or(RelationshipShapeError::MissingPredecessor)?;
                if previous.unsigned.id_body.lane_seq.checked_add(1) != Some(body.lane_seq) {
                    return Err(RelationshipShapeError::InvalidPredecessorSequence);
                }
            }
        }
        Ok(())
    }
}

pub fn derive_relationship_event_id(
    body: &RelationshipEventIdBodyV1,
) -> Result<RelationshipEventId, CanonicalWireError> {
    let canonical = encode_canonical_body(body)?;
    Ok(RelationshipEventId::from_bytes(blake3::derive_key(
        IdentifierDomain::RelationshipEvent.as_str(),
        &canonical,
    )))
}

fn decode_selected<T: CanonicalBodyV1>(
    bytes: &RelationshipEventBodyV1,
) -> Result<T, RelationshipShapeError> {
    decode_canonical_body(bytes.as_slice()).map_err(|_| RelationshipShapeError::InvalidEventBody)
}

fn is_strictly_sorted<T: Ord>(values: &[T]) -> bool {
    values.windows(2).all(|pair| pair[0] < pair[1])
}

fn event_sort_key(event: &SignedRelationshipEventV1) -> (u16, RelationshipEventId) {
    (event.unsigned.id_body.lane_seq, event.unsigned.event_id)
}

fn lane_selector(event: &SignedRelationshipEventV1) -> (AccountId, DeviceId, u32, AccountId) {
    let body = &event.unsigned.id_body;
    (
        body.account_id,
        body.author_device_id,
        body.author_device_generation,
        body.peer_account,
    )
}

const RELATIONSHIP_LANE_EVENTS_U16: u16 = RELATIONSHIP_LANE_EVENTS as u16;
const RELATIONSHIP_LANE_EVENTS_PLUS_ONE: u16 = RELATIONSHIP_LANE_EVENTS_U16 + 1;

#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum RelationshipShapeError {
    #[error("relationship event owner must differ from peer")]
    OwnerEqualsPeer,
    #[error("relationship event device generation must be at least one")]
    InvalidDeviceGeneration,
    #[error("relationship lane sequence must be in 1..=64")]
    InvalidLaneSequence,
    #[error("sequence one has no predecessor; later sequences require one")]
    InvalidPreviousEvent,
    #[error("relationship causal parents must be strictly sorted and unique")]
    CausalParentsNotSortedUnique,
    #[error("relationship event body does not match its canonical selected kind")]
    InvalidEventBody,
    #[error("selected relationship event body peer does not match outer peer")]
    SelectedBodyPeerMismatch,
    #[error("selected relationship event reference must appear in causal parents")]
    ReferencedEventNotCausalParent,
    #[error("derived relationship event id does not match id body")]
    IdentifierMismatch,
    #[error("canonical relationship event id body could not be encoded")]
    IdentifierEncodingFailed,
    #[error("relationship proof events must be strictly sorted by (lane_seq, event_id)")]
    ProofEventsNotSortedUnique,
    #[error("relationship proof target event is missing")]
    TargetEventMissing,
    #[error("relationship proof contains more than one lane selector")]
    MixedLaneSelector,
    #[error("relationship lane authorization anchor changed")]
    ChangedAuthorizationAnchor,
    #[error("relationship proof omits a named predecessor")]
    MissingPredecessor,
    #[error("relationship predecessor sequence is not exactly one lower")]
    InvalidPredecessorSequence,
}

macro_rules! canonical_body {
    ($type:ty, $name:literal, $max:expr) => {
        impl private::Sealed for $type {}

        impl CanonicalBodyV1 for $type {
            const BODY_NAME: &'static str = $name;
            const MAX_BODY_BYTES: usize = $max;
        }
    };
    ($type:ty, $name:literal, $max:expr, $validator:expr) => {
        impl private::Sealed for $type {}

        impl CanonicalBodyV1 for $type {
            const BODY_NAME: &'static str = $name;
            const MAX_BODY_BYTES: usize = $max;

            fn validate_shape(&self) -> Result<(), CanonicalShapeError> {
                ($validator)(self).map_err(|_| CanonicalShapeError::new(concat!("invalid ", $name)))
            }
        }
    };
}

canonical_body!(
    RelationshipContactRequestedV1,
    "relationship-contact-requested-v1",
    RELATIONSHIP_EVENT_BODY_BYTES
);
canonical_body!(
    RelationshipContactAcceptedV1,
    "relationship-contact-accepted-v1",
    RELATIONSHIP_EVENT_BODY_BYTES
);
canonical_body!(
    RelationshipRequestWithdrawnV1,
    "relationship-request-withdrawn-v1",
    RELATIONSHIP_EVENT_BODY_BYTES
);
canonical_body!(
    RelationshipContactRemovedV1,
    "relationship-contact-removed-v1",
    RELATIONSHIP_EVENT_BODY_BYTES
);
canonical_body!(
    RelationshipEventIdBodyV1,
    "relationship-event-id-body-v1",
    SIGNED_RELATIONSHIP_EVENT_BYTES,
    RelationshipEventIdBodyV1::validate_shape
);
canonical_body!(
    RelationshipEventUnsignedV1,
    "relationship-event-unsigned-v1",
    SIGNED_RELATIONSHIP_EVENT_BYTES,
    RelationshipEventUnsignedV1::validate_integrity
);
canonical_body!(
    SignedRelationshipEventV1,
    "signed-relationship-event-v1",
    SIGNED_RELATIONSHIP_EVENT_BYTES,
    SignedRelationshipEventV1::validate_integrity
);
canonical_body!(
    RelationshipLaneProofV1,
    "relationship-lane-proof-v1",
    RELATIONSHIP_LANE_PROOF_BYTES,
    RelationshipLaneProofV1::validate_shape
);
