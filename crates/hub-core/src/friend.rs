//! Canonical friendship carriers and decrypted payloads bound to relationship lane proof.

use serde::{Deserialize, Serialize};

use crate::{
    bounded::{BoundedBytes, BoundedString},
    codec::{
        CanonicalBodyV2, CanonicalShapeError, WireBodyV2, decode_canonical_body,
        encode_canonical_body, private,
    },
    hub_card::HubCardV1,
    ids::{AccountId, FriendRequestId},
    limits::{
        DISPLAY_NAME_BYTES, INLINE_PLAINTEXT_PAYLOAD_BYTES, V2_DEVICE_SYNC_BODY_BYTES,
        V2_FRIEND_REQUEST_BODY_BYTES, V2_INLINE_HUB_CARD_BYTES, V2_PACKET_BODY_BYTES,
        V2_RECEIPT_BODY_BYTES, V2_SMALL_AVATAR_BYTES,
    },
    manifest::{ManifestGovernanceProofV1, ManifestProofBytesV1},
    message::MessageTypeV2,
    packet::PacketEnvelopeV1,
    receipt::ReceiptV1,
    relationship::{
        RelationshipContactAcceptedV1, RelationshipContactRemovedV1,
        RelationshipContactRequestedV1, RelationshipRequestWithdrawnV1, SignedRelationshipEventV1,
    },
    relationship_proof::RelationshipLaneProofCarrierV2,
    wire::{
        FriendDecisionKind, PacketKindV1, PayloadClassV1, RelationshipEventKindV1, WireVersionV1,
    },
};

