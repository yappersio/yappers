//! QR pairing confirmation bound to the public transcript and live Iroh connection.

use std::fmt;

use hub_core::{
    manifest::{DirectAddresses, RelayUrls, TransportBindingUnsigned},
    pairing::{
        PairingAuthorizationProposal, PairingConfirmation, PairingPreAuthorizationTranscript,
        PairingSessionSecret, derive_pairing_transcript_digest,
    },
    wire::{
        HpkeEncapsulation, PairingConfirmationCiphertext, PairingConfirmationRole, X25519PublicKey,
    },
};
use zeroize::{Zeroize, ZeroizeOnDrop, Zeroizing};

use crate::{
    CryptoError, DeviceEncryptionKey, DeviceKeyBundle, EntropySource,
    provider::{
        open_pairing_psk_confirmation, seal_pairing_psk_confirmation, validate_hpke_public_key,
    },
    signing::verify_transport_binding,
};

/// Fixed Iroh TLS-exporter label for QR pairing connection binding.
pub const PAIRING_EXPORTER_LABEL: &[u8] = b"EXPORTER-hub-pairing-v1";

const HPKE_INFO_DOMAIN: &[u8] = b"hub.pairing-hpke-info.v1";
const CONFIRMATION_AAD_DOMAIN: &[u8] = b"hub.pairing-confirmation-aad.v1";
const CONFIRMATION_BODY: &[u8; 32] = b"hub.pairing.confirmation.body.v1";

/// Secret exported from the exact authenticated Iroh connection.
#[derive(PartialEq, Eq, Zeroize, ZeroizeOnDrop)]
pub struct PairingExporterSecret([u8; 32]);

impl PairingExporterSecret {
    pub fn try_from_bytes(bytes: [u8; 32]) -> Result<Self, CryptoError> {
        if bytes.iter().all(|byte| *byte == 0) {
            return Err(CryptoError::PairingConfirmationFailed);
        }
        Ok(Self(bytes))
    }

    pub(crate) const fn as_bytes(&self) -> &[u8; 32] {
        &self.0
    }
}

impl fmt::Debug for PairingExporterSecret {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("PairingExporterSecret([REDACTED])")
    }
}

#[derive(Clone, Debug)]
pub struct VerifiedPairingAuthorizationProposal(PairingAuthorizationProposal);

impl VerifiedPairingAuthorizationProposal {
    #[must_use]
    pub fn proposal(&self) -> &PairingAuthorizationProposal {
        &self.0
    }

    #[must_use]
    pub fn into_proposal(self) -> PairingAuthorizationProposal {
        self.0
    }
}

pub fn create_pairing_authorization_proposal(
    initiator: &DeviceKeyBundle,
    transcript: &PairingPreAuthorizationTranscript,
    addressing_generation: u32,
) -> Result<PairingAuthorizationProposal, CryptoError> {
    transcript
        .validate_shape()
        .map_err(|_| CryptoError::InvalidProtocolBody)?;
    let offer = &transcript.offer;
    if initiator.device_id() != offer.initiator_device_id
        || initiator.generation() != offer.proposed_device_generation
        || initiator.signing_key().public_key() != offer.signing_public_key
        || initiator.encryption_key().public_key() != offer.encryption_public_key
    {
        return Err(CryptoError::SelectorMismatch);
    }
    let unsigned = TransportBindingUnsigned {
        version: hub_core::wire::WireVersion::new(),
        account_id: transcript.challenge.requested_account_id,
        device_id: initiator.device_id(),
        device_generation: initiator.generation(),
        iroh_endpoint_id: offer.initiator_endpoint_id,
        addressing_generation,
        direct_addresses: DirectAddresses::new(offer.direct_addresses.clone().into_inner())
            .map_err(|_| CryptoError::InvalidProtocolBody)?,
        relay_urls: RelayUrls::new(offer.relay_urls.clone().into_inner())
            .map_err(|_| CryptoError::InvalidProtocolBody)?,
    };
    let initial_transport_binding = initiator.sign_transport_binding(unsigned)?;
    let proposal = PairingAuthorizationProposal {
        version: hub_core::wire::WireVersion::new(),
        session_id: offer.session_id,
        requested_account_id: transcript.challenge.requested_account_id,
        initiator_device_id: initiator.device_id(),
        proposed_device_generation: initiator.generation(),
        signing_public_key: initiator.signing_key().public_key(),
        encryption_public_key: initiator.encryption_key().public_key(),
        transcript_digest: derive_pairing_transcript_digest(transcript)
            .map_err(|_| CryptoError::CanonicalTranscriptFailed)?,
        initial_transport_binding,
    };
    proposal
        .validate_for_transcript(transcript)
        .map_err(|_| CryptoError::InvalidProtocolBody)?;
    Ok(proposal)
}

pub fn verify_pairing_authorization_proposal(
    proposal: &PairingAuthorizationProposal,
    transcript: &PairingPreAuthorizationTranscript,
) -> Result<VerifiedPairingAuthorizationProposal, CryptoError> {
    proposal
        .validate_for_transcript(transcript)
        .map_err(|_| CryptoError::InvalidProtocolBody)?;
    verify_transport_binding(
        proposal.signing_public_key,
        &proposal.initial_transport_binding,
    )?;
    validate_hpke_public_key(proposal.encryption_public_key)?;
    Ok(VerifiedPairingAuthorizationProposal(proposal.clone()))
}

