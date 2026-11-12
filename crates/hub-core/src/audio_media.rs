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

use std::fmt;

use crate::codec::canonical_body;
use serde::{
    Deserialize, Deserializer, Serialize, Serializer,
    de::{self, SeqAccess, Visitor},
    ser::SerializeTuple,
};

use crate::{
    audio_session::AudioReceiverReport,
    codec::{CanonicalBody, CanonicalShapeError, ExtensionRegion, WireBody, private},
    ids::{AccountId, AudioSessionId, DeviceId, EncryptionKeyId, RoomChannelId, RoomId},
    limits::{
        AUDIO_SESSION_BODY_BYTES, ENCRYPTED_MEDIA_FRAME_CIPHERTEXT_BYTES, MEDIA_FRAME_AAD_BYTES,
        MEDIA_KEY_GRANT_AAD_BYTES, MEDIA_KEY_GRANT_LIFETIME_MS, MEDIA_KEY_GRANT_SIGNED_BYTES,
        MEDIA_KEY_GRANT_UNSIGNED_BYTES, SMALL_EXTENSION_BYTES,
    },
    message::MessageType,
    video_media::StreamControl,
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
    pub ext: crate::codec::OpaqueExtensions,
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
        if !self.codec.is_known() {
            return Err(AudioMediaShapeError::InvalidCodec);
        }
        Ok(())
    }
}

canonical_body!(
    MediaKeyGrantAad,
    "media-key-grant-aad-v1",
    MEDIA_KEY_GRANT_AAD_BYTES,
    MediaKeyGrantAad::validate_shape
);
canonical_body!(
    MediaKeyGrantUnsigned,
    "media-key-grant-unsigned-v1",
    MEDIA_KEY_GRANT_UNSIGNED_BYTES,
    MediaKeyGrantUnsigned::validate_shape;
    ext = crate::limits::SMALL_EXTENSION_BYTES
);
canonical_body!(
    SignedMediaKeyGrant,
    "signed-media-key-grant-v1",
    MEDIA_KEY_GRANT_SIGNED_BYTES,
    SignedMediaKeyGrant::validate_shape;
    nested = |value: &SignedMediaKeyGrant| crate::codec::validate_nested_body(&value.unsigned)
);
canonical_body!(
    MediaFrameAad,
    "media-frame-aad-v1",
    MEDIA_FRAME_AAD_BYTES,
    MediaFrameAad::validate_shape
);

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

/// Magic bytes identifying one [`EncryptedMediaDatagram`].
pub const ENCRYPTED_MEDIA_FRAME_MAGIC: [u8; 4] = *b"HAE1";
/// Wire version for [`EncryptedMediaDatagram`].
pub const ENCRYPTED_MEDIA_FRAME_VERSION: u16 = 1;
/// Fixed header length before the ciphertext: magic, version, codec, session
/// id, key epoch, sequence, receiver device id and the ciphertext length.
pub const ENCRYPTED_MEDIA_FRAME_HEADER_BYTES: usize = 70;

/// Routing header and ciphertext for one per-receiver-device encrypted
/// live-audio media frame (`docs/mvp-plan.md` section 3.7).
///
/// An untrusted application relay parses only this shape: it forwards the
/// datagram to whichever subscription matches `session_id` and
/// `receiver_device_id` without ever decrypting `ciphertext`. `ciphertext`
/// is one receiver device's [`crate::audio_media::MediaFrameAad`]-sealed
/// encoding of the inner plaintext `hub_audio` `MediaDatagram`; `key_epoch`,
/// `sequence` and `codec` here are that same AAD's fields, carried on the
/// wire instead of being recomputed by the relay. The AAD's `room_id`,
/// `channel_id` and `sender_device_id` are not repeated here: sender and
/// receiver already agree on them from the live-audio session, and an
/// untrusted relay has no need to authenticate against them.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct EncryptedMediaDatagram {
    pub session_id: AudioSessionId,
    pub receiver_device_id: DeviceId,
    pub key_epoch: u32,
    pub sequence: u64,
    pub codec: AudioCodecProfile,
    pub ciphertext: Vec<u8>,
}

