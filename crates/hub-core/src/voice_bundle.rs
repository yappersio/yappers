//! P-VOICE-FORWARDERS (`docs/design/proposals/P-VOICE-FORWARDERS.md`): the
//! media of a large voice call, where speakers send to forwarders and each
//! listener takes its audio from one of them.
//!
//! ## Signed frames
//!
//! A speaker signs every 20 ms frame once with its device key, under
//! `SignatureDomain::VoiceFrame`, over its [`VoiceFrameOrigin`]: the room and
//! voice channel, the speaker's device and join, the frame's sequence, capture
//! time, level and flags, the codec and the Opus payload's digest. On the wire
//! only the join id names the speaker; a receiver takes the room and channel
//! from its link and the device and its key from the presence book, and
//! rebuilds the origin from those. A forwarder can drop or delay a frame,
//! never forge or change one.
//!
//! ## Bundles
//!
//! What each hop seals for its link, under the codec
//! `AudioCodecProfile::VOICE_BUNDLE_OPUS_20MS`, is one [`encode_voice_bundle`]
//! plaintext: a version byte, a count byte and up to
//! [`VOICE_BUNDLE_MAX_ENTRIES`] entries, each one speaker's signed frame. A
//! speaker sends a bundle of one; a forwarder packs the frames it forwards to
//! one listener within one tick into one bundle, and sends an empty one as a
//! keepalive while nobody is forwarded.
//!
//! ```text
//! bundle := version u8, count u8 (0..=4), entry*count
//! entry  := flags u8, level u8, join_id [16], sequence u64, capture_timestamp_us u64,
//!           signature [64], payload_len u16, opus_payload
//! ```
//!
//! Integers are little-endian. Shape and bounds only: a decoded entry proves
//! nothing about its signature or its speaker's standing.

use std::collections::BTreeSet;

use serde::{Deserialize, Deserializer, Serialize, Serializer};

use crate::{
    codec::{CanonicalBody, CanonicalShapeError, private},
    ids::{DeviceId, RoomChannelId, RoomId},
    limits::ENCRYPTED_MEDIA_FRAME_CIPHERTEXT_BYTES,
    voice_state::VoiceJoinId,
    wire::{AudioCodecProfile, Ed25519Signature, VoicePayloadDigest, WireVersion},
};

/// The bundle layout this build writes and reads.
pub const VOICE_BUNDLE_VERSION: u8 = 1;
/// The most frames one bundle carries: the loudest three a forwarder sends a
/// listener, and one more while a speaker takes over a slot.
///
/// bound: object -- bounds one record, page, frame or call; nothing accumulates.
pub const VOICE_BUNDLE_MAX_ENTRIES: usize = 4;
/// Bytes of a bundle before its entries: the version and the count.
pub const VOICE_BUNDLE_HEADER_BYTES: usize = 2;
/// Bytes of one entry before its payload: flags, level, join id, sequence,
/// capture time, signature and payload length = 100.
pub const VOICE_BUNDLE_ENTRY_HEADER_BYTES: usize = 1 + 1 + 16 + 8 + 8 + 64 + 2;
/// The most plaintext one bundle takes: what one encrypted media datagram
/// seals, less its 16-byte tag = 1,048.
///
/// bound: object -- the size of one item; nothing accumulates.
pub const VOICE_BUNDLE_MAX_BYTES: usize = ENCRYPTED_MEDIA_FRAME_CIPHERTEXT_BYTES - 16;
/// The largest Opus payload one frame carries: a bundle of that frame alone
/// fills [`VOICE_BUNDLE_MAX_BYTES`] = 946.
///
/// bound: object -- the size of one item; nothing accumulates.
pub const VOICE_FRAME_PAYLOAD_MAX_BYTES: usize =
    VOICE_BUNDLE_MAX_BYTES - VOICE_BUNDLE_HEADER_BYTES - VOICE_BUNDLE_ENTRY_HEADER_BYTES;
