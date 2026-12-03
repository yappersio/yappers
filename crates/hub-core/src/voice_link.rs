//! Plan milestone M12 (ADR 0055 owner decisions 19, 43, 45 and 48): the
//! carriers of one voice link, the connection two participating devices of a
//! Space voice channel carry their audio over. It has its own ALPN,
//! `/hub/voice-link/1`, apart from the scoped room session, so voice links
//! stay outside decision 24's session bound.
//!
//! A link opens with decision 19's handshake on its one reliable stream:
//! `VoiceLinkHello` (initiator) <-> `VoiceLinkHello` (responder) ->
//! `VoiceLinkTranscript` -> `SignedVoiceLinkProof` (initiator) <->
//! `SignedVoiceLinkProof` (responder) -> `VoiceLinkReady` (responder). Each
//! hello names the room, the voice channel and its sender's voice join id
//! (decision 45), so each side can check that the other is a current
//! participant of that channel with voice standing (decision 43); each proof
//! is its sender device's signature over the transcript digest bound to the
//! connection's TLS exporter, under a role-specific domain. The link carries
//! no account authority: both peers are members of one Space and resolve each
//! other's authority as they do for any member (decision 25).
//!
//! After `Ready` the stream carries [`VoiceLinkFrame`]s: each side's media key
//! grant (decision 48: a random key per link and direction, rotated every
//! [`VOICE_LINK_KEY_ROTATION_MS`] and sealed to the peer device), receiver
//! reports, a heartbeat every [`VOICE_LINK_HEARTBEAT_INTERVAL_MS`], a close
//! with its reason, (T13) the screen share's own controls
//! ([`crate::video_media::StreamControl`]) and (P-VOICE-FORWARDERS) a large
//! call's forward attachments ([`ForwardControl`]). The frame tag is open
//! (P-FORWARD-COMPAT D3, D6): a frame naming a tag this build does not know
//! decodes as `CanonicalWireError::Unknown`, and the reader answers it with
//! [`VoiceLinkFrameKind::Unsupported`]; the sender of a notice ignores that
//! answer, the sender of a request marks the feature missing on that link.
//! Media travels as unreliable datagrams carrying the existing encrypted media
//! frames ([`crate::audio_media::EncryptedMediaDatagram`]), headed by a format
//! byte, codec, key epoch and sequence and scoped to the link by the seal's
//! associated data; the link names them by its
//! [`derive_voice_link_media_session_id`]; a screen share's video travels on
//! unidirectional streams, one per frame, named by the link's
//! [`derive_voice_link_video_session_id`].
//!
//! Shape and bounds only. A decoded carrier proves nothing about a signature,
//! a participant's standing, a hello's freshness or a grant's key.
//!
//! [`VOICE_LINK_KEY_ROTATION_MS`]: crate::limits::VOICE_LINK_KEY_ROTATION_MS
//! [`VOICE_LINK_HEARTBEAT_INTERVAL_MS`]: crate::limits::VOICE_LINK_HEARTBEAT_INTERVAL_MS

use crate::codec::canonical_body;
use crate::wire::{closed_u16_registry, open_u16_registry};
use std::fmt;

use serde::{
    Deserialize, Deserializer, Serialize, Serializer,
    de::{self, SeqAccess, Visitor},
    ser::SerializeTuple,
};

use crate::{
    audio_media::SignedMediaKeyGrant,
    codec::{
        CanonicalBody, CanonicalShapeError, CanonicalWireError, ExtensionRegion, OpaqueExtensions,
        WireBody, encode_canonical_body, private,
    },
    ids::{AccountId, AudioSessionId, DeviceId, ManifestId, RoomChannelId, RoomId},
    limits::{
        ALLOWED_CLOCK_SKEW_MS, AUDIO_JITTER_BUFFER_FRAMES, AUDIO_MAX_BITRATE_BPS,
        AUDIO_MIN_BITRATE_BPS, AUDIO_RECEIVER_REPORT_FRAMES, AUDIO_RECEIVER_REPORT_INTERVAL_MAX_MS,
        AUDIO_RECEIVER_REPORT_INTERVAL_MIN_MS, AUDIO_RECEIVER_REPORT_JITTER_US,
        VOICE_LINK_FRAME_BYTES, VOICE_LINK_FRAME_EXTENSION_BYTES, VOICE_LINK_HELLO_BYTES,
        VOICE_LINK_HELLO_TTL_MS, VOICE_LINK_PROOF_BYTES, VOICE_LINK_PROOF_UNSIGNED_BYTES,
        VOICE_LINK_READY_BYTES, VOICE_LINK_TRANSCRIPT_BYTES,
    },
    message::MessageType,
    soundboard::SoundboardPlay,
    video_media::StreamControl,
    voice_state::VoiceJoinId,
    wire::{
        Ed25519PublicKey, Ed25519Signature, VoiceLinkExporterBinding, VoiceLinkNonce,
        VoiceLinkTranscriptDigest, WireVersion,
    },
};

/// See how other ALPNs are declared (`crate::ALPN_*`); this re-exports the
/// same value under the name this module's carriers use.
pub use crate::ALPN_VOICE_LINK as VOICE_LINK_ALPN;

