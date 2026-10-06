//! The author device's signature over a presence state (plan slice S44a):
//! presence is relayed by third parties, so the signature is what lets a
//! forwarded state be checked against the author's own device.

use crate::{CryptoError, provider::SigningSecret};
use hub_core::{
    domains::SignatureDomain,
    presence_state::{PresenceStateUnsigned, SignedPresenceState},
    wire::{Ed25519PublicKey, WireVersion},
};

pub(crate) fn sign_presence_state(
    key: &SigningSecret,
    unsigned: PresenceStateUnsigned,
) -> Result<SignedPresenceState, CryptoError> {
    unsigned
        .validate_shape()
        .map_err(|_| CryptoError::InvalidProtocolBody)?;
    let device_signature = super::sign_canonical(key, SignatureDomain::PresenceState, &unsigned)?;
    Ok(SignedPresenceState {
        version: WireVersion::new(),
        unsigned,
        device_signature,
    })
}

/// Checks shape and the supplied device key's signature only. That the key
/// is the named device's in the author's current manifest, the author's
/// membership, freshness and supersession are the receiver's separate
/// checks.
pub fn verify_presence_state_signature(
    public_key: Ed25519PublicKey,
    state: &SignedPresenceState,
) -> Result<(), CryptoError> {
    state
        .validate_shape()
        .map_err(|_| CryptoError::InvalidProtocolBody)?;
    super::verify_canonical(
        public_key,
        SignatureDomain::PresenceState,
        &state.unsigned,
        state.device_signature,
    )
}

#[cfg(test)]
mod tests {
    use hub_core::{
        domains::SignatureDomain,
        ids::{AccountId, DeviceId, RoomId},
        presence_state::{
            PresenceFlags, PresenceIncarnation, PresenceStateExt, PresenceStateUnsigned,
        },
        wire::WireVersion,
    };
    use zeroize::Zeroizing;

    use super::verify_presence_state_signature;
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

    fn state(device: &DeviceKeyBundle) -> PresenceStateUnsigned {
        PresenceStateUnsigned {
            version: WireVersion::new(),
            room_id: RoomId::from_bytes([0x21; 32]),
            account_id: AccountId::from_bytes([0x23; 32]),
            device_id: device.device_id(),
            device_generation: device.generation(),
            incarnation: PresenceIncarnation::from_bytes([0x24; 16]),
            sequence: 7,
            flags: PresenceFlags::NONE,
            created_at_ms: 1_790_000_000_000,
            ext: PresenceStateExt::default(),
        }
    }

    #[test]
    fn presence_state_signature_binds_every_field() {
        let author = device(5);
        let signed = author.sign_presence_state(state(&author)).unwrap();
        let public_key = author.signing_key().public_key();
        verify_presence_state_signature(public_key, &signed).unwrap();

        let base = signed.unsigned.clone();
        for unsigned in [
            PresenceStateUnsigned {
                room_id: RoomId::from_bytes([0x31; 32]),
                ..base.clone()
            },
            PresenceStateUnsigned {
                account_id: AccountId::from_bytes([0x33; 32]),
                ..base.clone()
            },
            PresenceStateUnsigned {
                device_id: DeviceId::from_bytes([0x34; 32]),
                ..base.clone()
            },
            PresenceStateUnsigned {
                device_generation: 2,
                ..base.clone()
            },
            PresenceStateUnsigned {
                incarnation: PresenceIncarnation::from_bytes([0x35; 16]),
                ..base.clone()
            },
            PresenceStateUnsigned {
                sequence: 8,
                ..base.clone()
            },
            PresenceStateUnsigned {
                flags: PresenceFlags::OFFLINE,
                ..base.clone()
            },
            PresenceStateUnsigned {
                created_at_ms: base.created_at_ms + 1,
                ..base.clone()
            },
            PresenceStateUnsigned {
                ext: PresenceStateExt {
                    renewal_ms: Some(120_000),
                    ..PresenceStateExt::default()
                },
                ..base.clone()
            },
        ] {
            let mut changed = signed.clone();
            changed.unsigned = unsigned;
            assert!(matches!(
                verify_presence_state_signature(public_key, &changed),
                Err(CryptoError::InvalidSignature)
            ));
        }

        // Another device's key does not verify it.
        let other = device(6);
        assert!(matches!(
            verify_presence_state_signature(other.signing_key().public_key(), &signed),
            Err(CryptoError::InvalidSignature)
        ));
    }

    #[test]
    fn only_the_named_device_signs_a_well_formed_presence_state() {
        let author = device(5);
        let other = device(6);
        assert!(matches!(
            other.sign_presence_state(state(&author)),
            Err(CryptoError::SigningIdentityMismatch)
        ));
        let other_generation = PresenceStateUnsigned {
            device_generation: 2,
            ..state(&author)
        };
        assert!(matches!(
            author.sign_presence_state(other_generation),
            Err(CryptoError::SigningIdentityMismatch)
        ));
        let hidden_online = PresenceStateUnsigned {
            flags: PresenceFlags::HIDDEN,
            ..state(&author)
        };
        assert!(matches!(
            author.sign_presence_state(hidden_online),
            Err(CryptoError::InvalidProtocolBody)
        ));

        // A malformed signed state is refused before its signature is read.
        let mut signed = author.sign_presence_state(state(&author)).unwrap();
        signed.unsigned.sequence = 0;
        assert!(matches!(
            verify_presence_state_signature(author.signing_key().public_key(), &signed),
            Err(CryptoError::InvalidProtocolBody)
        ));
    }

    #[test]
    fn presence_state_signature_is_under_its_own_domain() {
        // `device(5)` draws its signing seed from the same fixed entropy.
        let author = device(5);
        let key = SigningSecret::from_seed(Zeroizing::new([5; 32]));
        let public_key = author.signing_key().public_key();
        let mut signed = author.sign_presence_state(state(&author)).unwrap();
        for (domain, verifies) in [
            (SignatureDomain::RoomScopedOperation, false),
            (SignatureDomain::VoiceState, false),
            (SignatureDomain::TypingSignal, false),
            (SignatureDomain::PresenceState, true),
        ] {
            signed.device_signature =
                super::super::sign_canonical(&key, domain, &signed.unsigned).unwrap();
            assert_eq!(
                verify_presence_state_signature(public_key, &signed).is_ok(),
                verifies,
                "{domain:?}"
            );
        }
    }
}
