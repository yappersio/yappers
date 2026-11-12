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

use std::{fmt, ops::BitOr};

use serde::{
    Deserialize, Deserializer, Serialize, Serializer,
    de::{self, SeqAccess, Visitor},
    ser::SerializeTuple,
};

use crate::{
    audio_media::SignedMediaKeyGrant,
    codec::{
        CanonicalBody, CanonicalShapeError, CanonicalWireError, ExtensionRegion, UnknownPart,
        decode_canonical_body, encode_canonical_body, extensions, private,
    },
    ids::{AccountId, AudioSessionId, DeviceId, RoomChannelId, RoomId},
    limits::{
        SMALL_EXTENSION_BYTES, STREAM_CONTROL_BYTES, STREAM_MAX_CHILDREN, STREAM_MAX_DEPTH,
        VIDEO_FRAME_HEADER_BYTES, VIDEO_FRAME_MAX_BYTES, VIDEO_FRAME_ORIGIN_BYTES,
        VIDEO_FRAME_PAYLOAD_MAX_BYTES, VIDEO_MAX_DIMENSION, VIDEO_MAX_FPS,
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

macro_rules! closed_u8_registry {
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

            pub const fn from_code(code: u8) -> Result<Self, VideoShapeError> {
                match code {
                    $($code => Ok(Self::$constant),)+
                    _ => Err(VideoShapeError::UnknownCode),
                }
            }
        }

        impl Serialize for $name {
            fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
                serializer.serialize_u8(self.0)
            }
        }

        impl<'de> Deserialize<'de> for $name {
            fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
                Self::from_code(u8::deserialize(deserializer)?).map_err(de::Error::custom)
            }
        }
    };
}

closed_u8_registry!(
    /// Why a sharer refused a watch. A block is reported as `UNAVAILABLE`,
    /// never as a block.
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

closed_u8_registry!(
    /// What a sharer tells a relaying viewer about one of its children.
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

closed_u8_registry!(
    /// Why a viewer asks its sharer for another parent.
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
/// its canonical encoding, and no codec this build sends matches it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct VideoDecoders(u8);

impl VideoDecoders {
    pub const NONE: Self = Self(0);
    pub const H264_ANNEXB: Self = Self(1);
    pub const VP8: Self = Self(1 << 1);

    #[must_use]
    pub const fn bits(self) -> u8 {
        self.0
    }

    #[must_use]
    pub const fn from_bits(bits: u8) -> Self {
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
        serializer.serialize_u8(self.0)
    }
}

impl<'de> Deserialize<'de> for VideoDecoders {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        Ok(Self::from_bits(u8::deserialize(deserializer)?))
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

/// A viewer asks its sharer for the stream. `video: false` keeps its place
/// but pauses its video: its stage is hidden.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct StreamWatch {
    pub video: bool,
    pub decoders: VideoDecoders,
}

/// What a share shows: a screen or window, or (DM calls) the sharer's
/// camera. An open code: a code this build does not know shows as a screen.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct StreamSource(u8);

impl StreamSource {
    pub const SCREEN: Self = Self(0);
    pub const CAMERA: Self = Self(1);

    #[must_use]
    pub const fn code(self) -> u8 {
        self.0
    }

    #[must_use]
    pub const fn is_camera(self) -> bool {
        self.0 == Self::CAMERA.0
    }
}

extensions! {
    /// P-FORWARD-COMPAT: the fields a stream info gained after v1's core.
    pub struct StreamInfoExtensions {
        /// Ignorable: an older reader shows the stream as a screen. Absent
        /// for a screen.
        2 => source: StreamSource,
    }
}

/// The stream a viewer gets, sent as a watch is accepted, on every change,
/// and to every linked peer as the share starts. Its extension region is the
/// last element of every body that carries it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct StreamInfo {
    pub generation: u64,
    pub codec: AudioCodecProfile,
    pub width: u16,
    pub height: u16,
    pub fps: u8,
    /// The stream carries sound.
    pub audio: bool,
    pub ext: StreamInfoExtensions,
}

impl StreamInfo {
    /// What the stream shows; a screen when the field is absent or unknown.
    #[must_use]
    pub fn source(&self) -> StreamSource {
        match self.ext.source {
            Some(source) if source.is_camera() => StreamSource::CAMERA,
            _ => StreamSource::SCREEN,
        }
    }

    /// Sets the source: a screen leaves the field absent, the old encoding.
    pub fn set_source(&mut self, source: StreamSource) {
        self.ext.source = (source != StreamSource::SCREEN).then_some(source);
    }

    /// A codec this build does not know is a newer sharer's video codec:
    /// the info stands, and a viewer that decodes none of it cannot watch.
    pub fn validate_shape(&self) -> Result<(), VideoShapeError> {
        if self.generation == 0 {
            return Err(VideoShapeError::ZeroGeneration);
        }
        if self.codec.is_known() && !self.codec.is_video() {
            return Err(VideoShapeError::NotAVideoCodec);
        }
        if !(1..=VIDEO_MAX_DIMENSION).contains(&self.width)
            || !(1..=VIDEO_MAX_DIMENSION).contains(&self.height)
        {
            return Err(VideoShapeError::InvalidDimensions);
        }
        if !(1..=VIDEO_MAX_FPS).contains(&self.fps) {
            return Err(VideoShapeError::InvalidFrameRate);
        }
        Ok(())
    }
}

/// What a viewer saw of the stream over one report interval, sent to the
/// sharer about once a second.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct StreamReport {
    pub generation: u64,
    pub interval_ms: u16,
    pub received_frames: u16,
    /// Frames skipped to reach a keyframe, or never filled in time.
    pub skipped_frames: u16,
    pub late_frames: u16,
    /// Frames waiting in the viewer's decoder.
    pub decoder_queue: u16,
    pub received_bytes: u32,
}

impl StreamReport {
    pub fn validate_shape(&self) -> Result<(), VideoShapeError> {
        if self.generation == 0 {
            return Err(VideoShapeError::ZeroGeneration);
        }
        if self.interval_ms == 0 || self.late_frames > self.received_frames {
            return Err(VideoShapeError::InvalidReport);
        }
        Ok(())
    }
}

/// How many children a viewer can feed now: at most
/// [`STREAM_MAX_CHILDREN`], of which at most `relayed_children` over a relay.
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

/// The sharer's newest frame sequence, so a viewer tells a stalled parent
/// from a still screen.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct StreamProgress {
    pub generation: u64,
    pub sequence: u64,
}

