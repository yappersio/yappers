//! V1 encrypted friendship request and disclosed-decision carriers.

use serde::{Deserialize, Serialize};

use crate::{
    bounded::{BoundedBytes, BoundedString},
    codec::{CanonicalBodyV1, CanonicalShapeError, WireBodyV1, decode_canonical_body, private},
    governance::SignedOpV1,
    hub_card::HubCardV1,
    ids::FriendRequestId,
    limits::{
        DEVICE_SYNC_CONTROL_BODY_BYTES, DISPLAY_NAME_BYTES, FRIEND_REQUEST_BODY_BYTES,
        INLINE_PLAINTEXT_PAYLOAD_BYTES, SMALL_AVATAR_BYTES,
    },
    manifest::{ManifestGovernanceProofV1, ManifestProofBytesV1},
    message::MessageType,
    packet::PacketEnvelopeV1,
    wire::{FriendDecisionKindV1, PacketKindV1, PayloadClassV1, WireVersionV1},
};

pub type FriendDisplayNameV1 = BoundedString<DISPLAY_NAME_BYTES>;
pub type FriendSmallAvatarV1 = BoundedBytes<SMALL_AVATAR_BYTES>;

pub const FRIEND_REQUEST_CONTENT_TYPE: &str = "application/vnd.hub.friend-request.v1";
pub const FRIEND_DECISION_CONTENT_TYPE: &str = "application/vnd.hub.friend-decision.v1";

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct FriendRequestBodyV1 {
    pub version: WireVersionV1,
    pub sender_manifest_governance_proof: ManifestProofBytesV1,
    pub packet: PacketEnvelopeV1,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct FriendRequestPayloadV1 {
    pub version: WireVersionV1,
    pub request_id: FriendRequestId,
    pub contact_requested: SignedOpV1,
    pub return_hub_card: HubCardV1,
    pub display_name: FriendDisplayNameV1,
    pub small_avatar: Option<FriendSmallAvatarV1>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct FriendDecisionBodyV1 {
    pub version: WireVersionV1,
    pub sender_manifest_governance_proof: ManifestProofBytesV1,
    pub packet: PacketEnvelopeV1,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct FriendDecisionPayloadV1 {
    pub version: WireVersionV1,
    pub request_id: FriendRequestId,
    pub decision_kind: FriendDecisionKindV1,
    pub relationship_operation: SignedOpV1,
    pub return_hub_card: HubCardV1,
}

impl FriendRequestBodyV1 {
    pub fn validate_shape(&self) -> Result<(), FriendShapeError> {
        validate_outer_body(
            &self.sender_manifest_governance_proof,
            &self.packet,
            PacketKindV1::FRIEND_REQUEST,
            FRIEND_REQUEST_CONTENT_TYPE,
        )
    }
}

impl FriendRequestPayloadV1 {
    pub fn validate_shape(&self) -> Result<(), FriendShapeError> {
        self.contact_requested
            .validate_integrity()
            .map_err(|_| FriendShapeError::InvalidRelationshipOperation)?;
        self.return_hub_card
            .validate_shape()
            .map_err(|_| FriendShapeError::InvalidReturnHubCard)
    }
}

impl FriendDecisionBodyV1 {
    pub fn validate_shape(&self) -> Result<(), FriendShapeError> {
        validate_outer_body(
            &self.sender_manifest_governance_proof,
            &self.packet,
            PacketKindV1::FRIEND_DECISION,
            FRIEND_DECISION_CONTENT_TYPE,
        )
    }
}

impl FriendDecisionPayloadV1 {
    pub fn validate_shape(&self) -> Result<(), FriendShapeError> {
        self.relationship_operation
            .validate_integrity()
            .map_err(|_| FriendShapeError::InvalidRelationshipOperation)?;
        self.return_hub_card
            .validate_shape()
            .map_err(|_| FriendShapeError::InvalidReturnHubCard)
    }
}

fn validate_outer_body(
    proof_bytes: &ManifestProofBytesV1,
    packet: &PacketEnvelopeV1,
    expected_kind: PacketKindV1,
    expected_content_type: &'static str,
) -> Result<(), FriendShapeError> {
    packet
        .validate_integrity()
        .map_err(|_| FriendShapeError::InvalidPacket)?;
    if packet.kind != expected_kind {
        return Err(FriendShapeError::UnexpectedPacketKind);
    }
    if packet.payload_class != PayloadClassV1::INLINE {
        return Err(FriendShapeError::UnexpectedPayloadClass);
    }
    if packet.content_type.as_str() != expected_content_type {
        return Err(FriendShapeError::UnexpectedContentType);
    }
    if packet.schema_version != 1 {
        return Err(FriendShapeError::UnexpectedSchemaVersion);
    }

    let proof = decode_canonical_body::<ManifestGovernanceProofV1>(proof_bytes.as_slice())
        .map_err(|_| FriendShapeError::InvalidManifestProof)?;
    let manifest = &proof.manifest;
    if manifest.manifest_id != packet.sender_manifest_id
        || manifest.id_body.account_id != packet.from_account
    {
        return Err(FriendShapeError::SenderManifestMismatch);
    }
    let sender = manifest
        .id_body
        .active_devices
        .as_slice()
        .iter()
        .find(|entry| entry.device_id == packet.from_device)
        .ok_or(FriendShapeError::SenderNotActive)?;
    if sender.device_generation != packet.from_device_generation {
        return Err(FriendShapeError::SenderGenerationMismatch);
    }
    Ok(())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum FriendShapeError {
    #[error("friend carrier packet is not internally valid")]
    InvalidPacket,
    #[error("friend carrier packet has the wrong packet kind")]
    UnexpectedPacketKind,
    #[error("friend carrier packet must use the inline payload class")]
    UnexpectedPayloadClass,
    #[error("friend carrier packet has the wrong content type")]
    UnexpectedContentType,
    #[error("friend carrier packet schema version must be one")]
    UnexpectedSchemaVersion,
    #[error("sender manifest proof is not canonical or internally valid")]
    InvalidManifestProof,
    #[error("sender manifest proof does not match packet account or manifest")]
    SenderManifestMismatch,
    #[error("packet sender device is not active in the sender manifest proof")]
    SenderNotActive,
    #[error("packet sender generation does not match the sender manifest proof")]
    SenderGenerationMismatch,
    #[error("friend payload contains an invalid signed relationship operation")]
    InvalidRelationshipOperation,
    #[error("friend payload contains an invalid return HubCard")]
    InvalidReturnHubCard,
}

macro_rules! canonical_body {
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
    FriendRequestBodyV1,
    "friend-request-body-v1",
    FRIEND_REQUEST_BODY_BYTES,
    FriendRequestBodyV1::validate_shape
);
canonical_body!(
    FriendRequestPayloadV1,
    "friend-request-payload-v1",
    INLINE_PLAINTEXT_PAYLOAD_BYTES,
    FriendRequestPayloadV1::validate_shape
);
canonical_body!(
    FriendDecisionBodyV1,
    "friend-decision-body-v1",
    DEVICE_SYNC_CONTROL_BODY_BYTES,
    FriendDecisionBodyV1::validate_shape
);
canonical_body!(
    FriendDecisionPayloadV1,
    "friend-decision-payload-v1",
    INLINE_PLAINTEXT_PAYLOAD_BYTES,
    FriendDecisionPayloadV1::validate_shape
);

impl WireBodyV1 for FriendRequestBodyV1 {
    const MESSAGE_TYPE: MessageType = MessageType::FriendRequest;
}

impl WireBodyV1 for FriendDecisionBodyV1 {
    const MESSAGE_TYPE: MessageType = MessageType::FriendDecision;
}
