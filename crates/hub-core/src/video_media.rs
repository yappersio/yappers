//! Screen sharing (T13, `docs/design/screen-share.md`): the carriers of one
//! screen share over the links a call already holds, a Space voice link
//! (`crate::voice_link`) or a DM call's live-audio connection
//! (`crate::audio_media::MediaControlMessage`).
//!
//! ## Control
//!
//! [`StreamControl`] travels on the link's reliable control stream: a
//! viewer's watch, stop, keyframe request, report, capacity and reparent
//! request; a sharer's stream info, refusal, end, progress and the relay
//! tree's parent and child assignments; and each hop's video key grant and
//! catch-up notice. Every kind that belongs to one share names its
//! generation, a random nonzero number per share start, so a control of an
//! earlier share never acts on a later one.
//!
//! Drawing on a shared screen rides the same stream: a viewer's draw request
//! and stroke batches go to the sharer, the sharer's answer goes back, and the
//! sharer relays each stroke it accepted, naming its drawer, down the relay
//! tree ([`DrawStroke`], [`DrawRelay`], [`DrawPermission`]). The sharer's
//! device signs each relay over a [`DrawRelayOrigin`] under
//! `SignatureDomain::DrawRelay`, so a relaying viewer forwards it verbatim and
//! can drop it, never change or forge it.
//!
//! `StreamCapacity`, `StreamParent`, `StreamChild`, `StreamReparent` and
//! `StreamProgress` carry no extension region: a later field there is a new
//! control tag in the open tag byte, the sanctioned growth path of ADR 0064.
//! The bodies that already carry a region keep it.
//!
//! ## Frames
//!
//! Every video frame travels on a QUIC unidirectional stream of its own: its
//! [`VideoFrameHeader`] (`HVF1`), then its ciphertext, sealed for one link
//! under that link's video key with a [`crate::audio_media::MediaFrameAad`]
//! naming the link's video session, its key epoch, sequence and codec. The
//! plaintext is a [`SignedVideoFrame`]: the sharer's [`VideoFrameOrigin`] --
//! which share and frame, its capture time, whether it is a keyframe, its
//! codec and its payload's digest -- signed by the sharer's device under
//! `SignatureDomain::VideoFrame`, then the encoded payload. A viewer that
//! relays the stream seals the same signed frame again for each child: it can
//! drop frames, never change them.
//!
//! A share's sound (SS7) travels the same way, each 20 ms frame of it a
//! frame of the stereo sound codec (`OPUS_STEREO_48K_20MS`), numbered apart
//! from the video and never a keyframe.
//!
//! Shape and bounds only. A decoded carrier proves nothing about a
//! signature, a grant's key or a peer's right to watch.

use std::{collections::BTreeSet, fmt, ops::BitOr};

use serde::{
    Deserialize, Deserializer, Serialize, Serializer,
    de::{self, SeqAccess, Visitor},
    ser::SerializeTuple,
};

use crate::{
    bounded::BoundedVec,
    codec::{
        CanonicalBody, CanonicalShapeError, CanonicalWireError, ExtensionRegion, UnknownPart,
        decode_canonical_body, encode_canonical_body, extensions, private,
    },
    ids::{AccountId, AudioSessionId, DeviceId, RoomChannelId, RoomId},
    limits::{
        CONTROL_BATCH_MAX_EVENTS, CONTROL_TEXT_MAX_BYTES, CONTROL_TEXT_MAX_CHARS,
        DRAW_BATCH_MAX_POINTS, DRAW_MAX_WIDTH, DRAW_PALETTE_COLORS, DRAW_RELAY_ORIGIN_BYTES,
        SMALL_EXTENSION_BYTES, STREAM_CONTROL_BYTES, VIDEO_FRAME_HEADER_BYTES,
        VIDEO_FRAME_MAX_BYTES, VIDEO_FRAME_ORIGIN_BYTES, VIDEO_FRAME_PAYLOAD_MAX_BYTES,
    },
    wire::{AudioCodecProfile, Ed25519Signature, VideoPayloadDigest, WireVersion},
};

/// Magic bytes opening one video frame stream.
pub const VIDEO_FRAME_MAGIC: [u8; 4] = *b"HVF1";
/// Wire version of [`VideoFrameHeader`].
pub const VIDEO_FRAME_VERSION: u16 = 1;
/// BLAKE3 derive-key context of [`video_payload_digest`].
pub const VIDEO_PAYLOAD_DIGEST_CONTEXT: &str = "hub.video-frame-payload-digest.v1";
/// BLAKE3 derive-key context of [`derive_call_video_session_id`].
pub const CALL_VIDEO_SESSION_CONTEXT: &str = "hub.call-video-session-id.v1";

/// Declares an open one-byte registry (P-FORWARD-COMPAT D3): every byte
/// decodes and `is_known` says whether this build knows the code. A later
/// value is read as unknown by its reader, never as a malformed frame.
macro_rules! open_u8_registry {
    (
        $(#[$meta:meta])*
        $name:ident {
            $($(#[$constant_meta:meta])* $constant:ident = $code:literal),+ $(,)?
        }
    ) => {
        $(#[$meta])*
        #[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
        pub struct $name(u8);

        impl $name {
            $($(#[$constant_meta])* pub const $constant: Self = Self($code);)+

            #[must_use]
            pub const fn code(self) -> u8 {
                self.0
            }

            #[must_use]
            pub const fn is_known(self) -> bool {
                false $(|| self.0 == $code)+
            }

            #[must_use]
            pub const fn from_code(code: u8) -> Self {
                Self(code)
            }
        }

        impl Serialize for $name {
            fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
                serializer.serialize_u8(self.0)
            }
        }

        impl<'de> Deserialize<'de> for $name {
            fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
                Ok(Self::from_code(u8::deserialize(deserializer)?))
            }
        }
    };
}

open_u8_registry!(
    /// Why a sharer refused a watch. A block is reported as `UNAVAILABLE`,
    /// never as a block. Open: a code this build does not know reads as
    /// `UNAVAILABLE`, and the refusal is acted on all the same.
    StreamRefusal {
        /// The relay tree has no place left, even at the lowest bitrate.
        FULL = 1,
        /// The device is not live (any more).
        NOT_LIVE = 2,
        /// The viewer decodes none of the stream's codecs.
        UNSUPPORTED_CODEC = 3,
        UNAVAILABLE = 4,
    }
);

impl StreamRefusal {
    /// This refusal, or `UNAVAILABLE` for a code a later build named.
    #[must_use]
    pub const fn effective(self) -> Self {
        if self.is_known() {
            self
        } else {
            Self::UNAVAILABLE
        }
    }
}

open_u8_registry!(
    /// What a sharer tells a relaying viewer about one of its children. Open:
    /// a code this build does not know is ignored.
    ChildAction {
        /// Feed this child from now on.
        ADD = 1,
        /// Stop feeding this child.
        REMOVE = 2,
        /// Keep this child's place but send it no video: its stage is hidden.
        PAUSE = 3,
        /// Send this child video again, starting at a keyframe.
        RESUME = 4,
    }
);

open_u8_registry!(
    /// Why a viewer asks its sharer for another parent. Open: a code this
    /// build does not know is ignored.
    ReparentReason {
        /// The parent's link closed or it stopped relaying.
        PARENT_GONE = 1,
        /// No frame came from the parent for two seconds while the stream ran.
        STALLED = 2,
        /// The viewer refuses the parent it was given: a block stands between
        /// them, or it holds no link to it.
        REFUSED = 3,
        /// Frames from the parent failed their signature check.
        FORGED = 4,
    }
);

/// A video frame's flags, one byte on the wire. A bit this build does not
/// know is kept, as the sharer signed it, and means nothing here.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct VideoFrameFlags(u8);

impl VideoFrameFlags {
    pub const NONE: Self = Self(0);
    /// The frame decodes on its own; a joining or catching-up viewer starts
    /// at one.
    pub const KEYFRAME: Self = Self(1);

    #[must_use]
    pub const fn bits(self) -> u8 {
        self.0
    }

    #[must_use]
    pub const fn from_bits(bits: u8) -> Self {
        Self(bits)
    }

    #[must_use]
    pub const fn is_keyframe(self) -> bool {
        self.0 & Self::KEYFRAME.0 != 0
    }
}

impl Serialize for VideoFrameFlags {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_u8(self.0)
    }
}

impl<'de> Deserialize<'de> for VideoFrameFlags {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        Ok(Self::from_bits(u8::deserialize(deserializer)?))
    }
}

/// The video codecs one viewer device decodes, a bit set. A bit this build
/// does not know is a newer viewer's codec: it is kept, so the watch keeps
/// its canonical encoding, and no codec this build sends matches it. A
/// `u32`, so later codecs need no wire change.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct VideoDecoders(u32);

impl VideoDecoders {
    pub const NONE: Self = Self(0);
    pub const H264_ANNEXB: Self = Self(1);
    pub const VP8: Self = Self(1 << 1);

    #[must_use]
    pub const fn bits(self) -> u32 {
        self.0
    }

    #[must_use]
    pub const fn from_bits(bits: u32) -> Self {
        Self(bits)
    }

    /// Whether `codec` is one of these; never for an audio profile or a
    /// codec this build does not know.
    #[must_use]
    pub const fn decodes(self, codec: AudioCodecProfile) -> bool {
        let bit = match codec.code() {
            2 => Self::H264_ANNEXB.0,
            3 => Self::VP8.0,
            _ => return false,
        };
        self.0 & bit != 0
    }
}

impl BitOr for VideoDecoders {
    type Output = Self;

    fn bitor(self, other: Self) -> Self {
        Self(self.0 | other.0)
    }
}

impl Serialize for VideoDecoders {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_u32(self.0)
    }
}

impl<'de> Deserialize<'de> for VideoDecoders {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        Ok(Self::from_bits(u32::deserialize(deserializer)?))
    }
}