/// One screen-share control frame (see the module doc). Every kind encodes
/// as a (tag, body) pair, a kind without a body carrying a zero-byte unit.
/// The tag is open (P-FORWARD-COMPAT D3): a control of a tag this build does
/// not know decodes as `CanonicalWireError::Unknown`, and so does every body
/// that carries it.
#[derive(Clone, Debug, PartialEq, Eq)]
// Control frames keep key grants inline rather than allocating on the reliable stream.
#[allow(clippy::large_enum_variant)]
pub enum StreamControl {
    /// Tag 1, viewer to sharer: send me the stream, or pause its video.
    Watch(StreamWatch),
    /// Tag 2, viewer to sharer: stop sending to me; I leave the tree.
    Stop,
    /// Tag 3, sharer to viewer: the stream this viewer gets.
    Info(StreamInfo),
    /// Tag 4, sharer to viewer: the watch is refused.
    Refused(StreamRefusal),
    /// Tag 5, sharer to viewer: the share stopped.
    Ended { generation: u64 },
    /// Tag 6, viewer to sharer: the decoder needs a keyframe.
    KeyframeRequest { generation: u64 },
    /// Tag 7, viewer to sharer: about once a second.
    Report(StreamReport),
    /// Tag 8, one hop's sender to its receiver: the video key of this link
    /// in the sender's direction.
    KeyGrant(SignedMediaKeyGrant),
    /// Tag 9, viewer to sharer.
    Capacity(StreamCapacity),
    /// Tag 10, sharer to viewer.
    Parent(StreamParent),
    /// Tag 11, sharer to a relaying viewer.
    Child(StreamChild),
    /// Tag 12, viewer to sharer.
    Reparent(StreamReparent),
    /// Tag 13, one hop's sender to its receiver: frames up to the next
    /// keyframe were skipped for this receiver.
    CatchingUp { generation: u64 },
    /// Tag 14, sharer to viewer, about once a second while frames flow.
    Progress(StreamProgress),
    /// A tag this build does not know. Only decoding produces it, and the
    /// codec reports such a control as `CanonicalWireError::Unknown` without
    /// reading past the tag, so no decoded control carries it and no build
    /// sends it.
    Unknown { tag: u8 },
}

impl StreamControl {
    pub fn validate_shape(&self) -> Result<(), VideoShapeError> {
        match self {
            Self::Watch(_) | Self::Stop | Self::Refused(_) => Ok(()),
            Self::Info(info) => info.validate_shape(),
            Self::Ended { generation }
            | Self::KeyframeRequest { generation }
            | Self::CatchingUp { generation } => nonzero_generation(*generation),
            Self::Report(report) => report.validate_shape(),
            Self::KeyGrant(grant) => grant
                .validate_shape()
                .map_err(|_| VideoShapeError::InvalidMediaKeyGrant),
            Self::Capacity(capacity) => {
                nonzero_generation(capacity.generation)?;
                if capacity.children > STREAM_MAX_CHILDREN
                    || capacity.relayed_children > capacity.children
                {
                    return Err(VideoShapeError::InvalidCapacity);
                }
                Ok(())
            }
            Self::Parent(parent) => {
                nonzero_generation(parent.generation)?;
                let valid_depth = match parent.parent {
                    None => parent.depth == 1,
                    Some(peer) => {
                        peer.validate_shape()?;
                        (2..=STREAM_MAX_DEPTH).contains(&parent.depth)
                    }
                };
                if !valid_depth {
                    return Err(VideoShapeError::InvalidDepth);
                }
                Ok(())
            }
            Self::Child(child) => {
                nonzero_generation(child.generation)?;
                child.child.validate_shape()
            }
            Self::Reparent(reparent) => {
                nonzero_generation(reparent.generation)?;
                reparent.parent.validate_shape()
            }
            Self::Progress(progress) => nonzero_generation(progress.generation),
            Self::Unknown { .. } => Err(VideoShapeError::UnknownCode),
        }
    }

