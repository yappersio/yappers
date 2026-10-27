//! QR-PSK encrypted pairing bootstrap and durable-install confirmation.

use hub_core::{
    bounded::BoundedBytes,
    codec::{decode_canonical_body, encode_canonical_body},
    pairing::{
        PairingPreAuthorizationTranscript, PairingSessionSecret, derive_pairing_transcript_digest,
    },
    pairing_bootstrap::{
        PairingBootstrapBundle, PairingBootstrapConfirmation, PairingBootstrapEnvelope,
        PairingBootstrapHash, derive_pairing_bootstrap_hash,
    },
    wire::{HpkeEncapsulation, PairingConfirmationCiphertext, WireVersion},
};
use zeroize::Zeroizing;

use crate::{
    CryptoError, DeviceEncryptionKey, EntropySource, PairingExporterSecret,
    provider::{open_pairing_psk_payload, seal_pairing_psk_payload, validate_hpke_public_key},
    signing::{verify_device_route_signature, verify_root_governance},
};

const BOOTSTRAP_INFO_DOMAIN: &[u8] = b"hub.pairing-bootstrap-hpke-info.v1";
const BOOTSTRAP_AAD_DOMAIN: &[u8] = b"hub.pairing-bootstrap-aad.v1";
const BOOTSTRAP_PURPOSE: u16 = 1;
const CONFIRMATION_PURPOSE: u16 = 2;
const CONFIRMATION_BODY: &[u8; 32] = b"hub.pairing.bootstrap.confirm.v1";

pub fn seal_pairing_bootstrap(
    session_secret: &PairingSessionSecret,
    exporter_secret: &PairingExporterSecret,
    transcript: &PairingPreAuthorizationTranscript,
    bundle: &PairingBootstrapBundle,
    entropy: &mut impl EntropySource,
) -> Result<PairingBootstrapEnvelope, CryptoError> {
    validate_secrets(session_secret, exporter_secret)?;
    bundle
        .validate_for_transcript(transcript)
        .map_err(|_| CryptoError::InvalidProtocolBody)?;
    verify_bundle_crypto(bundle)?;
    let plaintext = Zeroizing::new(
        encode_canonical_body(bundle).map_err(|_| CryptoError::CanonicalTranscriptFailed)?,
    );
    let bootstrap_hash = derive_pairing_bootstrap_hash(bundle)
        .map_err(|_| CryptoError::CanonicalTranscriptFailed)?;
    let binding = Binding::from_bundle(bundle, bootstrap_hash);
    let info = hpke_info(&binding, exporter_secret, BOOTSTRAP_PURPOSE);
    let aad = hpke_aad(&binding, BOOTSTRAP_PURPOSE);
    let (encapsulation, ciphertext) = seal_pairing_psk_payload(
        transcript.offer.encryption_public_key,
        session_secret.as_bytes(),
        transcript.offer.session_id.as_bytes(),
        &info,
        &plaintext,
        &aad,
        entropy,
    )?;
    Ok(PairingBootstrapEnvelope {
        ext: Default::default(),
        version: WireVersion::new(),
        session_id: binding.session_id,
        transcript_digest: binding.transcript_digest,
        authorization_operation_id: binding.authorization_operation_id,
        bootstrap_hash,
        encapsulation: HpkeEncapsulation::from_bytes(encapsulation),
        ciphertext: BoundedBytes::new(ciphertext).map_err(|_| CryptoError::InvalidProtocolBody)?,
    })
}

pub struct OpenedPairingBootstrap {
    bundle: PairingBootstrapBundle,
    manifest: hub_core::manifest::DeviceManifest,
    binding: Binding,
}

impl OpenedPairingBootstrap {
    #[must_use]
    pub fn bundle(&self) -> &PairingBootstrapBundle {
        &self.bundle
    }

    /// Parsed manifest whose keys and bundle bindings were checked; complete
    /// accepted account governance remains a separate required validation.
    pub fn manifest(&self) -> &hub_core::manifest::DeviceManifest {
        &self.manifest
    }

    pub(crate) const fn bootstrap_hash(&self) -> PairingBootstrapHash {
        self.binding.bootstrap_hash
    }
}

impl std::fmt::Debug for OpenedPairingBootstrap {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("OpenedPairingBootstrap([VERIFIED])")
    }
}

