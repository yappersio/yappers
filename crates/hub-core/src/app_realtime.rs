//! Mini app realtime in a Space app room (note 33 section 3, webxdc S7r2):
//! "a call without a microphone".
//!
//! The members who joined an app room's live session take part in its voice
//! session with silent media; their app frames ride the session's voice
//! links on a stream type of their own. Each frame is one
//! [`AppRealtimeFrame`]: signed once by its sender's device under
//! [`crate::domains::SignatureDomain::AppRealtimeFrame`], bound to the room,
//! the channel, the sender's live voice join and the app instance. A
//! forwarder relays it unchanged and cannot alter or forge it; every
//! receiver verifies the signature against the device the join names.
//!
//! On a voice link a frame goes alone on one unidirectional stream:
//! [`APP_REALTIME_STREAM_MAGIC`], its body length as a big-endian `u32`,
//! then the canonical body. A build that does not know the magic hands the
//! stream to the screen share, whose frame reader refuses it; the link
//! stays up. Nothing of it is stored.

use serde::{Deserialize, Serialize};

use crate::{
    bounded::BoundedBytes,
    codec::OpaqueExtensions,
    ids::{AccountId, DeviceId, RoomChannelId, RoomId},
    voice_state::VoiceJoinId,
    webxdc::WebxdcInstanceId,
    webxdc_realtime::WEBXDC_REALTIME_MAX_BYTES,
    wire::{Ed25519Signature, WireVersion},
};

/// The first four bytes of a voice-link stream that carries one app frame:
/// the stream type a receiver routes by.
pub const APP_REALTIME_STREAM_MAGIC: [u8; 4] = *b"HAR1";

/// The extension region cap of an [`AppRealtimeFrameUnsigned`], prefix
/// included.
pub const APP_REALTIME_EXTENSION_BYTES: usize = 128;

/// The bound of one encoded [`AppRealtimeFrameUnsigned`]: `version` (3), the
/// room, channel and sender ids (4 x 32), the join (16), the generation (5),
/// the instance (16), the sequence (10), the payload (3 + 128,000) and the
/// extension region.
pub const APP_REALTIME_UNSIGNED_BYTES: usize =
    3 + 4 * 32 + 16 + 5 + 16 + 10 + 3 + WEBXDC_REALTIME_MAX_BYTES + APP_REALTIME_EXTENSION_BYTES;

/// The body bound of the realtime message type: a DM frame, or the signed
/// transcript of a Space app frame, whichever is larger. A Space frame's
/// signature domain is bound to that message type, whose bound must hold the
/// whole canonical body it signs.
pub const APP_REALTIME_MESSAGE_BYTES: usize = {
    let dm = crate::webxdc_realtime::DM_APP_REALTIME_BODY_BYTES;
    if dm > APP_REALTIME_UNSIGNED_BYTES {
        dm
    } else {
        APP_REALTIME_UNSIGNED_BYTES
    }
};

/// The bound of one encoded [`AppRealtimeFrame`]: `version` (3), the body and
/// the signature (64).
pub const APP_REALTIME_FRAME_BYTES: usize = 3 + APP_REALTIME_UNSIGNED_BYTES + 64;

/// What a sender's device signs for one app frame.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AppRealtimeFrameUnsigned {
    pub version: WireVersion,
    pub room_id: RoomId,
    pub channel_id: RoomChannelId,
    /// The sender's live participation in the channel's session.
    pub join_id: VoiceJoinId,
    pub sender_account_id: AccountId,
    pub sender_device_id: DeviceId,
    pub sender_device_generation: u32,
    pub instance: WebxdcInstanceId,
    /// Strictly increasing within one join, from 1: receivers drop a repeat.
    pub sequence: u64,
    pub payload: BoundedBytes<WEBXDC_REALTIME_MAX_BYTES>,
    pub ext: OpaqueExtensions,
}

impl AppRealtimeFrameUnsigned {
    pub fn validate_shape(&self) -> Result<(), AppRealtimeShapeError> {
        if all_zero(self.room_id.as_bytes())
            || all_zero(self.channel_id.as_bytes())
            || all_zero(self.join_id.as_bytes())
            || all_zero(self.sender_account_id.as_bytes())
            || all_zero(self.sender_device_id.as_bytes())
            || all_zero(&self.instance)
            || self.sender_device_generation == 0
            || self.sequence == 0
        {
            return Err(AppRealtimeShapeError::ZeroIdentifier);
        }
        Ok(())
    }
}