/// BLAKE3 derive-key context of [`derive_voice_link_transcript_digest`].
pub const VOICE_LINK_TRANSCRIPT_DIGEST_CONTEXT: &str = "hub.voice-link-transcript-digest.v1";
/// BLAKE3 derive-key context of [`derive_voice_link_media_session_id`].
pub const VOICE_LINK_MEDIA_SESSION_CONTEXT: &str = "hub.voice-link-media-session-id.v1";
/// BLAKE3 derive-key context of [`derive_voice_link_video_session_id`].
pub const VOICE_LINK_VIDEO_SESSION_CONTEXT: &str = "hub.voice-link-video-session-id.v1";

closed_u16_registry!(
    /// Handshake role; each side binds its own signature domain.
    VoiceLinkRole {
        INITIATOR = 1,
        RESPONDER = 2,
    }
    error: VoiceLinkShapeError = |_| VoiceLinkShapeError::UnknownRole
);

impl VoiceLinkRole {
    /// The other side's role.
    #[must_use]
    pub const fn peer(self) -> Self {
        if self.0 == Self::INITIATOR.0 {
            Self::RESPONDER
        } else {
            Self::INITIATOR
        }
    }
}

open_u16_registry!(
    /// Voice link close registry. Codes 3, 6 and 8 are unassigned, so the
    /// codes both registries share keep the values of `RoomScopedCloseCode`.
    /// `DONE` ends the link; `UNAUTHORIZED` refuses a peer outside the voice
    /// channel or behind a block; `PROTOCOL` and `VERSION` refuse it;
    /// `BUSY` carries `retry_after_ms`; `TIMEOUT` is three missed
    /// heartbeats. Open: a code this build does not know is read as
    /// `PROTOCOL`.
    VoiceLinkCloseReason {
        DONE = 1,
        UNAUTHORIZED = 2,
        PROTOCOL = 4,
        VERSION = 5,
        BUSY = 7,
        TIMEOUT = 9,
    }
);

impl VoiceLinkCloseReason {
    /// This reason, or `PROTOCOL` for a code a later build named.
    #[must_use]
    pub const fn effective(self) -> Self {
        if self.is_known() {
            self
        } else {
            Self::PROTOCOL
        }
    }
}

/// Lower and upper bound of a `BUSY` close's `retry_after_ms`, the same range
/// the scoped room session's `BUSY` close uses.
pub const VOICE_LINK_CLOSE_RETRY_AFTER_MS: std::ops::RangeInclusive<u32> = 250..=5_000;

/// One side's opening of a voice link: who it is and which participation it
/// links from.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct VoiceLinkHello {
    pub version: WireVersion,
    pub room_id: RoomId,
    pub channel_id: RoomChannelId,
    pub account_id: AccountId,
    pub device_id: DeviceId,
    pub device_generation: u32,
    pub manifest_id: ManifestId,
    pub device_signing_public_key: Ed25519PublicKey,
    /// The sender's current participation in the channel (decision 45).
    pub join_id: VoiceJoinId,
    pub nonce: VoiceLinkNonce,
    pub issued_at_ms: u64,
    pub expires_at_ms: u64,
    pub ext: crate::codec::OpaqueExtensions,
}

impl VoiceLinkHello {
    pub fn validate_shape(&self) -> Result<(), VoiceLinkShapeError> {
        if all_zero(self.room_id.as_bytes()) {
            return Err(VoiceLinkShapeError::ZeroRoomId);
        }
        if all_zero(self.channel_id.as_bytes()) {
            return Err(VoiceLinkShapeError::ZeroChannelId);
        }
        if all_zero(self.account_id.as_bytes()) {
            return Err(VoiceLinkShapeError::ZeroAccountId);
        }
        if all_zero(self.device_id.as_bytes()) {
            return Err(VoiceLinkShapeError::ZeroDeviceId);
        }
        if self.device_generation == 0 {
            return Err(VoiceLinkShapeError::ZeroDeviceGeneration);
        }
        if all_zero(self.manifest_id.as_bytes()) {
            return Err(VoiceLinkShapeError::ZeroManifestId);
        }
        if all_zero(self.device_signing_public_key.as_bytes()) {
            return Err(VoiceLinkShapeError::ZeroSigningKey);
        }
        if all_zero(self.join_id.as_bytes()) {
            return Err(VoiceLinkShapeError::ZeroJoinId);
        }
        if all_zero(self.nonce.as_bytes()) {
            return Err(VoiceLinkShapeError::ZeroNonce);
        }
        if self.issued_at_ms == 0
            || self.expires_at_ms <= self.issued_at_ms
            || self.expires_at_ms - self.issued_at_ms > VOICE_LINK_HELLO_TTL_MS
        {
            return Err(VoiceLinkShapeError::InvalidLifetime);
        }
        Ok(())
    }

    /// Whether this hello is current at the receiver's `now_ms`: issued no
    /// more than [`ALLOWED_CLOCK_SKEW_MS`] ahead of it and not expired more
    /// than that behind it.
    #[must_use]
    pub fn is_current_at(&self, now_ms: u64) -> bool {
        self.issued_at_ms <= now_ms.saturating_add(ALLOWED_CLOCK_SKEW_MS)
            && now_ms < self.expires_at_ms.saturating_add(ALLOWED_CLOCK_SKEW_MS)
    }
}

