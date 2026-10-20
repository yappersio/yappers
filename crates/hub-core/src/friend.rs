//! Canonical friendship carriers and decrypted payloads bound to relationship lane proof.

use crate::codec::canonical_body;
use serde::{Deserialize, Serialize};

use crate::{
    audio::is_audio_control_content_type,
    bounded::{BoundedBytes, BoundedString},
    codec::{
        CanonicalBody, CanonicalShapeError, ExtensionRegion, WireBody, decode_canonical_body,
        encode_canonical_body, extensions, private,
    },
    content::{CONTENT_OFFER_CONTENT_TYPE, CONTENT_VERIFIED_RECEIPT_CONTENT_TYPE},
    hub_card::HubCard,
    ids::{AccountId, FriendRequestId},
    limits::{
        DISPLAY_NAME_BYTES, FRIEND_DECISION_BODY_BYTES, FRIEND_REQUEST_BODY_BYTES,
        FRIEND_SMALL_AVATAR_BYTES, INLINE_HUB_CARD_BYTES, INLINE_PLAINTEXT_PAYLOAD_BYTES,
        PACKET_BODY_BYTES, RECEIPT_CARRIER_BODY_BYTES, SIGNED_RELATIONSHIP_EVENT_BYTES,
        SMALL_EXTENSION_BYTES,
    },
    manifest_authority::derive_receipt_authority_subject_id,
    message::MessageType,
    packet::PacketEnvelope,
    profile_avatar::inspect_request_preview,
    receipt::Receipt,
    relationship::{
        RelationshipContactAccepted, RelationshipContactRemoved, RelationshipContactRequested,
        RelationshipLaneEvents, RelationshipRequestWithdrawn, SignedRelationshipEvent,
    },
    relationship_proof::RelationshipLaneProofCarrier,
    request_work::RequestWork,
    sender_authority::{ArtifactAuthorityCarrier, ArtifactSubject},
    stream::is_stream_control_content_type,
    wire::{FriendDecisionKind, PacketKind, PayloadClass, RelationshipEventKind, WireVersion},
};

pub const FRIEND_REQUEST_CONTENT_TYPE: &str = "application/vnd.hub.friend-request.v1";
pub const FRIEND_DECISION_CONTENT_TYPE: &str = "application/vnd.hub.friend-decision.v1";

