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

/// ADR 0065: the last event of a lane epoch. Its `previous_event_id` names the head the epoch
/// ends at; the first event of the next epoch names this event as a causal parent and starts at
/// sequence one. It changes no relationship state: the pair reduction reads it as a link.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RelationshipLaneClosed {
    pub version: WireVersion,
    pub peer_account: AccountId,
    pub ext: crate::codec::OpaqueExtensions,
}

/// ADR 0065: where an event sits among its lane's epochs. Epoch zero is never written: it is
/// the absent extension field, so each epoch has exactly one encoding.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RelationshipLaneEpoch {
    /// The lane epoch, at least one.
    pub epoch: u32,
    /// On the epoch's first event only: the closing event of the previous epoch, which is also
    /// one of the event's causal parents.
    pub opened_after: Option<RelationshipEventId>,
}

crate::codec::extensions! {
    /// ADR 0065: the relationship event-id extension fields this build knows. The lane epoch is
    /// field 1, critical (odd): a reader that does not know epochs refuses the event as "needs a
    /// newer app" instead of skipping it. Absent means epoch zero.
    pub struct RelationshipEventIdExtensions {
        1 => lane_epoch: RelationshipLaneEpoch,
        /// L11: the relationship incarnation the event belongs to -- the id of the fresh request
        /// node at the root of its request chain. Required on every event kind and critical
        /// (odd): the lane selector holds it, so an incarnation's lanes start afresh and a
        /// retired incarnation's records are found and deleted by it. The claim is taken as
        /// signed and never checked against the node it names, held or pruned; a wrong claim
        /// harms only its author.
        3 => incarnation: RelationshipEventId,
    }
}

impl RelationshipEventIdExtensions {
    /// The region of an event of `incarnation` in `epoch`; `opened_after` names the previous
    /// epoch's closing event on the epoch's first event. Epoch zero is the absent epoch field.
    #[must_use]
    pub fn at(
        incarnation: RelationshipEventId,
        epoch: u32,
        opened_after: Option<RelationshipEventId>,
    ) -> Self {
        Self {
            lane_epoch: (epoch != 0).then_some(RelationshipLaneEpoch {
                epoch,
                opened_after,
            }),
            incarnation: Some(incarnation),
            unknown: crate::codec::UnknownFields::default(),
        }
    }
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
    pub ext: RelationshipEventIdExtensions,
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
    /// L11: the relationship incarnation this event claims. Shape validation requires the
    /// field, so a validated event always has one; an unvalidated body without it reads as the
    /// all-zero id, which names no request node.
    #[must_use]
    pub fn incarnation(&self) -> RelationshipEventId {
        self.ext
            .incarnation
            .unwrap_or(RelationshipEventId::from_bytes([0; 32]))
    }

    /// ADR 0065: the lane epoch this event belongs to; the absent extension field is epoch zero.
    #[must_use]
    pub fn lane_epoch(&self) -> u32 {
        self.ext.lane_epoch.map_or(0, |epoch| epoch.epoch)
    }

    /// ADR 0065: the event's place in its lane, `(epoch, sequence)`: the order of one
    /// continuous lane history.
    #[must_use]
    pub fn lane_position(&self) -> (u32, u32) {
        (self.lane_epoch(), self.lane_seq)
    }

    /// The event this one follows in its lane: its previous event, or on the first event of a
    /// later epoch the closing event of the epoch before. `None` only for the lane's first event.
    #[must_use]
    pub fn lane_predecessor(&self) -> Option<RelationshipEventId> {
        self.previous_event_id
            .or_else(|| self.ext.lane_epoch.and_then(|epoch| epoch.opened_after))
    }