/// The quietest level a frame states: -127 dBov, as RFC 6464 counts.
pub const VOICE_LEVEL_SILENT: u8 = 127;
/// BLAKE3 derive-key context of [`voice_payload_digest`].
pub const VOICE_PAYLOAD_DIGEST_CONTEXT: &str = "hub.voice-frame-payload-digest.v1";
/// Exact maximum canonical [`VoiceFrameOrigin`]: V1 byte + 32-byte room,
/// channel and device ids + 16-byte join id + two ten-byte varints + level
/// and flags bytes + three-byte codec + 32-byte digest = 170.
pub const VOICE_FRAME_ORIGIN_BYTES: usize = 1 + 3 * 32 + 16 + 10 + 10 + 1 + 1 + 3 + 32;

/// A voice frame's flags, one byte. A bit this build does not know is kept,
/// as the speaker signed it, and means nothing here.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct VoiceFrameFlags(u8);

impl VoiceFrameFlags {
    pub const NONE: Self = Self(0);
    /// The payload carries in-band forward error correction for the frame
    /// before it (`hub_audio::FLAG_FEC`).
    pub const FEC: Self = Self(1);
    /// The frame continues the one before it: the speaker talks (plan slice
    /// V8). Comfort-noise refreshes are never voiced.
    pub const VOICED: Self = Self(1 << 2);

    #[must_use]
    pub const fn bits(self) -> u8 {
        self.0
    }

    #[must_use]
    pub const fn from_bits(bits: u8) -> Self {
        Self(bits)
    }

    /// Whether every flag of `flags` is set here.
    #[must_use]
    pub const fn contains(self, flags: Self) -> bool {
        self.0 & flags.0 == flags.0
    }
}

impl std::ops::BitOr for VoiceFrameFlags {
    type Output = Self;

    fn bitor(self, other: Self) -> Self {
        Self(self.0 | other.0)
    }
}

impl Serialize for VoiceFrameFlags {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_u8(self.0)
    }
}

impl<'de> Deserialize<'de> for VoiceFrameFlags {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        Ok(Self(u8::deserialize(deserializer)?))
    }
}

/// What a speaker signs for one frame (see the module doc).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct VoiceFrameOrigin {
    pub version: WireVersion,
    pub room_id: RoomId,
    pub channel_id: RoomChannelId,
    pub speaker_device_id: DeviceId,
    pub join_id: VoiceJoinId,
    /// The speaker's capture-frame sequence, the one its mesh frames carry,
    /// from 1.
    pub sequence: u64,
    pub capture_timestamp_us: u64,
    /// The frame's level, 0 (loudest) to [`VOICE_LEVEL_SILENT`], as RFC 6464
    /// counts -dBov.
    pub level: u8,
    pub flags: VoiceFrameFlags,
    pub codec: AudioCodecProfile,
    pub payload_digest: VoicePayloadDigest,
}

impl VoiceFrameOrigin {
    pub fn validate_shape(&self) -> Result<(), VoiceBundleError> {
        if all_zero(self.room_id.as_bytes())
            || all_zero(self.channel_id.as_bytes())
            || all_zero(self.speaker_device_id.as_bytes())
            || all_zero(self.join_id.as_bytes())
        {
            return Err(VoiceBundleError::ZeroIdentifier);
        }
        if self.sequence == 0 {
            return Err(VoiceBundleError::ZeroSequence);
        }
        if self.capture_timestamp_us == 0 {
            return Err(VoiceBundleError::ZeroCaptureTimestamp);
        }
        if self.level > VOICE_LEVEL_SILENT {
            return Err(VoiceBundleError::Level(self.level));
        }
        if self.codec != AudioCodecProfile::OPUS_VOIP_MONO_48K_20MS {
            return Err(VoiceBundleError::Codec);
        }
        Ok(())
    }
}

impl private::Sealed for VoiceFrameOrigin {}
impl CanonicalBody for VoiceFrameOrigin {
    const BODY_NAME: &'static str = "voice-frame-origin-v1";
    /// bound: object -- the size of one item; nothing accumulates.
    const MAX_BODY_BYTES: usize = VOICE_FRAME_ORIGIN_BYTES;

    fn validate_shape(&self) -> Result<(), CanonicalShapeError> {
        VoiceFrameOrigin::validate_shape(self)
            .map_err(|_| CanonicalShapeError::new("invalid voice frame origin"))
    }
}