/// One participant device of a call, as the relay tree names it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct StreamPeer {
    pub account_id: AccountId,
    pub device_id: DeviceId,
}

impl StreamPeer {
    pub fn validate_shape(&self) -> Result<(), VideoShapeError> {
        if all_zero(self.account_id.as_bytes()) || all_zero(self.device_id.as_bytes()) {
            return Err(VideoShapeError::ZeroIdentifier);
        }
        Ok(())
    }
}

/// What one publication carries. An open one-byte code: this build knows the
/// camera and the screen, and a code it does not know decodes and is ignored
/// (controls) or dropped (frames). `0` is never a track.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct TrackKind(u8);

impl TrackKind {
    pub const CAMERA: Self = Self(1);
    pub const SCREEN: Self = Self(2);

    #[must_use]
    pub const fn code(self) -> u8 {
        self.0
    }

    pub const fn from_code(code: u8) -> Result<Self, VideoShapeError> {
        if code == 0 {
            return Err(VideoShapeError::ZeroTrack);
        }
        Ok(Self(code))
    }

    #[must_use]
    pub const fn is_camera(self) -> bool {
        self.0 == Self::CAMERA.0
    }

    #[must_use]
    pub const fn is_screen(self) -> bool {
        self.0 == Self::SCREEN.0
    }

    /// Whether this build knows the track. A code it does not know is
    /// dropped (frames) or ignored (controls).
    #[must_use]
    pub const fn is_known(self) -> bool {
        self.is_camera() || self.is_screen()
    }
}

impl Serialize for TrackKind {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_u8(self.0)
    }
}

impl<'de> Deserialize<'de> for TrackKind {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        Self::from_code(u8::deserialize(deserializer)?).map_err(de::Error::custom)
    }
}

/// A viewer asks its sharer for one track: an encoding (`None` keeps the
/// viewer's place but sends no video), how many temporal layers it decodes,
/// the codecs it decodes, and the pixel height of its tile as a hint for the
/// publisher's main size. Per-codec decoder limits live in the extension
/// region, one even field per codec, so a newer codec is additive.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct StreamSubscribe {
    pub encoding: Option<u8>,
    pub max_temporal: u8,
    pub decoders: VideoDecoders,
    pub max_height: u16,
    pub ext: StreamSubscribeExtensions,
}

extensions! {
    /// P-FORWARD-COMPAT: per-codec decoder limits a publisher may ignore.
    pub struct StreamSubscribeExtensions {
        /// The highest H.264 `level_idc` this viewer decodes; absent or 0
        /// means it did not report a limit. Even, so an older publisher
        /// ignores it. Later codecs take 4 (VP9), 6 (AV1), and so on.
        2 => h264_level: u8,
    }
}

impl StreamSubscribe {
    pub fn validate_shape(&self) -> Result<(), VideoShapeError> {
        // `max_temporal` is a product limit of the viewer that asks and of
        // the publisher that reads it, not a shape rule: any byte fits.
        if self.ext.encoded_len() > SMALL_EXTENSION_BYTES {
            return Err(VideoShapeError::ExtensionTooLarge);
        }
        Ok(())
    }
}

/// One encoding a publication offers: `0` is the main encoding, `1` the
/// camera's low one. Its codec may be one this build does not know: the info
/// still decodes, and a viewer that decodes none of its codecs cannot watch.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct EncodingInfo {
    pub id: u8,
    pub codec: AudioCodecProfile,
    pub width: u16,
    pub height: u16,
    pub fps: u8,
    pub bitrate_kbps: u16,
    pub temporal_layers: u8,
    pub ext: crate::codec::OpaqueExtensions,
}

impl EncodingInfo {
    pub fn validate_shape(&self) -> Result<(), VideoShapeError> {
        if self.codec.is_known() && !self.codec.is_video() {
            return Err(VideoShapeError::NotAVideoCodec);
        }
        // Size, frame rate and temporal layers are the author's product
        // limits: a reader accepts any value that fits these fields and
        // clamps or ignores it, so one over-limit encoding never malforms a
        // whole stream info. A bitrate is still required.
        if self.bitrate_kbps == 0 {
            return Err(VideoShapeError::InvalidEncoding);
        }
        if self.ext.encoded_len() > SMALL_EXTENSION_BYTES {
            return Err(VideoShapeError::ExtensionTooLarge);
        }
        Ok(())
    }
}

/// The stream one track of a publication offers, sent as a subscription is
/// accepted, on every change, and to every linked peer as the publication
/// starts. Its extension region is the last element of every body that
/// carries it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct StreamInfo {
    pub generation: u64,
    /// The track carries screen sound, a lane apart from its video.
    pub sound: bool,
    /// At least one and at most three encodings, each id unique.
    pub encodings: BoundedVec<EncodingInfo, 3>,
    pub ext: crate::codec::OpaqueExtensions,
}

impl StreamInfo {
    /// The encoding with `id`, if this publication offers one.
    #[must_use]
    pub fn encoding(&self, id: u8) -> Option<&EncodingInfo> {
        self.encodings.as_slice().iter().find(|info| info.id == id)
    }

    /// The main encoding, `0`.
    #[must_use]
    pub fn main_encoding(&self) -> Option<&EncodingInfo> {
        self.encoding(0)
    }

    /// The main encoding's codec, when the info lists one.
    #[must_use]
    pub fn codec(&self) -> Option<AudioCodecProfile> {
        self.main_encoding().map(|encoding| encoding.codec)
    }

    /// The main encoding's width, when the info lists one.
    #[must_use]
    pub fn width(&self) -> Option<u16> {
        self.main_encoding().map(|encoding| encoding.width)
    }

    /// The main encoding's height, when the info lists one.
    #[must_use]
    pub fn height(&self) -> Option<u16> {
        self.main_encoding().map(|encoding| encoding.height)
    }

    /// The main encoding's frame rate, when the info lists one.
    #[must_use]
    pub fn fps(&self) -> Option<u8> {
        self.main_encoding().map(|encoding| encoding.fps)
    }

    pub fn validate_shape(&self) -> Result<(), VideoShapeError> {
        if self.generation == 0 {
            return Err(VideoShapeError::ZeroGeneration);
        }
        if self.encodings.is_empty() {
            return Err(VideoShapeError::NoEncodings);
        }
        let mut ids = BTreeSet::new();
        for encoding in self.encodings.as_slice() {
            encoding.validate_shape()?;
            if !ids.insert(encoding.id) {
                return Err(VideoShapeError::DuplicateEncoding);
            }
        }
        Ok(())
    }
}

/// What a viewer saw of one encoding over one report interval, sent to the
/// sharer about once a second.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct StreamReport {
    pub generation: u64,
    pub encoding: u8,
    pub interval_ms: u16,
    pub received_frames: u16,
    /// Frames skipped to reach a keyframe, or never filled in time.
    pub skipped_frames: u16,
    pub late_frames: u16,
    /// Frames waiting in the viewer's decoder.
    pub decoder_queue: u16,
    /// Frames this viewer decoded in the interval.
    pub decoded_frames: u16,
    pub received_bytes: u32,
    /// How far the newest delivered frame sat above the viewer's playout
    /// floor, in milliseconds.
    pub delay_ms: u16,
    /// How long this encoding stayed frozen in the interval, in milliseconds.
    pub frozen_ms: u16,
    pub ext: crate::codec::OpaqueExtensions,
}