    /// ADR 0065: whether this event closes its lane epoch.
    #[must_use]
    pub fn closes_lane_epoch(&self) -> bool {
        self.event_kind == RelationshipEventKind::LANE_CLOSED
    }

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
        if self
            .ext
            .incarnation
            .is_none_or(|incarnation| incarnation.as_bytes() == &[0; 32])
        {
            return Err(RelationshipShapeError::MissingIncarnation);
        }
        self.validate_lane_epoch()?;
        self.validate_selected_body()
    }

    /// ADR 0065: epoch zero is the absent field; a later epoch's first event names the previous
    /// epoch's closing event, as a causal parent too, and no other event names one. A closing
    /// event follows at least one event of its epoch, and the epoch's last slot is kept for it,
    /// so a lane always has room to close and go on.
    fn validate_lane_epoch(&self) -> Result<(), RelationshipShapeError> {
        if let Some(epoch) = self.ext.lane_epoch {
            if epoch.epoch == 0 {
                return Err(RelationshipShapeError::InvalidLaneEpoch);
            }
            match (self.lane_seq, epoch.opened_after) {
                (1, Some(closing)) => self.validate_parent_reference(closing)?,
                (1, None) | (_, Some(_)) => {
                    return Err(RelationshipShapeError::MissingEpochOpening);
                }
                (_, None) => {}
            }
        }
        let closing = self.closes_lane_epoch();
        if (closing && self.lane_seq < 2)
            || (!closing && self.lane_seq == RELATIONSHIP_LANE_EVENTS_U32)
        {
            return Err(RelationshipShapeError::InvalidClosingPosition);
        }
        Ok(())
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
        } else if self.event_kind == RelationshipEventKind::LANE_CLOSED {
            let body = decode_selected::<RelationshipLaneClosed>(&self.event_body)?;
            self.validate_nested_peer(body.peer_account)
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
    /// ADR 0065: a proof carries the target's lane epoch. An event of a later epoch also
    /// carries, as its anchor, the closing event of the epoch before, which the epoch's first
    /// event names, and may carry the end of that epoch before the anchor (one unbroken chain
    /// up to it), so an event a holder missed near an epoch's end still reaches it with the next
    /// decisions, as within one epoch.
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
        let epoch = target.unsigned.id_body.lane_epoch();
        let manifest_id = target.unsigned.id_body.author_manifest_id;
        let in_tail = |event: &SignedRelationshipEvent| {
            epoch != 0 && event.unsigned.id_body.lane_epoch() == epoch - 1
        };
        let tail: Vec<_> = events.iter().filter(|event| in_tail(event)).collect();
        if !tail.is_empty() {
            // The tail is one chain ending at the epoch's closing event: walking back from it
            // reaches every tail event, and only the earliest may lack its predecessor.
            let anchors: Vec<_> = tail
                .iter()
                .filter(|event| event.unsigned.id_body.closes_lane_epoch())
                .collect();
            let [anchor] = anchors.as_slice() else {
                return Err(RelationshipShapeError::MixedLaneSelector);
            };
            let mut reached = 0;
            let mut current = Some(anchor.unsigned.event_id);
            while let Some(id) = current {
                let Some(event) = tail.iter().find(|event| event.unsigned.event_id == id) else {
                    break;
                };
                reached += 1;
                current = event.unsigned.id_body.previous_event_id;
                if let Some(previous) = current
                    && let Some(before) = tail
                        .iter()
                        .find(|event| event.unsigned.event_id == previous)
                    && !follows(&before.unsigned.id_body, &event.unsigned.id_body)
                {
                    return Err(RelationshipShapeError::InvalidPredecessorSequence);
                }
            }
            if reached != tail.len() {
                return Err(RelationshipShapeError::MissingPredecessor);
            }
        }

        for event in events {
            if lane_selector(event) != selector {
                return Err(RelationshipShapeError::MixedLaneSelector);
            }
            if in_tail(event) {
                continue;
            }
            let body = &event.unsigned.id_body;
            if body.lane_epoch() != epoch {
                return Err(RelationshipShapeError::MixedLaneSelector);
            }
            if body.author_manifest_id != manifest_id {
                return Err(RelationshipShapeError::ChangedAuthorizationAnchor);
            }
            if let Some(previous_id) = body.lane_predecessor() {
                let previous = events
                    .iter()
                    .find(|candidate| candidate.unsigned.event_id == previous_id)
                    .ok_or(RelationshipShapeError::MissingPredecessor)?;
                if !follows(&previous.unsigned.id_body, body) {
                    return Err(RelationshipShapeError::InvalidPredecessorSequence);
                }
            }
        }
        Ok(())
    }
}

