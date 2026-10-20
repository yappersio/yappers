//! A voice link peer device's signature over its handshake proof (plan
//! milestone M12), one domain per role so an initiator's proof never passes
//! as a responder's.

use crate::{CryptoError, provider::SigningSecret};
use hub_core::{
    domains::SignatureDomain,
    voice_link::{SignedVoiceLinkProof, VoiceLinkProofUnsigned, VoiceLinkRole},
    wire::{Ed25519PublicKey, WireVersion},
};

fn proof_domain(role: VoiceLinkRole) -> SignatureDomain {
    if role == VoiceLinkRole::INITIATOR {
        SignatureDomain::VoiceLinkInitiatorProof
    } else {
        SignatureDomain::VoiceLinkResponderProof
    }
}

pub(crate) fn sign_voice_link_device_proof(
    key: &SigningSecret,
    unsigned: VoiceLinkProofUnsigned,
) -> Result<SignedVoiceLinkProof, CryptoError> {
    unsigned
        .validate_shape()
        .map_err(|_| CryptoError::InvalidProtocolBody)?;
    let device_signature = super::sign_canonical(key, proof_domain(unsigned.role), &unsigned)?;
    Ok(SignedVoiceLinkProof {
        version: WireVersion::new(),
        unsigned,
        device_signature,
    })
}

/// Checks shape and the supplied device key's signature under the proof
/// role's domain only. Transcript and exporter binding are
/// [`crate::verify_voice_link_proof`]'s checks; that the key is the named
/// device's in its account's current manifest is the caller's.
pub fn verify_voice_link_device_proof_signature(
    public_key: Ed25519PublicKey,
    proof: &SignedVoiceLinkProof,
) -> Result<(), CryptoError> {
    proof
        .validate_shape()
        .map_err(|_| CryptoError::InvalidProtocolBody)?;
    super::verify_canonical(
        public_key,
        proof_domain(proof.unsigned.role),
        &proof.unsigned,
        proof.device_signature,
    )
}

#[cfg(test)]
mod tests {
    use hub_core::{
        domains::SignatureDomain,
        voice_link::{VoiceLinkProofUnsigned, VoiceLinkRole},
        wire::{VoiceLinkExporterBinding, VoiceLinkTranscriptDigest, WireVersion},
    };
    use zeroize::Zeroizing;

    use super::{sign_voice_link_device_proof, verify_voice_link_device_proof_signature};
    use crate::{CryptoError, provider::SigningSecret};

    fn unsigned(role: VoiceLinkRole) -> VoiceLinkProofUnsigned {
        VoiceLinkProofUnsigned {
            ext: Default::default(),
            version: WireVersion::new(),
            role,
            transcript_digest: VoiceLinkTranscriptDigest::from_bytes([0x41; 32]),
            exporter_binding: VoiceLinkExporterBinding::from_bytes([0x42; 32]),
        }
    }

    #[test]
    fn voice_link_proof_signature_is_under_its_role_domain() {
        let key = SigningSecret::from_seed(Zeroizing::new([7; 32]));
        let public_key = key.public_key();
        for role in [VoiceLinkRole::INITIATOR, VoiceLinkRole::RESPONDER] {
            let signed = sign_voice_link_device_proof(&key, unsigned(role)).unwrap();
            verify_voice_link_device_proof_signature(public_key, &signed).unwrap();

            // A proof relabelled to the other role does not verify.
            let mut relabelled = signed;
            relabelled.unsigned.role = role.peer();
            assert!(matches!(
                verify_voice_link_device_proof_signature(public_key, &relabelled),
                Err(CryptoError::InvalidSignature)
            ));
        }

        let mut signed =
            sign_voice_link_device_proof(&key, unsigned(VoiceLinkRole::INITIATOR)).unwrap();
        for (domain, verifies) in [
            (SignatureDomain::RoomScopedSessionInitiatorProof, false),
            (SignatureDomain::AudioSessionProof, false),
            (SignatureDomain::VoiceLinkResponderProof, false),
            (SignatureDomain::VoiceLinkInitiatorProof, true),
        ] {
            signed.device_signature =
                super::super::sign_canonical(&key, domain, &signed.unsigned).unwrap();
            assert_eq!(
                verify_voice_link_device_proof_signature(public_key, &signed).is_ok(),
                verifies,
                "{domain:?}"
            );
        }
    }

    #[test]
    fn malformed_voice_link_proof_is_refused_before_its_signature() {
        let key = SigningSecret::from_seed(Zeroizing::new([7; 32]));
        let mut zero_digest = unsigned(VoiceLinkRole::INITIATOR);
        zero_digest.transcript_digest = VoiceLinkTranscriptDigest::from_bytes([0; 32]);
        assert!(matches!(
            sign_voice_link_device_proof(&key, zero_digest),
            Err(CryptoError::InvalidProtocolBody)
        ));

        let mut signed =
            sign_voice_link_device_proof(&key, unsigned(VoiceLinkRole::RESPONDER)).unwrap();
        signed.unsigned.exporter_binding = VoiceLinkExporterBinding::from_bytes([0; 32]);
        assert!(matches!(
            verify_voice_link_device_proof_signature(key.public_key(), &signed),
            Err(CryptoError::InvalidProtocolBody)
        ));
    }
}
