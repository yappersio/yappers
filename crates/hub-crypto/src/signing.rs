//! Typed canonical signing and strict verification.

use hub_core::{
    codec::{CanonicalBodyV1, CanonicalBodyV2, encode_canonical_body, encode_canonical_body_v2},
    device_catalog_v2::{
        CatalogPageUnsignedV2, CatalogPageV2, CatalogRequestUnsignedV2, CatalogRequestV2,
        derive_catalog_page_id, derive_catalog_request_id,
    },
    domains::{SignatureDomain, SignatureDomainV2, signature_preimage, signature_preimage_v2},
    governance::{
        RootGovernanceEnvelopeV1, RootGovernanceUnsignedV1, SignedOpUnsignedV1, SignedOpV1,
    },
    hub_card::{HubCardUnsignedV1, HubCardV1},
    ids::AccountId,
    mailbox::{MailboxDeviceCommandUnsignedV1, MailboxDeviceCommandV1},
    manifest::{
        DeviceManifestCheckpointUnsignedV1, DeviceManifestCheckpointV1, DeviceManifestV1,
        TransportBindingUnsignedV1, TransportBindingV1,
    },
    packet::{PacketEnvelopeV1, PacketSignableV1},
    peer_governance_v2::{
        PeerGovernancePageUnsignedV2, PeerGovernancePageV2, PeerGovernanceRequestUnsignedV2,
        PeerGovernanceRequestV2, derive_peer_governance_page_id, derive_peer_governance_request_id,
    },
    receipt::{ReceiptUnsignedV1, ReceiptV1},
    relationship::{RelationshipEventUnsignedV1, SignedRelationshipEventV1},
    wire::{Ed25519PublicKeyV1, Ed25519SignatureV1, WireVersionV1, WireVersionV2},
};

use crate::{
    CryptoError,
    provider::{SigningSecret, verify_strict},
};

pub(crate) fn sign_root_governance(
    signing_key: &SigningSecret,
    unsigned: RootGovernanceUnsignedV1,
) -> Result<RootGovernanceEnvelopeV1, CryptoError> {
    unsigned
        .validate_integrity()
        .map_err(|_| CryptoError::InvalidProtocolBody)?;
    let root_signature = sign_canonical(signing_key, SignatureDomain::RootGovernance, &unsigned)?;
    Ok(RootGovernanceEnvelopeV1 {
        version: WireVersionV1::new(),
        unsigned,
        root_signature,
    })
}

pub fn verify_root_governance(
    account_id: AccountId,
    envelope: &RootGovernanceEnvelopeV1,
) -> Result<(), CryptoError> {
    if envelope.unsigned.id_body.account_id != account_id {
        return Err(CryptoError::SigningIdentityMismatch);
    }
    envelope
        .validate_integrity()
        .map_err(|_| CryptoError::InvalidProtocolBody)?;
    verify_canonical(
        Ed25519PublicKeyV1::from_bytes(account_id.into_bytes()),
        SignatureDomain::RootGovernance,
        &envelope.unsigned,
        envelope.root_signature,
    )
}

pub(crate) fn sign_manifest_checkpoint(
    signing_key: &SigningSecret,
    unsigned: DeviceManifestCheckpointUnsignedV1,
) -> Result<DeviceManifestCheckpointV1, CryptoError> {
    unsigned
        .validate_head_order()
        .map_err(|_| CryptoError::InvalidProtocolBody)?;
    let root_signature = sign_canonical(signing_key, SignatureDomain::DeviceManifest, &unsigned)?;
    Ok(DeviceManifestCheckpointV1 {
        version: WireVersionV1::new(),
        unsigned,
        root_signature,
    })
}

pub fn verify_manifest_checkpoint(
    account_id: AccountId,
    checkpoint: &DeviceManifestCheckpointV1,
) -> Result<(), CryptoError> {
    if checkpoint.unsigned.account_id != account_id {
        return Err(CryptoError::SigningIdentityMismatch);
    }
    checkpoint
        .validate_shape()
        .map_err(|_| CryptoError::InvalidProtocolBody)?;
    verify_canonical(
        Ed25519PublicKeyV1::from_bytes(account_id.into_bytes()),
        SignatureDomain::DeviceManifest,
        &checkpoint.unsigned,
        checkpoint.root_signature,
    )
}