impl EncryptedMediaDatagram {
    pub fn validate(&self) -> Result<(), EncryptedMediaDatagramError> {
        if is_zero(self.session_id.as_bytes()) {
            return Err(EncryptedMediaDatagramError::ZeroSessionId);
        }
        if is_zero(self.receiver_device_id.as_bytes()) {
            return Err(EncryptedMediaDatagramError::ZeroReceiverDevice);
        }
        if self.key_epoch == 0 {
            return Err(EncryptedMediaDatagramError::ZeroKeyEpoch);
        }
        if !self.codec.is_known() || self.codec.is_share_media() {
            return Err(EncryptedMediaDatagramError::InvalidCodec);
        }
        if self.ciphertext.is_empty()
            || self.ciphertext.len() > ENCRYPTED_MEDIA_FRAME_CIPHERTEXT_BYTES
        {
            return Err(EncryptedMediaDatagramError::CiphertextSize(
                self.ciphertext.len(),
            ));
        }
        Ok(())
    }
}

/// Encodes one [`EncryptedMediaDatagram`] for transmission as an unreliable
/// live-audio datagram, mirroring `hub_audio`'s own `MediaDatagram` framing.
pub fn encode_encrypted_media_datagram(
    frame: &EncryptedMediaDatagram,
) -> Result<Vec<u8>, EncryptedMediaDatagramError> {
    frame.validate()?;
    let ciphertext_bytes = u16::try_from(frame.ciphertext.len())
        .map_err(|_| EncryptedMediaDatagramError::CiphertextSize(frame.ciphertext.len()))?;
    let mut data = Vec::with_capacity(ENCRYPTED_MEDIA_FRAME_HEADER_BYTES + frame.ciphertext.len());
    data.extend_from_slice(&ENCRYPTED_MEDIA_FRAME_MAGIC);
    data.extend_from_slice(&ENCRYPTED_MEDIA_FRAME_VERSION.to_le_bytes());
    data.extend_from_slice(&frame.codec.code().to_le_bytes());
    data.extend_from_slice(frame.session_id.as_bytes());
    data.extend_from_slice(&frame.key_epoch.to_le_bytes());
    data.extend_from_slice(&frame.sequence.to_le_bytes());
    data.extend_from_slice(frame.receiver_device_id.as_bytes());
    data.extend_from_slice(&ciphertext_bytes.to_le_bytes());
    data.extend_from_slice(&frame.ciphertext);
    Ok(data)
}

/// Decodes one [`EncryptedMediaDatagram`], rejecting anything not addressed
/// to `expected_session_id`. The caller separately checks `receiver_device_id`
/// against its own identity: a relay checks it against active subscriptions,
/// while a session endpoint checks it against its local device.
pub fn decode_encrypted_media_datagram(
    data: &[u8],
    expected_session_id: AudioSessionId,
) -> Result<EncryptedMediaDatagram, EncryptedMediaDatagramError> {
    if is_zero(expected_session_id.as_bytes()) {
        return Err(EncryptedMediaDatagramError::ZeroSessionId);
    }
    // Another kind or version is told apart before the length, which is
    // this version's own.
    if !data.starts_with(&ENCRYPTED_MEDIA_FRAME_MAGIC) {
        return Err(EncryptedMediaDatagramError::Magic);
    }
    let Some(&[low, high]) = data.get(4..6) else {
        return Err(EncryptedMediaDatagramError::Truncated);
    };
    let version = u16::from_le_bytes([low, high]);
    if version != ENCRYPTED_MEDIA_FRAME_VERSION {
        return Err(EncryptedMediaDatagramError::Version(version));
    }
    if data.len() < ENCRYPTED_MEDIA_FRAME_HEADER_BYTES {
        return Err(EncryptedMediaDatagramError::Truncated);
    }
    let code = read_u16(data, 6);
    let codec = AudioCodecProfile::from_code(code)
        .filter(|codec| codec.is_known())
        .ok_or(EncryptedMediaDatagramError::UnknownCodec(code))?;
    if codec.is_share_media() {
        return Err(EncryptedMediaDatagramError::InvalidCodec);
    }

    let mut session_id = [0_u8; AudioSessionId::BYTE_LEN];
    session_id.copy_from_slice(&data[8..24]);
    let session_id = AudioSessionId::from_bytes(session_id);
    if session_id != expected_session_id {
        return Err(EncryptedMediaDatagramError::WrongSession);
    }
    let key_epoch = read_u32(data, 24);
    let sequence = read_u64(data, 28);

    let mut receiver_device_id = [0_u8; DeviceId::BYTE_LEN];
    receiver_device_id.copy_from_slice(&data[36..68]);
    let receiver_device_id = DeviceId::from_bytes(receiver_device_id);

    let ciphertext_bytes = usize::from(read_u16(data, 68));
    if data.len() != ENCRYPTED_MEDIA_FRAME_HEADER_BYTES + ciphertext_bytes {
        return Err(EncryptedMediaDatagramError::SizeMismatch);
    }

    let frame = EncryptedMediaDatagram {
        session_id,
        receiver_device_id,
        key_epoch,
        sequence,
        codec,
        ciphertext: data[ENCRYPTED_MEDIA_FRAME_HEADER_BYTES..].to_vec(),
    };
    frame.validate()?;
    Ok(frame)
}

