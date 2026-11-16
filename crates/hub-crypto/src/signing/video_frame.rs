//! T13 (`docs/design/screen-share.md`): the sharer device's signature over
//! each frame of its screen share, which every viewer checks before decoding
//! and a relaying viewer before forwarding, so a relay can drop frames but
//! never change them.

use crate::{CryptoError, provider::SigningSecret};
use hub_core::{
    domains::SignatureDomain,
    video_media::VideoFrameOrigin,
    wire::{Ed25519PublicKey, Ed25519Signature},
};

pub(crate) fn sign_video_frame(
    key: &SigningSecret,
    origin: &VideoFrameOrigin,
) -> Result<Ed25519Signature, CryptoError> {
    origin
        .validate_shape()
        .map_err(|_| CryptoError::InvalidProtocolBody)?;
    super::sign_canonical(key, SignatureDomain::VideoFrame, origin)
}

/// Checks `origin`'s shape and the supplied device key's signature only. That
/// the frame's payload matches the origin's digest is
/// `SignedVideoFrame::decode`'s check; that the key is the sharer device's,
/// and the share and scope the viewer's, are the receiver's.
pub fn verify_video_frame_signature(
    public_key: Ed25519PublicKey,
    origin: &VideoFrameOrigin,
    signature: Ed25519Signature,
) -> Result<(), CryptoError> {
    origin
        .validate_shape()
        .map_err(|_| CryptoError::InvalidProtocolBody)?;
    super::verify_canonical(public_key, SignatureDomain::VideoFrame, origin, signature)
}

#[cfg(test)]
mod tests {
    use hub_core::{
        domains::SignatureDomain,
        ids::{DeviceId, RoomChannelId, RoomId},
        video_media::{TrackKind, VideoFrameFlags, VideoFrameOrigin, video_payload_digest},
        wire::{AudioCodecProfile, WireVersion},
    };
    use zeroize::Zeroizing;

    use super::verify_video_frame_signature;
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

    fn origin(device: &DeviceKeyBundle) -> VideoFrameOrigin {
        VideoFrameOrigin {
            ext: Default::default(),
            version: WireVersion::new(),
            room_id: RoomId::from_bytes([0x21; 32]),
            channel_id: RoomChannelId::from_bytes([0x22; 32]),
            sharer_device_id: device.device_id(),
            generation: 7,
            track: TrackKind::CAMERA,
            encoding: 1,
            temporal: 0,
            sequence: 3,
            depends_on: 3,
            capture_timestamp_us: 1_790_000_000_000_000,
            capture_unix_us: 1_790_000_000_123_456,
            flags: VideoFrameFlags::KEYFRAME,
            codec: AudioCodecProfile::H264_ANNEXB,
            payload_digest: video_payload_digest(b"frame"),
        }
    }

    #[test]
    fn video_frame_signature_binds_every_field() {
        let sharer = device(5);
        let origin = origin(&sharer);
        let signature = sharer.sign_video_frame(&origin).unwrap();
        let public_key = sharer.signing_key().public_key();
        verify_video_frame_signature(public_key, &origin, signature).unwrap();

        let changed = [
            VideoFrameOrigin {
                room_id: RoomId::from_bytes([0x31; 32]),
                ..origin.clone()
            },
            VideoFrameOrigin {
                channel_id: RoomChannelId::from_bytes([0x32; 32]),
                ..origin.clone()
            },
            VideoFrameOrigin {
                sharer_device_id: DeviceId::from_bytes([0x33; 32]),
                ..origin.clone()
            },
            VideoFrameOrigin {
                generation: 8,
                ..origin.clone()
            },
            VideoFrameOrigin {
                track: TrackKind::SCREEN,
                ..origin.clone()
            },
            VideoFrameOrigin {
                encoding: 0,
                ..origin.clone()
            },
            VideoFrameOrigin {
                temporal: 2,
                ..origin.clone()
            },
            VideoFrameOrigin {
                sequence: 4,
                depends_on: 4,
                ..origin.clone()
            },
            VideoFrameOrigin {
                capture_timestamp_us: 1,
                ..origin.clone()
            },
            VideoFrameOrigin {
                flags: VideoFrameFlags::NONE,
                ..origin.clone()
            },
            VideoFrameOrigin {
                codec: AudioCodecProfile::VP8,
                ..origin.clone()
            },
            VideoFrameOrigin {
                payload_digest: video_payload_digest(b"other frame"),
                ..origin.clone()
            },
        ];
        for changed in changed {
            assert!(
                verify_video_frame_signature(public_key, &changed, signature).is_err(),
                "{changed:?}"
            );
        }
        // Another device's key does not verify it.
        assert!(
            verify_video_frame_signature(device(6).signing_key().public_key(), &origin, signature)
                .is_err()
        );
        // A dependent frame's `depends_on` is signed too; it must name an
        // earlier frame either way.
        let dependent = VideoFrameOrigin {
            flags: VideoFrameFlags::NONE,
            depends_on: 2,
            ..origin.clone()
        };
        let dependent_signature = sharer.sign_video_frame(&dependent).unwrap();
        verify_video_frame_signature(public_key, &dependent, dependent_signature).unwrap();
        for depends_on in [1, 3] {
            assert!(
                verify_video_frame_signature(
                    public_key,
                    &VideoFrameOrigin {
                        depends_on,
                        ..dependent.clone()
                    },
                    dependent_signature
                )
                .is_err()
            );
        }
        // A device signs only its own frames, and only well-formed ones.
        assert!(matches!(
            device(6).sign_video_frame(&origin),
            Err(CryptoError::SigningIdentityMismatch)
        ));
        assert!(matches!(
            sharer.sign_video_frame(&VideoFrameOrigin {
                generation: 0,
                ..origin.clone()
            }),
            Err(CryptoError::InvalidProtocolBody)
        ));
    }

    #[test]
    fn video_frame_signature_is_under_its_own_domain() {
        // `device(5)` draws its signing seed from the same fixed entropy.
        let sharer = device(5);
        let key = SigningSecret::from_seed(Zeroizing::new([5; 32]));
        let public_key = sharer.signing_key().public_key();
        let origin = origin(&sharer);
        for (domain, verifies) in [
            (SignatureDomain::VoiceState, false),
            (SignatureDomain::MediaKeyGrant, false),
            (SignatureDomain::VideoFrame, true),
        ] {
            let signature = super::super::sign_canonical(&key, domain, &origin).unwrap();
            assert_eq!(
                verify_video_frame_signature(public_key, &origin, signature).is_ok(),
                verifies,
                "{domain:?}"
            );
        }
    }
}