pub(crate) fn sign_device_operation(
    signing_key: &SigningSecret,
    unsigned: SignedOpUnsignedV1,
) -> Result<SignedOpV1, CryptoError> {
    unsigned
        .validate_integrity()
        .map_err(|_| CryptoError::InvalidProtocolBody)?;
    let device_signature =
        sign_canonical(signing_key, SignatureDomain::DeviceOperation, &unsigned)?;
    Ok(SignedOpV1 {
        version: WireVersionV1::new(),
        unsigned,
        device_signature,
    })
}

pub fn verify_device_operation(
    signing_public_key: Ed25519PublicKeyV1,
    operation: &SignedOpV1,
) -> Result<(), CryptoError> {
    operation
        .validate_integrity()
        .map_err(|_| CryptoError::InvalidProtocolBody)?;
    verify_canonical(
        signing_public_key,
        SignatureDomain::DeviceOperation,
        &operation.unsigned,
        operation.device_signature,
    )
}

pub(crate) fn sign_mailbox_device_command(
    signing_key: &SigningSecret,
    unsigned: MailboxDeviceCommandUnsignedV1,
) -> Result<MailboxDeviceCommandV1, CryptoError> {
    unsigned
        .validate_shape()
        .map_err(|_| CryptoError::InvalidProtocolBody)?;
    let device_signature = sign_canonical(signing_key, SignatureDomain::MailboxCommand, &unsigned)?;
    Ok(MailboxDeviceCommandV1 {
        version: WireVersionV1::new(),
        unsigned,
        device_signature,
    })
}

pub fn verify_mailbox_device_command_signature(
    signing_public_key: Ed25519PublicKeyV1,
    command: &MailboxDeviceCommandV1,
) -> Result<(), CryptoError> {
    command
        .validate_shape()
        .map_err(|_| CryptoError::InvalidProtocolBody)?;
    verify_canonical(
        signing_public_key,
        SignatureDomain::MailboxCommand,
        &command.unsigned,
        command.device_signature,
    )
}

pub(crate) fn sign_relationship_event(
    signing_key: &SigningSecret,
    unsigned: RelationshipEventUnsignedV1,
) -> Result<SignedRelationshipEventV1, CryptoError> {
    unsigned
        .validate_integrity()
        .map_err(|_| CryptoError::InvalidProtocolBody)?;
    let device_signature =
        sign_canonical(signing_key, SignatureDomain::RelationshipEvent, &unsigned)?;
    Ok(SignedRelationshipEventV1 {
        version: WireVersionV1::new(),
        unsigned,
        device_signature,
    })
}

/// Verifies event integrity and signature against the supplied key only.
///
/// Account, manifest, generation, governance, and lane authority must be
/// checked by the relationship reducer before this result grants authority.
pub fn verify_relationship_event_signature(
    signing_public_key: Ed25519PublicKeyV1,
    event: &SignedRelationshipEventV1,
) -> Result<(), CryptoError> {
    event
        .validate_integrity()
        .map_err(|_| CryptoError::InvalidProtocolBody)?;
    verify_canonical(
        signing_public_key,
        SignatureDomain::RelationshipEvent,
        &event.unsigned,
        event.device_signature,
    )
}

pub(crate) fn sign_catalog_request(
    signing_key: &SigningSecret,
    unsigned: CatalogRequestUnsignedV2,
) -> Result<CatalogRequestV2, CryptoError> {
    unsigned
        .validate_shape()
        .map_err(|_| CryptoError::InvalidProtocolBody)?;
    let request_id =
        derive_catalog_request_id(&unsigned).map_err(|_| CryptoError::InvalidProtocolBody)?;
    let device_signature = sign_canonical_v2(
        signing_key,
        SignatureDomainV2::DeviceCatalogRequest,
        &unsigned,
    )?;
    Ok(CatalogRequestV2 {
        version: WireVersionV2::new(),
        request_id,
        unsigned,
        device_signature,
    })
}

