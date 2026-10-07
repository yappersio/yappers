//! P-VOICE-FORWARDERS: the speaker device's signature over each frame of its
//! voice in a large call, which every listener checks before decoding, so a
//! forwarder can drop frames but never forge or change them.

use crate::{CryptoError, provider::SigningSecret};
use hub_core::{
    domains::SignatureDomain,
    voice_bundle::VoiceFrameOrigin,
    wire::{Ed25519PublicKey, Ed25519Signature},
};

pub(crate) fn sign_voice_frame(
    key: &SigningSecret,
    origin: &VoiceFrameOrigin,
) -> Result<Ed25519Signature, CryptoError> {
    origin
        .validate_shape()
        .map_err(|_| CryptoError::InvalidProtocolBody)?;
    super::sign_canonical(key, SignatureDomain::VoiceFrame, origin)
}

/// Checks `origin`'s shape and the supplied device key's signature only. That
/// the key is the speaker device's, named by the frame's join in the presence
/// book, and the room and channel the listener's, are the receiver's.
pub fn verify_voice_frame_signature(
    public_key: Ed25519PublicKey,
    origin: &VoiceFrameOrigin,
    signature: Ed25519Signature,
) -> Result<(), CryptoError> {
    origin
        .validate_shape()
        .map_err(|_| CryptoError::InvalidProtocolBody)?;
    super::verify_canonical(public_key, SignatureDomain::VoiceFrame, origin, signature)
}

#[cfg(test)]
mod tests {
    use hub_core::{
        domains::SignatureDomain,
        ids::{DeviceId, RoomChannelId, RoomId},
        voice_bundle::{VoiceFrameFlags, VoiceFrameOrigin, voice_payload_digest},
        voice_state::VoiceJoinId,
        wire::{AudioCodecProfile, WireVersion},
    };
    use zeroize::Zeroizing;

    use super::verify_voice_frame_signature;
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

    fn origin(device: &DeviceKeyBundle) -> VoiceFrameOrigin {
        VoiceFrameOrigin {
            version: WireVersion::new(),
            room_id: RoomId::from_bytes([0x21; 32]),
            channel_id: RoomChannelId::from_bytes([0x22; 32]),
            speaker_device_id: device.device_id(),
            join_id: VoiceJoinId::from_bytes([0x24; 16]),
            sequence: 300,
            capture_timestamp_us: 1_790_000_000_000_000,
            level: 30,
            flags: VoiceFrameFlags::VOICED,
            codec: AudioCodecProfile::OPUS_VOIP_MONO_48K_20MS,
            payload_digest: voice_payload_digest(b"opus"),
        }
    }

    #[test]
    fn voice_frame_signature_verifies_and_fails_on_any_changed_field() {
        let speaker = device(5);
        let origin = origin(&speaker);
        let signature = speaker.sign_voice_frame(&origin).unwrap();
        let public_key = speaker.signing_key().public_key();
        verify_voice_frame_signature(public_key, &origin, signature).unwrap();

        let changed = [
            VoiceFrameOrigin {
                room_id: RoomId::from_bytes([0x31; 32]),
                ..origin
            },
            VoiceFrameOrigin {
                channel_id: RoomChannelId::from_bytes([0x32; 32]),
                ..origin
            },
            VoiceFrameOrigin {
                speaker_device_id: DeviceId::from_bytes([0x33; 32]),
                ..origin
            },
            VoiceFrameOrigin {
                join_id: VoiceJoinId::from_bytes([0x34; 16]),
                ..origin
            },
            VoiceFrameOrigin {
                sequence: 301,
                ..origin
            },
            VoiceFrameOrigin {
                capture_timestamp_us: 1,
                ..origin
            },
            VoiceFrameOrigin { level: 0, ..origin },
            VoiceFrameOrigin {
                flags: VoiceFrameFlags::NONE,
                ..origin
            },
            VoiceFrameOrigin {
                payload_digest: voice_payload_digest(b"other"),
                ..origin
            },
        ];
        for changed in changed {
            assert!(
                verify_voice_frame_signature(public_key, &changed, signature).is_err(),
                "{changed:?}"
            );
        }
        // Another device's key does not verify it.
        assert!(
            verify_voice_frame_signature(device(6).signing_key().public_key(), &origin, signature)
                .is_err()
        );
        // A device signs only its own frames, and only well-formed ones.
        assert!(matches!(
            device(6).sign_voice_frame(&origin),
            Err(CryptoError::SigningIdentityMismatch)
        ));
        assert!(matches!(
            speaker.sign_voice_frame(&VoiceFrameOrigin {
                level: 128,
                ..origin
            }),
            Err(CryptoError::InvalidProtocolBody)
        ));
    }

    #[test]
    fn voice_frame_signature_is_domain_separated_from_video_frames() {
        // `device(5)` draws its signing seed from the same fixed entropy.
        let speaker = device(5);
        let key = SigningSecret::from_seed(Zeroizing::new([5; 32]));
        let public_key = speaker.signing_key().public_key();
        let origin = origin(&speaker);
        for (domain, verifies) in [
            (SignatureDomain::VideoFrame, false),
            (SignatureDomain::VoiceState, false),
            (SignatureDomain::VoiceFrame, true),
        ] {
            let signature = super::super::sign_canonical(&key, domain, &origin).unwrap();
            assert_eq!(
                verify_voice_frame_signature(public_key, &origin, signature).is_ok(),
                verifies,
                "{domain:?}"
            );
        }
    }
}