/// The digest of one frame's Opus payload that its origin carries.
#[must_use]
pub fn voice_payload_digest(payload: &[u8]) -> VoicePayloadDigest {
    let mut hasher = blake3::Hasher::new_derive_key(VOICE_PAYLOAD_DIGEST_CONTEXT);
    hasher.update(payload);
    VoicePayloadDigest::from_bytes(*hasher.finalize().as_bytes())
}

/// One speaker's signed frame as a bundle carries it (see the module doc).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VoiceBundleEntry {
    pub flags: VoiceFrameFlags,
    pub level: u8,
    pub join_id: VoiceJoinId,
    pub sequence: u64,
    pub capture_timestamp_us: u64,
    pub signature: Ed25519Signature,
    pub payload: Vec<u8>,
}

impl VoiceBundleEntry {
    /// What the speaker signed for this frame, the speaker being `speaker_device_id` in the
    /// voice channel `channel_id` of `room_id`.
    #[must_use]
    pub fn origin(
        &self,
        room_id: RoomId,
        channel_id: RoomChannelId,
        speaker_device_id: DeviceId,
    ) -> VoiceFrameOrigin {
        VoiceFrameOrigin {
            version: WireVersion::new(),
            room_id,
            channel_id,
            speaker_device_id,
            join_id: self.join_id,
            sequence: self.sequence,
            capture_timestamp_us: self.capture_timestamp_us,
            level: self.level,
            flags: self.flags,
            codec: AudioCodecProfile::OPUS_VOIP_MONO_48K_20MS,
            payload_digest: voice_payload_digest(&self.payload),
        }
    }

    /// The bytes this entry takes in a bundle.
    #[must_use]
    pub fn encoded_len(&self) -> usize {
        VOICE_BUNDLE_ENTRY_HEADER_BYTES + self.payload.len()
    }

    fn validate(&self) -> Result<(), VoiceBundleError> {
        if all_zero(self.join_id.as_bytes()) {
            return Err(VoiceBundleError::ZeroIdentifier);
        }
        if self.sequence == 0 {
            return Err(VoiceBundleError::ZeroSequence);
        }
        if self.capture_timestamp_us == 0 {
            return Err(VoiceBundleError::ZeroCaptureTimestamp);
        }
        if self.level > VOICE_LEVEL_SILENT {
            return Err(VoiceBundleError::Level(self.level));
        }
        if self.payload.is_empty() || self.payload.len() > VOICE_FRAME_PAYLOAD_MAX_BYTES {
            return Err(VoiceBundleError::PayloadSize(self.payload.len()));
        }
        Ok(())
    }
}

/// The bytes a bundle of `entries` takes.
#[must_use]
pub fn voice_bundle_len(entries: &[VoiceBundleEntry]) -> usize {
    VOICE_BUNDLE_HEADER_BYTES
        + entries
            .iter()
            .map(VoiceBundleEntry::encoded_len)
            .sum::<usize>()
}

/// Encodes `entries` as one bundle: at most [`VOICE_BUNDLE_MAX_ENTRIES`], one
/// per speaker, within [`VOICE_BUNDLE_MAX_BYTES`]. None is an empty bundle,
/// a forwarder's keepalive.
pub fn encode_voice_bundle(entries: &[VoiceBundleEntry]) -> Result<Vec<u8>, VoiceBundleError> {
    validate_entries(entries)?;
    let len = voice_bundle_len(entries);
    if len > VOICE_BUNDLE_MAX_BYTES {
        return Err(VoiceBundleError::TooLarge(len));
    }
    let mut bundle = Vec::with_capacity(len);
    bundle.push(VOICE_BUNDLE_VERSION);
    // At most four entries, checked above.
    bundle.push(entries.len() as u8);
    for entry in entries {
        let payload_len = u16::try_from(entry.payload.len())
            .map_err(|_| VoiceBundleError::PayloadSize(entry.payload.len()))?;
        bundle.push(entry.flags.bits());
        bundle.push(entry.level);
        bundle.extend_from_slice(entry.join_id.as_bytes());
        bundle.extend_from_slice(&entry.sequence.to_le_bytes());
        bundle.extend_from_slice(&entry.capture_timestamp_us.to_le_bytes());
        bundle.extend_from_slice(entry.signature.as_bytes());
        bundle.extend_from_slice(&payload_len.to_le_bytes());
        bundle.extend_from_slice(&entry.payload);
    }
    Ok(bundle)
}

