//! QR pairing confirmation bound to the public transcript and live Iroh connection.

use std::fmt;

use hub_core::{
    manifest::{DeviceManifest, DeviceRouteEnvelope},
    pairing::{
        PairingAuthorizationProposal, PairingConfirmation, PairingPreAuthorizationTranscript,
        PairingSessionSecret, PairingStableDeviceProofUnsigned, derive_pairing_transcript_digest,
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
    signing::{verify_device_route_signature, verify_pairing_stable_device_proof},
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
    initial_route: Option<DeviceRouteEnvelope>,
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
    let transcript_digest = derive_pairing_transcript_digest(transcript)
        .map_err(|_| CryptoError::CanonicalTranscriptFailed)?;
    let stable_device_proof =
        initiator.sign_pairing_stable_device_proof(PairingStableDeviceProofUnsigned {
            version: hub_core::wire::WireVersion::new(),
            session_id: offer.session_id,
            requested_account_id: transcript.challenge.requested_account_id,
            transcript_digest,
            device_id: initiator.device_id(),
            device_generation: initiator.generation(),
            signing_public_key: initiator.signing_key().public_key(),
            encryption_public_key: initiator.encryption_key().public_key(),
            iroh_endpoint_id: offer.initiator_endpoint_id,
        })?;
    let proposal = PairingAuthorizationProposal {
        version: hub_core::wire::WireVersion::new(),
        session_id: offer.session_id,
        requested_account_id: transcript.challenge.requested_account_id,
        initiator_device_id: initiator.device_id(),
        proposed_device_generation: initiator.generation(),
        signing_public_key: initiator.signing_key().public_key(),
        encryption_public_key: initiator.encryption_key().public_key(),
        transcript_digest,
        stable_device_proof,
        initial_route,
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
    verify_pairing_stable_device_proof(proposal.signing_public_key, &proposal.stable_device_proof)?;
    validate_hpke_public_key(proposal.encryption_public_key)?;
    Ok(VerifiedPairingAuthorizationProposal(proposal.clone()))
}

pub fn verify_pairing_initial_route_for_manifest(
    proposal: &PairingAuthorizationProposal,
    manifest: &DeviceManifest,
) -> Result<(), CryptoError> {
    let Some(route) = &proposal.initial_route else {
        return Ok(());
    };
    proposal
        .validate_initial_route_shape()
        .map_err(|_| CryptoError::InvalidProtocolBody)?;
    manifest
        .validate_integrity()
        .map_err(|_| CryptoError::InvalidProtocolBody)?;
    let entry = manifest
        .id_body
        .active_devices
        .as_slice()
        .iter()
        .find(|entry| {
            entry.device_id == proposal.initiator_device_id
                && entry.device_generation == proposal.proposed_device_generation
        })
        .ok_or(CryptoError::SelectorMismatch)?;
    if manifest.id_body.account_id != proposal.requested_account_id
        || entry.signing_public_key != proposal.signing_public_key
        || entry.encryption_public_key != proposal.encryption_public_key
        || entry.iroh_endpoint_id != proposal.stable_device_proof.unsigned.iroh_endpoint_id
    {
        return Err(CryptoError::SelectorMismatch);
    }
    verify_device_route_signature(entry.signing_public_key, route)
}

pub fn verify_pairing_approver_route_for_manifest(
    transcript: &PairingPreAuthorizationTranscript,
    manifest: &DeviceManifest,
) -> Result<(), CryptoError> {
    transcript
        .validate_for_derived_manifest(manifest)
        .map_err(|_| CryptoError::InvalidProtocolBody)?;
    transcript
        .challenge
        .validate_approver_route_shape()
        .map_err(|_| CryptoError::InvalidProtocolBody)?;
    let Some(route) = &transcript.challenge.approver_route else {
        return Ok(());
    };
    let entry = manifest
        .id_body
        .active_devices
        .as_slice()
        .iter()
        .find(|entry| {
            entry.device_id == transcript.challenge.approver_device_id
                && entry.device_generation == transcript.challenge.approver_device_generation
        })
        .ok_or(CryptoError::SelectorMismatch)?;
    verify_device_route_signature(entry.signing_public_key, route)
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
