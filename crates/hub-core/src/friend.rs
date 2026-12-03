//! Canonical friendship carriers and decrypted payloads bound to relationship lane proof.

use crate::codec::canonical_body;
use serde::{Deserialize, Serialize};

use crate::{
    audio::is_audio_control_content_type,
    bounded::BoundedString,
    codec::{CanonicalBody, CanonicalShapeError, ExtensionRegion, WireBody, private},
    hub_card::HubCard,
    limits::{
        DISPLAY_NAME_BYTES, FRIEND_DECISION_BODY_BYTES, PACKET_BODY_BYTES,
        RECEIPT_CARRIER_BODY_BYTES, SMALL_EXTENSION_BYTES,
    },
    manifest_authority::derive_receipt_authority_subject_id,
    message::MessageType,
    packet::{PacketEnvelope, PacketShapeError},
    receipt::Receipt,
    sender_authority::{ArtifactAuthorityCarrier, ArtifactSubject},
    wire::{PacketKind, PayloadClass, WireVersion},
};

pub const FRIEND_DECISION_CONTENT_TYPE: &str = "application/vnd.hub.friend-decision.v1";

/// Friend-packet content types of retired protocols, reserved: every build refuses a packet naming
/// one as invalid, never parks it as a newer build's unknown content, and no protocol takes one
/// again. The content-offer protocol's offers, provider claims and verified receipts, then the
/// legacy room invite and join.
pub const RETIRED_FRIEND_CONTENT_TYPES: [&str; 7] = [
    "application/vnd.hub.friend-request.v1",
    "application/vnd.hub.content-offer.v1",
    "application/vnd.hub.content-provider-claim.v1",
    "application/vnd.hub.content-verified-receipt.v1",
    "application/vnd.hub.room-invite.v1",
    "application/vnd.hub.room-join-request.v1",
    "application/vnd.hub.room-join-granted.v1",
];

mod decision;
pub use decision::{
    FRIEND_DECISION_EXTENSION_BYTES, FRIEND_DECISION_HISTORY_EVENTS, FriendDecisionPayload,
    FriendDecisionPayloadExt, FriendPayloadError,
};
mod request;
pub use request::{FriendRequestBody, FriendRequestBodyExtensions};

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
    /// A packet-level kind or payload class this build does not know is valid carrier data
    /// (P-FORWARD-COMPAT): the receive path parks it as opaque content and receipts it, so only
    /// its structural packet shape is checked here. Every known kind and class keeps its exact
    /// role.
    pub fn validate_immutable_shape(&self) -> Result<(), FriendCarrierError> {
        if !self.packet.kind.is_known() || !self.packet.payload_class.is_known() {
            return validate_opaque_sender_packet(self.version, &self.packet);
        }
        let payload_class = if is_audio_control_content_type(self.packet.content_type.as_str()) {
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
    packet.validate_integrity().map_err(|error| match error {
        PacketShapeError::Unknown(code) => FriendCarrierError::Unknown(code),
        _ => FriendCarrierError::InvalidPacket,
    })?;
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

/// The structural checks for a friend packet whose packet-level kind or payload class this build
/// does not know: its integrity still holds, and the carrier version and schema are the ones
/// every build reads. Its key-wrap suite must be known or the payload cannot be opened and
/// parked.
fn validate_opaque_sender_packet(
    version: WireVersion,
    packet: &PacketEnvelope,
) -> Result<(), FriendCarrierError> {
    packet.validate_integrity().map_err(|error| match error {
        PacketShapeError::Unknown(code) => FriendCarrierError::Unknown(code),
        _ => FriendCarrierError::InvalidPacket,
    })?;
    if version != WireVersion::new() || packet.schema_version != 1 {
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
    /// The packet names a key-wrap suite this build does not know, so its payload cannot be
    /// opened or parked.
    #[error("friend carrier packet names code {0} this build does not know")]
    Unknown(u16),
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

impl FriendCarrierError {
    /// This error at a canonical boundary: an unknown code stays unknown, anything else is
    /// `invalid`.
    #[must_use]
    pub const fn into_canonical(self, invalid: &'static str) -> CanonicalShapeError {
        match self {
            Self::Unknown(code) => CanonicalShapeError::unknown(code),
            _ => CanonicalShapeError::new(invalid),
        }
    }
}

canonical_body!(
    FriendDecisionBody,
    "friend-decision-body-v1",
    FRIEND_DECISION_BODY_BYTES,
    FriendDecisionBody::validate_shape => |error| error.into_canonical(
        "invalid friend-decision-body-v1"
    );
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
    FriendPacketBody::validate_shape => |error| error.into_canonical(
        "invalid friend-packet-body-v1"
    );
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
    /// bound: object -- the size of one item; nothing accumulates.
    const MAX_BODY_BYTES: usize = RECEIPT_CARRIER_BODY_BYTES;
    /// bound: object -- the size of one item; nothing accumulates.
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