/// Reads one bundle a hop opened. A version this build does not know is
/// refused whole; a flag bit it does not know is kept.
pub fn decode_voice_bundle(bundle: &[u8]) -> Result<Vec<VoiceBundleEntry>, VoiceBundleError> {
    if bundle.len() > VOICE_BUNDLE_MAX_BYTES {
        return Err(VoiceBundleError::TooLarge(bundle.len()));
    }
    let (&[version, count], mut rest) = bundle
        .split_first_chunk::<2>()
        .ok_or(VoiceBundleError::Truncated)?;
    if version != VOICE_BUNDLE_VERSION {
        return Err(VoiceBundleError::Version(version));
    }
    let count = usize::from(count);
    if count > VOICE_BUNDLE_MAX_ENTRIES {
        return Err(VoiceBundleError::TooManyEntries(count));
    }
    let mut entries = Vec::with_capacity(count);
    for _ in 0..count {
        let (header, after) = rest
            .split_first_chunk::<VOICE_BUNDLE_ENTRY_HEADER_BYTES>()
            .ok_or(VoiceBundleError::Truncated)?;
        let payload_len = usize::from(u16::from_le_bytes([header[98], header[99]]));
        if payload_len > after.len() {
            return Err(VoiceBundleError::Truncated);
        }
        let (payload, after) = after.split_at(payload_len);
        entries.push(VoiceBundleEntry {
            flags: VoiceFrameFlags(header[0]),
            level: header[1],
            join_id: VoiceJoinId::from_bytes(array(&header[2..18])),
            sequence: u64::from_le_bytes(array(&header[18..26])),
            capture_timestamp_us: u64::from_le_bytes(array(&header[26..34])),
            signature: Ed25519Signature::from_bytes(array(&header[34..98])),
            payload: payload.to_vec(),
        });
        rest = after;
    }
    if !rest.is_empty() {
        return Err(VoiceBundleError::TrailingBytes(rest.len()));
    }
    validate_entries(&entries)?;
    Ok(entries)
}

fn validate_entries(entries: &[VoiceBundleEntry]) -> Result<(), VoiceBundleError> {
    if entries.len() > VOICE_BUNDLE_MAX_ENTRIES {
        return Err(VoiceBundleError::TooManyEntries(entries.len()));
    }
    let mut speakers = BTreeSet::new();
    for entry in entries {
        entry.validate()?;
        if !speakers.insert(entry.join_id) {
            return Err(VoiceBundleError::DuplicateSpeaker);
        }
    }
    Ok(())
}

fn array<const N: usize>(bytes: &[u8]) -> [u8; N] {
    let mut array = [0_u8; N];
    array.copy_from_slice(bytes);
    array
}

fn all_zero(bytes: &[u8]) -> bool {
    bytes.iter().all(|byte| *byte == 0)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum VoiceBundleError {
    #[error("voice frame origin version does not match the current wire version")]
    VersionMismatch,
    #[error("voice frame names a zero room, channel, device or join")]
    ZeroIdentifier,
    #[error("voice frame sequence must start at 1")]
    ZeroSequence,
    #[error("voice frame capture timestamp cannot be zero")]
    ZeroCaptureTimestamp,
    #[error("voice frame level {0} is outside 0..=127")]
    Level(u8),
    #[error("voice frame codec must be Opus mono 48 kHz 20 ms")]
    Codec,
    #[error("voice frame payload size {0} is outside 1..=946 bytes")]
    PayloadSize(usize),
    #[error("voice bundle is shorter than its entries")]
    Truncated,
    #[error("unsupported voice bundle version {0}")]
    Version(u8),
    #[error("voice bundle carries {0} entries, more than four")]
    TooManyEntries(usize),
    #[error("voice bundle carries two frames of one speaker")]
    DuplicateSpeaker,
    #[error("voice bundle has {0} trailing bytes")]
    TrailingBytes(usize),
    #[error("voice bundle of {0} bytes is over its bound")]
    TooLarge(usize),
}