impl StreamReport {
    pub fn validate_shape(&self) -> Result<(), VideoShapeError> {
        if self.generation == 0 {
            return Err(VideoShapeError::ZeroGeneration);
        }
        if self.interval_ms == 0 {
            return Err(VideoShapeError::InvalidReport);
        }
        if self.ext.encoded_len() > SMALL_EXTENSION_BYTES {
            return Err(VideoShapeError::ExtensionTooLarge);
        }
        Ok(())
    }
}

/// How many children a viewer can feed now: at most
/// [`crate::limits::STREAM_MAX_CHILDREN`], of which at most
/// `relayed_children` over a relay.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct StreamCapacity {
    pub generation: u64,
    pub children: u8,
    pub relayed_children: u8,
}

/// The sharer tells a viewer where its frames come from: `None` from the
/// sharer itself, at depth 1; otherwise from a relaying viewer, `depth` hops
/// from the sharer.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct StreamParent {
    pub generation: u64,
    pub parent: Option<StreamPeer>,
    pub depth: u8,
}

/// The sharer tells a relaying viewer what to do about one child.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct StreamChild {
    pub generation: u64,
    pub child: StreamPeer,
    pub action: ChildAction,
}

/// A viewer asks its sharer for another parent than `parent`, the relaying
/// viewer it leaves, and a keyframe. Naming it lets the sharer pass over a
/// request its own repair already answered.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct StreamReparent {
    pub generation: u64,
    pub parent: StreamPeer,
    pub reason: ReparentReason,
}

/// The sharer's newest frame sequence of one encoding, so a viewer tells a
/// stalled parent from a still screen.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct StreamProgress {
    pub generation: u64,
    pub encoding: u8,
    pub sequence: u64,
}

/// What a viewer gets now, when a publisher lowers it from what was asked.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct StreamServing {
    pub generation: u64,
    /// The encoding now served, `None` while the viewer keeps its place but
    /// receives no video.
    pub encoding: Option<u8>,
    /// `UPLOAD` or `RELAY_BUDGET`; a code this build does not know is still
    /// a lowering it acts on. A `u16`, so later reasons need no wire change.
    pub reason: u16,
    pub ext: crate::codec::OpaqueExtensions,
}

impl StreamServing {
    pub const UPLOAD: u16 = 1;
    /// bound: object -- bounds one record, page, frame or call; nothing accumulates.
    pub const RELAY_BUDGET: u16 = 2;

    pub fn validate_shape(&self) -> Result<(), VideoShapeError> {
        nonzero_generation(self.generation)?;
        if self.reason == 0 {
            return Err(VideoShapeError::InvalidServing);
        }
        if self.ext.encoded_len() > SMALL_EXTENSION_BYTES {
            return Err(VideoShapeError::ExtensionTooLarge);
        }
        Ok(())
    }
}

/// The sharer's answer to a viewer's draw request, or a later change of it:
/// `GRANTED` with the colour the sharer gave this drawer, or why drawing is
/// not (or no longer) allowed. An open code: a state this build does not know
/// reads as not granted.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DrawPermission {
    pub generation: u64,
    pub state: u8,
    /// The palette index of this drawer's strokes, below
    /// [`DRAW_PALETTE_COLORS`]; `0` unless granted.
    pub color: u8,
}

impl DrawPermission {
    pub const GRANTED: u8 = 1;
    pub const DECLINED: u8 = 2;
    pub const REVOKED: u8 = 3;
    pub const EXPIRED: u8 = 4;

    #[must_use]
    pub const fn granted(&self) -> bool {
        self.state == Self::GRANTED
    }

    pub fn validate_shape(&self) -> Result<(), VideoShapeError> {
        nonzero_generation(self.generation)?;
        if self.state == 0 || usize::from(self.color) >= DRAW_PALETTE_COLORS {
            return Err(VideoShapeError::InvalidDraw);
        }
        Ok(())
    }
}

/// One point of a stroke, relative to the shared frame: `0` is the left or
/// top edge, `u16::MAX` the right or bottom one.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DrawPoint {
    pub x: u16,
    pub y: u16,
}

/// A batch of one stroke's points, from its drawer to the sharer. A stroke is
/// numbered by its drawer; its batches follow in order, the last one marked
/// `end`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DrawStroke {
    pub generation: u64,
    pub stroke: u32,
    /// The line width, in thousandths of the frame's height, `1..=`
    /// [`DRAW_MAX_WIDTH`].
    pub width: u8,
    pub end: bool,
    pub points: BoundedVec<DrawPoint, DRAW_BATCH_MAX_POINTS>,
}

impl DrawStroke {
    pub fn validate_shape(&self) -> Result<(), VideoShapeError> {
        nonzero_generation(self.generation)?;
        if self.width == 0 || self.width > DRAW_MAX_WIDTH || self.points.as_slice().is_empty() {
            return Err(VideoShapeError::InvalidDraw);
        }
        Ok(())
    }
}

/// A stroke batch the sharer accepted, relayed down the share's tree: who
/// drew it, as the sharer's own link to them said, its colour, and the
/// sharer device's signature over its [`DrawRelayOrigin`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DrawRelay {
    pub drawer: StreamPeer,
    pub color: u8,
    pub stroke: DrawStroke,
    pub signature: Ed25519Signature,
}

impl DrawRelay {
    pub fn validate_shape(&self) -> Result<(), VideoShapeError> {
        self.drawer.validate_shape()?;
        if usize::from(self.color) >= DRAW_PALETTE_COLORS {
            return Err(VideoShapeError::InvalidDraw);
        }
        self.stroke.validate_shape()
    }

    /// What the sharer signed for this relay, in the call and publication a
    /// receiver knows: the channel (or a DM call's stand-ins), the sharer's
    /// device and the track.
    #[must_use]
    pub fn origin(
        &self,
        room_id: RoomId,
        channel_id: RoomChannelId,
        sharer_device_id: DeviceId,
        track: TrackKind,
    ) -> DrawRelayOrigin {
        DrawRelayOrigin::new(
            room_id,
            channel_id,
            sharer_device_id,
            track,
            self.drawer,
            self.color,
            self.stroke.clone(),
        )
    }
}

/// What the sharer's device signs for one relayed stroke batch: the call,
/// the publication (its device, track and, in the stroke, its generation),
/// the drawer, the colour and the batch itself. Never sent: each receiver
/// rebuilds it from what it knows and the relay it got.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DrawRelayOrigin {
    pub version: WireVersion,
    pub room_id: RoomId,
    pub channel_id: RoomChannelId,
    pub sharer_device_id: DeviceId,
    pub track: TrackKind,
    pub drawer: StreamPeer,
    pub color: u8,
    pub stroke: DrawStroke,
}

impl DrawRelayOrigin {
    #[must_use]
    pub fn new(
        room_id: RoomId,
        channel_id: RoomChannelId,
        sharer_device_id: DeviceId,
        track: TrackKind,
        drawer: StreamPeer,
        color: u8,
        stroke: DrawStroke,
    ) -> Self {
        Self {
            version: WireVersion::new(),
            room_id,
            channel_id,
            sharer_device_id,
            track,
            drawer,
            color,
            stroke,
        }
    }

    pub fn validate_shape(&self) -> Result<(), VideoShapeError> {
        if all_zero(self.room_id.as_bytes())
            || all_zero(self.channel_id.as_bytes())
            || all_zero(self.sharer_device_id.as_bytes())
        {
            return Err(VideoShapeError::ZeroIdentifier);
        }
        self.drawer.validate_shape()?;
        if usize::from(self.color) >= DRAW_PALETTE_COLORS {
            return Err(VideoShapeError::InvalidDraw);
        }
        self.stroke.validate_shape()
    }
}

extensions! {
    /// Control permission extension fields. Field 2 (even) is the grant's
    /// identity: a grant is one answer, so a batch naming another grant can
    /// never act on this one.
    pub struct ControlPermissionExtensions {
        2 => grant_id: u64,
    }
}

/// Remote control: what the sharer tells a viewer about whether its screen
/// may be controlled and, when it may, who controls it now. Sent to the
/// requester as the answer and to every watcher whenever the holder changes,
/// so every participant sees who controls. An open code: a state this build
/// does not know reads as not granted.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ControlPermission {
    pub generation: u64,
    pub state: u8,
    /// The grant lets the controller send OS-level shortcuts; false unless
    /// granted.
    pub allow_shortcuts: bool,
    /// The controller now, on `GRANTED`; no one otherwise.
    pub controller: Option<StreamPeer>,
    /// The grant's identity on `GRANTED`; absent otherwise.
    pub ext: ControlPermissionExtensions,
}

impl ControlPermission {
    /// This monitor share can be controlled, and no one controls it now.
    pub const AVAILABLE: u8 = 1;
    pub const GRANTED: u8 = 2;
    pub const DECLINED: u8 = 3;
    pub const REVOKED: u8 = 4;
    pub const EXPIRED: u8 = 5;
    /// This share cannot be controlled here: a window share, a platform
    /// without injection or the sharer's permission missing.
    pub const UNAVAILABLE: u8 = 6;