/// Both hellos of one link, the input of its digest and proofs.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct VoiceLinkTranscript {
    pub version: WireVersion,
    pub initiator: VoiceLinkHello,
    pub responder: VoiceLinkHello,
}

impl VoiceLinkTranscript {
    /// Both hellos must be well formed and name the same room and voice
    /// channel with distinct nonces. The two sides must be distinct accounts:
    /// an account has at most one live voice presence in a Space (decision
    /// 45), so two of its devices never both participate.
    pub fn validate_shape(&self) -> Result<(), VoiceLinkShapeError> {
        self.initiator.validate_shape()?;
        self.responder.validate_shape()?;
        if self.initiator.room_id != self.responder.room_id {
            return Err(VoiceLinkShapeError::RoomMismatch);
        }
        if self.initiator.channel_id != self.responder.channel_id {
            return Err(VoiceLinkShapeError::ChannelMismatch);
        }
        if self.initiator.nonce == self.responder.nonce {
            return Err(VoiceLinkShapeError::NonceReuse);
        }
        if self.initiator.account_id == self.responder.account_id {
            return Err(VoiceLinkShapeError::AccountReuse);
        }
        Ok(())
    }

    #[must_use]
    pub fn hello(&self, role: VoiceLinkRole) -> &VoiceLinkHello {
        if role == VoiceLinkRole::INITIATOR {
            &self.initiator
        } else {
            &self.responder
        }
    }

    /// Checks that `grant`, sent by the side playing `sender`, keys exactly
    /// this link in that direction: this room and channel, the link's
    /// `media_session_id`, the sender's device as its sender and the other
    /// side's device as its receiver. Shape only: the grant's signature and
    /// lifetime are the receiver's to check when it opens the grant.
    pub fn check_media_key_grant(
        &self,
        media_session_id: AudioSessionId,
        sender: VoiceLinkRole,
        grant: &SignedMediaKeyGrant,
    ) -> Result<(), VoiceLinkShapeError> {
        grant
            .validate_shape()
            .map_err(|_| VoiceLinkShapeError::InvalidMediaKeyGrant)?;
        let aad = &grant.unsigned.aad;
        let from = self.hello(sender);
        let to = self.hello(sender.peer());
        if aad.room_id != from.room_id
            || aad.channel_id != from.channel_id
            || aad.session_id != media_session_id
            || (
                aad.sender_account_id,
                aad.sender_device_id,
                aad.sender_device_generation,
            ) != (from.account_id, from.device_id, from.device_generation)
            || (
                aad.receiver_account_id,
                aad.receiver_device_id,
                aad.receiver_device_generation,
            ) != (to.account_id, to.device_id, to.device_generation)
        {
            return Err(VoiceLinkShapeError::MediaKeyGrantMismatch);
        }
        Ok(())
    }
}

/// The digest both proofs of one link sign, over its canonical transcript.
pub fn derive_voice_link_transcript_digest(
    transcript: &VoiceLinkTranscript,
) -> Result<VoiceLinkTranscriptDigest, CanonicalWireError> {
    let canonical = encode_canonical_body(transcript)?;
    Ok(VoiceLinkTranscriptDigest::from_bytes(blake3::derive_key(
        VOICE_LINK_TRANSCRIPT_DIGEST_CONTEXT,
        &canonical,
    )))
}

/// The media session id that names one link's media: the session id of both
/// directions' media key grants and of every encrypted media frame on the
/// link. The first 16 bytes of BLAKE3 derive-key under
/// [`VOICE_LINK_MEDIA_SESSION_CONTEXT`] over the link's transcript digest,
/// so both ends derive it and no two links share it.
#[must_use]
pub fn derive_voice_link_media_session_id(digest: &VoiceLinkTranscriptDigest) -> AudioSessionId {
    derive_session_id(VOICE_LINK_MEDIA_SESSION_CONTEXT, digest)
}

/// T13: the session id that names one link's screen share video: the session
/// id of both directions' video key grants and of every video frame on the
/// link, derived as [`derive_voice_link_media_session_id`] is under
/// [`VOICE_LINK_VIDEO_SESSION_CONTEXT`], so an audio grant never keys video.
#[must_use]
pub fn derive_voice_link_video_session_id(digest: &VoiceLinkTranscriptDigest) -> AudioSessionId {
    derive_session_id(VOICE_LINK_VIDEO_SESSION_CONTEXT, digest)
}

