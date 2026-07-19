//! Device-signed live-audio proofs bound to Iroh TLS exporters.

use std::fmt;

use hub_core::{
    audio_session::{
        AudioSessionHelloTranscript, AudioSessionParameters, AudioSessionParticipantBinding,
        AudioSessionProof, AudioSessionProofUnsigned, AudioSessionRole, AudioSessionTranscript,
    },
    codec::encode_canonical_body,
    manifest::DeviceManifest,
    wire::{
        AudioAdmissionSecret, AudioSessionExporterDigest, WireVersion,
        derive_audio_admission_capability_id,
    },
};
use zeroize::{Zeroize, ZeroizeOnDrop};

use crate::{
    CryptoError, DeviceKeyBundle,
    signing::{verify_audio_session_proof_signature, verify_transport_binding},
};

pub use hub_core::audio_session::AUDIO_SESSION_EXPORTER_LABEL;

const EXPORTER_CONTEXT_DOMAIN: &str = "hub.live-audio-session-exporter-context.v1";
const EXPORTER_DIGEST_DOMAIN: &str = "hub.live-audio-session-exporter-digest.v1";

#[derive(PartialEq, Eq, Zeroize, ZeroizeOnDrop)]
pub struct AudioSessionExporterSecret([u8; 32]);

impl AudioSessionExporterSecret {
    pub fn try_from_bytes(bytes: [u8; 32]) -> Result<Self, CryptoError> {
        if bytes.iter().all(|byte| *byte == 0) {
            return Err(CryptoError::InvalidProtocolBody);
        }
        Ok(Self(bytes))
    }

    const fn as_bytes(&self) -> &[u8; 32] {
        &self.0
    }
}

impl fmt::Debug for AudioSessionExporterSecret {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("AudioSessionExporterSecret([REDACTED])")
    }
}

pub fn audio_session_exporter_context(
    transcript: &AudioSessionHelloTranscript,
) -> Result<[u8; 32], CryptoError> {
    transcript
        .validate_shape()
        .map_err(|_| CryptoError::InvalidProtocolBody)?;
    let canonical =
        encode_canonical_body(transcript).map_err(|_| CryptoError::CanonicalTranscriptFailed)?;
    Ok(blake3::derive_key(EXPORTER_CONTEXT_DOMAIN, &canonical))
}

pub fn bind_audio_session_exporter(
    hello_transcript: AudioSessionHelloTranscript,
    exporter_secret: &AudioSessionExporterSecret,
) -> Result<AudioSessionTranscript, CryptoError> {
    hello_transcript
        .validate_shape()
        .map_err(|_| CryptoError::InvalidProtocolBody)?;
    let transcript = AudioSessionTranscript {
        version: WireVersion::new(),
        hello_transcript,
        tls_exporter_digest: exporter_digest(exporter_secret),
    };
    transcript
        .validate_shape()
        .map_err(|_| CryptoError::InvalidProtocolBody)?;
    Ok(transcript)
}

pub fn create_audio_session_proof(
    device: &DeviceKeyBundle,
    current_manifest: &DeviceManifest,
    expected_parameters: AudioSessionParameters,
    transcript: &AudioSessionTranscript,
    role: AudioSessionRole,
    exporter_secret: &AudioSessionExporterSecret,
    admission_secret: Option<&AudioAdmissionSecret>,
) -> Result<AudioSessionProof, CryptoError> {
    validate_transcript(transcript, expected_parameters, exporter_secret)?;
    let participant = participant(transcript, role);
    let entry = validate_manifest_participant(current_manifest, participant)?;
    if participant.participant.device_id != device.device_id()
        || participant.participant.device_generation != device.generation()
        || entry.signing_public_key != device.signing_key().public_key()
    {
        return Err(CryptoError::SigningIdentityMismatch);
    }
    let admission_secret = expected_admission_secret(transcript, role, admission_secret)?;
    let transcript_id = transcript
        .transcript_id()
        .map_err(|_| CryptoError::CanonicalTranscriptFailed)?;
    device.sign_audio_session_proof(AudioSessionProofUnsigned {
        version: WireVersion::new(),
        role,
        transcript_id,
        admission_secret,
    })
}

