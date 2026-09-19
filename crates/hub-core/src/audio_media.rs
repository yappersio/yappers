//! Per-recipient live-audio media-frame encryption shapes.
//!
//! An application relay may forward `hub-audio` media datagrams without being
//! able to read them: the sender wraps a fresh random per-receiver-device,
//! per-session [`MediaKeyGrantUnsigned`] key over the existing exact-device
//! HPKE channel (`docs/mvp-plan.md` section 3.7 "Ses taşıma, şifreleme ve
//! işletmeci izin listesi"), and every frame is additionally sealed with
//! XChaCha20-Poly1305 whose associated data is [`MediaFrameAad`]. Shape
//! validation here establishes no authority; room/channel membership, speak
//! permission, block state and grant freshness are checked by the caller.

use serde::{Deserialize, Serialize};

use crate::{
    codec::{CanonicalBody, CanonicalShapeError, private},
    ids::{AccountId, AudioSessionId, DeviceId, EncryptionKeyId, RoomChannelId, RoomId},
    limits::{
        MEDIA_FRAME_AAD_BYTES, MEDIA_KEY_GRANT_AAD_BYTES, MEDIA_KEY_GRANT_LIFETIME_MS,
        MEDIA_KEY_GRANT_SIGNED_BYTES, MEDIA_KEY_GRANT_UNSIGNED_BYTES,
    },
    wire::{
        AudioCodecProfile, ContentKeyCiphertext, Ed25519Signature, HpkeEncapsulation, WireVersion,
    },
};

/// HPKE `info` label for wrapping one live-audio media-frame key.
pub const MEDIA_KEY_GRANT_INFO: &[u8] = b"hub.media-key-grant.v1";

/// Signed selectors for one exact-device live-audio media-frame key grant.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct MediaKeyGrantAad {
    pub version: WireVersion,
    pub room_id: RoomId,
    pub channel_id: RoomChannelId,
    pub session_id: AudioSessionId,
    pub sender_account_id: AccountId,
    pub sender_device_id: DeviceId,
    pub sender_device_generation: u32,
    pub receiver_account_id: AccountId,
    pub receiver_device_id: DeviceId,
    pub receiver_device_generation: u32,
    pub receiver_encryption_key_id: EncryptionKeyId,
    pub key_epoch: u32,
    pub grant_sequence: u64,
    pub issued_at_ms: u64,
    pub expires_at_ms: u64,
}

/// Unsigned envelope: selectors plus the HPKE-wrapped media-frame key.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct MediaKeyGrantUnsigned {
    pub version: WireVersion,
    pub aad: MediaKeyGrantAad,
    pub hpke_enc: HpkeEncapsulation,
    pub wrapped_key: ContentKeyCiphertext,
}

/// One device-signed live-audio media-frame key grant.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SignedMediaKeyGrant {
    pub version: WireVersion,
    pub unsigned: MediaKeyGrantUnsigned,
    pub device_signature: Ed25519Signature,
}

/// Associated data authenticated with every encrypted live-audio media frame.
///
/// Binds space/channel, sender and receiver device, session, key epoch,
/// per-key sequence and codec, so a forwarder relaying the ciphertext cannot
/// replay it into a different scope, session, epoch, direction or codec.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct MediaFrameAad {
    pub version: WireVersion,
    pub room_id: RoomId,
    pub channel_id: RoomChannelId,
    pub session_id: AudioSessionId,
    pub sender_device_id: DeviceId,
    pub receiver_device_id: DeviceId,
    pub key_epoch: u32,
    pub sequence: u64,
    pub codec: AudioCodecProfile,
}

