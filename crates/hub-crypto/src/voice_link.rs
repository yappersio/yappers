//! Device-signed voice link proofs bound to the link connection's TLS
//! exporter secret (plan milestone M12, ADR 0055 owner decision 19's
//! handshake reused for voice links). Shape and exporter/transcript binding
//! are checked here; that each side is a current participant of the named
//! voice channel with voice standing, and that its signing key is the named
//! device's in its account's current manifest, are the caller's checks.

use std::fmt;

use hub_core::{
    voice_link::{
        SignedVoiceLinkProof, VoiceLinkProofUnsigned, VoiceLinkRole, VoiceLinkTranscript,
        derive_voice_link_transcript_digest,
    },
    wire::{Ed25519PublicKey, VoiceLinkExporterBinding, WireVersion},
};
use zeroize::{Zeroize, ZeroizeOnDrop};

use crate::{CryptoError, DeviceKeyBundle, verify_voice_link_device_proof_signature};

/// Exporter label a voice link derives its [`VoiceLinkExporterSecret`] under.
pub const VOICE_LINK_EXPORTER_LABEL: &[u8] = b"EXPORTER-hub-voice-link-v1";
const EXPORTER_BINDING_DOMAIN: &str = "hub.voice-link-exporter-binding.v1";

#[derive(PartialEq, Eq, Zeroize, ZeroizeOnDrop)]
pub struct VoiceLinkExporterSecret([u8; 32]);

impl VoiceLinkExporterSecret {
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

impl fmt::Debug for VoiceLinkExporterSecret {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("VoiceLinkExporterSecret([REDACTED])")
    }
}

/// The exporter context of one link: its transcript digest, so the secret is
/// bound to both hellos.
pub fn voice_link_exporter_context(
    transcript: &VoiceLinkTranscript,
) -> Result<[u8; 32], CryptoError> {
    derive_voice_link_transcript_digest(transcript)
        .map(|digest| digest.into_bytes())
        .map_err(|_| CryptoError::CanonicalTranscriptFailed)
}

/// Signs `role`'s proof over `transcript`, bound to `exporter_secret`. The
/// transcript's hello for `role` must name this device, generation and
/// signing key.
pub fn sign_voice_link_proof(
    device: &DeviceKeyBundle,
    transcript: &VoiceLinkTranscript,
    role: VoiceLinkRole,
    exporter_secret: &VoiceLinkExporterSecret,
) -> Result<SignedVoiceLinkProof, CryptoError> {
    transcript
        .validate_shape()
        .map_err(|_| CryptoError::InvalidProtocolBody)?;
    let hello = transcript.hello(role);
    if hello.device_id != device.device_id()
        || hello.device_generation != device.generation()
        || hello.device_signing_public_key != device.signing_key().public_key()
    {
        return Err(CryptoError::SigningIdentityMismatch);
    }
    let transcript_digest = derive_voice_link_transcript_digest(transcript)
        .map_err(|_| CryptoError::CanonicalTranscriptFailed)?;
    device.sign_voice_link_proof(VoiceLinkProofUnsigned {
        ext: Default::default(),
        version: WireVersion::new(),
        role,
        transcript_digest,
        exporter_binding: derive_exporter_binding(transcript_digest.as_bytes(), exporter_secret),
    })
}

/// Verifies transcript/exporter binding and the device signature only.
///
/// `verified_signing_public_key` must be the key the caller holds for
/// `expected_role`'s hello; checking it against that device's current
/// manifest entry is the caller's.
pub fn verify_voice_link_proof(
    transcript: &VoiceLinkTranscript,
    expected_role: VoiceLinkRole,
    exporter_secret: &VoiceLinkExporterSecret,
    verified_signing_public_key: Ed25519PublicKey,
    proof: &SignedVoiceLinkProof,
) -> Result<(), CryptoError> {
    transcript
        .validate_shape()
        .map_err(|_| CryptoError::InvalidProtocolBody)?;
    proof
        .validate_shape()
        .map_err(|_| CryptoError::InvalidProtocolBody)?;
    let transcript_digest = derive_voice_link_transcript_digest(transcript)
        .map_err(|_| CryptoError::CanonicalTranscriptFailed)?;
    if proof.unsigned.role != expected_role
        || proof.unsigned.transcript_digest != transcript_digest
        || proof.unsigned.exporter_binding
            != derive_exporter_binding(transcript_digest.as_bytes(), exporter_secret)
        || transcript.hello(expected_role).device_signing_public_key != verified_signing_public_key
    {
        return Err(CryptoError::InvalidProtocolBody);
    }
    verify_voice_link_device_proof_signature(verified_signing_public_key, proof)
}

fn derive_exporter_binding(
    transcript_digest: &[u8; 32],
    exporter_secret: &VoiceLinkExporterSecret,
) -> VoiceLinkExporterBinding {
    let mut input = [0_u8; 64];
    input[..32].copy_from_slice(transcript_digest);
    input[32..].copy_from_slice(exporter_secret.as_bytes());
    VoiceLinkExporterBinding::from_bytes(blake3::derive_key(EXPORTER_BINDING_DOMAIN, &input))
}

