//! One frame of a share as every hop handles it: the sharer's signed frame,
//! the plaintext each hop seals for its link.

use hub_core::{
    ids::{RoomChannelId, RoomId},
    video_media::{
        SignedVideoFrame, TrackKind, VideoFrameError, VideoFrameFlags, VideoFrameOrigin,
        video_payload_digest,
    },
    wire::{Ed25519PublicKey, Ed25519Signature, WireVersion},
};
use hub_crypto::{CryptoError, DeviceKeyBundle, verify_video_frame_signature};

use super::EncodedVideoFrame;

/// One signed frame (see the module doc).
#[derive(Debug)]
pub(super) struct ShareFrame {
    pub(super) origin: VideoFrameOrigin,
    signature: Ed25519Signature,
    /// The signed frame, as every hop seals it.
    pub(super) plaintext: Vec<u8>,
    payload_offset: usize,
}

impl ShareFrame {
    /// The publisher's frame `sequence` of publication `generation` in the
    /// scope `room_id` and `channel_id` names, signed by `device`.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn sign(
        device: &DeviceKeyBundle,
        (room_id, channel_id): (RoomId, RoomChannelId),
        track: TrackKind,
        generation: u64,
        encoding: u8,
        temporal: u8,
        sequence: u64,
        depends_on: u64,
        frame: EncodedVideoFrame,
    ) -> Result<Self, ShareFrameError> {
        let origin = VideoFrameOrigin {
            ext: Default::default(),
            version: WireVersion::new(),
            room_id,
            channel_id,
            sharer_device_id: device.device_id(),
            generation,
            track,
            encoding,
            temporal,
            sequence,
            depends_on,
            capture_timestamp_us: frame.capture_timestamp_us,
            capture_unix_us: if frame.capture_unix_us == 0 {
                crate::audio_runtime::runtime_time_ms()
                    .unwrap_or(0)
                    .saturating_mul(1_000)
            } else {
                frame.capture_unix_us
            },
            flags: if frame.keyframe {
                VideoFrameFlags::KEYFRAME
            } else {
                VideoFrameFlags::NONE
            },
            codec: frame.codec,
            payload_digest: video_payload_digest(&frame.payload),
        };
        let signature = device.sign_video_frame(&origin)?;
        let signed = SignedVideoFrame {
            origin,
            signature,
            payload: frame.payload,
        };
        let plaintext = signed.encode()?;
        Self::parse(plaintext)
    }

    /// A hop's opened plaintext, its payload matching its origin's digest.
    /// The signature is [`Self::verify`]'s to check.
    pub(super) fn parse(plaintext: Vec<u8>) -> Result<Self, ShareFrameError> {
        let parts = SignedVideoFrame::parse(&plaintext)?;
        Ok(Self {
            origin: parts.origin,
            signature: parts.signature,
            plaintext,
            payload_offset: parts.payload_offset,
        })
    }

    /// Whether `sharer_key` signed this frame.
    pub(super) fn verify(&self, sharer_key: Ed25519PublicKey) -> bool {
        verify_video_frame_signature(sharer_key, &self.origin, self.signature).is_ok()
    }

    pub(super) fn payload(&self) -> &[u8] {
        &self.plaintext[self.payload_offset..]
    }

    pub(super) const fn sequence(&self) -> u64 {
        self.origin.sequence
    }

    pub(super) const fn is_keyframe(&self) -> bool {
        self.origin.flags.is_keyframe()
    }

    /// What the frame weighs in a queue.
    pub(super) fn len(&self) -> usize {
        self.plaintext.len()
    }
}

#[derive(Debug, thiserror::Error)]
pub(super) enum ShareFrameError {
    #[error(transparent)]
    Frame(#[from] VideoFrameError),
    #[error(transparent)]
    Crypto(#[from] CryptoError),
}