    /// This control's extension region, the last element of its encoding:
    /// a stream info's. Every body that carries a control last hands it on.
    #[must_use]
    pub fn extensions(&self) -> Option<&dyn ExtensionRegion> {
        match self {
            Self::Info(info) => Some(&info.ext),
            _ => None,
        }
    }

    /// The share this control belongs to, when it names one.
    #[must_use]
    pub const fn generation(&self) -> Option<u64> {
        match self {
            Self::Watch(_)
            | Self::Stop
            | Self::Refused(_)
            | Self::KeyGrant(_)
            | Self::Unknown { .. } => None,
            Self::Info(info) => Some(info.generation),
            Self::Ended { generation }
            | Self::KeyframeRequest { generation }
            | Self::CatchingUp { generation } => Some(*generation),
            Self::Report(report) => Some(report.generation),
            Self::Capacity(capacity) => Some(capacity.generation),
            Self::Parent(parent) => Some(parent.generation),
            Self::Child(child) => Some(child.generation),
            Self::Reparent(reparent) => Some(reparent.generation),
            Self::Progress(progress) => Some(progress.generation),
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
        let mut tuple = serializer.serialize_tuple(2)?;
        match self {
            Self::Watch(watch) => {
                tuple.serialize_element(&1_u8)?;
                tuple.serialize_element(watch)?;
            }
            Self::Stop => {
                tuple.serialize_element(&2_u8)?;
                tuple.serialize_element(&())?;
            }
            Self::Info(info) => {
                tuple.serialize_element(&3_u8)?;
                tuple.serialize_element(info)?;
            }
            Self::Refused(reason) => {
                tuple.serialize_element(&4_u8)?;
                tuple.serialize_element(reason)?;
            }
            Self::Ended { generation } => {
                tuple.serialize_element(&5_u8)?;
                tuple.serialize_element(generation)?;
            }
            Self::KeyframeRequest { generation } => {
                tuple.serialize_element(&6_u8)?;
                tuple.serialize_element(generation)?;
            }
            Self::Report(report) => {
                tuple.serialize_element(&7_u8)?;
                tuple.serialize_element(report)?;
            }
            Self::KeyGrant(grant) => {
                tuple.serialize_element(&8_u8)?;
                tuple.serialize_element(grant)?;
            }
            Self::Capacity(capacity) => {
                tuple.serialize_element(&9_u8)?;
                tuple.serialize_element(capacity)?;
            }
            Self::Parent(parent) => {
                tuple.serialize_element(&10_u8)?;
                tuple.serialize_element(parent)?;
            }
            Self::Child(child) => {
                tuple.serialize_element(&11_u8)?;
                tuple.serialize_element(child)?;
            }
            Self::Reparent(reparent) => {
                tuple.serialize_element(&12_u8)?;
                tuple.serialize_element(reparent)?;
            }
            Self::CatchingUp { generation } => {
                tuple.serialize_element(&13_u8)?;
                tuple.serialize_element(generation)?;
            }
            Self::Progress(progress) => {
                tuple.serialize_element(&14_u8)?;
                tuple.serialize_element(progress)?;
            }
            Self::Unknown { tag } => {
                tuple.serialize_element(tag)?;
                tuple.serialize_element(&())?;
            }
        }
        tuple.end()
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
                    1 => StreamControl::Watch(body(&mut sequence, &self)?),
                    2 => {
                        body::<A, ()>(&mut sequence, &self)?;
                        StreamControl::Stop
                    }
                    3 => StreamControl::Info(body(&mut sequence, &self)?),
                    4 => StreamControl::Refused(body(&mut sequence, &self)?),
                    5 => StreamControl::Ended {
                        generation: body(&mut sequence, &self)?,
                    },
                    6 => StreamControl::KeyframeRequest {
                        generation: body(&mut sequence, &self)?,
                    },
                    7 => StreamControl::Report(body(&mut sequence, &self)?),
                    8 => StreamControl::KeyGrant(body(&mut sequence, &self)?),
                    9 => StreamControl::Capacity(body(&mut sequence, &self)?),
                    10 => StreamControl::Parent(body(&mut sequence, &self)?),
                    11 => StreamControl::Child(body(&mut sequence, &self)?),
                    12 => StreamControl::Reparent(body(&mut sequence, &self)?),
                    13 => StreamControl::CatchingUp {
                        generation: body(&mut sequence, &self)?,
                    },
                    14 => StreamControl::Progress(body(&mut sequence, &self)?),
                    // Not this build's to read past: the control stops here,
                    // and the codec reports it unknown.
                    tag => StreamControl::Unknown { tag },
                };
                Ok(control)
            }
        }
        deserializer.deserialize_tuple(2, ControlVisitor)
    }
}

