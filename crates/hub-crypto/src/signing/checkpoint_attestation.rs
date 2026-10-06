//! A device's signature over its attestation of a governance checkpoint
//! (P-SPACE-CHECKPOINTS section 6): a joiner relayed attestations by third
//! parties checks each against its author's own device.

use crate::{CryptoError, provider::SigningSecret};
use hub_core::{
    domains::SignatureDomain,
    governance_checkpoint::{CheckpointAttestationUnsigned, SignedCheckpointAttestation},
    wire::{Ed25519PublicKey, WireVersion},
};

pub(crate) fn sign_checkpoint_attestation(
    key: &SigningSecret,
    unsigned: CheckpointAttestationUnsigned,
) -> Result<SignedCheckpointAttestation, CryptoError> {
    unsigned
        .validate_shape()
        .map_err(|_| CryptoError::InvalidProtocolBody)?;
    let device_signature =
        super::sign_canonical(key, SignatureDomain::CheckpointAttestation, &unsigned)?;
    Ok(SignedCheckpointAttestation {
        version: WireVersion::new(),
        unsigned,
        device_signature,
    })
}

/// Checks shape and the supplied device key's signature only. That the key
/// is the named device's in the author's current manifest, the author's
/// standing in the Space and the checkpoint's own verdict are the
/// receiver's separate checks.
pub fn verify_checkpoint_attestation_signature(
    public_key: Ed25519PublicKey,
    attestation: &SignedCheckpointAttestation,
) -> Result<(), CryptoError> {
    attestation
        .validate_shape()
        .map_err(|_| CryptoError::InvalidProtocolBody)?;
    super::verify_canonical(
        public_key,
        SignatureDomain::CheckpointAttestation,
        &attestation.unsigned,
        attestation.device_signature,
    )
}

#[cfg(test)]
mod tests {
    use hub_core::{
        governance_checkpoint::CheckpointAttestationUnsigned,
        ids::{AccountId, RoomId, RoomOperationId},
        wire::WireVersion,
    };

    use super::verify_checkpoint_attestation_signature;
    use crate::{CryptoError, DeviceKeyBundle, EntropyError, EntropySource};

    struct FixedEntropy(u8);

    impl EntropySource for FixedEntropy {
        fn fill(&mut self, bytes: &mut [u8]) -> Result<(), EntropyError> {
            bytes.fill(self.0);
            Ok(())
        }
    }

    fn device(seed: u8) -> DeviceKeyBundle {
        DeviceKeyBundle::generate(1, &mut FixedEntropy(seed)).unwrap()
    }

    #[test]
    fn checkpoint_attestation_signature_binds_the_checkpoint_and_its_root() {
        let author = device(7);
        let unsigned = CheckpointAttestationUnsigned {
            version: WireVersion::new(),
            room_id: RoomId::from_bytes([0x21; 32]),
            checkpoint_operation_id: RoomOperationId::from_bytes([0x22; 32]),
            state_root: [0x23; 32],
            account_id: AccountId::from_bytes([0x24; 32]),
            device_id: author.device_id(),
            device_generation: author.generation(),
        };
        let signed = author.sign_checkpoint_attestation(unsigned).unwrap();
        let public_key = author.signing_key().public_key();
        verify_checkpoint_attestation_signature(public_key, &signed).unwrap();
        for changed in [
            CheckpointAttestationUnsigned {
                checkpoint_operation_id: RoomOperationId::from_bytes([0x32; 32]),
                ..unsigned
            },
            CheckpointAttestationUnsigned {
                state_root: [0x33; 32],
                ..unsigned
            },
        ] {
            let mut forged = signed;
            forged.unsigned = changed;
            assert!(matches!(
                verify_checkpoint_attestation_signature(public_key, &forged),
                Err(CryptoError::InvalidSignature)
            ));
        }
        let other = device(8);
        assert!(other.sign_checkpoint_attestation(unsigned).is_err());
    }
}