fn read_u16(data: &[u8], offset: usize) -> u16 {
    u16::from_le_bytes([data[offset], data[offset + 1]])
}

fn read_u32(data: &[u8], offset: usize) -> u32 {
    u32::from_le_bytes([
        data[offset],
        data[offset + 1],
        data[offset + 2],
        data[offset + 3],
    ])
}

fn read_u64(data: &[u8], offset: usize) -> u64 {
    let mut bytes = [0_u8; 8];
    bytes.copy_from_slice(&data[offset..offset + 8]);
    u64::from_le_bytes(bytes)
}

#[derive(Clone, Debug, Eq, PartialEq, thiserror::Error)]
pub enum EncryptedMediaDatagramError {
    #[error("encrypted media datagram is shorter than its fixed header")]
    Truncated,
    #[error("invalid encrypted media datagram magic")]
    Magic,
    #[error("unsupported encrypted media datagram version {0}")]
    Version(u16),
    /// A codec this build knows that no live-audio datagram carries.
    #[error("encrypted media frame codec is not a live-audio codec")]
    InvalidCodec,
    /// A codec this build does not know: a newer peer's.
    #[error("encrypted media frame codec {0} is unknown to this build")]
    UnknownCodec(u16),
    #[error("encrypted media session id cannot be zero")]
    ZeroSessionId,
    #[error("encrypted media receiver device id cannot be zero")]
    ZeroReceiverDevice,
    #[error("encrypted media-frame key epoch cannot be zero")]
    ZeroKeyEpoch,
    #[error("encrypted media datagram belongs to a different session")]
    WrongSession,
    #[error("encrypted media ciphertext size {0} is outside 1..=1064 bytes")]
    CiphertextSize(usize),
    #[error("encrypted media datagram length does not match its declared ciphertext size")]
    SizeMismatch,
}

impl EncryptedMediaDatagramError {
    /// Whether the datagram is one a newer peer may send that this build
    /// cannot read -- another datagram kind, a later version, a codec it does
    /// not know -- rather than a malformed one. A receiver drops it and the
    /// call goes on (P-FORWARD-COMPAT).
    #[must_use]
    pub const fn is_unknown(&self) -> bool {
        matches!(self, Self::Magic | Self::Version(_) | Self::UnknownCodec(_))
    }
}

/// One message on the live-audio reliable control stream carried alongside
/// media-frame key grants: a receiver report, a key grant or (T13) a screen
/// share's control. All share `MessageType::LiveAudio` with the other
/// live-audio control bodies; wrapping them lets one control-stream reader
/// tell them apart without guessing a type from unlabelled bytes.
///
/// Every kind encodes as a (tag, body) pair, the tag a varint. The tag is
/// open (P-FORWARD-COMPAT D3): a message of a tag this build does not know,
/// or holding a part it does not know, decodes as
/// `CanonicalWireError::Unknown`, and the reader skips it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MediaControlMessage {
    /// Tag 0.
    ReceiverReport(AudioReceiverReport),
    /// Tag 1.
    MediaKeyGrant(SignedMediaKeyGrant),
    /// Tag 2.
    Stream(StreamControl),
    /// A tag this build does not know. Only decoding produces it, and the
    /// codec reports such a message as `CanonicalWireError::Unknown` without
    /// reading past the tag, so no decoded message carries it and no build
    /// sends it.
    Unknown { tag: u16 },
}