fn derive_session_id(context: &str, digest: &VoiceLinkTranscriptDigest) -> AudioSessionId {
    let derived = blake3::derive_key(context, digest.as_bytes());
    let mut session_id = [0_u8; AudioSessionId::BYTE_LEN];
    session_id.copy_from_slice(&derived[..AudioSessionId::BYTE_LEN]);
    AudioSessionId::from_bytes(session_id)
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct VoiceLinkProofUnsigned {
    pub version: WireVersion,
    pub role: VoiceLinkRole,
    pub transcript_digest: VoiceLinkTranscriptDigest,
    pub exporter_binding: VoiceLinkExporterBinding,
    pub ext: crate::codec::OpaqueExtensions,
}

impl VoiceLinkProofUnsigned {
    pub fn validate_shape(&self) -> Result<(), VoiceLinkShapeError> {
        if all_zero(self.transcript_digest.as_bytes()) {
            return Err(VoiceLinkShapeError::ZeroTranscriptDigest);
        }
        if all_zero(self.exporter_binding.as_bytes()) {
            return Err(VoiceLinkShapeError::ZeroExporterBinding);
        }
        Ok(())
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SignedVoiceLinkProof {
    pub version: WireVersion,
    pub unsigned: VoiceLinkProofUnsigned,
    pub device_signature: Ed25519Signature,
}

impl SignedVoiceLinkProof {
    pub fn validate_shape(&self) -> Result<(), VoiceLinkShapeError> {
        self.unsigned.validate_shape()?;
        if all_zero(self.device_signature.as_bytes()) {
            return Err(VoiceLinkShapeError::ZeroSignature);
        }
        Ok(())
    }
}

/// The responder's last handshake message: the link is open.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct VoiceLinkReady {
    pub version: WireVersion,
    pub transcript_digest: VoiceLinkTranscriptDigest,
    pub ext: crate::codec::OpaqueExtensions,
}

impl VoiceLinkReady {
    pub fn validate_shape(&self) -> Result<(), VoiceLinkShapeError> {
        if all_zero(self.transcript_digest.as_bytes()) {
            return Err(VoiceLinkShapeError::ZeroTranscriptDigest);
        }
        Ok(())
    }
}

/// What a receiver saw of its peer's media over one report interval, and the
/// bitrate it asks the peer to send it at. The peer's encoder follows the
/// lowest hint and the worst loss across its links (decision 48).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct VoiceLinkReceiverReport {
    /// Strictly increasing on one link, starting at 1.
    pub report_sequence: u64,
    pub highest_sequence: u64,
    pub interval_ms: u16,
    pub received_frames: u16,
    pub lost_frames: u16,
    pub late_frames: u16,
    pub queue_depth_frames: u16,
    pub jitter_us: u32,
    pub bitrate_hint_bps: u32,
}

impl VoiceLinkReceiverReport {
    /// The same bounds a direct call's `AudioReceiverReport` keeps, plus a
    /// bitrate hint inside the live-audio bitrate range.
    pub fn validate_shape(&self) -> Result<(), VoiceLinkShapeError> {
        let observed = self
            .received_frames
            .checked_add(self.lost_frames)
            .ok_or(VoiceLinkShapeError::InvalidReceiverReport)?;
        if self.report_sequence == 0
            || self.highest_sequence == 0
            || !(AUDIO_RECEIVER_REPORT_INTERVAL_MIN_MS..=AUDIO_RECEIVER_REPORT_INTERVAL_MAX_MS)
                .contains(&self.interval_ms)
            || observed == 0
            || observed > AUDIO_RECEIVER_REPORT_FRAMES
            || self.late_frames > observed
            || self.queue_depth_frames > AUDIO_JITTER_BUFFER_FRAMES
            || self.jitter_us > AUDIO_RECEIVER_REPORT_JITTER_US
            || !(AUDIO_MIN_BITRATE_BPS..=AUDIO_MAX_BITRATE_BPS).contains(&self.bitrate_hint_bps)
        {
            return Err(VoiceLinkShapeError::InvalidReceiverReport);
        }
        Ok(())
    }
}

/// P-VOICE-FORWARDERS: an open code, a reason a forwarder refuses an
/// attachment. A code this build does not know is kept and counts as a
/// refusal without a reason.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ForwardRefusal(u16);

impl ForwardRefusal {
    /// The forwarder feeds as many listeners as it can.
    pub const FULL: Self = Self(1);
    /// The forwarder does not forward in this call (any more).
    pub const NOT_FORWARDING: Self = Self(2);

    #[must_use]
    pub const fn code(self) -> u16 {
        self.0
    }

    pub const fn from_code(code: u16) -> Result<Self, VoiceLinkShapeError> {
        if code == 0 {
            return Err(VoiceLinkShapeError::ZeroForwardReason);
        }
        Ok(Self(code))
    }
}

/// P-VOICE-FORWARDERS: an open code, why one side ends an attachment. A code
/// this build does not know is kept and ends the attachment all the same.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ForwardDetachReason(u16);

impl ForwardDetachReason {
    /// The forwarder or the listener leaves the call.
    pub const LEAVING: Self = Self(1);
    /// The forwarder stops forwarding; it goes on for a moment while its
    /// listeners move.
    pub const RETIRING: Self = Self(2);
    /// The listener moves to another forwarder.
    pub const REBALANCE: Self = Self(3);

    #[must_use]
    pub const fn code(self) -> u16 {
        self.0
    }

    pub const fn from_code(code: u16) -> Result<Self, VoiceLinkShapeError> {
        if code == 0 {
            return Err(VoiceLinkShapeError::ZeroForwardReason);
        }
        Ok(Self(code))
    }
}

macro_rules! open_code_serde {
    ($ty:ty) => {
        impl Serialize for $ty {
            fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
                serializer.serialize_u16(self.0)
            }
        }

        impl<'de> Deserialize<'de> for $ty {
            fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
                Self::from_code(u16::deserialize(deserializer)?).map_err(de::Error::custom)
            }
        }
    };
}
open_code_serde!(ForwardRefusal);
open_code_serde!(ForwardDetachReason);

