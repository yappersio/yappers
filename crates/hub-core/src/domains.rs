//! Closed transcript-domain registries from ADR 0001.

use crate::{
    limits::{max_body_bytes, max_body_bytes_v2},
    message::{MessageType, MessageTypeV2},
};

const TRANSCRIPT_MAGIC: &[u8; 8] = b"HUBSIG\0\0";
const WIRE_VERSION_V1: u16 = 1;
const WIRE_VERSION_V2: u16 = 2;

/// Error returned when a body cannot be represented by the V1 transcript.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum TranscriptError {
    #[error("canonical body is too large for {message_type:?}: {actual} > {max}")]
    BodyTooLarge {
        message_type: MessageType,
        actual: usize,
        max: usize,
    },
    #[error("canonical V2 body is too large for {message_type:?}: {actual} > {max}")]
    BodyTooLargeV2 {
        message_type: MessageTypeV2,
        actual: usize,
        max: usize,
    },
    #[error("transcript capacity overflow")]
    CapacityOverflow,
}

/// Domains for records authenticated by a root or device signature.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum SignatureDomain {
    RootGovernance,
    DeviceOperation,
    TransportBinding,
    DeviceManifest,
    HubCard,
    Packet,
    Receipt,
    MailboxCommand,
    PairingControl,
    DeviceSync,
    RelationshipEvent,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum SignatureDomainV2 {
    DeviceCatalogRequest,
    DeviceCatalogPage,
    PeerGovernanceRequest,
    PeerGovernancePage,
}

impl SignatureDomainV2 {
    #[must_use]
    pub const fn as_bytes(self) -> &'static [u8] {
        match self {
            Self::DeviceCatalogRequest => b"hub.device-catalog-request.v2",
            Self::DeviceCatalogPage => b"hub.device-catalog-page.v2",
            Self::PeerGovernanceRequest => b"hub.peer-governance-request.v2",
            Self::PeerGovernancePage => b"hub.peer-governance-page.v2",
        }
    }

    #[must_use]
    pub const fn message_type(self) -> MessageTypeV2 {
        match self {
            Self::DeviceCatalogRequest | Self::DeviceCatalogPage => MessageTypeV2::DeviceCatalog,
            Self::PeerGovernanceRequest | Self::PeerGovernancePage => MessageTypeV2::PeerGovernance,
        }
    }
}

impl SignatureDomain {
    /// Exact lowercase ASCII domain bytes, without a terminator.
    #[must_use]
    pub const fn as_bytes(self) -> &'static [u8] {
        match self {
            Self::RootGovernance => b"hub.root-governance.v1",
            Self::DeviceOperation => b"hub.device-operation.v1",
            Self::TransportBinding => b"hub.transport-binding.v1",
            Self::DeviceManifest => b"hub.device-manifest.v1",
            Self::HubCard => b"hub.hub-card.v1",
            Self::Packet => b"hub.packet.v1",
            Self::Receipt => b"hub.receipt.v1",
            Self::MailboxCommand => b"hub.mailbox-command.v1",
            Self::PairingControl => b"hub.pairing-control.v1",
            Self::DeviceSync => b"hub.device-sync.v1",
            Self::RelationshipEvent => b"hub.relationship-event-signature.v1",
        }
    }

    /// Message type bound into this domain's transcript.
    #[must_use]
    pub const fn message_type(self) -> MessageType {
        match self {
            Self::RootGovernance => MessageType::RootGovernance,
            Self::DeviceOperation => MessageType::DeviceOperation,
            Self::TransportBinding => MessageType::TransportBinding,
            Self::DeviceManifest => MessageType::DeviceManifest,
            Self::HubCard => MessageType::HubCard,
            Self::Packet => MessageType::Packet,
            Self::Receipt => MessageType::Receipt,
            Self::MailboxCommand => MessageType::MailboxCommand,
            Self::PairingControl => MessageType::Pairing,
            Self::DeviceSync => MessageType::DeviceSync,
            Self::RelationshipEvent => MessageType::DeviceOperation,
        }
    }
}

/// Packet encryption domains that reuse the signed-transcript framing.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum AadDomain {
    PacketPayload,
    HpkeKeySlot,
}

/// BLAKE3 derive-key contexts for V1 protocol identifiers.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum IdentifierDomain {
    Manifest,
    EncryptionKey,
    Scope,
    Document,
    RelationshipDocument,
    Operation,
    GovernanceOperation,
    AccountView,
    AccountViewV2,
    Packet,
    Capability,
    RelationshipEvent,
    RelationshipFreezeEvidence,
    RelationshipLaneMapKey,
    RelationshipLaneMapValue,
    RelationshipLaneOverflowWitness,
    RelationshipSelectorOverflowWitness,
}

