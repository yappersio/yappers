//! Device-signed scoped room-session proofs bound to the authenticated
//! [`hub_net::scoped_link::ScopedLink`] exporter secret (ADR 0055 "Scoped
//! room session carriers", S8/S11a). Mirrors `room_session.rs`'s legacy
//! Hello/Proof/Ready proof helpers without their legacy semantics: shape and
//! exporter/transcript binding are checked here; manifest/account authority
//! is exchanged separately over the scoped session (owner decision "Authority
//! exchange" -- G11) and is never embedded in the Hello.

use std::fmt;

use hub_core::{
    room_scoped_session::{
        RoomScopedProofUnsigned, RoomScopedSessionRole, RoomScopedTranscript,
        SignedRoomScopedProof, derive_room_scoped_session_transcript_digest,
    },
    wire::{Ed25519PublicKey, RoomScopedSessionExporterBinding, WireVersion},
};
use zeroize::{Zeroize, ZeroizeOnDrop};

use crate::{
    CryptoError, DeviceKeyBundle,
    verify_room_scoped_session_proof_signature as verify_device_signature,
};

/// Exporter label for [`ScopedLink::export_secret`], mirroring
/// [`crate::ROOM_SESSION_EXPORTER_LABEL`]'s legacy counterpart.
pub const ROOM_SCOPED_SESSION_EXPORTER_LABEL: &[u8] = b"EXPORTER-hub-room-scoped-session-v1";
const EXPORTER_BINDING_DOMAIN: &str = "hub.room-scoped-session-exporter-binding.v1";

#[derive(PartialEq, Eq, Zeroize, ZeroizeOnDrop)]
pub struct RoomScopedSessionExporterSecret([u8; 32]);

impl RoomScopedSessionExporterSecret {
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

impl fmt::Debug for RoomScopedSessionExporterSecret {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("RoomScopedSessionExporterSecret([REDACTED])")
    }
}

pub fn room_scoped_session_exporter_context(
    transcript: &RoomScopedTranscript,
) -> Result<[u8; 32], CryptoError> {
    derive_room_scoped_session_transcript_digest(transcript)
        .map(|digest| digest.into_bytes())
        .map_err(|_| CryptoError::CanonicalTranscriptFailed)
}

pub fn sign_room_scoped_proof(
    device: &DeviceKeyBundle,
    transcript: &RoomScopedTranscript,
    role: RoomScopedSessionRole,
    exporter_secret: &RoomScopedSessionExporterSecret,
) -> Result<SignedRoomScopedProof, CryptoError> {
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
    let transcript_digest = derive_room_scoped_session_transcript_digest(transcript)
        .map_err(|_| CryptoError::CanonicalTranscriptFailed)?;
    device.sign_room_scoped_session_proof(RoomScopedProofUnsigned {
        version: WireVersion::new(),
        role,
        transcript_digest,
        exporter_binding: derive_exporter_binding(transcript_digest.as_bytes(), exporter_secret),
    })
}

/// Verifies transcript/exporter binding and the device signature only.
///
/// `verified_signing_public_key` must already be authorized for the exact
/// scoped-session hello and its account authority by the caller (the
/// separate G11 authority exchange, not this module).
pub fn verify_room_scoped_proof_signature(
    transcript: &RoomScopedTranscript,
    expected_role: RoomScopedSessionRole,
    exporter_secret: &RoomScopedSessionExporterSecret,
    verified_signing_public_key: Ed25519PublicKey,
    proof: &SignedRoomScopedProof,
) -> Result<(), CryptoError> {
    transcript
        .validate_shape()
        .map_err(|_| CryptoError::InvalidProtocolBody)?;
    proof
        .validate_shape()
        .map_err(|_| CryptoError::InvalidProtocolBody)?;
    let transcript_digest = derive_room_scoped_session_transcript_digest(transcript)
        .map_err(|_| CryptoError::CanonicalTranscriptFailed)?;
    if proof.unsigned.role != expected_role
        || proof.unsigned.transcript_digest != transcript_digest
        || proof.unsigned.exporter_binding
            != derive_exporter_binding(transcript_digest.as_bytes(), exporter_secret)
        || transcript.hello(expected_role).device_signing_public_key != verified_signing_public_key
    {
        return Err(CryptoError::InvalidProtocolBody);
    }
    verify_device_signature(verified_signing_public_key, proof)
}

fn derive_exporter_binding(
    transcript_digest: &[u8; 32],
    exporter_secret: &RoomScopedSessionExporterSecret,
) -> RoomScopedSessionExporterBinding {
    let mut input = [0_u8; 64];
    input[..32].copy_from_slice(transcript_digest);
    input[32..].copy_from_slice(exporter_secret.as_bytes());
    RoomScopedSessionExporterBinding::from_bytes(blake3::derive_key(
        EXPORTER_BINDING_DOMAIN,
        &input,
    ))
}

#[cfg(test)]
mod tests {
    use hub_core::{
        ids::{AccountId, ManifestId, RoomId},
        room_scope::{RoomScopeIdBody, RoomScopeKind},
        room_scoped_session::{RoomScopedHello, RoomScopedSessionScopes},
        wire::RoomScopedSessionNonce,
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
        transcript: RoomScopedTranscript,
    }