/// What the sharer signs for one frame: which share and frame, its capture
/// time, its flags and codec, and its payload's digest.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct VideoFrameOrigin {
    pub version: WireVersion,
    pub room_id: RoomId,
    pub channel_id: RoomChannelId,
    pub sharer_device_id: DeviceId,
    pub generation: u64,
    /// The sharer's frame number within its share and kind, video or sound,
    /// from 0, with no gaps: every frame the encoder hands over gets the
    /// next.
    pub sequence: u64,
    pub capture_timestamp_us: u64,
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
        if !self.codec.is_share_media() {
            return Err(VideoShapeError::NotAShareCodec);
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

/// The fixed header opening one video frame stream (`HVF1`). Its codec,
/// flags, generation and capture time repeat the signed origin's, and a
/// receiver checks that they do; its key epoch and sequence name the hop's
/// sealing.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct VideoFrameHeader {
    pub codec: AudioCodecProfile,
    pub flags: VideoFrameFlags,
    pub generation: u64,
    pub key_epoch: u32,
    pub sequence: u64,
    pub capture_timestamp_us: u64,
    /// At most [`VIDEO_FRAME_MAX_BYTES`].
    pub ciphertext_len: u32,
}

impl VideoFrameHeader {
    pub fn validate(&self) -> Result<(), VideoFrameError> {
        if !self.codec.is_share_media() {
            return Err(VideoFrameError::Header(VideoShapeError::NotAShareCodec));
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
        bytes[9..17].copy_from_slice(&self.generation.to_le_bytes());
        bytes[17..21].copy_from_slice(&self.key_epoch.to_le_bytes());
        bytes[21..29].copy_from_slice(&self.sequence.to_le_bytes());
        bytes[29..37].copy_from_slice(&self.capture_timestamp_us.to_le_bytes());
        bytes[37..41].copy_from_slice(&self.ciphertext_len.to_le_bytes());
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
            generation: u64::from_le_bytes(array(&bytes[9..17])),
            key_epoch: u32::from_le_bytes(array(&bytes[17..21])),
            sequence: u64::from_le_bytes(array(&bytes[21..29])),
            capture_timestamp_us: u64::from_le_bytes(array(&bytes[29..37])),
            ciphertext_len: u32::from_le_bytes(array(&bytes[37..41])),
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
    /// every body carrying one is unknown alike, whatever follows it.
    fn validate_nested_regions(&self) -> Result<(), CanonicalWireError> {
        match self {
            Self::KeyGrant(grant) => crate::codec::validate_nested_body(grant),
            Self::Unknown { tag } => Err(CanonicalWireError::Unknown(UnknownPart::Kind(
                u16::from(*tag),
            ))),
            _ => Ok(()),
        }
    }

    const BODY_NAME: &'static str = "stream-control-v1";
    const MAX_BODY_BYTES: usize = STREAM_CONTROL_BYTES;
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

impl private::Sealed for VideoFrameOrigin {}
impl CanonicalBody for VideoFrameOrigin {
    const MAX_EXTENSION_BYTES: usize = crate::limits::SMALL_EXTENSION_BYTES;
    fn extensions(&self) -> Option<&dyn crate::codec::ExtensionRegion> {
        Some(&self.ext)
    }

    const BODY_NAME: &'static str = "video-frame-origin-v1";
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
    #[error("share generation must be nonzero")]
    ZeroGeneration,
    #[error("stream identifiers must not be zero")]
    ZeroIdentifier,
    #[error("the codec is not a video codec")]
    NotAVideoCodec,
    #[error("the codec is neither a video codec nor a screen share's sound")]
    NotAShareCodec,
    #[error("stream dimensions are outside their bounds")]
    InvalidDimensions,
    #[error("stream frame rate is outside its bounds")]
    InvalidFrameRate,
    #[error("stream capacity is outside its bounds")]
    InvalidCapacity,
    #[error("relay tree depth is outside its bounds")]
    InvalidDepth,
    #[error("stream report is outside its bounds")]
    InvalidReport,
    #[error("stream key grant is malformed")]
    InvalidMediaKeyGrant,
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