pub const FRIEND_REQUEST_CONTENT_TYPE: &str = "application/vnd.hub.friend-request.v1";
pub const FRIEND_DECISION_CONTENT_TYPE: &str = "application/vnd.hub.friend-decision.v1";

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct FriendRequestBody {
    pub version: WireVersionV1,
    pub sender_manifest_governance_proof: ManifestProofBytesV1,
    pub packet: PacketEnvelopeV1,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct FriendDecisionBody {
    pub version: WireVersionV1,
    pub sender_manifest_governance_proof: ManifestProofBytesV1,
    pub packet: PacketEnvelopeV1,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct FriendPacketBody {
    pub version: WireVersionV1,
    pub sender_manifest_governance_proof: ManifestProofBytesV1,
    pub packet: PacketEnvelopeV1,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReceiptBody {
    pub version: WireVersionV1,
    pub receiver_manifest_governance_proof: ManifestProofBytesV1,
    pub receipt: ReceiptV1,
}

pub type FriendDisplayName = BoundedString<DISPLAY_NAME_BYTES>;
pub type FriendSmallAvatar = BoundedBytes<V2_SMALL_AVATAR_BYTES>;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct FriendRequestPayload {
    pub version: WireVersionV1,
    pub request_id: FriendRequestId,
    pub proof: RelationshipLaneProofCarrierV2,
    pub return_hub_card: HubCardV1,
    pub display_name: FriendDisplayName,
    pub small_avatar: Option<FriendSmallAvatar>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct FriendDecisionPayload {
    pub version: WireVersionV1,
    pub request_id: FriendRequestId,
    pub decision_kind: FriendDecisionKind,
    pub proof: RelationshipLaneProofCarrierV2,
    pub return_hub_card: HubCardV1,
}

impl FriendRequestBody {
    pub fn validate_shape(&self) -> Result<(), FriendCarrierError> {
        validate_sender_body(
            &self.sender_manifest_governance_proof,
            &self.packet,
            PacketKindV1::FRIEND_REQUEST,
            Some(FRIEND_REQUEST_CONTENT_TYPE),
        )
    }
}

impl FriendDecisionBody {
    pub fn validate_shape(&self) -> Result<(), FriendCarrierError> {
        validate_sender_body(
            &self.sender_manifest_governance_proof,
            &self.packet,
            PacketKindV1::FRIEND_DECISION,
            Some(FRIEND_DECISION_CONTENT_TYPE),
        )
    }
}

impl FriendPacketBody {
    pub fn validate_shape(&self) -> Result<(), FriendCarrierError> {
        validate_sender_body(
            &self.sender_manifest_governance_proof,
            &self.packet,
            PacketKindV1::GENERIC,
            None,
        )
    }
}

impl ReceiptBody {
    pub fn validate_shape(&self) -> Result<(), FriendCarrierError> {
        self.receipt
            .validate_shape()
            .map_err(|_| FriendCarrierError::InvalidReceipt)?;
        let proof = decode_manifest_proof(&self.receiver_manifest_governance_proof)?;
        let receipt = &self.receipt.unsigned;
        if proof.manifest.manifest_id != receipt.recipient_manifest_id
            || proof.manifest.id_body.account_id != receipt.receiver_account
        {
            return Err(FriendCarrierError::ManifestMismatch);
        }
        let receiver = proof
            .manifest
            .id_body
            .active_devices
            .as_slice()
            .iter()
            .find(|entry| entry.device_id == receipt.receiving_device)
            .ok_or(FriendCarrierError::DeviceNotActive)?;
        if receiver.device_generation != receipt.receiving_device_generation {
            return Err(FriendCarrierError::GenerationMismatch);
        }
        Ok(())
    }
}

fn validate_sender_body(
    proof_bytes: &ManifestProofBytesV1,
    packet: &PacketEnvelopeV1,
    expected_kind: PacketKindV1,
    expected_content_type: Option<&str>,
) -> Result<(), FriendCarrierError> {
    packet
        .validate_integrity()
        .map_err(|_| FriendCarrierError::InvalidPacket)?;
    if packet.kind != expected_kind
        || packet.payload_class != PayloadClassV1::INLINE
        || packet.schema_version != 1
        || expected_content_type.is_some_and(|expected| packet.content_type.as_str() != expected)
    {
        return Err(FriendCarrierError::PacketRoleMismatch);
    }
    let proof = decode_manifest_proof(proof_bytes)?;
    if proof.manifest.manifest_id != packet.sender_manifest_id
        || proof.manifest.id_body.account_id != packet.from_account
    {
        return Err(FriendCarrierError::ManifestMismatch);
    }
    let sender = proof
        .manifest
        .id_body
        .active_devices
        .as_slice()
        .iter()
        .find(|entry| entry.device_id == packet.from_device)
        .ok_or(FriendCarrierError::DeviceNotActive)?;
    if sender.device_generation != packet.from_device_generation {
        return Err(FriendCarrierError::GenerationMismatch);
    }
    Ok(())
}

fn decode_manifest_proof(
    proof_bytes: &ManifestProofBytesV1,
) -> Result<ManifestGovernanceProofV1, FriendCarrierError> {
    decode_canonical_body(proof_bytes.as_slice())
        .map_err(|_| FriendCarrierError::InvalidManifestProof)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum FriendCarrierError {
    #[error("friend carrier packet is invalid")]
    InvalidPacket,
    #[error("friend carrier packet role, schema, class, or content type is invalid")]
    PacketRoleMismatch,
    #[error("friend carrier manifest proof is invalid")]
    InvalidManifestProof,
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
        if target.unsigned.id_body.event_kind != RelationshipEventKindV1::CONTACT_REQUESTED {
            return Err(FriendPayloadError::EventKindMismatch);
        }
        let selected = decode_canonical_body::<RelationshipContactRequestedV1>(
            target.unsigned.id_body.event_body.as_slice(),
        )
        .map_err(|_| FriendPayloadError::InvalidSelectedEvent)?;
        if selected.request_id != self.request_id {
            return Err(FriendPayloadError::RequestIdMismatch);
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

    pub fn target_event(&self) -> Result<&SignedRelationshipEventV1, FriendPayloadError> {
        selected_target(&self.proof)
    }
}

impl FriendDecisionPayload {
    pub fn validate_shape(&self) -> Result<(), FriendPayloadError> {
        let target = validate_common(&self.proof, &self.return_hub_card)?;
        let body = &target.unsigned.id_body;
        if self.decision_kind == FriendDecisionKind::ACCEPTED {
            if body.event_kind != RelationshipEventKindV1::CONTACT_ACCEPTED {
                return Err(FriendPayloadError::EventKindMismatch);
            }
            let selected =
                decode_canonical_body::<RelationshipContactAcceptedV1>(body.event_body.as_slice())
                    .map_err(|_| FriendPayloadError::InvalidSelectedEvent)?;
            if selected.request_id != self.request_id {
                return Err(FriendPayloadError::RequestIdMismatch);
            }
        } else if self.decision_kind == FriendDecisionKind::WITHDRAWN {
            if body.event_kind != RelationshipEventKindV1::REQUEST_WITHDRAWN {
                return Err(FriendPayloadError::EventKindMismatch);
            }
            let selected =
                decode_canonical_body::<RelationshipRequestWithdrawnV1>(body.event_body.as_slice())
                    .map_err(|_| FriendPayloadError::InvalidSelectedEvent)?;
            if selected.request_id != self.request_id {
                return Err(FriendPayloadError::RequestIdMismatch);
            }
        } else {
            if body.event_kind != RelationshipEventKindV1::CONTACT_REMOVED {
                return Err(FriendPayloadError::EventKindMismatch);
            }
            let selected =
                decode_canonical_body::<RelationshipContactRemovedV1>(body.event_body.as_slice())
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

    pub fn target_event(&self) -> Result<&SignedRelationshipEventV1, FriendPayloadError> {
        selected_target(&self.proof)
    }
}

fn validate_common<'a>(
    proof: &'a RelationshipLaneProofCarrierV2,
    card: &HubCardV1,
) -> Result<&'a SignedRelationshipEventV1, FriendPayloadError> {
    let target = selected_target(proof)?;
    let card_bytes = encode_canonical_body(card).map_err(|_| FriendPayloadError::InvalidHubCard)?;
    if card_bytes.len() > V2_INLINE_HUB_CARD_BYTES {
        return Err(FriendPayloadError::HubCardTooLarge);
    }
    Ok(target)
}

fn selected_target(
    proof: &RelationshipLaneProofCarrierV2,
) -> Result<&SignedRelationshipEventV1, FriendPayloadError> {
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
    target: &SignedRelationshipEventV1,
    card: &HubCardV1,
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
    #[error("friend return HubCard is invalid")]
    InvalidHubCard,
    #[error("friend inline HubCard exceeds 64 KiB")]
    HubCardTooLarge,
    #[error("friend target event or return card account direction is invalid")]
    AccountMismatch,
}

macro_rules! canonical_payload {
    ($type:ty, $name:literal, $validator:expr) => {
        impl private::SealedV2 for $type {}
        impl CanonicalBodyV2 for $type {
            const BODY_NAME: &'static str = $name;
            const MAX_BODY_BYTES: usize = INLINE_PLAINTEXT_PAYLOAD_BYTES;

            fn validate_shape(&self) -> Result<(), CanonicalShapeError> {
                ($validator)(self).map_err(|_| CanonicalShapeError::new(concat!("invalid ", $name)))
            }
        }
    };
}

macro_rules! canonical_outer {
    ($type:ty, $name:literal, $max:expr, $message:expr, $validator:expr) => {
        impl private::SealedV2 for $type {}
        impl CanonicalBodyV2 for $type {
            const BODY_NAME: &'static str = $name;
            const MAX_BODY_BYTES: usize = $max;

            fn validate_shape(&self) -> Result<(), CanonicalShapeError> {
                ($validator)(self).map_err(|_| CanonicalShapeError::new(concat!("invalid ", $name)))
            }
        }
        impl WireBodyV2 for $type {
            const MESSAGE_TYPE: MessageTypeV2 = $message;
        }
    };
}

canonical_outer!(
    FriendRequestBody,
    "friend-request-body-v1",
    V2_FRIEND_REQUEST_BODY_BYTES,
    MessageTypeV2::FriendRequest,
    FriendRequestBody::validate_shape
);
canonical_outer!(
    FriendDecisionBody,
    "friend-decision-body-v1",
    V2_DEVICE_SYNC_BODY_BYTES,
    MessageTypeV2::FriendDecision,
    FriendDecisionBody::validate_shape
);
canonical_outer!(
    FriendPacketBody,
    "friend-packet-body-v1",
    V2_PACKET_BODY_BYTES,
    MessageTypeV2::Packet,
    FriendPacketBody::validate_shape
);
canonical_outer!(
    ReceiptBody,
    "receipt-body-v1",
    V2_RECEIPT_BODY_BYTES,
    MessageTypeV2::Receipt,
    ReceiptBody::validate_shape
);

canonical_payload!(
    FriendRequestPayload,
    "friend-request-payload-v1",
    FriendRequestPayload::validate_shape
);
canonical_payload!(
    FriendDecisionPayload,
    "friend-decision-payload-v1",
    FriendDecisionPayload::validate_shape
);