    impl Fixture {
        fn new() -> Self {
            let room_id = RoomId::from_bytes([90; 32]);
            let device_a = DeviceKeyBundle::generate(1, &mut MarkerEntropy(10)).unwrap();
            let device_b = DeviceKeyBundle::generate(1, &mut MarkerEntropy(20)).unwrap();
            let scope = RoomScopeIdBody {
                version: WireVersion::new(),
                kind: RoomScopeKind::SPACE_GOVERNANCE,
                room_id,
                channel_id: None,
                subject_account_id: None,
                authority_grant_id: None,
            };
            let hello = |device: &DeviceKeyBundle, account_byte: u8, nonce: u8| RoomScopedHello {
                version: WireVersion::new(),
                room_id,
                account_id: AccountId::from_bytes([account_byte; 32]),
                device_id: device.device_id(),
                device_generation: device.generation(),
                manifest_id: ManifestId::from_bytes([account_byte.wrapping_add(1); 32]),
                device_signing_public_key: device.signing_key().public_key(),
                requested_scopes: RoomScopedSessionScopes::new(vec![scope]).unwrap(),
                nonce: RoomScopedSessionNonce::from_bytes([nonce; 32]),
                issued_at_ms: 1_000,
                expires_at_ms: 5_000,
            };
            Self {
                transcript: RoomScopedTranscript {
                    version: WireVersion::new(),
                    initiator: hello(&device_a, 30, 50),
                    responder: hello(&device_b, 31, 51),
                },
                device_a,
                device_b,
            }
        }
    }

    #[test]
    fn both_roles_bind_transcript_and_exporter() {
        let fixture = Fixture::new();
        let exporter = RoomScopedSessionExporterSecret::try_from_bytes([60; 32]).unwrap();
        let initiator = sign_room_scoped_proof(
            &fixture.device_a,
            &fixture.transcript,
            RoomScopedSessionRole::INITIATOR,
            &exporter,
        )
        .unwrap();
        let responder = sign_room_scoped_proof(
            &fixture.device_b,
            &fixture.transcript,
            RoomScopedSessionRole::RESPONDER,
            &exporter,
        )
        .unwrap();

        verify_room_scoped_proof_signature(
            &fixture.transcript,
            RoomScopedSessionRole::INITIATOR,
            &exporter,
            fixture.transcript.initiator.device_signing_public_key,
            &initiator,
        )
        .unwrap();
        verify_room_scoped_proof_signature(
            &fixture.transcript,
            RoomScopedSessionRole::RESPONDER,
            &exporter,
            fixture.transcript.responder.device_signing_public_key,
            &responder,
        )
        .unwrap();
    }

    #[test]
    fn wrong_exporter_role_key_or_transcript_is_rejected() {
        let fixture = Fixture::new();
        let exporter = RoomScopedSessionExporterSecret::try_from_bytes([60; 32]).unwrap();
        let wrong_exporter = RoomScopedSessionExporterSecret::try_from_bytes([61; 32]).unwrap();
        let proof = sign_room_scoped_proof(
            &fixture.device_a,
            &fixture.transcript,
            RoomScopedSessionRole::INITIATOR,
            &exporter,
        )
        .unwrap();

        // Wrong exporter secret.
        assert!(
            verify_room_scoped_proof_signature(
                &fixture.transcript,
                RoomScopedSessionRole::INITIATOR,
                &wrong_exporter,
                fixture.transcript.initiator.device_signing_public_key,
                &proof,
            )
            .is_err()
        );
        // Wrong expected role.
        assert!(
            verify_room_scoped_proof_signature(
                &fixture.transcript,
                RoomScopedSessionRole::RESPONDER,
                &exporter,
                fixture.transcript.responder.device_signing_public_key,
                &proof,
            )
            .is_err()
        );
        // Wrong verifying key (the other side's device).
        assert!(
            verify_room_scoped_proof_signature(
                &fixture.transcript,
                RoomScopedSessionRole::INITIATOR,
                &exporter,
                fixture.transcript.responder.device_signing_public_key,
                &proof,
            )
            .is_err()
        );
        // Tampered transcript (nonce changed after signing).
        let mut changed = fixture.transcript.clone();
        changed.responder.nonce = RoomScopedSessionNonce::from_bytes([52; 32]);
        assert!(
            verify_room_scoped_proof_signature(
                &changed,
                RoomScopedSessionRole::INITIATOR,
                &exporter,
                changed.initiator.device_signing_public_key,
                &proof,
            )
            .is_err()
        );
    }

    #[test]
    fn signature_by_another_device_is_rejected() {
        let fixture = Fixture::new();
        let exporter = RoomScopedSessionExporterSecret::try_from_bytes([60; 32]).unwrap();
        // `device_b` signing over the initiator role's own transcript slot
        // (identity mismatch: the transcript's initiator hello names
        // `device_a`, not `device_b`).
        assert!(
            sign_room_scoped_proof(
                &fixture.device_b,
                &fixture.transcript,
                RoomScopedSessionRole::INITIATOR,
                &exporter,
            )
            .is_err()
        );
    }
}
