//! The participant device's signature over a voice state (plan milestone
//! M12): presence travels only between live peers, so the signature is what
//! lets a forwarded state be checked against the participant's own device.

use crate::{CryptoError, provider::SigningSecret};
use hub_core::{
    domains::SignatureDomain,
    voice_state::{SignedVoiceState, VoiceStateUnsigned},
    wire::{Ed25519PublicKey, WireVersion},
};

pub(crate) fn sign_voice_state(
    key: &SigningSecret,
    unsigned: VoiceStateUnsigned,
) -> Result<SignedVoiceState, CryptoError> {
    unsigned
        .validate_shape()
        .map_err(|_| CryptoError::InvalidProtocolBody)?;
    let device_signature = super::sign_canonical(key, SignatureDomain::VoiceState, &unsigned)?;
    Ok(SignedVoiceState {
        version: WireVersion::new(),
        unsigned,
        device_signature,
    })
}

/// Checks shape and the supplied device key's signature only. That the key
/// is the named device's in the participant's current manifest, the
/// participant's standing in the channel, freshness and supersession are the
/// receiver's separate checks.
pub fn verify_voice_state_signature(
    public_key: Ed25519PublicKey,
    state: &SignedVoiceState,
) -> Result<(), CryptoError> {
    state
        .validate_shape()
        .map_err(|_| CryptoError::InvalidProtocolBody)?;
    super::verify_canonical(
        public_key,
        SignatureDomain::VoiceState,
        &state.unsigned,
        state.device_signature,
    )
}

#[cfg(test)]
mod tests {
    use hub_core::{
        domains::SignatureDomain,
        ids::{AccountId, DeviceId, RoomChannelId, RoomId},
        voice_state::{VoiceJoinId, VoiceStateExt, VoiceStateFlags, VoiceStateUnsigned},
        wire::WireVersion,
    };
    use zeroize::Zeroizing;

    use super::verify_voice_state_signature;
    use crate::{
        CryptoError, DeviceKeyBundle, EntropyError, EntropySource, provider::SigningSecret,
    };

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

    fn state(device: &DeviceKeyBundle) -> VoiceStateUnsigned {
        VoiceStateUnsigned {
            version: WireVersion::new(),
            room_id: RoomId::from_bytes([0x21; 32]),
            channel_id: RoomChannelId::from_bytes([0x22; 32]),
            account_id: AccountId::from_bytes([0x23; 32]),
            device_id: device.device_id(),
            device_generation: device.generation(),
            join_id: VoiceJoinId::from_bytes([0x24; 16]),
            sequence: 7,
            flags: VoiceStateFlags::SELF_MUTED,
            created_at_ms: 1_790_000_000_000,
            ext: VoiceStateExt::default(),
        }
    }

    #[test]
    fn voice_state_signature_binds_every_field() {
        let participant = device(5);
        let signed = participant.sign_voice_state(state(&participant)).unwrap();
        let public_key = participant.signing_key().public_key();
        verify_voice_state_signature(public_key, &signed).unwrap();

        let mut mutations = Vec::new();
        let base = signed.unsigned.clone();
        for unsigned in [
            VoiceStateUnsigned {
                room_id: RoomId::from_bytes([0x31; 32]),
                ..base.clone()
            },
            VoiceStateUnsigned {
                channel_id: RoomChannelId::from_bytes([0x32; 32]),
                ..base.clone()
            },
            VoiceStateUnsigned {
                account_id: AccountId::from_bytes([0x33; 32]),
                ..base.clone()
            },
            VoiceStateUnsigned {
                device_id: DeviceId::from_bytes([0x34; 32]),
                ..base.clone()
            },
            VoiceStateUnsigned {
                device_generation: 2,
                ..base.clone()
            },
            VoiceStateUnsigned {
                join_id: VoiceJoinId::from_bytes([0x35; 16]),
                ..base.clone()
            },
            VoiceStateUnsigned {
                sequence: 8,
                ..base.clone()
            },
            VoiceStateUnsigned {
                flags: VoiceStateFlags::NONE,
                ..base.clone()
            },
            VoiceStateUnsigned {
                created_at_ms: base.created_at_ms + 1,
                ..base.clone()
            },
        ] {
            let mut changed = signed.clone();
            changed.unsigned = unsigned;
            mutations.push(changed);
        }
        for mutation in &mutations {
            assert!(matches!(
                verify_voice_state_signature(public_key, mutation),
                Err(CryptoError::InvalidSignature)
            ));
        }

        // Another device's key does not verify it.
        let other = device(6);
        assert!(matches!(
            verify_voice_state_signature(other.signing_key().public_key(), &signed),
            Err(CryptoError::InvalidSignature)
        ));
    }

    #[test]
    fn only_the_named_device_signs_a_well_formed_voice_state() {
        let participant = device(5);
        let other = device(6);
        assert!(matches!(
            other.sign_voice_state(state(&participant)),
            Err(CryptoError::SigningIdentityMismatch)
        ));
        let other_generation = VoiceStateUnsigned {
            device_generation: 2,
            ..state(&participant)
        };
        assert!(matches!(
            participant.sign_voice_state(other_generation),
            Err(CryptoError::SigningIdentityMismatch)
        ));
        let muted_leaving = VoiceStateUnsigned {
            flags: VoiceStateFlags::LEAVING | VoiceStateFlags::SELF_MUTED,
            ..state(&participant)
        };
        assert!(matches!(
            participant.sign_voice_state(muted_leaving),
            Err(CryptoError::InvalidProtocolBody)
        ));

        // A malformed signed state is refused before its signature is read.
        let mut signed = participant.sign_voice_state(state(&participant)).unwrap();
        signed.unsigned.sequence = 0;
        assert!(matches!(
            verify_voice_state_signature(participant.signing_key().public_key(), &signed),
            Err(CryptoError::InvalidProtocolBody)
        ));
    }

    #[test]
    fn voice_state_signature_is_under_its_own_domain() {
        // `device(5)` draws its signing seed from the same fixed entropy.
        let participant = device(5);
        let key = SigningSecret::from_seed(Zeroizing::new([5; 32]));
        let public_key = participant.signing_key().public_key();
        let mut signed = participant.sign_voice_state(state(&participant)).unwrap();
        for (domain, verifies) in [
            (SignatureDomain::RoomScopedOperation, false),
            (SignatureDomain::RoomScopedSessionInitiatorProof, false),
            (SignatureDomain::MediaKeyGrant, false),
            (SignatureDomain::VoiceState, true),
        ] {
            signed.device_signature =
                super::super::sign_canonical(&key, domain, &signed.unsigned).unwrap();
            assert_eq!(
                verify_voice_state_signature(public_key, &signed).is_ok(),
                verifies,
                "{domain:?}"
            );
        }
    }
}