    #[must_use]
    pub const fn granted(&self) -> bool {
        self.state == Self::GRANTED
    }

    pub fn validate_shape(&self) -> Result<(), VideoShapeError> {
        nonzero_generation(self.generation)?;
        if self.state == 0 {
            return Err(VideoShapeError::InvalidControl);
        }
        match self.controller {
            Some(controller) if self.granted() => controller.validate_shape()?,
            None if !self.granted() => {}
            _ => return Err(VideoShapeError::InvalidControl),
        }
        if self.ext.unknown_critical().is_some() {
            return Err(VideoShapeError::InvalidControl);
        }
        if self.granted() && self.ext.grant_id.is_none_or(|id| id == 0) {
            return Err(VideoShapeError::InvalidControl);
        }
        Ok(())
    }
}

/// One remote input event, from the controller to the sharer. An open kind:
/// a kind this build does not know decodes and is ignored. Coordinates are
/// normalised to the captured monitor in 0..=65535, and the sharer clamps
/// anything outside it. `code` is a [`ControlKey`] for a key, a button for a
/// pointer button, and a wheel's tick count for a wheel.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ControlEvent {
    pub kind: u8,
    /// The modifiers held: the `CONTROL_*` bits.
    pub modifiers: u8,
    pub x: i32,
    pub y: i32,
    pub code: u16,
    pub text: crate::bounded::BoundedString<CONTROL_TEXT_MAX_BYTES>,
}

impl ControlEvent {
    pub const MOVE: u8 = 1;
    pub const BUTTON_DOWN: u8 = 2;
    pub const BUTTON_UP: u8 = 3;
    pub const WHEEL: u8 = 4;
    pub const KEY_DOWN: u8 = 5;
    pub const KEY_UP: u8 = 6;
    pub const TEXT: u8 = 7;

    pub const CONTROL: u8 = 1;
    pub const ALT: u8 = 2;
    pub const SHIFT: u8 = 4;
    pub const META: u8 = 8;
}

/// A keyboard key a controller sends as a code rather than text: an open
/// `u16` registry, so a later key needs no wire change. A code this build
/// does not know is ignored.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct ControlKey(pub u16);

impl ControlKey {
    pub const ENTER: Self = Self(1);
    pub const BACKSPACE: Self = Self(2);
    pub const TAB: Self = Self(3);
    pub const ESCAPE: Self = Self(4);
    pub const ARROW_LEFT: Self = Self(5);
    pub const ARROW_RIGHT: Self = Self(6);
    pub const ARROW_UP: Self = Self(7);
    pub const ARROW_DOWN: Self = Self(8);
    pub const F1: Self = Self(9);
    pub const F2: Self = Self(10);
    pub const F3: Self = Self(11);
    pub const F4: Self = Self(12);
    pub const F5: Self = Self(13);
    pub const F6: Self = Self(14);
    pub const F7: Self = Self(15);
    pub const F8: Self = Self(16);
    pub const F9: Self = Self(17);
    pub const F10: Self = Self(18);
    pub const F11: Self = Self(19);
    pub const F12: Self = Self(20);
    pub const CONTROL: Self = Self(21);
    pub const ALT: Self = Self(22);
    pub const SHIFT: Self = Self(23);
    pub const META: Self = Self(24);
    pub const DELETE: Self = Self(25);
    pub const HOME: Self = Self(26);
    pub const END: Self = Self(27);
    pub const PAGE_UP: Self = Self(28);
    pub const PAGE_DOWN: Self = Self(29);
    pub const SPACE: Self = Self(30);
    pub const Q: Self = Self(31);
    pub const R: Self = Self(32);
    pub const X: Self = Self(33);
    pub const L: Self = Self(34);
    /// The letters a modified chord needs (Ctrl+C, Ctrl+V): a plain letter is
    /// text, sent as Unicode, and only a held modifier makes it a key code.
    pub const A: Self = Self(35);
    pub const B: Self = Self(36);
    pub const C: Self = Self(37);
    pub const D: Self = Self(38);
    pub const E: Self = Self(39);
    pub const F: Self = Self(40);
    pub const G: Self = Self(41);
    pub const H: Self = Self(42);
    pub const I: Self = Self(43);
    pub const J: Self = Self(44);
    pub const K: Self = Self(45);
    pub const M: Self = Self(46);
    pub const N: Self = Self(47);
    pub const O: Self = Self(48);
    pub const P: Self = Self(49);
    pub const S: Self = Self(50);
    pub const T: Self = Self(51);
    pub const U: Self = Self(52);
    pub const V: Self = Self(53);
    pub const W: Self = Self(54);
    pub const Y: Self = Self(55);
    pub const Z: Self = Self(56);

    #[must_use]
    pub const fn is_known(self) -> bool {
        self.0 >= Self::ENTER.0 && self.0 <= Self::Z.0
    }
}

extensions! {
    /// Control input extension fields. Field 2 (even) names the grant whose
    /// held input this batch continues; the sharer accepts it only for the
    /// grant it holds now.
    pub struct ControlInputExtensions {
        2 => grant_id: u64,
    }
}

/// One batch of remote input events from a controller to the sharer: the
/// grant generation it belongs to and a sequence that only grows.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ControlInput {
    pub generation: u64,
    pub sequence: u64,
    pub events: BoundedVec<ControlEvent, CONTROL_BATCH_MAX_EVENTS>,
    /// The grant this batch was built for; absent only from an older build.
    pub ext: ControlInputExtensions,
}

impl ControlInput {
    pub fn validate_shape(&self) -> Result<(), VideoShapeError> {
        nonzero_generation(self.generation)?;
        if self.sequence == 0 || self.events.as_slice().is_empty() {
            return Err(VideoShapeError::InvalidControl);
        }
        if self.ext.unknown_critical().is_some() {
            return Err(VideoShapeError::InvalidControl);
        }
        let mut chars = 0_usize;
        let mut bytes = 0_usize;
        for event in self.events.as_slice() {
            if event.kind == ControlEvent::TEXT && event.text.is_empty() {
                return Err(VideoShapeError::InvalidControl);
            }
            chars = chars.saturating_add(event.text.as_str().chars().count());
            bytes = bytes.saturating_add(event.text.len());
        }
        if chars > CONTROL_TEXT_MAX_CHARS || bytes > CONTROL_TEXT_MAX_BYTES {
            return Err(VideoShapeError::InvalidControl);
        }
        Ok(())
    }
}

/// One media control frame (see the module doc). Every kind encodes as a
/// `(tag, track, body)` triple: the tag says what, the track says which
/// publication, and the body names the rest. A kind without a body carries a
/// zero-byte unit. The tag is open (P-FORWARD-COMPAT D3): a control of a tag
/// this build does not know decodes as `CanonicalWireError::Unknown`, and so
/// does every body that carries it. A track code this build does not know is
/// kept and the control is ignored by its reader.
#[derive(Clone, Debug, PartialEq, Eq)]
// Control frames keep key grants inline rather than allocating on the reliable stream.
#[allow(clippy::large_enum_variant)]
pub enum StreamControl {
    /// Tag 1, viewer to sharer: send me this track, at this encoding and
    /// quality, or keep my place with no video.
    Subscribe {
        track: TrackKind,
        request: StreamSubscribe,
    },
    /// Tag 2, viewer to sharer: stop sending this track to me; I leave its
    /// tree.
    Unsubscribe { track: TrackKind },
    /// Tag 3, sharer to viewer: the track this viewer gets.
    Info { track: TrackKind, info: StreamInfo },
    /// Tag 4, sharer to viewer: the subscription is refused.
    Refused {
        track: TrackKind,
        reason: StreamRefusal,
    },
    /// Tag 5, sharer to viewer: the publication stopped.
    Ended { track: TrackKind, generation: u64 },
    /// Tag 6, viewer to sharer: the decoder of `encoding` needs a keyframe.
    KeyframeRequest {
        track: TrackKind,
        generation: u64,
        encoding: u8,
    },
    /// Tag 7, viewer to sharer: about once a second.
    Report {
        track: TrackKind,
        report: StreamReport,
    },
    /// Tag 9, viewer to sharer.
    Capacity {
        track: TrackKind,
        capacity: StreamCapacity,
    },
    /// Tag 10, sharer to viewer.
    Parent {
        track: TrackKind,
        parent: StreamParent,
    },
    /// Tag 11, sharer to a relaying viewer.
    Child {
        track: TrackKind,
        child: StreamChild,
    },
    /// Tag 12, viewer to sharer.
    Reparent {
        track: TrackKind,
        reparent: StreamReparent,
    },
    /// Tag 13, one hop's sender to its receiver: frames up to the next
    /// keyframe of `encoding` were skipped for this receiver.
    CatchingUp {
        track: TrackKind,
        generation: u64,
        encoding: u8,
    },
    /// Tag 14, sharer to viewer, about once a second while frames flow.
    Progress {
        track: TrackKind,
        progress: StreamProgress,
    },
    /// Tag 15, sharer to viewer: what this viewer gets now, when it differs
    /// from what it asked.
    Serving {
        track: TrackKind,
        serving: StreamServing,
    },
    /// Tag 16, viewer to sharer: may I draw on this screen?
    DrawRequest { track: TrackKind, generation: u64 },
    /// Tag 17, sharer to viewer: the answer to a draw request, or a revoke.
    DrawPermission {
        track: TrackKind,
        permission: DrawPermission,
    },
    /// Tag 18, an allowed drawer to the sharer: one batch of a stroke.
    DrawStroke {
        track: TrackKind,
        stroke: DrawStroke,
    },
    /// Tag 19, sharer to viewer: a stroke batch the sharer accepted.
    DrawRelay { track: TrackKind, relay: DrawRelay },
    /// Tag 20, viewer to sharer: may I control this screen's mouse and
    /// keyboard?
    ControlRequest { track: TrackKind, generation: u64 },
    /// Tag 21, sharer to viewer: whether this screen may be controlled and
    /// who controls it now.
    ControlPermission {
        track: TrackKind,
        permission: ControlPermission,
    },
    /// Tag 22, controller to sharer: one batch of remote input.
    ControlInput {
        track: TrackKind,
        input: ControlInput,
    },
    /// Tag 23, controller to sharer: I give control back.
    ControlRelease { track: TrackKind, generation: u64 },
    /// A tag this build does not know. Only decoding produces it, and the
    /// codec reports such a control as `CanonicalWireError::Unknown` without
    /// reading past the tag, so no decoded control carries it and no build
    /// sends it.
    Unknown { tag: u8 },
}