#[cfg(test)]
mod tests {
    use hub_core::{
        ids::{AccountId, ManifestId, RoomChannelId, RoomId},
        voice_link::VoiceLinkHello,
        voice_state::VoiceJoinId,
        wire::VoiceLinkNonce,
    };

    use crate::{EntropyError, EntropySource};

    use super::*;

    struct MarkerEntropy(u8);

    impl EntropySource for MarkerEntropy {
        fn fill(&mut self, destination: &mut [u8]) -> Result<(), EntropyError> {
            destination.fill(self.0);
            self.0 = self.0.checked_add(1).ok_or(EntropyError::Unavailable)?;
            Ok(())
        }
    }

    struct Fixture {
        device_a: DeviceKeyBundle,
        device_b: DeviceKeyBundle,
        transcript: VoiceLinkTranscript,
    }

    impl Fixture {
        fn new() -> Self {
            let device_a = DeviceKeyBundle::generate(1, &mut MarkerEntropy(10)).unwrap();
            let device_b = DeviceKeyBundle::generate(1, &mut MarkerEntropy(20)).unwrap();
            let hello = |device: &DeviceKeyBundle, account_byte: u8| VoiceLinkHello {
                ext: Default::default(),
                version: WireVersion::new(),
                room_id: RoomId::from_bytes([90; 32]),
                channel_id: RoomChannelId::from_bytes([91; 32]),
                account_id: AccountId::from_bytes([account_byte; 32]),
                device_id: device.device_id(),
                device_generation: device.generation(),
                manifest_id: ManifestId::from_bytes([account_byte.wrapping_add(1); 32]),
                device_signing_public_key: device.signing_key().public_key(),
                join_id: VoiceJoinId::from_bytes([account_byte.wrapping_add(2); 16]),
                nonce: VoiceLinkNonce::from_bytes([account_byte.wrapping_add(3); 32]),
                issued_at_ms: 1_000,
                expires_at_ms: 5_000,
            };
            Self {
                transcript: VoiceLinkTranscript {
                    version: WireVersion::new(),
                    initiator: hello(&device_a, 30),
                    responder: hello(&device_b, 40),
                },
                device_a,
                device_b,
            }
        }
    }

    #[test]
    fn voice_link_proofs_bind_transcript_and_exporter_for_both_roles() {
        let fixture = Fixture::new();
        let exporter = VoiceLinkExporterSecret::try_from_bytes([60; 32]).unwrap();
        for (device, role) in [
            (&fixture.device_a, VoiceLinkRole::INITIATOR),
            (&fixture.device_b, VoiceLinkRole::RESPONDER),
        ] {
            let proof =
                sign_voice_link_proof(device, &fixture.transcript, role, &exporter).unwrap();
            verify_voice_link_proof(
                &fixture.transcript,
                role,
                &exporter,
                fixture.transcript.hello(role).device_signing_public_key,
                &proof,
            )
            .unwrap();
        }
    }

    #[test]
    fn voice_link_proof_under_another_exporter_role_key_or_transcript_is_refused() {
        let fixture = Fixture::new();
        let exporter = VoiceLinkExporterSecret::try_from_bytes([60; 32]).unwrap();
        let other_exporter = VoiceLinkExporterSecret::try_from_bytes([61; 32]).unwrap();
        let proof = sign_voice_link_proof(
            &fixture.device_a,
            &fixture.transcript,
            VoiceLinkRole::INITIATOR,
            &exporter,
        )
        .unwrap();
        let initiator_key = fixture.transcript.initiator.device_signing_public_key;
        let responder_key = fixture.transcript.responder.device_signing_public_key;

        // Another link's exporter secret.
        assert!(
            verify_voice_link_proof(
                &fixture.transcript,
                VoiceLinkRole::INITIATOR,
                &other_exporter,
                initiator_key,
                &proof,
            )
            .is_err()
        );
        // The other role.
        assert!(
            verify_voice_link_proof(
                &fixture.transcript,
                VoiceLinkRole::RESPONDER,
                &exporter,
                responder_key,
                &proof,
            )
            .is_err()
        );
        // The other device's key.
        assert!(
            verify_voice_link_proof(
                &fixture.transcript,
                VoiceLinkRole::INITIATOR,
                &exporter,
                responder_key,
                &proof,
            )
            .is_err()
        );
        // A transcript naming another voice channel.
        let mut other_channel = fixture.transcript;
        other_channel.initiator.channel_id = RoomChannelId::from_bytes([92; 32]);
        other_channel.responder.channel_id = RoomChannelId::from_bytes([92; 32]);
        assert!(
            verify_voice_link_proof(
                &other_channel,
                VoiceLinkRole::INITIATOR,
                &exporter,
                initiator_key,
                &proof,
            )
            .is_err()
        );
    }

    #[test]
    fn only_the_named_device_signs_its_role() {
        let fixture = Fixture::new();
        let exporter = VoiceLinkExporterSecret::try_from_bytes([60; 32]).unwrap();
        assert!(matches!(
            sign_voice_link_proof(
                &fixture.device_b,
                &fixture.transcript,
                VoiceLinkRole::INITIATOR,
                &exporter,
            ),
            Err(CryptoError::SigningIdentityMismatch)
        ));
        assert!(VoiceLinkExporterSecret::try_from_bytes([0; 32]).is_err());
    }
}