/// Canonical connection-exporter context for this pre-authorization transcript.
pub fn pairing_exporter_context(
    transcript: &PairingPreAuthorizationTranscript,
) -> Result<[u8; 32], CryptoError> {
    transcript_digest(transcript)
}

/// Seals one role-specific proof of the QR secret and live Iroh connection.
pub fn seal_pairing_confirmation(
    session_secret: &PairingSessionSecret,
    exporter_secret: &PairingExporterSecret,
    transcript: &PairingPreAuthorizationTranscript,
    role: PairingConfirmationRole,
    entropy: &mut impl EntropySource,
) -> Result<PairingConfirmation, CryptoError> {
    validate_pairing_secrets(session_secret, exporter_secret)?;
    let transcript_digest = transcript_digest(transcript)?;
    let recipient = recipient_public_key(transcript, role);
    let info = hpke_info(role, &transcript_digest, exporter_secret);
    let aad = confirmation_aad(role);
    let (encapsulation, ciphertext) = seal_pairing_psk_confirmation(
        recipient,
        session_secret.as_bytes(),
        transcript.offer.session_id.as_bytes(),
        &info,
        CONFIRMATION_BODY,
        &aad,
        entropy,
    )?;

    Ok(PairingConfirmation {
        version: hub_core::wire::WireVersion::new(),
        role,
        encapsulation: HpkeEncapsulation::from_bytes(encapsulation),
        ciphertext: PairingConfirmationCiphertext::from_bytes(ciphertext),
    })
}

/// Opens and verifies one role-specific QR pairing confirmation.
pub fn open_pairing_confirmation(
    recipient_key: &DeviceEncryptionKey,
    session_secret: &PairingSessionSecret,
    exporter_secret: &PairingExporterSecret,
    transcript: &PairingPreAuthorizationTranscript,
    expected_role: PairingConfirmationRole,
    confirmation: &PairingConfirmation,
) -> Result<(), CryptoError> {
    validate_pairing_secrets(session_secret, exporter_secret)?;
    confirmation
        .validate_shape()
        .map_err(|_| CryptoError::PairingConfirmationFailed)?;
    if confirmation.role != expected_role
        || recipient_key.public_key() != recipient_public_key(transcript, expected_role)
    {
        return Err(CryptoError::PairingConfirmationFailed);
    }

    let transcript_digest = transcript_digest(transcript)?;
    let info = hpke_info(expected_role, &transcript_digest, exporter_secret);
    let aad = confirmation_aad(expected_role);
    let plaintext = open_pairing_psk_confirmation(
        recipient_key.recipient_secret(),
        session_secret.as_bytes(),
        transcript.offer.session_id.as_bytes(),
        &info,
        confirmation.encapsulation.as_bytes(),
        confirmation.ciphertext.as_bytes(),
        &aad,
    )?;
    if plaintext.as_slice() != CONFIRMATION_BODY {
        return Err(CryptoError::PairingConfirmationFailed);
    }
    Ok(())
}

fn validate_pairing_secrets(
    session_secret: &PairingSessionSecret,
    exporter_secret: &PairingExporterSecret,
) -> Result<(), CryptoError> {
    if session_secret.as_bytes().iter().all(|byte| *byte == 0)
        || exporter_secret.as_bytes().iter().all(|byte| *byte == 0)
    {
        return Err(CryptoError::PairingConfirmationFailed);
    }
    Ok(())
}

fn transcript_digest(
    transcript: &PairingPreAuthorizationTranscript,
) -> Result<[u8; 32], CryptoError> {
    derive_pairing_transcript_digest(transcript)
        .map(|digest| digest.into_bytes())
        .map_err(|_| CryptoError::CanonicalTranscriptFailed)
}

fn recipient_public_key(
    transcript: &PairingPreAuthorizationTranscript,
    role: PairingConfirmationRole,
) -> X25519PublicKey {
    if role == PairingConfirmationRole::APPROVER {
        transcript.offer.encryption_public_key
    } else {
        transcript.challenge.approver_encryption_public_key
    }
}

fn hpke_info(
    role: PairingConfirmationRole,
    transcript_digest: &[u8; 32],
    exporter_secret: &PairingExporterSecret,
) -> Zeroizing<Vec<u8>> {
    let mut info = Zeroizing::new(Vec::with_capacity(HPKE_INFO_DOMAIN.len() + 66));
    info.extend_from_slice(HPKE_INFO_DOMAIN);
    info.extend_from_slice(&role.code().to_be_bytes());
    info.extend_from_slice(transcript_digest);
    info.extend_from_slice(exporter_secret.as_bytes());
    info
}

fn confirmation_aad(role: PairingConfirmationRole) -> Vec<u8> {
    let mut aad = Vec::with_capacity(CONFIRMATION_AAD_DOMAIN.len() + 2);
    aad.extend_from_slice(CONFIRMATION_AAD_DOMAIN);
    aad.extend_from_slice(&role.code().to_be_bytes());
    aad
}