impl StreamControl {
    pub fn validate_shape(&self) -> Result<(), VideoShapeError> {
        match self {
            Self::Subscribe { request, .. } => request.validate_shape(),
            Self::Unsubscribe { .. } => Ok(()),
            Self::Info { info, .. } => info.validate_shape(),
            Self::Refused { .. } => Ok(()),
            Self::Ended {
                generation: value, ..
            }
            | Self::DrawRequest {
                generation: value, ..
            }
            | Self::ControlRequest {
                generation: value, ..
            }
            | Self::ControlRelease {
                generation: value, ..
            }
            | Self::KeyframeRequest {
                generation: value, ..
            }
            | Self::CatchingUp {
                generation: value, ..
            } => nonzero_generation(*value),
            Self::Report { report, .. } => report.validate_shape(),
            // What a node can feed and how deep the tree placed a viewer are
            // the publisher's product limits. A reader clamps them.
            Self::Capacity { capacity, .. } => nonzero_generation(capacity.generation),
            Self::Parent { parent, .. } => {
                nonzero_generation(parent.generation)?;
                if let Some(peer) = parent.parent {
                    peer.validate_shape()?;
                }
                Ok(())
            }
            Self::Child { child, .. } => {
                nonzero_generation(child.generation)?;
                child.child.validate_shape()
            }
            Self::Reparent { reparent, .. } => {
                nonzero_generation(reparent.generation)?;
                reparent.parent.validate_shape()
            }
            Self::Progress { progress, .. } => nonzero_generation(progress.generation),
            Self::Serving { serving, .. } => serving.validate_shape(),
            Self::DrawPermission { permission, .. } => permission.validate_shape(),
            Self::DrawStroke { stroke, .. } => stroke.validate_shape(),
            Self::DrawRelay { relay, .. } => relay.validate_shape(),
            Self::ControlPermission { permission, .. } => permission.validate_shape(),
            Self::ControlInput { input, .. } => input.validate_shape(),
            Self::Unknown { .. } => Err(VideoShapeError::UnknownCode),
        }
    }

    /// This control's extension region, the last element of its encoding: a
    /// subscribe's, a stream info's, a report's or a serving notice's. Every
    /// body that carries a control last hands it on.
    #[must_use]
    pub fn extensions(&self) -> Option<&dyn ExtensionRegion> {
        match self {
            Self::Subscribe { request, .. } => Some(&request.ext),
            Self::Info { info, .. } => Some(&info.ext),
            Self::Report { report, .. } => Some(&report.ext),
            Self::Serving { serving, .. } => Some(&serving.ext),
            _ => None,
        }
    }

    /// The publication this control names.
    #[must_use]
    pub const fn track(&self) -> Option<TrackKind> {
        match self {
            Self::Subscribe { track, .. }
            | Self::Unsubscribe { track }
            | Self::Info { track, .. }
            | Self::Refused { track, .. }
            | Self::Ended { track, .. }
            | Self::KeyframeRequest { track, .. }
            | Self::Report { track, .. }
            | Self::Capacity { track, .. }
            | Self::Parent { track, .. }
            | Self::Child { track, .. }
            | Self::Reparent { track, .. }
            | Self::CatchingUp { track, .. }
            | Self::Progress { track, .. }
            | Self::Serving { track, .. }
            | Self::DrawRequest { track, .. }
            | Self::DrawPermission { track, .. }
            | Self::DrawStroke { track, .. }
            | Self::DrawRelay { track, .. }
            | Self::ControlRequest { track, .. }
            | Self::ControlPermission { track, .. }
            | Self::ControlInput { track, .. }
            | Self::ControlRelease { track, .. } => Some(*track),
            Self::Unknown { .. } => None,
        }
    }

    /// The share this control belongs to, when it names one.
    #[must_use]
    pub const fn generation(&self) -> Option<u64> {
        match self {
            Self::Subscribe { .. }
            | Self::Unsubscribe { .. }
            | Self::Refused { .. }
            | Self::Unknown { .. } => None,
            Self::Info { info, .. } => Some(info.generation),
            Self::Ended { generation, .. }
            | Self::KeyframeRequest { generation, .. }
            | Self::CatchingUp { generation, .. }
            | Self::DrawRequest { generation, .. }
            | Self::ControlRequest { generation, .. }
            | Self::ControlRelease { generation, .. } => Some(*generation),
            Self::DrawPermission { permission, .. } => Some(permission.generation),
            Self::DrawStroke { stroke, .. } => Some(stroke.generation),
            Self::DrawRelay { relay, .. } => Some(relay.stroke.generation),
            Self::ControlPermission { permission, .. } => Some(permission.generation),
            Self::ControlInput { input, .. } => Some(input.generation),
            Self::Report { report, .. } => Some(report.generation),
            Self::Capacity { capacity, .. } => Some(capacity.generation),
            Self::Parent { parent, .. } => Some(parent.generation),
            Self::Child { child, .. } => Some(child.generation),
            Self::Reparent { reparent, .. } => Some(reparent.generation),
            Self::Progress { progress, .. } => Some(progress.generation),
            Self::Serving { serving, .. } => Some(serving.generation),
        }
    }
}

const fn nonzero_generation(generation: u64) -> Result<(), VideoShapeError> {
    if generation == 0 {
        return Err(VideoShapeError::ZeroGeneration);
    }
    Ok(())
}