pub fn verify_catalog_request_signature(
    signing_public_key: Ed25519PublicKeyV1,
    request: &CatalogRequestV2,
) -> Result<(), CryptoError> {
    request
        .validate_shape()
        .map_err(|_| CryptoError::InvalidProtocolBody)?;
    verify_canonical_v2(
        signing_public_key,
        SignatureDomainV2::DeviceCatalogRequest,
        &request.unsigned,
        request.device_signature,
    )
}

pub(crate) fn sign_catalog_page(
    signing_key: &SigningSecret,
    unsigned: CatalogPageUnsignedV2,
) -> Result<CatalogPageV2, CryptoError> {
    unsigned
        .validate_shape()
        .map_err(|_| CryptoError::InvalidProtocolBody)?;
    let page_id =
        derive_catalog_page_id(&unsigned).map_err(|_| CryptoError::InvalidProtocolBody)?;
    let responder_signature =
        sign_canonical_v2(signing_key, SignatureDomainV2::DeviceCatalogPage, &unsigned)?;
    Ok(CatalogPageV2 {
        version: WireVersionV2::new(),
        page_id,
        unsigned,
        responder_signature,
    })
}

pub fn verify_catalog_page_signature(
    signing_public_key: Ed25519PublicKeyV1,
    page: &CatalogPageV2,
) -> Result<(), CryptoError> {
    page.validate_shape()
        .map_err(|_| CryptoError::InvalidProtocolBody)?;
    verify_canonical_v2(
        signing_public_key,
        SignatureDomainV2::DeviceCatalogPage,
        &page.unsigned,
        page.responder_signature,
    )
}

pub(crate) fn sign_peer_governance_request(
    signing_key: &SigningSecret,
    unsigned: PeerGovernanceRequestUnsignedV2,
) -> Result<PeerGovernanceRequestV2, CryptoError> {
    unsigned
        .validate_shape()
        .map_err(|_| CryptoError::InvalidProtocolBody)?;
    let request_id = derive_peer_governance_request_id(&unsigned)
        .map_err(|_| CryptoError::InvalidProtocolBody)?;
    let requester_signature = sign_canonical_v2(
        signing_key,
        SignatureDomainV2::PeerGovernanceRequest,
        &unsigned,
    )?;
    Ok(PeerGovernanceRequestV2 {
        version: WireVersionV2::new(),
        request_id,
        unsigned,
        requester_signature,
    })
}

pub fn verify_peer_governance_request_signature(
    signing_public_key: Ed25519PublicKeyV1,
    request: &PeerGovernanceRequestV2,
) -> Result<(), CryptoError> {
    request
        .validate_shape()
        .map_err(|_| CryptoError::InvalidProtocolBody)?;
    verify_canonical_v2(
        signing_public_key,
        SignatureDomainV2::PeerGovernanceRequest,
        &request.unsigned,
        request.requester_signature,
    )
}

pub(crate) fn sign_peer_governance_page(
    signing_key: &SigningSecret,
    unsigned: PeerGovernancePageUnsignedV2,
) -> Result<PeerGovernancePageV2, CryptoError> {
    unsigned
        .validate_shape()
        .map_err(|_| CryptoError::InvalidProtocolBody)?;
    let page_id =
        derive_peer_governance_page_id(&unsigned).map_err(|_| CryptoError::InvalidProtocolBody)?;
    let responder_signature = sign_canonical_v2(
        signing_key,
        SignatureDomainV2::PeerGovernancePage,
        &unsigned,
    )?;
    Ok(PeerGovernancePageV2 {
        version: WireVersionV2::new(),
        page_id,
        unsigned,
        responder_signature,
    })
}

pub fn verify_peer_governance_page_signature(
    signing_public_key: Ed25519PublicKeyV1,
    page: &PeerGovernancePageV2,
) -> Result<(), CryptoError> {
    page.validate_shape()
        .map_err(|_| CryptoError::InvalidProtocolBody)?;
    verify_canonical_v2(
        signing_public_key,
        SignatureDomainV2::PeerGovernancePage,
        &page.unsigned,
        page.responder_signature,
    )
}

pub(crate) fn sign_transport_binding(
    signing_key: &SigningSecret,
    unsigned: TransportBindingUnsignedV1,
) -> Result<TransportBindingV1, CryptoError> {
    unsigned
        .validate_hint_order()
        .map_err(|_| CryptoError::InvalidProtocolBody)?;
    let device_signature =
        sign_canonical(signing_key, SignatureDomain::TransportBinding, &unsigned)?;
    Ok(TransportBindingV1 {
        version: WireVersionV1::new(),
        unsigned,
        device_signature,
    })
}