/// P-VOICE-FORWARDERS: one forward attachment control. `generation` is a
/// random nonzero number per attachment, drawn by the listener, so a late
/// answer never acts on another attachment.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ForwardControl {
    /// Tag 6, listener to forwarder, a request: feed me the call's loudest
    /// speakers. Answered `Attached` or `Refused`.
    Attach {
        generation: u64,
        ext: OpaqueExtensions,
    },
    /// Tag 7, forwarder to listener: the attachment stands.
    Attached {
        generation: u64,
        ext: OpaqueExtensions,
    },
    /// Tag 8, forwarder to listener: the attachment is refused.
    Refused {
        generation: u64,
        reason: ForwardRefusal,
    },
    /// Tag 9, either side, a notice: the attachment ends.
    Detach {
        generation: u64,
        reason: ForwardDetachReason,
    },
}

impl ForwardControl {
    #[must_use]
    pub const fn generation(&self) -> u64 {
        match self {
            Self::Attach { generation, .. }
            | Self::Attached { generation, .. }
            | Self::Refused { generation, .. }
            | Self::Detach { generation, .. } => *generation,
        }
    }

    const fn tag(&self) -> u16 {
        match self {
            Self::Attach { .. } => 6,
            Self::Attached { .. } => 7,
            Self::Refused { .. } => 8,
            Self::Detach { .. } => 9,
        }
    }
}

/// The voice link frame tags. Serde enum ordinals are never relied on: every
/// kind encodes as a uniform (tag, slot0, slot1) triple, an unused slot
/// carrying a zero-byte unit, the same manual tagged encoding
/// `RoomScopedFrameKind` uses. A forward attachment's last slot is its
/// extension region, the frame's last element. The tag is open (see the
/// module doc).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum VoiceLinkFrameKind {
    /// Tag 1: the sender's current media key for its direction of the link,
    /// sealed to the receiving device. Sent once the link opens and again at
    /// each rotation.
    MediaKeyGrant(SignedMediaKeyGrant),
    /// Tag 2: the sender's report on the media it received.
    ReceiverReport(VoiceLinkReceiverReport),
    /// Tag 3: the sender is still here; `sequence` is strictly increasing on
    /// one link, starting at 1.
    Heartbeat { sequence: u64 },
    /// Tag 4: the sender ends the link, or refuses to open it. Only a `BUSY`
    /// close carries `retry_after_ms`, and it must.
    Close {
        reason: VoiceLinkCloseReason,
        retry_after_ms: Option<u32>,
    },
    /// Tag 5 (T13): one screen-share control frame.
    Stream(StreamControl),
    /// Tags 6 to 9 (P-VOICE-FORWARDERS): one forward attachment control.
    Forward(ForwardControl),
    /// Tag 10 (P-FORWARD-COMPAT D6): the answer to a frame whose tag `tag`
    /// the sender does not know, as HTTP answers 501. The link goes on.
    Unsupported { tag: u16 },
    /// Tag 11: the sender's link-level video key for its direction of the
    /// link, used by every video lane this device sends on it.
    VideoKey(SignedMediaKeyGrant),
    /// Tag 12: one sender-signed soundboard play. Every listener decodes the
    /// clip locally; a forwarder may relay the play but never change it.
    Soundboard(SoundboardPlay),
    /// A tag this build does not know. Only decoding produces it, and the
    /// codec reports such a frame as `CanonicalWireError::Unknown` without
    /// reading past the tag, so no decoded frame carries it and no build
    /// sends it.
    Unknown { tag: u16 },
}

/// The tag of [`VoiceLinkFrameKind::Unsupported`].
const UNSUPPORTED_TAG: u16 = 10;
/// The tag of [`VoiceLinkFrameKind::VideoKey`].
const VIDEO_KEY_TAG: u16 = 11;
/// The tag of [`VoiceLinkFrameKind::Soundboard`].
const SOUNDBOARD_TAG: u16 = 12;

impl VoiceLinkFrameKind {
    pub fn validate_shape(&self) -> Result<(), VoiceLinkShapeError> {
        match self {
            Self::MediaKeyGrant(grant) => grant
                .validate_shape()
                .map_err(|_| VoiceLinkShapeError::InvalidMediaKeyGrant),
            Self::ReceiverReport(report) => report.validate_shape(),
            Self::Heartbeat { sequence } => {
                if *sequence == 0 {
                    return Err(VoiceLinkShapeError::ZeroHeartbeatSequence);
                }
                Ok(())
            }
            Self::Close {
                reason,
                retry_after_ms,
            } => {
                // A code this build does not know says nothing about the
                // retry hint, so it is accepted either way.
                if !reason.is_known() {
                    return Ok(());
                }
                match (*reason == VoiceLinkCloseReason::BUSY, retry_after_ms) {
                    (true, Some(value)) if VOICE_LINK_CLOSE_RETRY_AFTER_MS.contains(value) => {
                        Ok(())
                    }
                    (false, None) => Ok(()),
                    _ => Err(VoiceLinkShapeError::InvalidCloseRetryAfter),
                }
            }
            Self::Stream(control) => control
                .validate_shape()
                .map_err(|_| VoiceLinkShapeError::InvalidStreamControl),
            Self::VideoKey(grant) => grant
                .validate_shape()
                .map_err(|_| VoiceLinkShapeError::InvalidMediaKeyGrant),
            Self::Soundboard(play) => play.validate_shape().map_err(|error| match error {
                crate::soundboard::SoundboardShapeError::UnknownScope(tag) => {
                    VoiceLinkShapeError::UnknownSoundboardScope(tag)
                }
                _ => VoiceLinkShapeError::InvalidSoundboardPlay,
            }),
            Self::Forward(control) => {
                if control.generation() == 0 {
                    return Err(VoiceLinkShapeError::ZeroForwardGeneration);
                }
                Ok(())
            }
            // Only a tag this build does not know gets the answer.
            Self::Unsupported { tag } => {
                if (1..=SOUNDBOARD_TAG).contains(tag) {
                    return Err(VoiceLinkShapeError::InvalidUnsupportedTag);
                }
                Ok(())
            }
            Self::Unknown { tag } => Err(VoiceLinkShapeError::UnknownFrameKind(*tag)),
        }
    }