/// One signed app frame.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AppRealtimeFrame {
    pub version: WireVersion,
    pub unsigned: AppRealtimeFrameUnsigned,
    pub device_signature: Ed25519Signature,
}

impl AppRealtimeFrame {
    pub fn validate_shape(&self) -> Result<(), AppRealtimeShapeError> {
        self.unsigned.validate_shape()?;
        if self.device_signature.as_bytes() == &[0; 64] {
            return Err(AppRealtimeShapeError::Signature);
        }
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum AppRealtimeShapeError {
    #[error("app realtime frame names no room, channel, join, sender, instance or sequence")]
    ZeroIdentifier,
    #[error("app realtime frame carries no signature")]
    Signature,
}

crate::codec::canonical_body!(
    AppRealtimeFrameUnsigned,
    "app-realtime-frame-unsigned-v1",
    APP_REALTIME_UNSIGNED_BYTES,
    AppRealtimeFrameUnsigned::validate_shape;
    ext = APP_REALTIME_EXTENSION_BYTES
);
crate::codec::canonical_body!(
    AppRealtimeFrame,
    "app-realtime-frame-v1",
    APP_REALTIME_FRAME_BYTES,
    AppRealtimeFrame::validate_shape;
    nested = |value: &AppRealtimeFrame| crate::codec::validate_nested_body(&value.unsigned)
);

fn all_zero(bytes: &[u8]) -> bool {
    bytes.iter().all(|byte| *byte == 0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::codec::{decode_canonical_body, encode_canonical_body};

    fn unsigned(payload: Vec<u8>) -> AppRealtimeFrameUnsigned {
        AppRealtimeFrameUnsigned {
            version: WireVersion::new(),
            room_id: RoomId::from_bytes([1; 32]),
            channel_id: RoomChannelId::from_bytes([2; 32]),
            join_id: VoiceJoinId::from_bytes([3; 16]),
            sender_account_id: AccountId::from_bytes([4; 32]),
            sender_device_id: DeviceId::from_bytes([5; 32]),
            sender_device_generation: 1,
            instance: [6; 16],
            sequence: 1,
            payload: BoundedBytes::new(payload).unwrap(),
            ext: OpaqueExtensions::default(),
        }
    }

    #[test]
    fn the_largest_frame_round_trips_within_its_bound() {
        let frame = AppRealtimeFrame {
            version: WireVersion::new(),
            unsigned: unsigned(vec![9; WEBXDC_REALTIME_MAX_BYTES]),
            device_signature: Ed25519Signature::from_bytes([7; 64]),
        };
        let bytes = encode_canonical_body(&frame).unwrap();
        assert!(bytes.len() <= APP_REALTIME_FRAME_BYTES);
        assert_eq!(
            decode_canonical_body::<AppRealtimeFrame>(&bytes).unwrap(),
            frame
        );
    }

    #[test]
    fn a_frame_without_identity_sequence_or_signature_is_refused() {
        let mut no_join = unsigned(vec![1]);
        no_join.join_id = VoiceJoinId::from_bytes([0; 16]);
        let mut no_sequence = unsigned(vec![1]);
        no_sequence.sequence = 0;
        let mut no_instance = unsigned(vec![1]);
        no_instance.instance = [0; 16];
        for body in [no_join, no_sequence, no_instance] {
            assert!(encode_canonical_body(&body).is_err());
        }
        let unsigned_frame = AppRealtimeFrame {
            version: WireVersion::new(),
            unsigned: unsigned(vec![1]),
            device_signature: Ed25519Signature::from_bytes([0; 64]),
        };
        assert!(encode_canonical_body(&unsigned_frame).is_err());
    }

    #[test]
    fn the_largest_body_fits_its_signature_transcript() {
        let bytes = encode_canonical_body(&unsigned(vec![9; WEBXDC_REALTIME_MAX_BYTES])).unwrap();
        assert!(
            crate::domains::signature_preimage(
                crate::domains::SignatureDomain::AppRealtimeFrame,
                &bytes
            )
            .is_ok()
        );
    }

    #[test]
    fn the_stream_magic_is_not_a_video_frame_magic() {
        assert_ne!(
            APP_REALTIME_STREAM_MAGIC,
            crate::video_media::VIDEO_FRAME_MAGIC
        );
    }
}