pub fn verify_transport_binding(
    signing_public_key: Ed25519PublicKeyV1,
    binding: &TransportBindingV1,
) -> Result<VerifiedTransportBindingV1, CryptoError> {
    binding
        .unsigned
        .validate_hint_order()
        .map_err(|_| CryptoError::InvalidProtocolBody)?;
    verify_canonical(
        signing_public_key,
        SignatureDomain::TransportBinding,
        &binding.unsigned,
        binding.device_signature,
    )?;
    Ok(VerifiedTransportBindingV1 {
        signing_public_key,
        binding: binding.clone(),
    })
}

pub(crate) fn sign_hub_card(
    signing_key: &SigningSecret,
    unsigned: HubCardUnsignedV1,
) -> Result<HubCardV1, CryptoError> {
    unsigned
        .validate_shape()
        .map_err(|_| CryptoError::InvalidProtocolBody)?;
    let device_signature = sign_canonical(signing_key, SignatureDomain::HubCard, &unsigned)?;
    Ok(HubCardV1 {
        version: WireVersionV1::new(),
        unsigned,
        device_signature,
    })
}

pub(crate) fn verify_hub_card_signature(card: &HubCardV1) -> Result<(), CryptoError> {
    card.validate_shape()
        .map_err(|_| CryptoError::InvalidProtocolBody)?;
    verify_canonical(
        card.unsigned.signer_public_key,
        SignatureDomain::HubCard,
        &card.unsigned,
        card.device_signature,
    )
}

#[derive(Clone)]
pub struct VerifiedTransportBindingV1 {
    signing_public_key: Ed25519PublicKeyV1,
    binding: TransportBindingV1,
}

impl VerifiedTransportBindingV1 {
    #[must_use]
    pub fn binding(&self) -> &TransportBindingV1 {
        &self.binding
    }

    #[must_use]
    pub const fn signing_public_key(&self) -> Ed25519PublicKeyV1 {
        self.signing_public_key
    }

    #[must_use]
    pub fn into_inner(self) -> TransportBindingV1 {
        self.binding
    }
}

impl std::fmt::Debug for VerifiedTransportBindingV1 {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("VerifiedTransportBindingV1")
            .field("signing_public_key", &self.signing_public_key)
            .field("account_id", &self.binding.unsigned.account_id)
            .field("device_id", &self.binding.unsigned.device_id)
            .field(
                "device_generation",
                &self.binding.unsigned.device_generation,
            )
            .field(
                "addressing_generation",
                &self.binding.unsigned.addressing_generation,
            )
            .field("iroh_endpoint_id", &self.binding.unsigned.iroh_endpoint_id)
            .finish_non_exhaustive()
    }
}

pub(crate) fn sign_packet(
    signing_key: &SigningSecret,
    signable: &PacketSignableV1,
) -> Result<Ed25519SignatureV1, CryptoError> {
    signable
        .validate_integrity()
        .map_err(|_| CryptoError::InvalidProtocolBody)?;
    sign_canonical(signing_key, SignatureDomain::Packet, signable)
}

pub fn verify_packet_signature(
    signing_public_key: Ed25519PublicKeyV1,
    envelope: &PacketEnvelopeV1,
) -> Result<(), CryptoError> {
    envelope
        .validate_integrity()
        .map_err(|_| CryptoError::InvalidProtocolBody)?;
    verify_canonical(
        signing_public_key,
        SignatureDomain::Packet,
        &envelope.packet_signable(),
        envelope.device_signature,
    )
}

pub(crate) fn sign_receipt(
    signing_key: &SigningSecret,
    unsigned: ReceiptUnsignedV1,
) -> Result<ReceiptV1, CryptoError> {
    unsigned
        .validate_shape()
        .map_err(|_| CryptoError::InvalidProtocolBody)?;
    let device_signature = sign_canonical(signing_key, SignatureDomain::Receipt, &unsigned)?;
    Ok(ReceiptV1 {
        version: WireVersionV1::new(),
        unsigned,
        device_signature,
    })
}