    fn extensions(&self) -> Option<&dyn ExtensionRegion> {
        match self {
            Self::Forward(
                ForwardControl::Attach { ext, .. } | ForwardControl::Attached { ext, .. },
            ) => Some(ext),
            // Only a zero-byte unit follows the control.
            Self::Stream(control) => control.extensions(),
            _ => None,
        }
    }
}

impl Serialize for VoiceLinkFrameKind {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut tuple = serializer.serialize_tuple(3)?;
        match self {
            Self::MediaKeyGrant(grant) => {
                tuple.serialize_element(&1_u16)?;
                tuple.serialize_element(grant)?;
                tuple.serialize_element(&())?;
            }
            Self::ReceiverReport(report) => {
                tuple.serialize_element(&2_u16)?;
                tuple.serialize_element(report)?;
                tuple.serialize_element(&())?;
            }
            Self::Heartbeat { sequence } => {
                tuple.serialize_element(&3_u16)?;
                tuple.serialize_element(sequence)?;
                tuple.serialize_element(&())?;
            }
            Self::Close {
                reason,
                retry_after_ms,
            } => {
                tuple.serialize_element(&4_u16)?;
                tuple.serialize_element(reason)?;
                tuple.serialize_element(retry_after_ms)?;
            }
            Self::Stream(control) => {
                tuple.serialize_element(&5_u16)?;
                tuple.serialize_element(control)?;
                tuple.serialize_element(&())?;
            }
            Self::Forward(control) => {
                tuple.serialize_element(&control.tag())?;
                tuple.serialize_element(&control.generation())?;
                match control {
                    ForwardControl::Attach { ext, .. } | ForwardControl::Attached { ext, .. } => {
                        tuple.serialize_element(ext)?;
                    }
                    ForwardControl::Refused { reason, .. } => tuple.serialize_element(reason)?,
                    ForwardControl::Detach { reason, .. } => tuple.serialize_element(reason)?,
                }
            }
            Self::Unsupported { tag } => {
                tuple.serialize_element(&UNSUPPORTED_TAG)?;
                tuple.serialize_element(tag)?;
                tuple.serialize_element(&())?;
            }
            Self::VideoKey(grant) => {
                tuple.serialize_element(&VIDEO_KEY_TAG)?;
                tuple.serialize_element(grant)?;
                tuple.serialize_element(&())?;
            }
            Self::Soundboard(play) => {
                tuple.serialize_element(&SOUNDBOARD_TAG)?;
                tuple.serialize_element(play)?;
                tuple.serialize_element(&())?;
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

impl<'de> Deserialize<'de> for VoiceLinkFrameKind {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct KindVisitor;
        impl<'de> Visitor<'de> for KindVisitor {
            type Value = VoiceLinkFrameKind;

            fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                formatter.write_str("a tagged voice link frame kind")
            }

            fn visit_seq<A: SeqAccess<'de>>(
                self,
                mut sequence: A,
            ) -> Result<Self::Value, A::Error> {
                let tag = sequence
                    .next_element::<u16>()?
                    .ok_or_else(|| de::Error::invalid_length(0, &self))?;
                let value = match tag {
                    1 => {
                        let grant = sequence
                            .next_element()?
                            .ok_or_else(|| de::Error::invalid_length(1, &self))?;
                        sequence
                            .next_element::<()>()?
                            .ok_or_else(|| de::Error::invalid_length(2, &self))?;
                        VoiceLinkFrameKind::MediaKeyGrant(grant)
                    }
                    2 => {
                        let report = sequence
                            .next_element()?
                            .ok_or_else(|| de::Error::invalid_length(1, &self))?;
                        sequence
                            .next_element::<()>()?
                            .ok_or_else(|| de::Error::invalid_length(2, &self))?;
                        VoiceLinkFrameKind::ReceiverReport(report)
                    }
                    3 => {
                        let heartbeat = sequence
                            .next_element()?
                            .ok_or_else(|| de::Error::invalid_length(1, &self))?;
                        sequence
                            .next_element::<()>()?
                            .ok_or_else(|| de::Error::invalid_length(2, &self))?;
                        VoiceLinkFrameKind::Heartbeat {
                            sequence: heartbeat,
                        }
                    }
                    4 => {
                        let reason = sequence
                            .next_element()?
                            .ok_or_else(|| de::Error::invalid_length(1, &self))?;
                        let retry_after_ms = sequence
                            .next_element()?
                            .ok_or_else(|| de::Error::invalid_length(2, &self))?;
                        VoiceLinkFrameKind::Close {
                            reason,
                            retry_after_ms,
                        }
                    }
                    5 => {
                        let control = sequence
                            .next_element()?
                            .ok_or_else(|| de::Error::invalid_length(1, &self))?;
                        sequence
                            .next_element::<()>()?
                            .ok_or_else(|| de::Error::invalid_length(2, &self))?;
                        VoiceLinkFrameKind::Stream(control)
                    }
                    6..=9 => {
                        let generation = sequence
                            .next_element()?
                            .ok_or_else(|| de::Error::invalid_length(1, &self))?;
                        let control = match tag {
                            6 => ForwardControl::Attach {
                                generation,
                                ext: last_slot(&mut sequence, &self)?,
                            },
                            7 => ForwardControl::Attached {
                                generation,
                                ext: last_slot(&mut sequence, &self)?,
                            },
                            8 => ForwardControl::Refused {
                                generation,
                                reason: last_slot(&mut sequence, &self)?,
                            },
                            _ => ForwardControl::Detach {
                                generation,
                                reason: last_slot(&mut sequence, &self)?,
                            },
                        };
                        VoiceLinkFrameKind::Forward(control)
                    }
                    UNSUPPORTED_TAG => {
                        let tag = sequence
                            .next_element()?
                            .ok_or_else(|| de::Error::invalid_length(1, &self))?;
                        sequence
                            .next_element::<()>()?
                            .ok_or_else(|| de::Error::invalid_length(2, &self))?;
                        VoiceLinkFrameKind::Unsupported { tag }
                    }
                    VIDEO_KEY_TAG => {
                        let grant = sequence
                            .next_element()?
                            .ok_or_else(|| de::Error::invalid_length(1, &self))?;
                        sequence
                            .next_element::<()>()?
                            .ok_or_else(|| de::Error::invalid_length(2, &self))?;
                        VoiceLinkFrameKind::VideoKey(grant)
                    }
                    SOUNDBOARD_TAG => {
                        let play = sequence
                            .next_element()?
                            .ok_or_else(|| de::Error::invalid_length(1, &self))?;
                        sequence
                            .next_element::<()>()?
                            .ok_or_else(|| de::Error::invalid_length(2, &self))?;
                        VoiceLinkFrameKind::Soundboard(play)
                    }
                    // Not this build's to read past: the frame stops here,
                    // and the codec reports it unknown.
                    tag => VoiceLinkFrameKind::Unknown { tag },
                };
                Ok(value)
            }
        }
        deserializer.deserialize_tuple(3, KindVisitor)
    }
}

