//! Current decision payloads bind signed lane actions, exact request identity and return-card direction.
#![deny(missing_docs, warnings)]
use super::*;
use crate::{
    codec::{decode_canonical_body, encode_canonical_body, extensions},
    ids::{AccountId, FriendRequestId},
    limits::{
        INLINE_HUB_CARD_BYTES, INLINE_PLAINTEXT_PAYLOAD_BYTES, SIGNED_RELATIONSHIP_EVENT_BYTES,
    },
    relationship::{
        RelationshipContactAccepted, RelationshipContactRemoved, RelationshipLaneEvents,
        RelationshipRequestWithdrawn, SignedRelationshipEvent,
    },
    relationship_proof::RelationshipLaneProofCarrier,
    wire::{FriendDecisionKind, RelationshipEventKind},
};

/// The most own-account history events a re-sync acceptance carries.
pub const FRIEND_DECISION_HISTORY_EVENTS: usize = 32;
/// The decision extension cap: the history at its largest, framing included.
pub const FRIEND_DECISION_EXTENSION_BYTES: usize =
    FRIEND_DECISION_HISTORY_EVENTS * SIGNED_RELATIONSHIP_EVENT_BYTES + 64;

extensions! {
    /// A friend decision payload's extension region (P-FORWARD-COMPAT). Every field is
    /// ignorable.
    pub struct FriendDecisionPayloadExt {
        /// Test round 2026-10-15 #32: in a re-sync acceptance only, the requester account's
        /// own older relationship events the friend holds for this friendship, for a device of
        /// it restored with no sibling and no backup. The requester verifies them against its
        /// own governance as it verifies a sibling's.
        2 => history: RelationshipLaneEvents,
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
/// Decrypted decision content tied to a signed relationship lane target.
pub struct FriendDecisionPayload {
    /// Current wire family.
    pub version: WireVersion,
    /// Exact logical request acted on by the selected event.
    pub request_id: FriendRequestId,
    /// Accepted, withdrawn or removed action.
    pub decision_kind: FriendDecisionKind,
    /// Authenticated lane event proof selecting the decision.
    pub proof: RelationshipLaneProofCarrier,
    /// Sender-signed current live route returned to the friend.
    pub return_hub_card: HubCard,
    /// Bounded future fields retained exactly.
    pub ext: FriendDecisionPayloadExt,
}

impl FriendDecisionPayload {
    /// Rejects mismatched decision kinds, selected bodies and request identities.
    pub fn validate_shape(&self) -> Result<(), FriendPayloadError> {
        let target = validate_common(&self.proof, &self.return_hub_card)?;
        let body = &target.unsigned.id_body;
        if self.decision_kind == FriendDecisionKind::ACCEPTED {
            if body.event_kind != RelationshipEventKind::CONTACT_ACCEPTED {
                return Err(FriendPayloadError::EventKindMismatch);
            }
            let selected =
                decode_canonical_body::<RelationshipContactAccepted>(body.event_body.as_slice())
                    .map_err(|_| FriendPayloadError::InvalidSelectedEvent)?;
            if selected.request_id != self.request_id {
                return Err(FriendPayloadError::RequestIdMismatch);
            }
        } else if self.decision_kind == FriendDecisionKind::WITHDRAWN {
            if body.event_kind != RelationshipEventKind::REQUEST_WITHDRAWN {
                return Err(FriendPayloadError::EventKindMismatch);
            }
            let selected =
                decode_canonical_body::<RelationshipRequestWithdrawn>(body.event_body.as_slice())
                    .map_err(|_| FriendPayloadError::InvalidSelectedEvent)?;
            if selected.request_id != self.request_id {
                return Err(FriendPayloadError::RequestIdMismatch);
            }
        } else if self.decision_kind == FriendDecisionKind::REMOVED {
            if body.event_kind != RelationshipEventKind::CONTACT_REMOVED {
                return Err(FriendPayloadError::EventKindMismatch);
            }
            let selected =
                decode_canonical_body::<RelationshipContactRemoved>(body.event_body.as_slice())
                    .map_err(|_| FriendPayloadError::InvalidSelectedEvent)?;
            if selected.request_id != self.request_id {
                return Err(FriendPayloadError::RequestIdMismatch);
            }
        } else {
            return Err(FriendPayloadError::UnknownDecisionKind);
        }
        Ok(())
    }

    /// Additionally binds both event and return card to the expected account direction.
    pub fn validate_for_accounts(
        &self,
        sender: AccountId,
        receiver: AccountId,
    ) -> Result<(), FriendPayloadError> {
        self.validate_shape()?;
        validate_accounts(
            self.target_event()?,
            &self.return_hub_card,
            sender,
            receiver,
        )
    }

    /// Returns the exact selected signed event, refusing a missing or ambiguous proof.
    pub fn target_event(&self) -> Result<&SignedRelationshipEvent, FriendPayloadError> {
        selected_target(&self.proof)
    }
}

fn validate_common<'a>(
    proof: &'a RelationshipLaneProofCarrier,
    card: &HubCard,
) -> Result<&'a SignedRelationshipEvent, FriendPayloadError> {
    let target = selected_target(proof)?;
    let card_bytes = encode_canonical_body(card).map_err(|_| FriendPayloadError::InvalidHubCard)?;
    if card_bytes.len() > INLINE_HUB_CARD_BYTES {
        return Err(FriendPayloadError::HubCardTooLarge);
    }
    Ok(target)
}