#[derive(Clone)]
pub struct VerifiedReceiptV1(ReceiptV1);

impl VerifiedReceiptV1 {
    #[must_use]
    pub fn receipt(&self) -> &ReceiptV1 {
        &self.0
    }

    #[must_use]
    pub fn into_inner(self) -> ReceiptV1 {
        self.0
    }
}

impl std::fmt::Debug for VerifiedReceiptV1 {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("VerifiedReceiptV1")
            .field("delivery_id", &self.0.unsigned.delivery_id)
            .field("packet_id", &self.0.unsigned.packet_id)
            .field("receiving_device", &self.0.unsigned.receiving_device)
            .finish_non_exhaustive()
    }
}

pub fn verify_receipt_for_manifest(
    receipt: &ReceiptV1,
    recipient_manifest: &DeviceManifestV1,
) -> Result<VerifiedReceiptV1, CryptoError> {
    receipt
        .validate_shape()
        .map_err(|_| CryptoError::InvalidProtocolBody)?;
    recipient_manifest
        .validate_integrity()
        .map_err(|_| CryptoError::InvalidProtocolBody)?;
    if receipt.unsigned.recipient_manifest_id != recipient_manifest.manifest_id
        || receipt.unsigned.receiver_account != recipient_manifest.id_body.account_id
    {
        return Err(CryptoError::SelectorMismatch);
    }
    let device = recipient_manifest
        .id_body
        .active_devices
        .as_slice()
        .iter()
        .find(|device| {
            device.device_id == receipt.unsigned.receiving_device
                && device.device_generation == receipt.unsigned.receiving_device_generation
        })
        .ok_or(CryptoError::SelectorMismatch)?;
    verify_canonical(
        device.signing_public_key,
        SignatureDomain::Receipt,
        &receipt.unsigned,
        receipt.device_signature,
    )?;
    Ok(VerifiedReceiptV1(receipt.clone()))
}

fn sign_canonical<T: CanonicalBodyV1>(
    signing_key: &SigningSecret,
    domain: SignatureDomain,
    body: &T,
) -> Result<Ed25519SignatureV1, CryptoError> {
    let preimage = canonical_preimage(domain, body)?;
    Ok(signing_key.sign(&preimage))
}

fn verify_canonical<T: CanonicalBodyV1>(
    public_key: Ed25519PublicKeyV1,
    domain: SignatureDomain,
    body: &T,
    signature: Ed25519SignatureV1,
) -> Result<(), CryptoError> {
    let preimage = canonical_preimage(domain, body)?;
    verify_strict(public_key, &preimage, signature)
}

fn canonical_preimage<T: CanonicalBodyV1>(
    domain: SignatureDomain,
    body: &T,
) -> Result<Vec<u8>, CryptoError> {
    let canonical =
        encode_canonical_body(body).map_err(|_| CryptoError::CanonicalTranscriptFailed)?;
    signature_preimage(domain, &canonical).map_err(|_| CryptoError::CanonicalTranscriptFailed)
}

fn sign_canonical_v2<T: CanonicalBodyV2>(
    signing_key: &SigningSecret,
    domain: SignatureDomainV2,
    body: &T,
) -> Result<Ed25519SignatureV1, CryptoError> {
    let preimage = canonical_preimage_v2(domain, body)?;
    Ok(signing_key.sign(&preimage))
}

fn verify_canonical_v2<T: CanonicalBodyV2>(
    public_key: Ed25519PublicKeyV1,
    domain: SignatureDomainV2,
    body: &T,
    signature: Ed25519SignatureV1,
) -> Result<(), CryptoError> {
    let preimage = canonical_preimage_v2(domain, body)?;
    verify_strict(public_key, &preimage, signature)
}

fn canonical_preimage_v2<T: CanonicalBodyV2>(
    domain: SignatureDomainV2,
    body: &T,
) -> Result<Vec<u8>, CryptoError> {
    let canonical =
        encode_canonical_body_v2(body).map_err(|_| CryptoError::CanonicalTranscriptFailed)?;
    signature_preimage_v2(domain, &canonical).map_err(|_| CryptoError::CanonicalTranscriptFailed)
}