/// ADR 0065: whether `next` may follow `previous` in one lane: the next sequence of the same
/// epoch after an event that does not close it, or the first event of the next epoch after the
/// closing event of the one before.
#[must_use]
pub fn follows(previous: &RelationshipEventIdBody, next: &RelationshipEventIdBody) -> bool {
    let (previous_epoch, previous_seq) = previous.lane_position();
    let (epoch, seq) = next.lane_position();
    if previous.closes_lane_epoch() {
        seq == 1 && previous_epoch.checked_add(1) == Some(epoch)
    } else {
        epoch == previous_epoch && previous_seq.checked_add(1) == Some(seq)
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

/// The order of one lane's events: `(epoch, sequence, event id)`.
#[must_use]
pub fn event_sort_key(event: &SignedRelationshipEvent) -> (u32, u32, RelationshipEventId) {
    let (epoch, seq) = event.unsigned.id_body.lane_position();
    (epoch, seq, event.unsigned.event_id)
}

fn lane_selector(
    event: &SignedRelationshipEvent,
) -> (AccountId, DeviceId, u32, AccountId, RelationshipEventId) {
    let body = &event.unsigned.id_body;
    (
        body.account_id,
        body.author_device_id,
        body.author_device_generation,
        body.peer_account,
        body.incarnation(),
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
    #[error("relationship event names no incarnation")]
    MissingIncarnation,
    #[error("relationship lane epoch zero must be the absent field")]
    InvalidLaneEpoch,
    #[error("a later lane epoch's first event, and only it, names the closing event before it")]
    MissingEpochOpening,
    #[error("a lane closing event follows an event of its epoch, and the last slot is its alone")]
    InvalidClosingPosition,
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
    #[error("relationship proof events must be strictly sorted by (epoch, lane_seq, event_id)")]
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
    RelationshipLaneClosed,
    "relationship-lane-closed-v1",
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
        codec::{CanonicalWireError, UnknownPart, decode_canonical_body, encode_canonical_body},
        ids::{AccountId, DeviceId, ManifestId},
        wire::{Ed25519Signature, RelationshipEventKind, WireVersion},
    };

    use super::{
        RelationshipEventIdBody, RelationshipEventIdExtensions, RelationshipEventUnsigned,
        RelationshipLaneProof, SignedRelationshipEvent, derive_relationship_event_id,
    };

    const INCARNATION: crate::ids::RelationshipEventId =
        crate::ids::RelationshipEventId::from_bytes([0x1c; 32]);

    fn event(ext: RelationshipEventIdExtensions) -> SignedRelationshipEvent {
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
            ext: RelationshipEventIdExtensions {
                incarnation: Some(INCARNATION),
                ..ext
            },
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

    fn even_ext() -> RelationshipEventIdExtensions {
        let mut ext = RelationshipEventIdExtensions::at(INCARNATION, 0, None);
        ext.unknown.push(4, vec![7; 5]);
        ext
    }

    /// The encoder refuses to produce an unknown critical field, as it should; a later build's
    /// bytes are simulated by relabelling the ignorable field 4 as critical field 5.
    fn critical_event_bytes() -> Vec<u8> {
        let mut bytes = encode_canonical_body(&event(even_ext())).unwrap();
        let entry = [4, 5, 7, 7, 7, 7, 7];
        let offset = bytes
            .windows(entry.len())
            .position(|window| window == entry)
            .expect("the even extension entry is in the event bytes");
        bytes[offset] = 5;
        bytes
    }

    #[test]
    fn an_event_with_an_unknown_critical_field_is_reported_unknown() {
        let bytes = critical_event_bytes();
        assert!(matches!(
            decode_canonical_body::<SignedRelationshipEvent>(&bytes),
            Err(CanonicalWireError::Unknown(UnknownPart::CriticalField(5)))
        ));
    }

    #[test]
    fn an_event_with_an_unknown_ignorable_field_keeps_it() {
        let base = event(RelationshipEventIdExtensions::at(INCARNATION, 0, None));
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
        bytes[offset] = 5;
        assert!(matches!(
            decode_canonical_body::<RelationshipLaneProof>(&bytes),
            Err(CanonicalWireError::Unknown(UnknownPart::CriticalField(5)))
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

    /// The same id body as an older build reads it: its extension region holds no known field.
    #[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
    struct OlderIdBody {
        version: WireVersion,
        account_id: AccountId,
        peer_account: AccountId,
        author_device_id: DeviceId,
        author_device_generation: u32,
        author_manifest_id: ManifestId,
        lane_seq: u32,
        previous_event_id: Option<crate::ids::RelationshipEventId>,
        causal_parents: super::RelationshipCausalParents,
        created_at_ms: u64,
        event_kind: RelationshipEventKind,
        event_body: super::RelationshipEventBody,
        ext: crate::codec::OpaqueExtensions,
    }

    impl crate::codec::private::Sealed for OlderIdBody {}
    impl crate::codec::CanonicalBody for OlderIdBody {
        const BODY_NAME: &'static str = "relationship-event-id-body-v1";
        const MAX_BODY_BYTES: usize = crate::limits::SIGNED_RELATIONSHIP_EVENT_BYTES;
        const MAX_EXTENSION_BYTES: usize = crate::limits::SMALL_EXTENSION_BYTES;
        fn extensions(&self) -> Option<&dyn crate::codec::ExtensionRegion> {
            Some(&self.ext)
        }
    }

    fn epoch_body(epoch: u32, lane_seq: u32) -> RelationshipEventIdBody {
        let mut body = event(RelationshipEventIdExtensions::at(INCARNATION, 0, None))
            .unsigned
            .id_body;
        let closing = crate::ids::RelationshipEventId::from_bytes([8; 32]);
        body.lane_seq = lane_seq;
        body.previous_event_id =
            (lane_seq > 1).then(|| crate::ids::RelationshipEventId::from_bytes([9; 32]));
        body.causal_parents = crate::bounded::BoundedVec::new(vec![closing]).unwrap();
        body.ext = RelationshipEventIdExtensions::at(
            INCARNATION,
            epoch,
            (lane_seq == 1).then_some(closing),
        );
        body
    }

    /// ADR 0065: the lane epoch is known field 1 and round-trips byte for byte.
    #[test]
    fn a_lane_epoch_round_trips_as_known_field_one() {
        let body = epoch_body(3, 1);
        let bytes = encode_canonical_body(&body).unwrap();
        let decoded = decode_canonical_body::<RelationshipEventIdBody>(&bytes).unwrap();
        assert_eq!(decoded, body);
        assert_eq!(decoded.lane_position(), (3, 1));
        assert_eq!(
            decoded.lane_predecessor(),
            Some(crate::ids::RelationshipEventId::from_bytes([8; 32]))
        );
        assert!(decoded.ext.unknown.is_empty());
        assert_eq!(encode_canonical_body(&decoded).unwrap(), bytes);
        // Epoch zero has one encoding: the absent region, the bytes of a body without epochs.
        let zero = event(RelationshipEventIdExtensions::at(INCARNATION, 0, None))
            .unsigned
            .id_body;
        assert_eq!(
            encode_canonical_body(&zero).unwrap(),
            encode_canonical_body(
                &event(RelationshipEventIdExtensions {
                    incarnation: Some(INCARNATION),
                    ..RelationshipEventIdExtensions::default()
                })
                .unsigned
                .id_body
            )
            .unwrap()
        );
    }

    /// ADR 0065: field 1 is critical, so a build that does not know epochs refuses the event as
    /// one that needs a newer app, never skipping it.
    #[test]
    fn an_older_reader_refuses_a_lane_epoch_as_critical() {
        let bytes = encode_canonical_body(&epoch_body(1, 2)).unwrap();
        assert!(matches!(
            decode_canonical_body::<OlderIdBody>(&bytes),
            Err(CanonicalWireError::Unknown(UnknownPart::CriticalField(1)))
        ));
    }

    /// ADR 0065: epoch zero is never written, a later epoch's first event names the closing
    /// event it continues (as a causal parent too), and no other event names one.
    #[test]
    fn lane_epoch_shapes_are_canonical() {
        use super::{RelationshipLaneEpoch, RelationshipShapeError};
        let mut zero = epoch_body(1, 2);
        zero.ext.lane_epoch = Some(RelationshipLaneEpoch {
            epoch: 0,
            opened_after: None,
        });
        assert_eq!(
            zero.validate_shape(),
            Err(RelationshipShapeError::InvalidLaneEpoch)
        );
        let mut unnamed = epoch_body(1, 1);
        unnamed.ext = RelationshipEventIdExtensions::at(INCARNATION, 1, None);
        assert_eq!(
            unnamed.validate_shape(),
            Err(RelationshipShapeError::MissingEpochOpening)
        );
        let mut not_parent = epoch_body(1, 1);
        not_parent.causal_parents = crate::bounded::BoundedVec::new(Vec::new()).unwrap();
        assert_eq!(
            not_parent.validate_shape(),
            Err(RelationshipShapeError::ReferencedEventNotCausalParent)
        );
        let mut later = epoch_body(1, 2);
        later.ext = RelationshipEventIdExtensions::at(
            INCARNATION,
            1,
            Some(crate::ids::RelationshipEventId::from_bytes([8; 32])),
        );
        assert_eq!(
            later.validate_shape(),
            Err(RelationshipShapeError::MissingEpochOpening)
        );
        // The last slot of an epoch is kept for its closing event.
        let mut last = epoch_body(0, 64);
        last.ext = RelationshipEventIdExtensions::at(INCARNATION, 0, None);
        assert_eq!(
            last.validate_shape(),
            Err(RelationshipShapeError::InvalidClosingPosition)
        );
    }
}