impl Serialize for StreamControl {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut tuple = serializer.serialize_tuple(3)?;
        match self {
            Self::Subscribe { track, request } => {
                tuple.serialize_element(&1_u8)?;
                tuple.serialize_element(track)?;
                tuple.serialize_element(request)?;
            }
            Self::Unsubscribe { track } => {
                tuple.serialize_element(&2_u8)?;
                tuple.serialize_element(track)?;
                tuple.serialize_element(&())?;
            }
            Self::Info { track, info } => {
                tuple.serialize_element(&3_u8)?;
                tuple.serialize_element(track)?;
                tuple.serialize_element(info)?;
            }
            Self::Refused { track, reason } => {
                tuple.serialize_element(&4_u8)?;
                tuple.serialize_element(track)?;
                tuple.serialize_element(reason)?;
            }
            Self::Ended { track, generation } => {
                tuple.serialize_element(&5_u8)?;
                tuple.serialize_element(track)?;
                tuple.serialize_element(generation)?;
            }
            Self::KeyframeRequest {
                track,
                generation,
                encoding,
            } => {
                tuple.serialize_element(&6_u8)?;
                tuple.serialize_element(track)?;
                tuple.serialize_element(&(generation, encoding))?;
            }
            Self::Report { track, report } => {
                tuple.serialize_element(&7_u8)?;
                tuple.serialize_element(track)?;
                tuple.serialize_element(report)?;
            }
            Self::Capacity { track, capacity } => {
                tuple.serialize_element(&9_u8)?;
                tuple.serialize_element(track)?;
                tuple.serialize_element(capacity)?;
            }
            Self::Parent { track, parent } => {
                tuple.serialize_element(&10_u8)?;
                tuple.serialize_element(track)?;
                tuple.serialize_element(parent)?;
            }
            Self::Child { track, child } => {
                tuple.serialize_element(&11_u8)?;
                tuple.serialize_element(track)?;
                tuple.serialize_element(child)?;
            }
            Self::Reparent { track, reparent } => {
                tuple.serialize_element(&12_u8)?;
                tuple.serialize_element(track)?;
                tuple.serialize_element(reparent)?;
            }
            Self::CatchingUp {
                track,
                generation,
                encoding,
            } => {
                tuple.serialize_element(&13_u8)?;
                tuple.serialize_element(track)?;
                tuple.serialize_element(&(generation, encoding))?;
            }
            Self::Progress { track, progress } => {
                tuple.serialize_element(&14_u8)?;
                tuple.serialize_element(track)?;
                tuple.serialize_element(progress)?;
            }
            Self::Serving { track, serving } => {
                tuple.serialize_element(&15_u8)?;
                tuple.serialize_element(track)?;
                tuple.serialize_element(serving)?;
            }
            Self::DrawRequest { track, generation } => {
                tuple.serialize_element(&16_u8)?;
                tuple.serialize_element(track)?;
                tuple.serialize_element(generation)?;
            }
            Self::DrawPermission { track, permission } => {
                tuple.serialize_element(&17_u8)?;
                tuple.serialize_element(track)?;
                tuple.serialize_element(permission)?;
            }
            Self::DrawStroke { track, stroke } => {
                tuple.serialize_element(&18_u8)?;
                tuple.serialize_element(track)?;
                tuple.serialize_element(stroke)?;
            }
            Self::DrawRelay { track, relay } => {
                tuple.serialize_element(&19_u8)?;
                tuple.serialize_element(track)?;
                tuple.serialize_element(relay)?;
            }
            Self::ControlRequest { track, generation } => {
                tuple.serialize_element(&20_u8)?;
                tuple.serialize_element(track)?;
                tuple.serialize_element(generation)?;
            }
            Self::ControlPermission { track, permission } => {
                tuple.serialize_element(&21_u8)?;
                tuple.serialize_element(track)?;
                tuple.serialize_element(permission)?;
            }
            Self::ControlInput { track, input } => {
                tuple.serialize_element(&22_u8)?;
                tuple.serialize_element(track)?;
                tuple.serialize_element(input)?;
            }
            Self::ControlRelease { track, generation } => {
                tuple.serialize_element(&23_u8)?;
                tuple.serialize_element(track)?;
                tuple.serialize_element(generation)?;
            }
            Self::Unknown { tag } => {
                tuple.serialize_element(tag)?;
                tuple.serialize_element(&())?;
                tuple.serialize_element(&())?;
            }
        }
        tuple.end()
    }
}

/// The body after a tag and a track; its absence is a short tuple.
fn body<'de, A: SeqAccess<'de>, T: Deserialize<'de>>(
    sequence: &mut A,
    expected: &dyn de::Expected,
) -> Result<T, A::Error> {
    sequence
        .next_element()?
        .ok_or_else(|| de::Error::invalid_length(2, expected))
}

/// The track after a known tag.
fn track<'de, A: SeqAccess<'de>>(sequence: &mut A) -> Result<TrackKind, A::Error> {
    sequence
        .next_element()?
        .ok_or_else(|| de::Error::invalid_length(1, &"a stream control track"))
}

impl<'de> Deserialize<'de> for StreamControl {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct ControlVisitor;
        impl<'de> Visitor<'de> for ControlVisitor {
            type Value = StreamControl;

            fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                formatter.write_str("a tagged stream control")
            }

            fn visit_seq<A: SeqAccess<'de>>(
                self,
                mut sequence: A,
            ) -> Result<Self::Value, A::Error> {
                let tag = sequence
                    .next_element::<u8>()?
                    .ok_or_else(|| de::Error::invalid_length(0, &self))?;
                let control = match tag {
                    1 => StreamControl::Subscribe {
                        track: track(&mut sequence)?,
                        request: body(&mut sequence, &self)?,
                    },
                    2 => {
                        let track = track(&mut sequence)?;
                        body::<A, ()>(&mut sequence, &self)?;
                        StreamControl::Unsubscribe { track }
                    }
                    3 => StreamControl::Info {
                        track: track(&mut sequence)?,
                        info: body(&mut sequence, &self)?,
                    },
                    4 => StreamControl::Refused {
                        track: track(&mut sequence)?,
                        reason: body(&mut sequence, &self)?,
                    },
                    5 => StreamControl::Ended {
                        track: track(&mut sequence)?,
                        generation: body(&mut sequence, &self)?,
                    },
                    6 => {
                        let track = track(&mut sequence)?;
                        let (generation, encoding) = body(&mut sequence, &self)?;
                        StreamControl::KeyframeRequest {
                            track,
                            generation,
                            encoding,
                        }
                    }
                    7 => StreamControl::Report {
                        track: track(&mut sequence)?,
                        report: body(&mut sequence, &self)?,
                    },
                    8 => {
                        // Retired: the grant is a link-level control now.
                        return Ok(StreamControl::Unknown { tag });
                    }
                    9 => StreamControl::Capacity {
                        track: track(&mut sequence)?,
                        capacity: body(&mut sequence, &self)?,
                    },
                    10 => StreamControl::Parent {
                        track: track(&mut sequence)?,
                        parent: body(&mut sequence, &self)?,
                    },
                    11 => StreamControl::Child {
                        track: track(&mut sequence)?,
                        child: body(&mut sequence, &self)?,
                    },
                    12 => StreamControl::Reparent {
                        track: track(&mut sequence)?,
                        reparent: body(&mut sequence, &self)?,
                    },
                    13 => {
                        let track = track(&mut sequence)?;
                        let (generation, encoding) = body(&mut sequence, &self)?;
                        StreamControl::CatchingUp {
                            track,
                            generation,
                            encoding,
                        }
                    }
                    14 => StreamControl::Progress {
                        track: track(&mut sequence)?,
                        progress: body(&mut sequence, &self)?,
                    },
                    15 => StreamControl::Serving {
                        track: track(&mut sequence)?,
                        serving: body(&mut sequence, &self)?,
                    },
                    16 => StreamControl::DrawRequest {
                        track: track(&mut sequence)?,
                        generation: body(&mut sequence, &self)?,
                    },
                    17 => StreamControl::DrawPermission {
                        track: track(&mut sequence)?,
                        permission: body(&mut sequence, &self)?,
                    },
                    18 => StreamControl::DrawStroke {
                        track: track(&mut sequence)?,
                        stroke: body(&mut sequence, &self)?,
                    },
                    19 => StreamControl::DrawRelay {
                        track: track(&mut sequence)?,
                        relay: body(&mut sequence, &self)?,
                    },
                    20 => StreamControl::ControlRequest {
                        track: track(&mut sequence)?,
                        generation: body(&mut sequence, &self)?,
                    },
                    21 => StreamControl::ControlPermission {
                        track: track(&mut sequence)?,
                        permission: body(&mut sequence, &self)?,
                    },
                    22 => StreamControl::ControlInput {
                        track: track(&mut sequence)?,
                        input: body(&mut sequence, &self)?,
                    },
                    23 => StreamControl::ControlRelease {
                        track: track(&mut sequence)?,
                        generation: body(&mut sequence, &self)?,
                    },
                    // Not this build's to read past: the control stops here,
                    // and the codec reports it unknown.
                    tag => StreamControl::Unknown { tag },
                };
                Ok(control)
            }
        }
        deserializer.deserialize_tuple(3, ControlVisitor)
    }
}

/// What the sharer signs for one frame: which publication, encoding and
/// frame, its capture time, its flags and codec, and its payload's digest.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct VideoFrameOrigin {
    pub version: WireVersion,
    pub room_id: RoomId,
    pub channel_id: RoomChannelId,
    pub sharer_device_id: DeviceId,
    pub generation: u64,
    pub track: TrackKind,
    /// `0` is a publication's main encoding, `1` a camera's low one.
    pub encoding: u8,
    /// This frame's temporal layer inside its encoding; `0` is the base.
    pub temporal: u8,
    /// The sharer's frame number within its publication, track and encoding,
    /// from 0, with no gaps: every frame the encoder hands over gets the
    /// next.
    pub sequence: u64,
    /// The sequence of the one earlier frame this frame needs. A keyframe
    /// names itself.
    pub depends_on: u64,
    pub capture_timestamp_us: u64,
    /// The same capture on the Unix clock, in microseconds, when the
    /// producer knows it; 0 when it does not. Sound and video use separate
    /// capture clocks, so this one field lets a later receiver put both on
    /// one time line without another wire change.
    pub capture_unix_us: u64,
    pub flags: VideoFrameFlags,
    pub codec: AudioCodecProfile,
    pub payload_digest: VideoPayloadDigest,
    pub ext: crate::codec::OpaqueExtensions,
}