/// Reads a kind's last slot.
fn last_slot<'de, A: SeqAccess<'de>, T: Deserialize<'de>>(
    sequence: &mut A,
    expected: &dyn de::Expected,
) -> Result<T, A::Error> {
    sequence
        .next_element()?
        .ok_or_else(|| de::Error::invalid_length(2, expected))
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct VoiceLinkFrame {
    pub version: WireVersion,
    pub kind: VoiceLinkFrameKind,
}

impl VoiceLinkFrame {
    pub fn validate_shape(&self) -> Result<(), VoiceLinkShapeError> {
        self.kind.validate_shape()
    }
}

fn all_zero(bytes: &[u8]) -> bool {
    bytes.iter().all(|byte| *byte == 0)
}

canonical_body!(
    VoiceLinkHello,
    "voice-link-hello-v1",
    VOICE_LINK_HELLO_BYTES,
    VoiceLinkHello::validate_shape;
    ext = crate::limits::FRAME_EXTENSION_BYTES
);
canonical_body!(
    VoiceLinkTranscript,
    "voice-link-transcript-v1",
    VOICE_LINK_TRANSCRIPT_BYTES,
    VoiceLinkTranscript::validate_shape;
    nested = |value: &VoiceLinkTranscript| {
crate::codec::validate_nested_body(&value.initiator)?;
crate::codec::validate_nested_body(&value.responder)?;
Ok(())
}
);
canonical_body!(
    VoiceLinkProofUnsigned,
    "voice-link-proof-unsigned-v1",
    VOICE_LINK_PROOF_UNSIGNED_BYTES,
    VoiceLinkProofUnsigned::validate_shape;
    ext = crate::limits::FRAME_EXTENSION_BYTES
);
canonical_body!(
    SignedVoiceLinkProof,
    "voice-link-proof-v1",
    VOICE_LINK_PROOF_BYTES,
    SignedVoiceLinkProof::validate_shape;
    nested = |value: &SignedVoiceLinkProof| crate::codec::validate_nested_body(&value.unsigned)
);
canonical_body!(
    VoiceLinkReady,
    "voice-link-ready-v1",
    VOICE_LINK_READY_BYTES,
    VoiceLinkReady::validate_shape;
    ext = crate::limits::FRAME_EXTENSION_BYTES
);

impl private::Sealed for VoiceLinkFrame {}
impl CanonicalBody for VoiceLinkFrame {
    fn validate_nested_regions(&self) -> Result<(), crate::codec::CanonicalWireError> {
        let value = self;
        value.kind.validate_nested_regions()?;
        Ok(())
    }

    const BODY_NAME: &'static str = "voice-link-frame-v1";
    /// bound: object -- the size of one item; nothing accumulates.
    const MAX_BODY_BYTES: usize = VOICE_LINK_FRAME_BYTES;
    /// bound: object -- the size of one item; nothing accumulates.
    const MAX_EXTENSION_BYTES: usize = VOICE_LINK_FRAME_EXTENSION_BYTES;

    fn extensions(&self) -> Option<&dyn ExtensionRegion> {
        self.kind.extensions()
    }

    fn validate_shape(&self) -> Result<(), CanonicalShapeError> {
        VoiceLinkFrame::validate_shape(self).map_err(|error| match error {
            VoiceLinkShapeError::UnknownFrameKind(tag)
            | VoiceLinkShapeError::UnknownSoundboardScope(tag) => CanonicalShapeError::unknown(tag),
            _ => CanonicalShapeError::new("invalid voice-link-frame-v1"),
        })
    }
}

impl WireBody for VoiceLinkHello {
    const MESSAGE_TYPE: MessageType = MessageType::LiveAudio;
}

impl WireBody for SignedVoiceLinkProof {
    const MESSAGE_TYPE: MessageType = MessageType::LiveAudio;
}

impl WireBody for VoiceLinkReady {
    const MESSAGE_TYPE: MessageType = MessageType::LiveAudio;
}

impl WireBody for VoiceLinkFrame {
    const MESSAGE_TYPE: MessageType = MessageType::LiveAudio;
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum VoiceLinkShapeError {
    #[error("voice link carrier version does not match the current wire version")]
    VersionMismatch,
    #[error("voice link role code is unknown")]
    UnknownRole,
    #[error("voice link hello room id must not be zero")]
    ZeroRoomId,
    #[error("voice link hello channel id must not be zero")]
    ZeroChannelId,
    #[error("voice link hello account id must not be zero")]
    ZeroAccountId,
    #[error("voice link hello device id must not be zero")]
    ZeroDeviceId,
    #[error("voice link hello device generation must be nonzero")]
    ZeroDeviceGeneration,
    #[error("voice link hello manifest id must not be zero")]
    ZeroManifestId,
    #[error("voice link hello device signing key must not be zero")]
    ZeroSigningKey,
    #[error("voice link hello join id must not be zero")]
    ZeroJoinId,
    #[error("voice link hello nonce must not be zero")]
    ZeroNonce,
    #[error("voice link hello issued/expiry window is invalid")]
    InvalidLifetime,
    #[error("voice link peers named different rooms")]
    RoomMismatch,
    #[error("voice link peers named different voice channels")]
    ChannelMismatch,
    #[error("voice link peers reused one nonce")]
    NonceReuse,
    #[error("voice link peers are the same account")]
    AccountReuse,
    #[error("voice link transcript digest must not be zero")]
    ZeroTranscriptDigest,
    #[error("voice link exporter binding must not be zero")]
    ZeroExporterBinding,
    #[error("voice link proof signature must not be zero")]
    ZeroSignature,
    #[error("voice link media key grant is malformed")]
    InvalidMediaKeyGrant,
    #[error("voice link soundboard play is malformed")]
    InvalidSoundboardPlay,
    #[error("voice link soundboard scope kind {0} is unknown to this build")]
    UnknownSoundboardScope(u16),
    #[error("voice link media key grant does not key this link in the sender's direction")]
    MediaKeyGrantMismatch,
    #[error("voice link receiver report is outside its bounds")]
    InvalidReceiverReport,
    #[error("voice link heartbeat sequence must start at 1")]
    ZeroHeartbeatSequence,
    #[error("voice link close retry-after is invalid for its reason")]
    InvalidCloseRetryAfter,
    #[error("voice link stream control is malformed")]
    InvalidStreamControl,
    #[error("voice link forward attachment generation must be nonzero")]
    ZeroForwardGeneration,
    #[error("voice link forward reason code must be nonzero")]
    ZeroForwardReason,
    #[error("voice link unsupported answer names a tag every build knows")]
    InvalidUnsupportedTag,
    #[error("voice link frame tag {0} is unknown to this build")]
    UnknownFrameKind(u16),
}

impl VoiceLinkFrameKind {
    pub(crate) fn validate_nested_regions(&self) -> Result<(), crate::codec::CanonicalWireError> {
        let value = self;
        match value {
            Self::MediaKeyGrant(nested_field_0) => {
                crate::codec::validate_nested_body(nested_field_0)?;
            }
            Self::VideoKey(nested_field_0) => {
                crate::codec::validate_nested_body(nested_field_0)?;
            }
            Self::Stream(nested_field_0) => {
                crate::codec::validate_nested_body(nested_field_0)?;
            }
            Self::Soundboard(nested_field_0) => {
                crate::codec::validate_nested_body(nested_field_0)?;
            }
            _ => {}
        }
        Ok(())
    }
}