impl Serialize for MediaControlMessage {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut tuple = serializer.serialize_tuple(2)?;
        match self {
            Self::ReceiverReport(report) => {
                tuple.serialize_element(&0_u32)?;
                tuple.serialize_element(report)?;
            }
            Self::MediaKeyGrant(grant) => {
                tuple.serialize_element(&1_u32)?;
                tuple.serialize_element(grant)?;
            }
            Self::Stream(control) => {
                tuple.serialize_element(&2_u32)?;
                tuple.serialize_element(control)?;
            }
            Self::Unknown { tag } => {
                tuple.serialize_element(&u32::from(*tag))?;
                tuple.serialize_element(&())?;
            }
        }
        tuple.end()
    }
}

impl<'de> Deserialize<'de> for MediaControlMessage {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct MessageVisitor;
        impl<'de> Visitor<'de> for MessageVisitor {
            type Value = MediaControlMessage;

            fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                formatter.write_str("a tagged media control message")
            }

            fn visit_seq<A: SeqAccess<'de>>(
                self,
                mut sequence: A,
            ) -> Result<Self::Value, A::Error> {
                let tag = sequence
                    .next_element::<u32>()?
                    .ok_or_else(|| de::Error::invalid_length(0, &self))?;
                let message = match tag {
                    0 => MediaControlMessage::ReceiverReport(body(&mut sequence, &self)?),
                    1 => MediaControlMessage::MediaKeyGrant(body(&mut sequence, &self)?),
                    2 => MediaControlMessage::Stream(body(&mut sequence, &self)?),
                    // Not this build's to read past: the message stops here,
                    // and the codec reports it unknown.
                    tag => MediaControlMessage::Unknown {
                        tag: u16::try_from(tag)
                            .map_err(|_| de::Error::custom("media control tag is out of range"))?,
                    },
                };
                Ok(message)
            }
        }
        deserializer.deserialize_tuple(2, MessageVisitor)
    }
}

/// The body after a tag; its absence is a short tuple.
fn body<'de, A: SeqAccess<'de>, T: Deserialize<'de>>(
    sequence: &mut A,
    expected: &dyn de::Expected,
) -> Result<T, A::Error> {
    sequence
        .next_element()?
        .ok_or_else(|| de::Error::invalid_length(1, expected))
}

impl private::Sealed for MediaControlMessage {}

impl CanonicalBody for MediaControlMessage {
    fn validate_nested_regions(&self) -> Result<(), crate::codec::CanonicalWireError> {
        let value = self;
        match value {
            Self::MediaKeyGrant(nested_field_0) => {
                crate::codec::validate_nested_body(nested_field_0)?;
            }
            Self::Stream(nested_field_0) => {
                crate::codec::validate_nested_body(nested_field_0)?;
            }
            _ => {}
        }
        Ok(())
    }

    const BODY_NAME: &'static str = "media-control-message-v1";
    const MAX_BODY_BYTES: usize = AUDIO_SESSION_BODY_BYTES;
    const MAX_EXTENSION_BYTES: usize = SMALL_EXTENSION_BYTES;

    /// A stream control sits last, so its region is this message's.
    fn extensions(&self) -> Option<&dyn ExtensionRegion> {
        match self {
            Self::Stream(control) => control.extensions(),
            Self::ReceiverReport(_) | Self::MediaKeyGrant(_) | Self::Unknown { .. } => None,
        }
    }

    fn validate_shape(&self) -> Result<(), CanonicalShapeError> {
        match self {
            Self::ReceiverReport(report) => (*report)
                .validate_shape()
                .map_err(|_| CanonicalShapeError::new("invalid media-control-message-v1 report")),
            Self::MediaKeyGrant(grant) => grant
                .validate_shape()
                .map_err(|_| CanonicalShapeError::new("invalid media-control-message-v1 grant")),
            Self::Stream(control) => control
                .validate_shape()
                .map_err(|_| CanonicalShapeError::new("invalid media-control-message-v1 stream")),
            Self::Unknown { tag } => Err(CanonicalShapeError::unknown(*tag)),
        }
    }
}

impl WireBody for MediaControlMessage {
    const MESSAGE_TYPE: MessageType = MessageType::LiveAudio;
}