impl IdentifierDomain {
    /// Exact lowercase ASCII context string used by BLAKE3 derive-key mode.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Manifest => "hub.manifest-id.v1",
            Self::EncryptionKey => "hub.encryption-key-id.v1",
            Self::Scope => "hub.scope-id.v1",
            Self::Document => "hub.document-id.v1",
            Self::RelationshipDocument => "hub.relationship-document-id.v1",
            Self::Operation => "hub.operation-id.v1",
            Self::GovernanceOperation => "hub.governance-operation-id.v1",
            Self::AccountView => "hub.account-view-id.v1",
            Self::AccountViewV2 => "hub.account-view-id.v2",
            Self::Packet => "hub.packet-id.v1",
            Self::Capability => "hub.capability-id.v1",
            Self::RelationshipEvent => "hub.relationship-event-id.v1",
            Self::RelationshipFreezeEvidence => "hub.relationship-freeze-evidence-id.v1",
            Self::RelationshipLaneMapKey => "hub.relationship-lane-map-key.v1",
            Self::RelationshipLaneMapValue => "hub.relationship-lane-map-value.v1",
            Self::RelationshipLaneOverflowWitness => "hub.relationship-lane-overflow-witness.v1",
            Self::RelationshipSelectorOverflowWitness => {
                "hub.relationship-selector-overflow-witness.v1"
            }
        }
    }
}

impl AadDomain {
    /// Exact lowercase ASCII domain bytes, without a terminator.
    #[must_use]
    pub const fn as_bytes(self) -> &'static [u8] {
        match self {
            Self::PacketPayload => b"hub.packet-aad.v1",
            Self::HpkeKeySlot => b"hub.hpke-key-slot-aad.v1",
        }
    }

    /// Both V1 AAD bodies are packet sub-transcripts.
    #[must_use]
    pub const fn message_type(self) -> MessageType {
        MessageType::Packet
    }
}

/// Builds exact V1 bytes signed by root and device keys.
pub fn signature_preimage(
    domain: SignatureDomain,
    canonical_unsigned_body: &[u8],
) -> Result<Vec<u8>, TranscriptError> {
    transcript(
        domain.as_bytes(),
        domain.message_type(),
        canonical_unsigned_body,
    )
}

pub fn signature_preimage_v2(
    domain: SignatureDomainV2,
    canonical_unsigned_body: &[u8],
) -> Result<Vec<u8>, TranscriptError> {
    let max = max_body_bytes_v2(domain.message_type());
    if canonical_unsigned_body.len() > max {
        return Err(TranscriptError::BodyTooLargeV2 {
            message_type: domain.message_type(),
            actual: canonical_unsigned_body.len(),
            max,
        });
    }
    let domain_bytes = domain.as_bytes();
    let domain_len = u16::try_from(domain_bytes.len()).expect("closed V2 domain fits u16");
    let body_len = u32::try_from(canonical_unsigned_body.len()).expect("V2 body limit fits u32");
    let capacity = TRANSCRIPT_MAGIC
        .len()
        .checked_add(2)
        .and_then(|value| value.checked_add(domain_bytes.len()))
        .and_then(|value| value.checked_add(2 + 2 + 4))
        .and_then(|value| value.checked_add(canonical_unsigned_body.len()))
        .ok_or(TranscriptError::CapacityOverflow)?;
    let mut output = Vec::with_capacity(capacity);
    output.extend_from_slice(TRANSCRIPT_MAGIC);
    output.extend_from_slice(&domain_len.to_be_bytes());
    output.extend_from_slice(domain_bytes);
    output.extend_from_slice(&WIRE_VERSION_V2.to_be_bytes());
    output.extend_from_slice(&domain.message_type().code().to_be_bytes());
    output.extend_from_slice(&body_len.to_be_bytes());
    output.extend_from_slice(canonical_unsigned_body);
    Ok(output)
}

/// Builds exact V1 AAD transcript bytes for packet encryption.
pub fn aad_transcript(
    domain: AadDomain,
    canonical_aad_body: &[u8],
) -> Result<Vec<u8>, TranscriptError> {
    transcript(domain.as_bytes(), domain.message_type(), canonical_aad_body)
}

fn transcript(
    domain: &'static [u8],
    message_type: MessageType,
    body: &[u8],
) -> Result<Vec<u8>, TranscriptError> {
    let max = max_body_bytes(message_type);
    if body.len() > max {
        return Err(TranscriptError::BodyTooLarge {
            message_type,
            actual: body.len(),
            max,
        });
    }

    let domain_len = u16::try_from(domain.len()).expect("closed V1 domain fits u16");
    let body_len = u32::try_from(body.len()).expect("V1 body limit fits u32");
    let capacity = TRANSCRIPT_MAGIC
        .len()
        .checked_add(2)
        .and_then(|value| value.checked_add(domain.len()))
        .and_then(|value| value.checked_add(2 + 2 + 4))
        .and_then(|value| value.checked_add(body.len()))
        .ok_or(TranscriptError::CapacityOverflow)?;

    let mut output = Vec::with_capacity(capacity);
    output.extend_from_slice(TRANSCRIPT_MAGIC);
    output.extend_from_slice(&domain_len.to_be_bytes());
    output.extend_from_slice(domain);
    output.extend_from_slice(&WIRE_VERSION_V1.to_be_bytes());
    output.extend_from_slice(&message_type.code().to_be_bytes());
    output.extend_from_slice(&body_len.to_be_bytes());
    output.extend_from_slice(body);
    Ok(output)
}
