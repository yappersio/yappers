//! Canonical peer-scoped relationship events and active lane proofs.

use crate::codec::canonical_body;
use serde::{Deserialize, Serialize};

use crate::{
    bounded::{BoundedBytes, BoundedVec},
    codec::{
        CanonicalBody, CanonicalShapeError, CanonicalWireError, decode_canonical_body,
        encode_canonical_body,
    },
    domains::IdentifierDomain,
    ids::{AccountId, DeviceId, FriendRequestId, ManifestId, RelationshipEventId},
    limits::{
        RELATIONSHIP_CAUSAL_PARENTS, RELATIONSHIP_EVENT_BODY_BYTES, RELATIONSHIP_LANE_EVENTS,
        RELATIONSHIP_LANE_PROOF_BYTES, SIGNED_RELATIONSHIP_EVENT_BYTES,
    },
    wire::{Ed25519Signature, RelationshipEventKind, WireVersion},
};

pub type RelationshipCausalParents = BoundedVec<RelationshipEventId, RELATIONSHIP_CAUSAL_PARENTS>;
pub type RelationshipEventBody = BoundedBytes<RELATIONSHIP_EVENT_BODY_BYTES>;
pub type RelationshipLaneEvents = BoundedVec<SignedRelationshipEvent, RELATIONSHIP_LANE_EVENTS>;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RelationshipContactAccepted {
    pub version: WireVersion,
    pub request_id: FriendRequestId,
    pub peer_account: AccountId,
    pub requested_event_id: RelationshipEventId,
    pub ext: crate::codec::OpaqueExtensions,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RelationshipRequestWithdrawn {
    pub version: WireVersion,
    pub request_id: FriendRequestId,
    pub peer_account: AccountId,
    pub requested_event_id: RelationshipEventId,
    pub ext: crate::codec::OpaqueExtensions,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RelationshipContactRemoved {
    pub version: WireVersion,
    pub request_id: FriendRequestId,
    pub peer_account: AccountId,
    pub accepted_event_id: RelationshipEventId,
    pub ext: crate::codec::OpaqueExtensions,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RelationshipEventIdBody {
    pub version: WireVersion,
    pub account_id: AccountId,
    pub peer_account: AccountId,
    pub author_device_id: DeviceId,
    pub author_device_generation: u32,
    pub author_manifest_id: ManifestId,
    pub lane_seq: u32,
    pub previous_event_id: Option<RelationshipEventId>,
    pub causal_parents: RelationshipCausalParents,
    pub created_at_ms: u64,
    pub event_kind: RelationshipEventKind,
    pub event_body: RelationshipEventBody,
    pub ext: crate::codec::OpaqueExtensions,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RelationshipEventUnsigned {
    pub version: WireVersion,
    pub event_id: RelationshipEventId,
    pub id_body: RelationshipEventIdBody,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SignedRelationshipEvent {
    pub version: WireVersion,
    pub unsigned: RelationshipEventUnsigned,
    pub device_signature: Ed25519Signature,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RelationshipLaneProof {
    pub version: WireVersion,
    pub target_event_id: RelationshipEventId,
    pub events: RelationshipLaneEvents,
}

impl RelationshipEventIdBody {
    pub fn validate_shape(&self) -> Result<(), RelationshipShapeError> {
        if self.account_id == self.peer_account {
            return Err(RelationshipShapeError::OwnerEqualsPeer);
        }
        if self.author_device_generation == 0 {
            return Err(RelationshipShapeError::InvalidDeviceGeneration);
        }
        match (self.lane_seq, self.previous_event_id) {
            (1, None) | (2..=RELATIONSHIP_LANE_EVENTS_U32, Some(_)) => {}
            (0, _) | (RELATIONSHIP_LANE_EVENTS_PLUS_ONE..=u32::MAX, _) => {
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
        if self.event_kind == RelationshipEventKind::CONTACT_ACCEPTED {
            let body = decode_selected::<RelationshipContactAccepted>(&self.event_body)?;
            self.validate_nested_peer(body.peer_account)?;
            self.validate_parent_reference(body.requested_event_id)
        } else if self.event_kind == RelationshipEventKind::REQUEST_WITHDRAWN {
            let body = decode_selected::<RelationshipRequestWithdrawn>(&self.event_body)?;
            self.validate_nested_peer(body.peer_account)?;
            self.validate_parent_reference(body.requested_event_id)
        } else if self.event_kind == RelationshipEventKind::CONTACT_REMOVED {
            let body = decode_selected::<RelationshipContactRemoved>(&self.event_body)?;
            self.validate_nested_peer(body.peer_account)?;
            self.validate_parent_reference(body.accepted_event_id)
        } else if self.event_kind.code().is_multiple_of(2) {
            // An unknown even kind (P-FORWARD-COMPAT): the signed event stays a lane link,
            // counted and chained, whose opaque body has no effect here.
            Ok(())
        } else {
            // An unknown odd kind is one this build must refuse, never skip.
            Err(RelationshipShapeError::Unknown(self.event_kind.code()))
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

impl RelationshipEventUnsigned {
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

impl SignedRelationshipEvent {
    /// Validates canonical ids and event shape, but not signature authority.
    ///
    /// Callers must verify the signature and manifest/governance authorization
    /// before treating this event as relationship authority.
    pub fn validate_integrity(&self) -> Result<(), RelationshipShapeError> {
        self.unsigned.validate_integrity()
    }
}

impl RelationshipLaneProof {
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
    body: &RelationshipEventIdBody,
) -> Result<RelationshipEventId, CanonicalWireError> {
    let canonical = encode_canonical_body(body)?;
    Ok(RelationshipEventId::from_bytes(blake3::derive_key(
        IdentifierDomain::RelationshipEvent.as_str(),
        &canonical,
    )))
}

fn decode_selected<T: CanonicalBody>(
    bytes: &RelationshipEventBody,
) -> Result<T, RelationshipShapeError> {
    decode_canonical_body(bytes.as_slice()).map_err(|_| RelationshipShapeError::InvalidEventBody)
}

fn is_strictly_sorted<T: Ord>(values: &[T]) -> bool {
    values.windows(2).all(|pair| pair[0] < pair[1])
}

fn event_sort_key(event: &SignedRelationshipEvent) -> (u32, RelationshipEventId) {
    (event.unsigned.id_body.lane_seq, event.unsigned.event_id)
}

fn lane_selector(event: &SignedRelationshipEvent) -> (AccountId, DeviceId, u32, AccountId) {
    let body = &event.unsigned.id_body;
    (
        body.account_id,
        body.author_device_id,
        body.author_device_generation,
        body.peer_account,
    )
}

const RELATIONSHIP_LANE_EVENTS_U32: u32 = RELATIONSHIP_LANE_EVENTS as u32;
const RELATIONSHIP_LANE_EVENTS_PLUS_ONE: u32 = RELATIONSHIP_LANE_EVENTS_U32 + 1;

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
    #[error("relationship event kind {0} needs a newer app")]
    Unknown(u16),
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

impl RelationshipShapeError {
    /// The codec's view: a kind this build does not know becomes an unknown part, so a caller
    /// can tell "needs a newer app" apart from a malformed event.
    fn canonical(self) -> CanonicalShapeError {
        match self {
            Self::Unknown(code) => CanonicalShapeError::unknown(code),
            _ => CanonicalShapeError::new("invalid relationship event"),
        }
    }
}

canonical_body!(
    RelationshipContactAccepted,
    "relationship-contact-accepted-v1",
    RELATIONSHIP_EVENT_BODY_BYTES;
    ext = crate::limits::SMALL_EXTENSION_BYTES
);
canonical_body!(
    RelationshipRequestWithdrawn,
    "relationship-request-withdrawn-v1",
    RELATIONSHIP_EVENT_BODY_BYTES;
    ext = crate::limits::SMALL_EXTENSION_BYTES
);
canonical_body!(
    RelationshipContactRemoved,
    "relationship-contact-removed-v1",
    RELATIONSHIP_EVENT_BODY_BYTES;
    ext = crate::limits::SMALL_EXTENSION_BYTES
);
canonical_body!(
    RelationshipEventIdBody,
    "relationship-event-id-body-v1",
    SIGNED_RELATIONSHIP_EVENT_BYTES,
    RelationshipEventIdBody::validate_shape => RelationshipShapeError::canonical;
    ext = crate::limits::SMALL_EXTENSION_BYTES
);
canonical_body!(
    RelationshipEventUnsigned,
    "relationship-event-unsigned-v1",
    SIGNED_RELATIONSHIP_EVENT_BYTES,
    RelationshipEventUnsigned::validate_integrity => RelationshipShapeError::canonical;
    forward_ext = id_body, crate::limits::SMALL_EXTENSION_BYTES
);
canonical_body!(
    SignedRelationshipEvent,
    "signed-relationship-event-v1",
    SIGNED_RELATIONSHIP_EVENT_BYTES,
    SignedRelationshipEvent::validate_integrity => RelationshipShapeError::canonical;
    nested = |value: &SignedRelationshipEvent| crate::codec::validate_nested_body(&value.unsigned)
);
canonical_body!(
    RelationshipLaneProof,
    "relationship-lane-proof-v1",
    RELATIONSHIP_LANE_PROOF_BYTES,
    RelationshipLaneProof::validate_shape => RelationshipShapeError::canonical;
    nested = |value: &RelationshipLaneProof| {
for nested_0 in value.events.as_slice() {
crate::codec::validate_nested_body(nested_0)?;
}
Ok(())
}
);

#[cfg(test)]
mod unknown_ext_tests {
    use crate::{
        codec::{
            CanonicalWireError, OpaqueExtensions, UnknownPart, decode_canonical_body,
            encode_canonical_body,
        },
        ids::{AccountId, DeviceId, ManifestId},
        wire::{Ed25519Signature, RelationshipEventKind, WireVersion},
    };

    use super::{
        RelationshipEventIdBody, RelationshipEventUnsigned, RelationshipLaneProof,
        SignedRelationshipEvent, derive_relationship_event_id,
    };

    fn event(ext: OpaqueExtensions) -> SignedRelationshipEvent {
        let id_body = RelationshipEventIdBody {
            version: WireVersion::new(),
            account_id: AccountId::from_bytes([1; 32]),
            peer_account: AccountId::from_bytes([2; 32]),
            author_device_id: DeviceId::from_bytes([3; 32]),
            author_device_generation: 1,
            author_manifest_id: ManifestId::from_bytes([4; 32]),
            lane_seq: 1,
            previous_event_id: None,
            causal_parents: crate::bounded::BoundedVec::new(Vec::new()).unwrap(),
            created_at_ms: 5,
            event_kind: RelationshipEventKind::from_code(6).unwrap(),
            event_body: crate::bounded::BoundedBytes::new(Vec::new()).unwrap(),
            ext,
        };
        SignedRelationshipEvent {
            version: WireVersion::new(),
            unsigned: RelationshipEventUnsigned {
                version: WireVersion::new(),
                event_id: derive_relationship_event_id(&id_body).unwrap(),
                id_body,
            },
            device_signature: Ed25519Signature::from_bytes([6; 64]),
        }
    }

    fn even_ext() -> OpaqueExtensions {
        let mut ext = OpaqueExtensions::empty();
        ext.unknown.push(4, vec![7; 5]);
        ext
    }

    /// The encoder refuses to produce an unknown critical field, as it should; a later build's
    /// bytes are simulated by relabelling the ignoble field 4 as critical field 3.
    fn critical_event_bytes() -> Vec<u8> {
        let mut bytes = encode_canonical_body(&event(even_ext())).unwrap();
        let entry = [4, 5, 7, 7, 7, 7, 7];
        let offset = bytes
            .windows(entry.len())
            .position(|window| window == entry)
            .expect("the even extension entry is in the event bytes");
        bytes[offset] = 3;
        bytes
    }

    #[test]
    fn an_event_with_an_unknown_critical_field_is_reported_unknown() {
        let bytes = critical_event_bytes();
        assert!(matches!(
            decode_canonical_body::<SignedRelationshipEvent>(&bytes),
            Err(CanonicalWireError::Unknown(UnknownPart::CriticalField(3)))
        ));
    }

    #[test]
    fn an_event_with_an_unknown_ignorable_field_keeps_it() {
        let base = event(OpaqueExtensions::empty());
        let kept = event(even_ext());
        assert_ne!(kept.unsigned.event_id, base.unsigned.event_id);
        let bytes = encode_canonical_body(&kept).unwrap();
        let decoded = decode_canonical_body::<SignedRelationshipEvent>(&bytes).unwrap();
        assert_eq!(encode_canonical_body(&decoded).unwrap(), bytes);
        assert_eq!(
            decoded
                .unsigned
                .id_body
                .ext
                .unknown
                .iter()
                .collect::<Vec<_>>(),
            [(4, [7_u8; 5].as_slice())]
        );
    }

    #[test]
    fn a_lane_proof_with_an_unknown_critical_event_field_fails_as_a_whole() {
        let event = event(even_ext());
        let proof = RelationshipLaneProof {
            version: WireVersion::new(),
            target_event_id: event.unsigned.event_id,
            events: crate::bounded::BoundedVec::new(vec![event]).unwrap(),
        };
        let mut bytes = encode_canonical_body(&proof).unwrap();
        let entry = [4, 5, 7, 7, 7, 7, 7];
        let offset = bytes
            .windows(entry.len())
            .position(|window| window == entry)
            .expect("the even extension entry is in the proof bytes");
        bytes[offset] = 3;
        assert!(matches!(
            decode_canonical_body::<RelationshipLaneProof>(&bytes),
            Err(CanonicalWireError::Unknown(UnknownPart::CriticalField(3)))
        ));
    }

    #[test]
    fn a_lane_proof_with_an_unknown_ignorable_event_field_keeps_it() {
        let event = event(even_ext());
        let proof = RelationshipLaneProof {
            version: WireVersion::new(),
            target_event_id: event.unsigned.event_id,
            events: crate::bounded::BoundedVec::new(vec![event]).unwrap(),
        };
        let bytes = encode_canonical_body(&proof).unwrap();
        let decoded = decode_canonical_body::<RelationshipLaneProof>(&bytes).unwrap();
        assert_eq!(encode_canonical_body(&decoded).unwrap(), bytes);
        assert_eq!(decoded.events.as_slice().len(), 1);
        assert_eq!(
            decoded.events.as_slice()[0]
                .unsigned
                .id_body
                .ext
                .unknown
                .iter()
                .collect::<Vec<_>>(),
            [(4, [7_u8; 5].as_slice())]
        );
    }
}