impl MediaKeyGrantAad {
    pub fn validate_shape(&self) -> Result<(), AudioMediaShapeError> {
        if is_zero(self.room_id.as_bytes())
            || is_zero(self.channel_id.as_bytes())
            || is_zero(self.session_id.as_bytes())
            || is_zero(self.sender_account_id.as_bytes())
            || is_zero(self.sender_device_id.as_bytes())
            || is_zero(self.receiver_account_id.as_bytes())
            || is_zero(self.receiver_device_id.as_bytes())
            || is_zero(self.receiver_encryption_key_id.as_bytes())
            || self.sender_device_generation == 0
            || self.receiver_device_generation == 0
            || self.key_epoch == 0
            || self.grant_sequence == 0
            || self.issued_at_ms == 0
        {
            return Err(AudioMediaShapeError::InvalidSelector);
        }
        if self.issued_at_ms.checked_add(MEDIA_KEY_GRANT_LIFETIME_MS) != Some(self.expires_at_ms) {
            return Err(AudioMediaShapeError::InvalidLifetime);
        }
        Ok(())
    }
}

impl MediaKeyGrantUnsigned {
    pub fn validate_shape(&self) -> Result<(), AudioMediaShapeError> {
        self.aad.validate_shape()?;
        if self.hpke_enc.as_bytes() == &[0; 32] || self.wrapped_key.as_bytes() == &[0; 48] {
            return Err(AudioMediaShapeError::InvalidCiphertext);
        }
        Ok(())
    }
}

impl SignedMediaKeyGrant {
    pub fn validate_shape(&self) -> Result<(), AudioMediaShapeError> {
        self.unsigned.validate_shape()?;
        if self.device_signature.as_bytes() == &[0; 64] {
            return Err(AudioMediaShapeError::InvalidSignature);
        }
        Ok(())
    }
}

impl MediaFrameAad {
    pub fn validate_shape(&self) -> Result<(), AudioMediaShapeError> {
        if is_zero(self.room_id.as_bytes())
            || is_zero(self.channel_id.as_bytes())
            || is_zero(self.session_id.as_bytes())
            || is_zero(self.sender_device_id.as_bytes())
            || is_zero(self.receiver_device_id.as_bytes())
            || self.key_epoch == 0
        {
            return Err(AudioMediaShapeError::InvalidSelector);
        }
        AudioCodecProfile::from_code(self.codec.code())
            .map_err(|_| AudioMediaShapeError::InvalidCodec)?;
        Ok(())
    }
}

macro_rules! canonical {
    ($ty:ty, $name:literal, $limit:expr) => {
        impl private::Sealed for $ty {}
        impl CanonicalBody for $ty {
            const BODY_NAME: &'static str = $name;
            const MAX_BODY_BYTES: usize = $limit;
            fn validate_shape(&self) -> Result<(), CanonicalShapeError> {
                self.validate_shape()
                    .map_err(|_| CanonicalShapeError::new(concat!("invalid ", $name)))
            }
        }
    };
}
canonical!(
    MediaKeyGrantAad,
    "media-key-grant-aad-v1",
    MEDIA_KEY_GRANT_AAD_BYTES
);
canonical!(
    MediaKeyGrantUnsigned,
    "media-key-grant-unsigned-v1",
    MEDIA_KEY_GRANT_UNSIGNED_BYTES
);
canonical!(
    SignedMediaKeyGrant,
    "signed-media-key-grant-v1",
    MEDIA_KEY_GRANT_SIGNED_BYTES
);
canonical!(MediaFrameAad, "media-frame-aad-v1", MEDIA_FRAME_AAD_BYTES);

#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum AudioMediaShapeError {
    #[error("live-audio media key-grant selectors are invalid")]
    InvalidSelector,
    #[error("live-audio media key-grant lifetime is invalid")]
    InvalidLifetime,
    #[error("live-audio media key-grant HPKE output is invalid")]
    InvalidCiphertext,
    #[error("live-audio media key-grant signature is invalid")]
    InvalidSignature,
    #[error("live-audio media frame codec is unknown")]
    InvalidCodec,
}

fn is_zero(bytes: &[u8]) -> bool {
    bytes.iter().all(|byte| *byte == 0)
}