pub fn verify_audio_session_proof(
    expected_parameters: AudioSessionParameters,
    transcript: &AudioSessionTranscript,
    expected_role: AudioSessionRole,
    exporter_secret: &AudioSessionExporterSecret,
    current_manifest: &DeviceManifest,
    proof: &AudioSessionProof,
) -> Result<(), CryptoError> {
    validate_transcript(transcript, expected_parameters, exporter_secret)?;
    let participant = participant(transcript, expected_role);
    let entry = validate_manifest_participant(current_manifest, participant)?;
    proof
        .validate_exact(*transcript, expected_role, entry.signing_public_key)
        .map_err(|_| CryptoError::InvalidProtocolBody)?;
    verify_audio_session_proof_signature(entry.signing_public_key, proof)
}

fn validate_transcript(
    transcript: &AudioSessionTranscript,
    expected_parameters: AudioSessionParameters,
    exporter_secret: &AudioSessionExporterSecret,
) -> Result<(), CryptoError> {
    transcript
        .validate_exact(expected_parameters, exporter_digest(exporter_secret))
        .map_err(|_| CryptoError::InvalidProtocolBody)
}

fn participant(
    transcript: &AudioSessionTranscript,
    role: AudioSessionRole,
) -> AudioSessionParticipantBinding {
    let parameters = transcript.hello_transcript.initiator_hello.parameters;
    if role == AudioSessionRole::INITIATOR {
        parameters.offerer
    } else {
        parameters.answerer
    }
}

fn validate_manifest_participant(
    manifest: &DeviceManifest,
    participant: AudioSessionParticipantBinding,
) -> Result<&hub_core::manifest::ActiveDeviceEntry, CryptoError> {
    manifest
        .validate_integrity()
        .map_err(|_| CryptoError::InvalidProtocolBody)?;
    if manifest.id_body.account_id != participant.participant.account_id
        || manifest.manifest_id != participant.participant.manifest_id
    {
        return Err(CryptoError::SelectorMismatch);
    }
    let entry = manifest
        .id_body
        .active_devices
        .as_slice()
        .iter()
        .find(|entry| {
            entry.device_id == participant.participant.device_id
                && entry.device_generation == participant.participant.device_generation
        })
        .ok_or(CryptoError::SelectorMismatch)?;
    verify_transport_binding(entry.signing_public_key, &entry.transport_binding)?;
    let binding = &entry.transport_binding.unsigned;
    if binding.iroh_endpoint_id != participant.endpoint_id
        || binding.addressing_generation != participant.addressing_generation
    {
        return Err(CryptoError::SelectorMismatch);
    }
    Ok(entry)
}

fn exporter_digest(secret: &AudioSessionExporterSecret) -> AudioSessionExporterDigest {
    AudioSessionExporterDigest::from_bytes(blake3::derive_key(
        EXPORTER_DIGEST_DOMAIN,
        secret.as_bytes(),
    ))
}

fn expected_admission_secret(
    transcript: &AudioSessionTranscript,
    role: AudioSessionRole,
    secret: Option<&AudioAdmissionSecret>,
) -> Result<Option<AudioAdmissionSecret>, CryptoError> {
    if role == AudioSessionRole::RESPONDER {
        return if secret.is_none() {
            Ok(None)
        } else {
            Err(CryptoError::InvalidProtocolBody)
        };
    }
    let secret = secret.ok_or(CryptoError::InvalidProtocolBody)?;
    let capability_id = transcript
        .hello_transcript
        .initiator_hello
        .parameters
        .admission_capability_id;
    if derive_audio_admission_capability_id(secret) != capability_id {
        return Err(CryptoError::SelectorMismatch);
    }
    Ok(Some(*secret))
}