pub fn open_pairing_bootstrap(
    recipient_key: &DeviceEncryptionKey,
    session_secret: &PairingSessionSecret,
    exporter_secret: &PairingExporterSecret,
    transcript: &PairingPreAuthorizationTranscript,
    envelope: &PairingBootstrapEnvelope,
) -> Result<OpenedPairingBootstrap, CryptoError> {
    validate_secrets(session_secret, exporter_secret)?;
    envelope
        .validate_shape()
        .map_err(|_| CryptoError::PairingConfirmationFailed)?;
    let expected_digest = derive_pairing_transcript_digest(transcript)
        .map_err(|_| CryptoError::CanonicalTranscriptFailed)?;
    if recipient_key.public_key() != transcript.offer.encryption_public_key
        || envelope.session_id != transcript.offer.session_id
        || envelope.transcript_digest != expected_digest
    {
        return Err(CryptoError::PairingConfirmationFailed);
    }
    let binding = Binding::from_envelope(envelope);
    let info = hpke_info(&binding, exporter_secret, BOOTSTRAP_PURPOSE);
    let aad = hpke_aad(&binding, BOOTSTRAP_PURPOSE);
    let plaintext = open_pairing_psk_payload(
        recipient_key.recipient_secret(),
        session_secret.as_bytes(),
        transcript.offer.session_id.as_bytes(),
        &info,
        envelope.encapsulation.as_bytes(),
        envelope.ciphertext.as_slice(),
        &aad,
    )?;
    let bundle = decode_canonical_body::<PairingBootstrapBundle>(&plaintext)
        .map_err(|_| CryptoError::PairingConfirmationFailed)?;
    bundle
        .validate_for_transcript(transcript)
        .map_err(|_| CryptoError::PairingConfirmationFailed)?;
    let manifest = verify_bundle_crypto(&bundle)?;
    if bundle.authorization_operation_id != envelope.authorization_operation_id
        || derive_pairing_bootstrap_hash(&bundle)
            .map_err(|_| CryptoError::PairingConfirmationFailed)?
            != envelope.bootstrap_hash
    {
        return Err(CryptoError::PairingConfirmationFailed);
    }
    Ok(OpenedPairingBootstrap {
        bundle,
        manifest,
        binding,
    })
}

pub fn seal_pairing_bootstrap_confirmation(
    session_secret: &PairingSessionSecret,
    exporter_secret: &PairingExporterSecret,
    transcript: &PairingPreAuthorizationTranscript,
    opened: &OpenedPairingBootstrap,
    activation: &hub_core::governance::GovernanceEnvelope,
    entropy: &mut impl EntropySource,
) -> Result<PairingBootstrapConfirmation, CryptoError> {
    validate_secrets(session_secret, exporter_secret)?;
    crate::verify_governance_operation_crypto(opened.manifest.id_body.account_id, activation)?;
    let hub_core::governance::GovernanceSigner::Device { signing_public_key } = activation.signer
    else {
        return Err(CryptoError::PairingConfirmationFailed);
    };
    if signing_public_key
        != opened
            .bundle
            .authorized_target()
            .map_err(|_| CryptoError::PairingConfirmationFailed)?
            .signing_public_key
    {
        return Err(CryptoError::PairingConfirmationFailed);
    }
    let binding = opened.binding;
    let digest = derive_pairing_transcript_digest(transcript)
        .map_err(|_| CryptoError::CanonicalTranscriptFailed)?;
    if binding.session_id != transcript.offer.session_id || binding.transcript_digest != digest {
        return Err(CryptoError::PairingConfirmationFailed);
    }
    let info = hpke_info(&binding, exporter_secret, CONFIRMATION_PURPOSE);
    let aad = hpke_aad(&binding, CONFIRMATION_PURPOSE);
    let (encapsulation, ciphertext) = seal_pairing_psk_payload(
        transcript.challenge.approver_encryption_public_key,
        session_secret.as_bytes(),
        transcript.offer.session_id.as_bytes(),
        &info,
        CONFIRMATION_BODY,
        &aad,
        entropy,
    )?;
    Ok(PairingBootstrapConfirmation {
        ext: Default::default(),
        activation: activation.clone(),
        version: WireVersion::new(),
        session_id: binding.session_id,
        authorization_operation_id: binding.authorization_operation_id,
        bootstrap_hash: binding.bootstrap_hash,
        encapsulation: HpkeEncapsulation::from_bytes(encapsulation),
        ciphertext: PairingConfirmationCiphertext::from_bytes(
            ciphertext
                .try_into()
                .map_err(|_| CryptoError::PairingConfirmationFailed)?,
        ),
    })
}

