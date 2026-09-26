//! The author device's signature over a typing signal (plan slice S44a):
//! typing is relayed by third parties, so the signature is what lets a
//! forwarded signal be checked against the author's own device.

use crate::{CryptoError, provider::SigningSecret};
use hub_core::{
    domains::SignatureDomain,
    typing_signal::{SignedTypingSignal, TypingSignalUnsigned},
    wire::{Ed25519PublicKey, WireVersion},
};

pub(crate) fn sign_typing_signal(
    key: &SigningSecret,
    unsigned: TypingSignalUnsigned,
) -> Result<SignedTypingSignal, CryptoError> {
    unsigned
        .validate_shape()
        .map_err(|_| CryptoError::InvalidProtocolBody)?;
    let device_signature = super::sign_canonical(key, SignatureDomain::TypingSignal, &unsigned)?;
    Ok(SignedTypingSignal {
        version: WireVersion::new(),
        unsigned,
        device_signature,
    })
}

/// Checks shape and the supplied device key's signature only. That the key
/// is the named device's in the author's current manifest, the author's
/// standing in the channel, freshness and the watermark are the receiver's
/// separate checks.
pub fn verify_typing_signal_signature(
    public_key: Ed25519PublicKey,
    signal: &SignedTypingSignal,
) -> Result<(), CryptoError> {
    signal
        .validate_shape()
        .map_err(|_| CryptoError::InvalidProtocolBody)?;
    super::verify_canonical(
        public_key,
        SignatureDomain::TypingSignal,
        &signal.unsigned,
        signal.device_signature,
    )
}

#[cfg(test)]
mod tests {
    use hub_core::{
        domains::SignatureDomain,
        ids::{AccountId, DeviceId, RoomChannelId, RoomId},
        typing_signal::{TypingFlags, TypingSignalUnsigned},
        wire::WireVersion,
    };
    use zeroize::Zeroizing;

    use super::verify_typing_signal_signature;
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

    fn signal(device: &DeviceKeyBundle) -> TypingSignalUnsigned {
        TypingSignalUnsigned {
            version: WireVersion::new(),
            room_id: RoomId::from_bytes([0x21; 32]),
            channel_id: RoomChannelId::from_bytes([0x22; 32]),
            account_id: AccountId::from_bytes([0x23; 32]),
            device_id: device.device_id(),
            device_generation: device.generation(),
            flags: TypingFlags::NONE,
            created_at_ms: 1_790_000_000_000,
        }
    }

    #[test]
    fn typing_signal_signature_binds_every_field() {
        let author = device(5);
        let signed = author.sign_typing_signal(signal(&author)).unwrap();
        let public_key = author.signing_key().public_key();
        verify_typing_signal_signature(public_key, &signed).unwrap();

        let base = signed.unsigned;
        for unsigned in [
            TypingSignalUnsigned {
                room_id: RoomId::from_bytes([0x31; 32]),
                ..base
            },
            TypingSignalUnsigned {
                channel_id: RoomChannelId::from_bytes([0x32; 32]),
                ..base
            },
            TypingSignalUnsigned {
                account_id: AccountId::from_bytes([0x33; 32]),
                ..base
            },
            TypingSignalUnsigned {
                device_id: DeviceId::from_bytes([0x34; 32]),
                ..base
            },
            TypingSignalUnsigned {
                device_generation: 2,
                ..base
            },
            TypingSignalUnsigned {
                flags: TypingFlags::STOPPED,
                ..base
            },
            TypingSignalUnsigned {
                created_at_ms: base.created_at_ms + 1,
                ..base
            },
        ] {
            let mut changed = signed;
            changed.unsigned = unsigned;
            assert!(matches!(
                verify_typing_signal_signature(public_key, &changed),
                Err(CryptoError::InvalidSignature)
            ));
        }

        // Another device's key does not verify it.
        let other = device(6);
        assert!(matches!(
            verify_typing_signal_signature(other.signing_key().public_key(), &signed),
            Err(CryptoError::InvalidSignature)
        ));
    }

    #[test]
    fn only_the_named_device_signs_a_well_formed_typing_signal() {
        let author = device(5);
        let other = device(6);
        assert!(matches!(
            other.sign_typing_signal(signal(&author)),
            Err(CryptoError::SigningIdentityMismatch)
        ));
        let other_generation = TypingSignalUnsigned {
            device_generation: 2,
            ..signal(&author)
        };
        assert!(matches!(
            author.sign_typing_signal(other_generation),
            Err(CryptoError::SigningIdentityMismatch)
        ));
        let timeless = TypingSignalUnsigned {
            created_at_ms: 0,
            ..signal(&author)
        };
        assert!(matches!(
            author.sign_typing_signal(timeless),
            Err(CryptoError::InvalidProtocolBody)
        ));

        // A malformed signed signal is refused before its signature is read.
        let mut signed = author.sign_typing_signal(signal(&author)).unwrap();
        signed.unsigned.device_generation = 0;
        assert!(matches!(
            verify_typing_signal_signature(author.signing_key().public_key(), &signed),
            Err(CryptoError::InvalidProtocolBody)
        ));
    }

    #[test]
    fn typing_signal_signature_is_under_its_own_domain() {
        // `device(5)` draws its signing seed from the same fixed entropy.
        let author = device(5);
        let key = SigningSecret::from_seed(Zeroizing::new([5; 32]));
        let public_key = author.signing_key().public_key();
        let mut signed = author.sign_typing_signal(signal(&author)).unwrap();
        for (domain, verifies) in [
            (SignatureDomain::RoomScopedOperation, false),
            (SignatureDomain::VoiceState, false),
            (SignatureDomain::PresenceState, false),
            (SignatureDomain::TypingSignal, true),
        ] {
            signed.device_signature =
                super::super::sign_canonical(&key, domain, &signed.unsigned).unwrap();
            assert_eq!(
                verify_typing_signal_signature(public_key, &signed).is_ok(),
                verifies,
                "{domain:?}"
            );
        }
    }
}