fn selected_target(
    proof: &RelationshipLaneProofCarrier,
) -> Result<&SignedRelationshipEvent, FriendPayloadError> {
    proof
        .validate_shape()
        .map_err(|_| FriendPayloadError::InvalidProof)?;
    let target_id = proof
        .target_event_id()
        .map_err(|_| FriendPayloadError::InvalidProof)?;
    let events = proof
        .active
        .as_ref()
        .map(|active| active.events.as_slice())
        .or_else(|| proof.frozen.as_ref().map(|frozen| frozen.events.as_slice()))
        .ok_or(FriendPayloadError::InvalidProof)?;
    events
        .iter()
        .find(|event| event.unsigned.event_id == target_id)
        .ok_or(FriendPayloadError::InvalidProof)
}

fn validate_accounts(
    target: &SignedRelationshipEvent,
    card: &HubCard,
    sender: AccountId,
    receiver: AccountId,
) -> Result<(), FriendPayloadError> {
    let body = &target.unsigned.id_body;
    if body.account_id != sender
        || body.peer_account != receiver
        || card.unsigned.account_id != sender
    {
        return Err(FriendPayloadError::AccountMismatch);
    }
    Ok(())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
/// Invalid decrypted friend-control bindings; none grants contact consent.
pub enum FriendPayloadError {
    #[error("friend decision kind is unknown to this build")]
    /// A newer peer's decision kind, which this build never acts on.
    UnknownDecisionKind,
    #[error("friend payload has an invalid relationship proof")]
    /// The selected event proof is absent or invalid.
    InvalidProof,
    #[error("friend payload target event kind does not match its action")]
    /// The selected lane action differs from the decision.
    EventKindMismatch,
    #[error("friend payload target selected body is invalid")]
    /// The selected event body is malformed.
    InvalidSelectedEvent,
    #[error("friend request id differs from the target event")]
    /// Logical request identities differ.
    RequestIdMismatch,
    #[error("friend return HubCard is invalid")]
    /// The return card is malformed.
    InvalidHubCard,
    #[error("friend inline HubCard exceeds 64 KiB")]
    /// The inline return card exceeds its byte cap.
    HubCardTooLarge,
    #[error("friend target event or return card account direction is invalid")]
    /// The event or return card names another account direction.
    AccountMismatch,
}

impl private::Sealed for FriendDecisionPayload {}
impl CanonicalBody for FriendDecisionPayload {
    fn validate_nested_regions(&self) -> Result<(), crate::codec::CanonicalWireError> {
        let value = self;
        crate::codec::validate_nested_body(&value.proof)?;
        crate::codec::validate_nested_body(&value.return_hub_card)?;
        Ok(())
    }

    const BODY_NAME: &'static str = "friend-decision-payload-v1";
    /// bound: object -- the size of one item; nothing accumulates.
    const MAX_BODY_BYTES: usize = INLINE_PLAINTEXT_PAYLOAD_BYTES;
    /// bound: object -- the size of one item; nothing accumulates.
    const MAX_EXTENSION_BYTES: usize = FRIEND_DECISION_EXTENSION_BYTES;

    fn extensions(&self) -> Option<&dyn ExtensionRegion> {
        Some(&self.ext)
    }

    fn validate_shape(&self) -> Result<(), CanonicalShapeError> {
        if !self.decision_kind.is_known() {
            return Err(CanonicalShapeError::unknown(self.decision_kind.code()));
        }
        FriendDecisionPayload::validate_shape(self)
            .map_err(|_| CanonicalShapeError::new("invalid friend-decision-payload-v1"))
    }
}

#[cfg(test)]
mod decision_extension_tests {
    use super::*;

    /// The re-sync history field is ignorable: a reader that does not know it keeps it as an
    /// unknown even field and decodes the payload (decision 2026-10-18, after v1 too).
    #[test]
    fn the_history_field_is_ignorable_by_a_reader_without_it() {
        let region = FriendDecisionPayloadExt {
            history: Some(RelationshipLaneEvents::new(Vec::new()).unwrap()),
            ..Default::default()
        };
        let bytes = postcard::to_allocvec(&region).unwrap();
        let older: crate::codec::OpaqueExtensions = postcard::from_bytes(&bytes).unwrap();
        assert_eq!(older.unknown.len(), 1);
        assert_eq!(older.unknown.critical(), None);
    }
}