pub fn open_pairing_bootstrap_confirmation(
    recipient_key: &DeviceEncryptionKey,
    session_secret: &PairingSessionSecret,
    exporter_secret: &PairingExporterSecret,
    transcript: &PairingPreAuthorizationTranscript,
    envelope: &PairingBootstrapEnvelope,
    confirmation: &PairingBootstrapConfirmation,
) -> Result<(), CryptoError> {
    validate_secrets(session_secret, exporter_secret)?;
    validate_envelope_for_transcript(envelope, transcript)?;
    confirmation
        .validate_shape()
        .map_err(|_| CryptoError::PairingConfirmationFailed)?;
    let binding = Binding::from_envelope(envelope);
    if recipient_key.public_key() != transcript.challenge.approver_encryption_public_key
        || confirmation.session_id != binding.session_id
        || confirmation.authorization_operation_id != binding.authorization_operation_id
        || confirmation.bootstrap_hash != binding.bootstrap_hash
    {
        return Err(CryptoError::PairingConfirmationFailed);
    }
    let info = hpke_info(&binding, exporter_secret, CONFIRMATION_PURPOSE);
    let aad = hpke_aad(&binding, CONFIRMATION_PURPOSE);
    let plaintext = open_pairing_psk_payload(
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

fn verify_bundle_crypto(
    bundle: &PairingBootstrapBundle,
) -> Result<hub_core::manifest::DeviceManifest, CryptoError> {
    let manifest = bundle.manifest.decode().map_err(crate::canonical::error)?;
    let account_id = manifest.id_body.account_id;
    verify_root_governance(account_id, &bundle.authorization_operation)?;
    for entry in manifest.id_body.active_devices.as_slice() {
        validate_hpke_public_key(entry.encryption_public_key)?;
    }
    let source = manifest
        .id_body
        .active_devices
        .as_slice()
        .iter()
        .find(|entry| {
            entry.device_id == bundle.source_device_id
                && entry.device_generation == bundle.source_device_generation
        })
        .ok_or(CryptoError::PairingConfirmationFailed)?;
    if source.iroh_endpoint_id != bundle.source_endpoint_id {
        return Err(CryptoError::SelectorMismatch);
    }
    bundle
        .validate_source_route_shape()
        .map_err(|_| CryptoError::InvalidProtocolBody)?;
    if let Some(route) = &bundle.source_route {
        verify_device_route_signature(source.signing_public_key, route)?;
    }
    Ok(manifest)
}

#[derive(Clone, Copy)]
struct Binding {
    session_id: hub_core::ids::PairingSessionId,
    transcript_digest: hub_core::wire::PairingTranscriptDigest,
    authorization_operation_id: hub_core::ids::GovernanceOpId,
    bootstrap_hash: PairingBootstrapHash,
}

impl Binding {
    fn from_bundle(bundle: &PairingBootstrapBundle, bootstrap_hash: PairingBootstrapHash) -> Self {
        Self {
            session_id: bundle.session_id,
            transcript_digest: bundle.transcript_digest,
            authorization_operation_id: bundle.authorization_operation_id,
            bootstrap_hash,
        }
    }
    fn from_envelope(envelope: &PairingBootstrapEnvelope) -> Self {
        Self {
            session_id: envelope.session_id,
            transcript_digest: envelope.transcript_digest,
            authorization_operation_id: envelope.authorization_operation_id,
            bootstrap_hash: envelope.bootstrap_hash,
        }
    }
}

fn hpke_info(
    binding: &Binding,
    exporter: &PairingExporterSecret,
    purpose: u16,
) -> Zeroizing<Vec<u8>> {
    let mut value = Zeroizing::new(Vec::with_capacity(BOOTSTRAP_INFO_DOMAIN.len() + 150));
    value.extend_from_slice(BOOTSTRAP_INFO_DOMAIN);
    value.extend_from_slice(&purpose.to_be_bytes());
    value.extend_from_slice(binding.session_id.as_bytes());
    value.extend_from_slice(binding.transcript_digest.as_bytes());
    value.extend_from_slice(exporter.as_bytes());
    value.extend_from_slice(binding.authorization_operation_id.as_bytes());
    value.extend_from_slice(binding.bootstrap_hash.as_bytes());
    value
}

fn hpke_aad(binding: &Binding, purpose: u16) -> Vec<u8> {
    let mut value = Vec::with_capacity(BOOTSTRAP_AAD_DOMAIN.len() + 114);
    value.extend_from_slice(BOOTSTRAP_AAD_DOMAIN);
    value.extend_from_slice(&purpose.to_be_bytes());
    value.extend_from_slice(binding.session_id.as_bytes());
    value.extend_from_slice(binding.transcript_digest.as_bytes());
    value.extend_from_slice(binding.authorization_operation_id.as_bytes());
    value.extend_from_slice(binding.bootstrap_hash.as_bytes());
    value
}

fn validate_secrets(
    session: &PairingSessionSecret,
    exporter: &PairingExporterSecret,
) -> Result<(), CryptoError> {
    if session.as_bytes().iter().all(|byte| *byte == 0)
        || exporter.as_bytes().iter().all(|byte| *byte == 0)
    {
        return Err(CryptoError::PairingConfirmationFailed);
    }
    Ok(())
}

fn validate_envelope_for_transcript(
    envelope: &PairingBootstrapEnvelope,
    transcript: &PairingPreAuthorizationTranscript,
) -> Result<(), CryptoError> {
    envelope
        .validate_shape()
        .map_err(|_| CryptoError::InvalidProtocolBody)?;
    let digest = derive_pairing_transcript_digest(transcript)
        .map_err(|_| CryptoError::CanonicalTranscriptFailed)?;
    if envelope.session_id != transcript.offer.session_id || envelope.transcript_digest != digest {
        return Err(CryptoError::PairingConfirmationFailed);
    }
    Ok(())
}