impl VideoFrameOrigin {
    pub fn validate_shape(&self) -> Result<(), VideoShapeError> {
        if all_zero(self.room_id.as_bytes())
            || all_zero(self.channel_id.as_bytes())
            || all_zero(self.sharer_device_id.as_bytes())
        {
            return Err(VideoShapeError::ZeroIdentifier);
        }
        nonzero_generation(self.generation)?;
        // A codec this build does not know is a later build's codec. A
        // generation-1 relay forwards such a frame without understanding it;
        // only a known codec that no share carries is malformed.
        if self.codec.is_known() && !self.codec.is_share_media() {
            return Err(VideoShapeError::NotAShareCodec);
        }
        if self.flags.is_keyframe() {
            if self.depends_on != self.sequence {
                return Err(VideoShapeError::InvalidDependency);
            }
        } else if !self.codec.is_known() || self.codec.is_stream_audio() {
            // A share's sound is one lane, not a video decode chain, and an
            // unknown codec's chain is not this build's to check: its first
            // frame has no earlier frame to name.
            if self.depends_on > self.sequence {
                return Err(VideoShapeError::InvalidDependency);
            }
        } else if self.depends_on >= self.sequence {
            return Err(VideoShapeError::InvalidDependency);
        }
        Ok(())
    }
}

/// The digest of one encoded frame's payload that its origin carries.
#[must_use]
pub fn video_payload_digest(payload: &[u8]) -> VideoPayloadDigest {
    let mut hasher = blake3::Hasher::new_derive_key(VIDEO_PAYLOAD_DIGEST_CONTEXT);
    hasher.update(payload);
    VideoPayloadDigest::from_bytes(*hasher.finalize().as_bytes())
}

/// The video session id of a DM call: the session id of its video key grants
/// and video frames, derived from the call's audio session id so both ends
/// derive it and no audio grant ever keys video.
#[must_use]
pub fn derive_call_video_session_id(call_session_id: AudioSessionId) -> AudioSessionId {
    let derived = blake3::derive_key(CALL_VIDEO_SESSION_CONTEXT, call_session_id.as_bytes());
    let mut session_id = [0_u8; AudioSessionId::BYTE_LEN];
    session_id.copy_from_slice(&derived[..AudioSessionId::BYTE_LEN]);
    AudioSessionId::from_bytes(session_id)
}

/// One frame as the sharer signed it: the plaintext every hop seals.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SignedVideoFrame {
    pub origin: VideoFrameOrigin,
    pub signature: Ed25519Signature,
    pub payload: Vec<u8>,
}

impl SignedVideoFrame {
    /// The plaintext a hop seals: the origin's canonical length (two bytes,
    /// little-endian) and body, the 64-byte signature, then the payload.
    pub fn encode(&self) -> Result<Vec<u8>, VideoFrameError> {
        if self.payload.is_empty() || self.payload.len() > VIDEO_FRAME_PAYLOAD_MAX_BYTES {
            return Err(VideoFrameError::PayloadSize(self.payload.len()));
        }
        if video_payload_digest(&self.payload) != self.origin.payload_digest {
            return Err(VideoFrameError::PayloadDigest);
        }
        let origin = encode_canonical_body(&self.origin)?;
        let origin_len = u16::try_from(origin.len()).map_err(|_| VideoFrameError::OriginSize)?;
        let mut plaintext = Vec::with_capacity(2 + origin.len() + 64 + self.payload.len());
        plaintext.extend_from_slice(&origin_len.to_le_bytes());
        plaintext.extend_from_slice(&origin);
        plaintext.extend_from_slice(self.signature.as_bytes());
        plaintext.extend_from_slice(&self.payload);
        Ok(plaintext)
    }

    /// Reads a hop's opened plaintext, refusing a payload its origin's
    /// digest does not name. The signature is the receiver's to check.
    pub fn decode(plaintext: &[u8]) -> Result<Self, VideoFrameError> {
        let parts = Self::parse(plaintext)?;
        Ok(Self {
            origin: parts.origin,
            signature: parts.signature,
            payload: plaintext[parts.payload_offset..].to_vec(),
        })
    }

    /// [`Self::decode`] without copying the payload: where it starts in
    /// `plaintext` instead.
    pub fn parse(plaintext: &[u8]) -> Result<SignedVideoFrameParts, VideoFrameError> {
        let (length, rest) = plaintext
            .split_first_chunk::<2>()
            .ok_or(VideoFrameError::Truncated)?;
        let origin_len = usize::from(u16::from_le_bytes(*length));
        if origin_len > VIDEO_FRAME_ORIGIN_BYTES || rest.len() < origin_len + 64 {
            return Err(VideoFrameError::OriginSize);
        }
        let (origin, rest) = rest.split_at(origin_len);
        let origin: VideoFrameOrigin = decode_canonical_body(origin)?;
        let (signature, payload) = rest.split_at(64);
        let mut signature_bytes = [0_u8; 64];
        signature_bytes.copy_from_slice(signature);
        if payload.is_empty() || payload.len() > VIDEO_FRAME_PAYLOAD_MAX_BYTES {
            return Err(VideoFrameError::PayloadSize(payload.len()));
        }
        if video_payload_digest(payload) != origin.payload_digest {
            return Err(VideoFrameError::PayloadDigest);
        }
        Ok(SignedVideoFrameParts {
            origin,
            signature: Ed25519Signature::from_bytes(signature_bytes),
            payload_offset: 2 + origin_len + 64,
        })
    }
}

/// A signed frame's origin and signature, read from its plaintext, and where
/// its payload starts there ([`SignedVideoFrame::parse`]).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SignedVideoFrameParts {
    pub origin: VideoFrameOrigin,
    pub signature: Ed25519Signature,
    pub payload_offset: usize,
}

/// The fixed header opening one video frame stream (`HVF1`). Its track,
/// encoding, codec, flags, generation and capture time repeat the signed
/// origin's, and a receiver checks that they do; its key epoch and sequence
/// name the hop's sealing.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct VideoFrameHeader {
    pub codec: AudioCodecProfile,
    pub flags: VideoFrameFlags,
    pub track: u8,
    pub encoding: u8,
    pub generation: u64,
    pub key_epoch: u32,
    pub sequence: u64,
    pub capture_timestamp_us: u64,
    /// At most [`VIDEO_FRAME_MAX_BYTES`].
    pub ciphertext_len: u32,
}

impl VideoFrameHeader {
    pub fn validate(&self) -> Result<(), VideoFrameError> {
        // A later build's codec is forwarded, not refused.
        if self.codec.is_known() && !self.codec.is_share_media() {
            return Err(VideoFrameError::Header(VideoShapeError::NotAShareCodec));
        }
        if self.track == 0 {
            return Err(VideoFrameError::Header(VideoShapeError::ZeroTrack));
        }
        nonzero_generation(self.generation).map_err(VideoFrameError::Header)?;
        if self.key_epoch == 0 {
            return Err(VideoFrameError::ZeroKeyEpoch);
        }
        let ciphertext_len = usize::try_from(self.ciphertext_len).unwrap_or(usize::MAX);
        if ciphertext_len == 0 || ciphertext_len > VIDEO_FRAME_MAX_BYTES {
            return Err(VideoFrameError::CiphertextSize(ciphertext_len));
        }
        Ok(())
    }

    pub fn encode(&self) -> Result<[u8; VIDEO_FRAME_HEADER_BYTES], VideoFrameError> {
        self.validate()?;
        let mut bytes = [0_u8; VIDEO_FRAME_HEADER_BYTES];
        bytes[0..4].copy_from_slice(&VIDEO_FRAME_MAGIC);
        bytes[4..6].copy_from_slice(&VIDEO_FRAME_VERSION.to_le_bytes());
        bytes[6..8].copy_from_slice(&self.codec.code().to_le_bytes());
        bytes[8] = self.flags.bits();
        bytes[9] = self.track;
        bytes[10] = self.encoding;
        bytes[11..19].copy_from_slice(&self.generation.to_le_bytes());
        bytes[19..23].copy_from_slice(&self.key_epoch.to_le_bytes());
        bytes[23..31].copy_from_slice(&self.sequence.to_le_bytes());
        bytes[31..39].copy_from_slice(&self.capture_timestamp_us.to_le_bytes());
        bytes[39..43].copy_from_slice(&self.ciphertext_len.to_le_bytes());
        Ok(bytes)
    }

