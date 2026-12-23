//! Voice links (plan milestone M12, ADR 0055 decisions 19, 43, 45 and
//! 48): the connection between two participating devices of a Space voice
//! channel, on its own ALPN `/hub/voice-link/1` beside the scoped room
//! session, so voice links stay outside decision 24's session bound.
//!
//! ## Handshake
//!
//! [`dial_voice_link`] and [`accept_voice_link`] run decision 19's mutual,
//! exporter-bound device proofs over the link's one reliable stream:
//! `VoiceLinkHello` both ways, then `SignedVoiceLinkProof` both ways, then
//! the responder's `VoiceLinkReady` (`hub_core::voice_link`). The hellos name
//! the room, the voice channel and each sender's voice join id; a peer in
//! another room or channel is refused `UNAUTHORIZED`, a proof that does not
//! verify against its hello's signing key and the connection's TLS exporter
//! is refused `UNAUTHORIZED`, and [`VoiceLinkAuthority`] decides the rest:
//! which local participation an inbound link joins, and whether the peer is
//! a current participant with voice standing (the application, V5b). Every
//! refusal travels as a close frame with its reason before the connection
//! closes.
//!
//! ## Control and media
//!
//! An open [`VoiceLink`] carries typed control frames on the same stream --
//! media key grants, receiver reports, heartbeats, a close with its reason
//! and (T13) a screen share's controls -- and the existing encrypted media
//! frames as datagrams. A peer that sends nothing for three heartbeat
//! intervals is gone.
//!
//! ## Video
//!
//! T13 (`docs/design/screen-share.md`): a screen share's video frames go one
//! per unidirectional stream ([`VoiceLink::open_video_stream`],
//! [`write_video_frame`], [`read_video_frame`]), each at most
//! `VIDEO_FRAME_MAX_BYTES` of ciphertext, below the control stream's
//! priority; a frame given up is reset ([`VideoSend::reset`]). Its sound's
//! frames go the same way ([`VoiceLink::open_sound_stream`]), ahead of the
//! video. A voice link lets its peer hold `STREAM_MAX_UNI_STREAMS` of them
//! open at once.
//! [`VoiceLink::stats`] reads the connection's path, round-trip time and
//! congestion window.
//!
//! ## Transport rule
//!
//! [`VoiceLink::send_media`] sends every frame on the connection's currently
//! selected path, direct or relayed alike: some pairs (a hard NAT on one
//! side, or a peer in RelayOnly mode) never get a direct path, and their
//! link carries audio over the relay instead of withholding it. iroh moves
//! the connection to a direct path by itself once hole punching succeeds, so
//! the link never has to; it only exposes the path and its changes, as
//! [`VoiceLink::path`] and [`VoiceLink::path_changes`].
//!
//! ## Cap
//!
//! A device holds at most [`MAX_VOICE_LINKS`] links, dialed and accepted
//! together, counted by one [`VoiceLinkCapacity`]: a dial beyond it fails
//! locally and an inbound link beyond it is refused `BUSY`, which its
//! initiator takes with a retry hint. Only an authorized peer takes a place:
//! an inbound link waits for its handshake among a bounded number of pending
//! links, by a deadline, with nothing allocated for it before its admission
//! (BE-01, see [`VoiceLinkCapacity::admit_inbound`]).

mod admission;
mod app_stream;
mod link;
mod memory;
mod transport;
mod video;

use std::sync::{
    Arc, Mutex,
    atomic::{AtomicUsize, Ordering},
};

pub use admission::{
    InboundVoiceLink, MAX_PENDING_VOICE_LINKS, MAX_PENDING_VOICE_LINKS_PER_ENDPOINT,
    MAX_RELAYED_STRANGER_PENDING_VOICE_LINKS, MAX_STRANGER_PENDING_VOICE_LINKS,
    MAX_STRANGER_PENDING_VOICE_LINKS_PER_ADDRESS, MEMBER_VOICE_LINK_DEADLINE,
    STRANGER_VOICE_LINK_DEADLINE,
};
pub use app_stream::{
    APP_STREAM_PRIORITY, APP_STREAM_READ_TIMEOUT, AppFrameIoError, MAX_QUEUED_STREAMS,
    encode_app_frame_stream, read_app_frame,
};
pub use link::{
    MediaSend, VOICE_LINK_HANDSHAKE_TIMEOUT, VoiceLink, VoiceLinkAuthority, VoiceLinkControl,
    VoiceLinkError, VoiceLinkParticipant, accept_voice_link, dial_voice_link,
};
pub use memory::{
    MEMORY_VOICE_LINK_DATAGRAM_BYTES, MemoryVoiceLinkDialer, MemoryVoiceLinkListener,
    MemoryVoiceNetwork,
};
pub(crate) use transport::connection_stats;
pub use transport::{
    IrohVoiceLinkAcceptHandler, IrohVoiceLinkDialer, MAX_QUEUED_VOICE_DATAGRAMS,
    VOICE_DATAGRAM_BUFFER_BYTES, VoiceLinkDatagramError, VoiceLinkDialer, VoiceLinkFailure,
    VoiceLinkStats, VoiceLinkTransport, voice_queue_is_stale,
};
pub use video::{
    CAMERA_STREAM_PRIORITY, CONTROL_STREAM_PRIORITY, KEYFRAME_PRIORITY_RAISE,
    SOUND_STREAM_PRIORITY, VIDEO_FRAME_READ_TIMEOUT, VIDEO_STREAM_PRIORITY, VideoFrameIoError,
    VideoSend, VideoSendStream, read_video_frame, read_video_frame_body, read_video_frame_header,
    write_video_frame,
};

/// Most voice links one device holds: one to every other participant of a
/// call of 75 (P-VOICE-FORWARDERS), and one media forwarder.
pub const MAX_VOICE_LINKS: usize = 75;

/// Counts the voice links one device holds, dialed and accepted alike, and
/// (BE-01) the inbound links it admitted that are not open yet. Share one
/// per device between its dials, its router and its accepts.
#[derive(Clone, Debug, Default)]
pub struct VoiceLinkCapacity {
    held: Arc<AtomicUsize>,
    pending: Arc<Mutex<admission::PendingCounts>>,
}

impl VoiceLinkCapacity {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Links held now.
    #[must_use]
    pub fn held(&self) -> usize {
        self.held.load(Ordering::Acquire)
    }

    /// Takes a place for one more link, `None` at [`MAX_VOICE_LINKS`].
    fn try_acquire(&self) -> Option<VoiceLinkPermit> {
        self.held
            .fetch_update(Ordering::AcqRel, Ordering::Acquire, |held| {
                (held < MAX_VOICE_LINKS).then_some(held + 1)
            })
            .ok()?;
        Some(VoiceLinkPermit {
            held: Arc::clone(&self.held),
        })
    }
}

/// One link's place in its device's [`VoiceLinkCapacity`], given back when
/// the link is dropped.
struct VoiceLinkPermit {
    held: Arc<AtomicUsize>,
}

impl Drop for VoiceLinkPermit {
    fn drop(&mut self) {
        self.held.fetch_sub(1, Ordering::AcqRel);
    }
}

#[cfg(test)]
mod tests;