/// Friend-packet content types of retired protocols, reserved: every build refuses a packet naming
/// one as invalid, never parks it as a newer build's unknown content, and no protocol takes one
/// again. The content-offer protocol's offers, provider claims and verified receipts, then the
/// legacy room invite and join.
pub const RETIRED_FRIEND_CONTENT_TYPES: [&str; 6] = [
    CONTENT_OFFER_CONTENT_TYPE,
    "application/vnd.hub.content-provider-claim.v1",
    CONTENT_VERIFIED_RECEIPT_CONTENT_TYPE,
    "application/vnd.hub.room-invite.v1",
    "application/vnd.hub.room-join-request.v1",
    "application/vnd.hub.room-join-granted.v1",
];

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct FriendRequestBody {
    pub version: WireVersion,
    pub authority: ArtifactAuthorityCarrier,
    pub packet: PacketEnvelope,
    pub ext: crate::codec::OpaqueExtensions,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct FriendDecisionBody {
    pub version: WireVersion,
    pub authority: ArtifactAuthorityCarrier,
    pub packet: PacketEnvelope,
    pub ext: crate::codec::OpaqueExtensions,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct FriendPacketBody {
    pub version: WireVersion,
    pub authority: ArtifactAuthorityCarrier,
    pub packet: PacketEnvelope,
    pub ext: crate::codec::OpaqueExtensions,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReceiptBody {
    pub version: WireVersion,
    pub authority: ArtifactAuthorityCarrier,
    pub receipt: Receipt,
}

pub type FriendDisplayName = BoundedString<DISPLAY_NAME_BYTES>;
/// A friend request's preview of its sender's photo, a thumbnail
/// (`crate::profile_avatar::inspect_request_preview`).
pub type FriendSmallAvatar = BoundedBytes<FRIEND_SMALL_AVATAR_BYTES>;

extensions! {
    /// A friend request payload's extension region (P-FORWARD-COMPAT). Every field is
    /// ignorable.
    pub struct FriendRequestPayloadExt {
        /// Backlog item 7h: the proof of work the recipient's published difficulty asked of a
        /// stranger, bound to the sender and recipient accounts (`hub_crypto::work`).
        2 => work: RequestWork,
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct FriendRequestPayload {
    pub version: WireVersion,
    pub request_id: FriendRequestId,
    pub proof: RelationshipLaneProofCarrier,
    pub return_hub_card: HubCard,
    pub display_name: FriendDisplayName,
    pub small_avatar: Option<FriendSmallAvatar>,
    pub ext: FriendRequestPayloadExt,
}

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
pub struct FriendDecisionPayload {
    pub version: WireVersion,
    pub request_id: FriendRequestId,
    pub decision_kind: FriendDecisionKind,
    pub proof: RelationshipLaneProofCarrier,
    pub return_hub_card: HubCard,
    pub ext: FriendDecisionPayloadExt,
}

impl FriendRequestBody {
    pub fn validate_immutable_shape(&self) -> Result<(), FriendCarrierError> {
        validate_sender_packet(
            self.version,
            &self.packet,
            PacketKind::FRIEND_REQUEST,
            Some(FRIEND_REQUEST_CONTENT_TYPE),
            PayloadClass::INLINE,
        )
    }

    pub fn validate_shape(&self) -> Result<(), FriendCarrierError> {
        self.validate_immutable_shape()?;
        validate_sender_authority(&self.authority, &self.packet)
    }
}

impl FriendDecisionBody {
    pub fn validate_immutable_shape(&self) -> Result<(), FriendCarrierError> {
        validate_sender_packet(
            self.version,
            &self.packet,
            PacketKind::FRIEND_DECISION,
            Some(FRIEND_DECISION_CONTENT_TYPE),
            PayloadClass::INLINE,
        )
    }

    pub fn validate_shape(&self) -> Result<(), FriendCarrierError> {
        self.validate_immutable_shape()?;
        validate_sender_authority(&self.authority, &self.packet)
    }
}

impl FriendPacketBody {
    pub fn validate_immutable_shape(&self) -> Result<(), FriendCarrierError> {
        let payload_class = if self.packet.content_type.as_str() == CONTENT_OFFER_CONTENT_TYPE {
            PayloadClass::CONTENT_REF
        } else if is_stream_control_content_type(self.packet.content_type.as_str())
            || is_audio_control_content_type(self.packet.content_type.as_str())
        {
            PayloadClass::SESSION_CONTROL
        } else {
            PayloadClass::INLINE
        };
        validate_sender_packet(
            self.version,
            &self.packet,
            PacketKind::GENERIC,
            None,
            payload_class,
        )
    }

    pub fn validate_shape(&self) -> Result<(), FriendCarrierError> {
        self.validate_immutable_shape()?;
        validate_sender_authority(&self.authority, &self.packet)
    }
}

impl ReceiptBody {
    pub fn validate_shape(&self) -> Result<(), FriendCarrierError> {
        self.receipt
            .validate_shape()
            .map_err(|_| FriendCarrierError::InvalidReceipt)?;
        let receipt = &self.receipt.unsigned;
        self.authority
            .validate_shape()
            .map_err(|_| FriendCarrierError::InvalidManifestAuthority)?;
        let commitment = &self.authority.evidence.as_slice()
            [usize::from(self.authority.historical_evidence_ref)]
        .commitment;
        if self.authority.subject
            != ArtifactSubject::receipt(
                derive_receipt_authority_subject_id(&self.receipt)
                    .map_err(|_| FriendCarrierError::InvalidManifestAuthority)?,
            )
            || commitment.target_manifest_id != receipt.recipient_manifest_id
            || commitment.account_id != receipt.receiver_account
        {
            return Err(FriendCarrierError::ManifestMismatch);
        }
        Ok(())
    }
}

fn validate_sender_packet(
    version: WireVersion,
    packet: &PacketEnvelope,
    expected_kind: PacketKind,
    expected_content_type: Option<&str>,
    expected_payload_class: PayloadClass,
) -> Result<(), FriendCarrierError> {
    packet
        .validate_integrity()
        .map_err(|_| FriendCarrierError::InvalidPacket)?;
    if version != WireVersion::new()
        || packet.kind != expected_kind
        || packet.payload_class != expected_payload_class
        || packet.schema_version != 1
        || expected_content_type.is_some_and(|expected| packet.content_type.as_str() != expected)
    {
        return Err(FriendCarrierError::PacketRoleMismatch);
    }
    Ok(())
}

fn validate_sender_authority(
    authority: &ArtifactAuthorityCarrier,
    packet: &PacketEnvelope,
) -> Result<(), FriendCarrierError> {
    authority
        .validate_shape()
        .map_err(|_| FriendCarrierError::InvalidManifestAuthority)?;
    let commitment =
        &authority.evidence.as_slice()[usize::from(authority.historical_evidence_ref)].commitment;
    if authority.subject != ArtifactSubject::packet(packet.packet_id)
        || commitment.target_manifest_id != packet.sender_manifest_id
        || commitment.account_id != packet.from_account
    {
        return Err(FriendCarrierError::ManifestMismatch);
    }
    Ok(())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum FriendCarrierError {
    #[error("friend carrier packet is invalid")]
    InvalidPacket,
    #[error("friend carrier packet role, schema, class, or content type is invalid")]
    PacketRoleMismatch,
    #[error("friend carrier manifest authority is invalid")]
    InvalidManifestAuthority,
    #[error("friend carrier manifest does not match its packet or receipt")]
    ManifestMismatch,
    #[error("friend carrier device is not active")]
    DeviceNotActive,
    #[error("friend carrier device generation mismatches its manifest")]
    GenerationMismatch,
    #[error("receipt carrier contains an invalid receipt")]
    InvalidReceipt,
}

impl FriendRequestPayload {
    pub fn validate_shape(&self) -> Result<(), FriendPayloadError> {
        let target = validate_common(&self.proof, &self.return_hub_card)?;
        if target.unsigned.id_body.event_kind != RelationshipEventKind::CONTACT_REQUESTED {
            return Err(FriendPayloadError::EventKindMismatch);
        }
        let selected = decode_canonical_body::<RelationshipContactRequested>(
            target.unsigned.id_body.event_body.as_slice(),
        )
        .map_err(|_| FriendPayloadError::InvalidSelectedEvent)?;
        if selected.request_id != self.request_id {
            return Err(FriendPayloadError::RequestIdMismatch);
        }
        if selected.display_name != self.display_name
            || selected.avatar_included != self.small_avatar.is_some()
        {
            return Err(FriendPayloadError::ProfilePreviewMismatch);
        }
        if self
            .small_avatar
            .as_ref()
            .is_some_and(|preview| inspect_request_preview(preview.as_slice()).is_err())
        {
            return Err(FriendPayloadError::InvalidProfilePreview);
        }
        Ok(())
    }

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

    pub fn target_event(&self) -> Result<&SignedRelationshipEvent, FriendPayloadError> {
        selected_target(&self.proof)
    }
}

impl FriendDecisionPayload {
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
        } else {
            if body.event_kind != RelationshipEventKind::CONTACT_REMOVED {
                return Err(FriendPayloadError::EventKindMismatch);
            }
            let selected =
                decode_canonical_body::<RelationshipContactRemoved>(body.event_body.as_slice())
                    .map_err(|_| FriendPayloadError::InvalidSelectedEvent)?;
            if selected.request_id != self.request_id {
                return Err(FriendPayloadError::RequestIdMismatch);
            }
        }
        Ok(())
    }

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
pub enum FriendPayloadError {
    #[error("friend payload has an invalid relationship proof")]
    InvalidProof,
    #[error("friend payload target event kind does not match its action")]
    EventKindMismatch,
    #[error("friend payload target selected body is invalid")]
    InvalidSelectedEvent,
    #[error("friend request id differs from the target event")]
    RequestIdMismatch,
    #[error("friend request profile preview differs from the signed target event")]
    ProfilePreviewMismatch,
    #[error("friend request photo preview is no still image within its bounds")]
    InvalidProfilePreview,
    #[error("friend return HubCard is invalid")]
    InvalidHubCard,
    #[error("friend inline HubCard exceeds 64 KiB")]
    HubCardTooLarge,
    #[error("friend target event or return card account direction is invalid")]
    AccountMismatch,
}

canonical_body!(
    FriendRequestBody,
    "friend-request-body-v1",
    FRIEND_REQUEST_BODY_BYTES,
    FriendRequestBody::validate_shape;
    ext = crate::limits::SMALL_EXTENSION_BYTES;
    nested = |value: &FriendRequestBody| {
crate::codec::validate_nested_body(&value.authority)?;
crate::codec::validate_nested_body(&value.packet)?;
Ok(())
};
    wire = MessageType::FriendRequest
);
canonical_body!(
    FriendDecisionBody,
    "friend-decision-body-v1",
    FRIEND_DECISION_BODY_BYTES,
    FriendDecisionBody::validate_shape;
    ext = crate::limits::SMALL_EXTENSION_BYTES;
    nested = |value: &FriendDecisionBody| {
crate::codec::validate_nested_body(&value.authority)?;
crate::codec::validate_nested_body(&value.packet)?;
Ok(())
};
    wire = MessageType::FriendDecision
);
canonical_body!(
    FriendPacketBody,
    "friend-packet-body-v1",
    PACKET_BODY_BYTES,
    FriendPacketBody::validate_shape;
    ext = crate::limits::SMALL_EXTENSION_BYTES;
    nested = |value: &FriendPacketBody| {
crate::codec::validate_nested_body(&value.authority)?;
crate::codec::validate_nested_body(&value.packet)?;
Ok(())
};
    wire = MessageType::Packet
);

// The receipt ends the carrier, so its extension region ends the carrier too.
impl private::Sealed for ReceiptBody {}
impl CanonicalBody for ReceiptBody {
    fn validate_nested_regions(&self) -> Result<(), crate::codec::CanonicalWireError> {
        let value = self;
        crate::codec::validate_nested_body(&value.authority)?;
        Ok(())
    }

    const BODY_NAME: &'static str = "receipt-body-v1";
    const MAX_BODY_BYTES: usize = RECEIPT_CARRIER_BODY_BYTES;
    const MAX_EXTENSION_BYTES: usize = SMALL_EXTENSION_BYTES;

    fn extensions(&self) -> Option<&dyn ExtensionRegion> {
        Some(&self.receipt.unsigned.ext)
    }

    fn validate_shape(&self) -> Result<(), CanonicalShapeError> {
        ReceiptBody::validate_shape(self)
            .map_err(|_| CanonicalShapeError::new("invalid receipt-body-v1"))
    }
}
impl WireBody for ReceiptBody {
    const MESSAGE_TYPE: MessageType = MessageType::Receipt;
}

// The extension region ends the payload; a payload written before it existed reads as empty.
impl private::Sealed for FriendRequestPayload {}
impl CanonicalBody for FriendRequestPayload {
    fn validate_nested_regions(&self) -> Result<(), crate::codec::CanonicalWireError> {
        let value = self;
        crate::codec::validate_nested_body(&value.proof)?;
        crate::codec::validate_nested_body(&value.return_hub_card)?;
        Ok(())
    }

    const BODY_NAME: &'static str = "friend-request-payload-v1";
    const MAX_BODY_BYTES: usize = INLINE_PLAINTEXT_PAYLOAD_BYTES;
    const MAX_EXTENSION_BYTES: usize = SMALL_EXTENSION_BYTES;

    fn extensions(&self) -> Option<&dyn ExtensionRegion> {
        Some(&self.ext)
    }

    fn validate_shape(&self) -> Result<(), CanonicalShapeError> {
        FriendRequestPayload::validate_shape(self)
            .map_err(|_| CanonicalShapeError::new("invalid friend-request-payload-v1"))
    }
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
    const MAX_BODY_BYTES: usize = INLINE_PLAINTEXT_PAYLOAD_BYTES;
    const MAX_EXTENSION_BYTES: usize = FRIEND_DECISION_EXTENSION_BYTES;

    fn extensions(&self) -> Option<&dyn ExtensionRegion> {
        Some(&self.ext)
    }

    fn validate_shape(&self) -> Result<(), CanonicalShapeError> {
        FriendDecisionPayload::validate_shape(self)
            .map_err(|_| CanonicalShapeError::new("invalid friend-decision-payload-v1"))
    }
}

#[cfg(test)]
mod decision_extension_tests {
    use super::*;

    /// The re-sync history field is ignorable: a reader that does not know it keeps it as an
    /// unknown even field and decodes the payload (owner 2026-10-18, after v1 too).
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