    pub fn decode(bytes: &[u8; VIDEO_FRAME_HEADER_BYTES]) -> Result<Self, VideoFrameError> {
        if bytes[0..4] != VIDEO_FRAME_MAGIC {
            return Err(VideoFrameError::Magic);
        }
        let version = u16::from_le_bytes([bytes[4], bytes[5]]);
        if version != VIDEO_FRAME_VERSION {
            return Err(VideoFrameError::Version(version));
        }
        let codec = AudioCodecProfile::from_code(u16::from_le_bytes([bytes[6], bytes[7]]))
            .ok_or(VideoFrameError::Header(VideoShapeError::NotAShareCodec))?;
        let header = Self {
            codec,
            flags: VideoFrameFlags::from_bits(bytes[8]),
            track: bytes[9],
            encoding: bytes[10],
            generation: u64::from_le_bytes(array(&bytes[11..19])),
            key_epoch: u32::from_le_bytes(array(&bytes[19..23])),
            sequence: u64::from_le_bytes(array(&bytes[23..31])),
            capture_timestamp_us: u64::from_le_bytes(array(&bytes[31..39])),
            ciphertext_len: u32::from_le_bytes(array(&bytes[39..43])),
        };
        header.validate()?;
        Ok(header)
    }

    /// Whether `origin`, what the sharer signed, is the frame this header
    /// announces.
    #[must_use]
    pub fn matches(&self, origin: &VideoFrameOrigin) -> bool {
        self.codec == origin.codec
            && self.flags == origin.flags
            && self.track == origin.track.code()
            && self.encoding == origin.encoding
            && self.generation == origin.generation
            && self.capture_timestamp_us == origin.capture_timestamp_us
    }
}

fn array<const N: usize>(bytes: &[u8]) -> [u8; N] {
    let mut array = [0_u8; N];
    array.copy_from_slice(bytes);
    array
}

/// One sealed video frame as it crosses one hop: its header and ciphertext.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EncryptedVideoFrame {
    pub header: VideoFrameHeader,
    pub ciphertext: Vec<u8>,
}

impl EncryptedVideoFrame {
    /// A frame whose header names `ciphertext`'s length.
    pub fn new(mut header: VideoFrameHeader, ciphertext: Vec<u8>) -> Result<Self, VideoFrameError> {
        header.ciphertext_len = u32::try_from(ciphertext.len())
            .map_err(|_| VideoFrameError::CiphertextSize(ciphertext.len()))?;
        header.validate()?;
        Ok(Self { header, ciphertext })
    }
}

fn all_zero(bytes: &[u8]) -> bool {
    bytes.iter().all(|byte| *byte == 0)
}

impl private::Sealed for StreamControl {}
impl CanonicalBody for StreamControl {
    /// A control of a tag this build does not know is reported here, so
    /// every body carrying one is unknown alike, whatever follows it. The
    /// nested extension regions of a subscribe, an encoding, a report and a
    /// serving notice are checked here, as their critical fields make the
    /// whole control unknown.
    fn validate_nested_regions(&self) -> Result<(), CanonicalWireError> {
        match self {
            Self::Subscribe { request, .. } => crate::codec::validate_nested_region(
                &request.ext,
                SMALL_EXTENSION_BYTES,
                "stream-subscribe-v1",
            ),
            Self::Info { info, .. } => {
                for encoding in info.encodings.as_slice() {
                    crate::codec::validate_nested_region(
                        &encoding.ext,
                        SMALL_EXTENSION_BYTES,
                        "encoding-info-v1",
                    )?;
                }
                Ok(())
            }
            Self::Report { report, .. } => crate::codec::validate_nested_region(
                &report.ext,
                SMALL_EXTENSION_BYTES,
                "stream-report-v1",
            ),
            Self::Serving { serving, .. } => crate::codec::validate_nested_region(
                &serving.ext,
                SMALL_EXTENSION_BYTES,
                "stream-serving-v1",
            ),
            Self::ControlPermission { permission, .. } => crate::codec::validate_nested_region(
                &permission.ext,
                SMALL_EXTENSION_BYTES,
                "control-permission-v1",
            ),
            Self::ControlInput { input, .. } => crate::codec::validate_nested_region(
                &input.ext,
                SMALL_EXTENSION_BYTES,
                "control-input-v1",
            ),
            Self::Unknown { tag } => Err(CanonicalWireError::Unknown(UnknownPart::Kind(
                u16::from(*tag),
            ))),
            _ => Ok(()),
        }
    }

    const BODY_NAME: &'static str = "stream-control-v1";
    /// bound: object -- the size of one item; nothing accumulates.
    const MAX_BODY_BYTES: usize = STREAM_CONTROL_BYTES;
    /// bound: object -- the size of one item; nothing accumulates.
    const MAX_EXTENSION_BYTES: usize = SMALL_EXTENSION_BYTES;

    fn extensions(&self) -> Option<&dyn ExtensionRegion> {
        StreamControl::extensions(self)
    }

    fn validate_shape(&self) -> Result<(), CanonicalShapeError> {
        if let Self::Unknown { tag } = self {
            return Err(CanonicalShapeError::unknown(u16::from(*tag)));
        }
        StreamControl::validate_shape(self)
            .map_err(|_| CanonicalShapeError::new("invalid stream control"))
    }
}

impl private::Sealed for DrawRelayOrigin {}
impl CanonicalBody for DrawRelayOrigin {
    const BODY_NAME: &'static str = "draw-relay-origin-v1";
    /// bound: object -- the size of one item; nothing accumulates.
    const MAX_BODY_BYTES: usize = DRAW_RELAY_ORIGIN_BYTES;

    fn validate_shape(&self) -> Result<(), CanonicalShapeError> {
        DrawRelayOrigin::validate_shape(self)
            .map_err(|_| CanonicalShapeError::new("invalid draw relay origin"))
    }
}

impl private::Sealed for VideoFrameOrigin {}
impl CanonicalBody for VideoFrameOrigin {
    /// bound: object -- the size of one item; nothing accumulates.
    const MAX_EXTENSION_BYTES: usize = crate::limits::SMALL_EXTENSION_BYTES;
    fn extensions(&self) -> Option<&dyn crate::codec::ExtensionRegion> {
        Some(&self.ext)
    }

    const BODY_NAME: &'static str = "video-frame-origin-v1";
    /// bound: object -- the size of one item; nothing accumulates.
    const MAX_BODY_BYTES: usize = VIDEO_FRAME_ORIGIN_BYTES;

    fn validate_shape(&self) -> Result<(), CanonicalShapeError> {
        VideoFrameOrigin::validate_shape(self)
            .map_err(|_| CanonicalShapeError::new("invalid video frame origin"))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum VideoShapeError {
    #[error("video carrier version does not match the current wire version")]
    VersionMismatch,
    #[error("stream control code is unknown")]
    UnknownCode,
    #[error("track code must be nonzero")]
    ZeroTrack,
    #[error("share generation must be nonzero")]
    ZeroGeneration,
    #[error("stream identifiers must not be zero")]
    ZeroIdentifier,
    #[error("the codec is not a video codec")]
    NotAVideoCodec,
    #[error("the codec is neither a video codec nor a screen share's sound")]
    NotAShareCodec,
    #[error("stream encoding is outside its bounds")]
    InvalidEncoding,
    #[error("stream info carries no encoding")]
    NoEncodings,
    #[error("stream info repeats an encoding id")]
    DuplicateEncoding,
    #[error("stream report is outside its bounds")]
    InvalidReport,
    #[error("stream serving reason is invalid")]
    InvalidServing,
    #[error("a nested extension region is over its cap")]
    ExtensionTooLarge,
    #[error("a frame depends on itself or a later frame")]
    InvalidDependency,
    #[error("stream key grant is malformed")]
    InvalidMediaKeyGrant,
    #[error("a draw control is outside its bounds")]
    InvalidDraw,
    #[error("a remote control is outside its bounds")]
    InvalidControl,
}

#[derive(Debug, thiserror::Error)]
pub enum VideoFrameError {
    #[error("video frame is shorter than its fixed parts")]
    Truncated,
    #[error("invalid video frame magic")]
    Magic,
    #[error("unsupported video frame version {0}")]
    Version(u16),
    #[error(transparent)]
    Header(VideoShapeError),
    #[error("video frame key epoch cannot be zero")]
    ZeroKeyEpoch,
    #[error("video frame ciphertext size {0} is outside 1..=2 MiB")]
    CiphertextSize(usize),
    #[error("video frame origin is too large or cut short")]
    OriginSize,
    #[error(transparent)]
    Origin(#[from] CanonicalWireError),
    #[error("video frame payload size {0} is outside its bounds")]
    PayloadSize(usize),
    #[error("video frame payload does not match its origin's digest")]
    PayloadDigest,
}
