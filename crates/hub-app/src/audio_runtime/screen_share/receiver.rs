//! Receiving one share's frames (`docs/design/screen-share.md`, "Loss and
//! lateness"): each link's reader, and the viewer's reorder buffer.
//!
//! A link's reader accepts the peer's frame streams and reads as many at
//! once as the peer may hold open, each within its read timeout. Most are a
//! share's sound, a few hundred bytes each; a frame past a small size first
//! takes room for its ciphertext from the link's read budget, so the bytes
//! held stay bounded however many keyframes arrive together. It opens each
//! frame with the link's video key, holding one whose key's grant has not
//! arrived yet, reads the signed frame inside and checks that its header
//! repeats what the sharer signed, then hands it to the hub. Anything else
//! is dropped: a reset stream, one past the size cap, a frame of another
//! share or a forgery.
//!
//! The viewer delivers frames in sequence order and at once: there is no
//! jitter buffer. It starts at a keyframe. A later keyframe jumps over
//! whatever is missing before it. A gap not filled within 300 ms skips to
//! the next keyframe, and the viewer asks the sharer for one; so does a
//! reorder buffer past its 8 MB bound. Frames that overtook a keyframe are
//! kept for it: a lost packet holds the keyframe's own stream back a round
//! trip, not the small frames sent after it.

use std::{
    collections::{BTreeMap, BTreeSet},
    sync::{Arc, Mutex, PoisonError},
    time::Duration,
};

use hub_core::{
    limits::{STREAM_MAX_UNI_STREAMS, VIDEO_FRAME_MAX_BYTES},
    video_media::{EncryptedVideoFrame, VideoFrameHeader},
};
use hub_net::{
    ScopedRecvStream,
    voice_link::{VIDEO_FRAME_READ_TIMEOUT, read_video_frame_body, read_video_frame_header},
};
use tokio::{
    sync::{OwnedSemaphorePermit, Semaphore, mpsc},
    task::{JoinHandle, JoinSet},
    time::{Instant, timeout},
};

use super::{
    carrier::StreamCarrier,
    frame::ShareFrame,
    keys::{Opened, VideoOpeners},
};

/// Frame streams one link reads at once, the peer's stream limit.
const MAX_READS: usize = STREAM_MAX_UNI_STREAMS as usize;
/// A frame of at most this much ciphertext reads without the read budget:
/// any frame of a share's sound, and a small video frame. All of the reads
/// together hold at most 2 MiB of them.
const SMALL_FRAME_BYTES: usize = 16 * 1024;
/// The most ciphertext of larger frames one link's reads hold at once:
/// sixteen of the largest frames. A frame that does not fit waits within its
/// read timeout for one ahead of it to finish.
const READ_BUDGET_BYTES: usize = 16 * VIDEO_FRAME_MAX_BYTES;
/// How long a gap in the sequence waits to be filled, at least: on a quick
/// path, or before the parent's round trip is known.
pub(super) const GAP_WAIT: Duration = Duration::from_millis(300);
/// The longest a gap waits, however slow the path: a stall past it is the
/// parent's, which the viewer's stall check repairs.
pub(super) const GAP_WAIT_MAX: Duration = Duration::from_secs(1);
/// A gap waits this many of the parent's round trips. A lost packet is
/// resent once QUIC calls it lost, about 9/8 of a round trip after it left,
/// and arrives half a round trip later; with a fixed 300 ms every loss on a
/// 300 ms path became a skip to the next keyframe.
const GAP_WAIT_ROUND_TRIPS: u32 = 2;
/// The most a viewer's reorder buffer holds.
const REORDER_MAX_BYTES: usize = 8 * 1024 * 1024;
/// How many of the newest frames are kept while a keyframe is awaited: what
/// can overtake it within [`GAP_WAIT_MAX`] at 60 frames a second.
const EARLY_FRAMES: usize = 64;
/// Frames one link may have waiting for the hub at once. Each link has its
/// own share, so a link that floods never takes the room another link's
/// frames need, and the hub's queue holds at most this many per link.
const LINK_INBOUND_FRAMES: usize = 64;

/// One frame a link's reader hands to its hub.
pub(super) struct InboundFrame {
    pub(super) serial: u64,
    pub(super) frame: Arc<ShareFrame>,
    /// The link's place in the hub's queue, given back when the hub drops
    /// the frame.
    _room: OwnedSemaphorePermit,
}

impl InboundFrame {
    /// `frame` as link `serial` hands it over, with a place of its own.
    #[cfg(test)]
    pub(super) fn for_test(serial: u64, frame: Arc<ShareFrame>) -> Self {
        Self {
            serial,
            frame,
            _room: Arc::new(Semaphore::new(1))
                .try_acquire_owned()
                .expect("a fresh place"),
        }
    }
}

/// Where the link numbered `serial` hands its frames to the hub: the hub's
/// queue, and the link's own share of it.
#[derive(Clone)]
pub(super) struct LinkInbound {
    serial: u64,
    queue: mpsc::UnboundedSender<InboundFrame>,
    room: Arc<Semaphore>,
}

impl LinkInbound {
    pub(super) fn new(serial: u64, queue: mpsc::UnboundedSender<InboundFrame>) -> Self {
        Self {
            serial,
            queue,
            room: Arc::new(Semaphore::new(LINK_INBOUND_FRAMES)),
        }
    }
}

#[derive(Clone, Copy)]
enum ReadEnd {
    Timeout,
    Incomplete,
    Dropped,
    Held,
    Opened,
}

/// Starts the reader of the link `inbound` names (see the module doc).
pub(super) fn spawn_reader(
    carrier: Arc<dyn StreamCarrier>,
    openers: Arc<Mutex<VideoOpeners>>,
    inbound: LinkInbound,
) -> JoinHandle<()> {
    tokio::spawn(async move {
        let mut reads = JoinSet::<ReadEnd>::new();
        let mut since = Instant::now();
        let (mut timed_out, mut incomplete, mut dropped, mut held, mut opened) =
            (0_u64, 0_u64, 0_u64, 0_u64, 0_u64);
        let budget = Arc::new(Semaphore::new(READ_BUDGET_BYTES));
        loop {
            tokio::select! {
                accepted = carrier.accept_frame_stream(), if reads.len() < MAX_READS => {
                    let Ok(mut stream) = accepted else {
                        break;
                    };
                    let openers = Arc::clone(&openers);
                    let inbound = inbound.clone();
                    let budget = Arc::clone(&budget);
                    reads.spawn(async move {
                        let frame = match read_frame(&mut stream, &budget).await {
                            Ok(frame) => frame,
                            Err(end) => return end,
                        };
                        let opened = openers
                            .lock()
                            .unwrap_or_else(PoisonError::into_inner)
                            .open(frame, Instant::now());
                        match opened {
                            Opened::Plaintext(header, plaintext) => {
                                deliver(header, plaintext, &inbound);
                                ReadEnd::Opened
                            }
                            Opened::Held => ReadEnd::Held,
                            Opened::Dropped => ReadEnd::Dropped,
                        }
                    });
                }
                Some(result) = reads.join_next(), if !reads.is_empty() => {
                    match result {
                        Ok(ReadEnd::Timeout) => timed_out += 1,
                        Ok(ReadEnd::Incomplete) | Err(_) => incomplete += 1,
                        Ok(ReadEnd::Dropped) => dropped += 1,
                        Ok(ReadEnd::Held) => held += 1,
                        Ok(ReadEnd::Opened) => opened += 1,
                    }
                    // Count failures before the viewer can observe a frame.
                    // Report once per link window, never log frame contents.
                    if since.elapsed() >= super::report::REPORT_EVERY {
                        if timed_out + incomplete + dropped + held > 0 {
                            tracing::info!(peer = %super::log::short_peer(carrier.peer().peer),
                                timed_out, incomplete, dropped, held, opened, "video: link frame reads");
                        }
                        (timed_out, incomplete, dropped, held, opened) = (0, 0, 0, 0, 0);
                        since = Instant::now();
                    }
                }
            }
        }
    })
}

/// Reads the one frame `stream` carries within its read timeout, a frame
/// past [`SMALL_FRAME_BYTES`] holding room for its ciphertext in `budget`
/// while its bytes are read. Keep expiry distinct from a failed read.
async fn read_frame(
    stream: &mut ScopedRecvStream,
    budget: &Arc<Semaphore>,
) -> Result<EncryptedVideoFrame, ReadEnd> {
    timeout(VIDEO_FRAME_READ_TIMEOUT, async {
        let header = read_video_frame_header(stream).await.ok()?;
        // The header checked it is at most `VIDEO_FRAME_MAX_BYTES`.
        let declared = header.ciphertext_len;
        let _room = if usize::try_from(declared).is_ok_and(|bytes| bytes > SMALL_FRAME_BYTES) {
            Some(Arc::clone(budget).acquire_many_owned(declared).await.ok()?)
        } else {
            None
        };
        read_video_frame_body(stream, header).await.ok()
    })
    .await
    .map_err(|_| ReadEnd::Timeout)?
    .ok_or(ReadEnd::Incomplete)
}

/// Reads one opened frame and hands it to the hub when its header repeats
/// what its sharer signed; drops it otherwise, or when the link's share of
/// the hub's queue is full.
pub(super) fn deliver(header: VideoFrameHeader, plaintext: Vec<u8>, inbound: &LinkInbound) {
    let Ok(frame) = ShareFrame::parse(plaintext) else {
        return;
    };
    if !header.matches(&frame.origin) || !frame.origin.track.is_known() {
        return;
    }
    let Ok(room) = Arc::clone(&inbound.room).try_acquire_owned() else {
        tracing::debug!("screen share: a received frame was dropped");
        return;
    };
    let _ = inbound.queue.send(InboundFrame {
        serial: inbound.serial,
        frame: Arc::new(frame),
        _room: room,
    });
}

/// What one step of the reorder buffer did.
#[derive(Default)]
pub(super) struct Reordered {
    /// The frames to decode now, in order.
    pub(super) ready: Vec<Arc<ShareFrame>>,
    /// Frames dropped to reach a keyframe.
    pub(super) skipped: u16,
    /// Frames that came after their turn, or twice.
    pub(super) late: u16,
    /// The viewer skips to a keyframe it has not got: ask the sharer.
    pub(super) wants_keyframe: bool,
}

/// A viewer's reorder buffer (see the module doc).
/// Inner-origin admission is independent of the hop's AEAD replay window.
/// One machine word retains recent out-of-order frames without an unbounded set.
#[derive(Default)]
pub(super) struct OriginWindow {
    highest: Option<u64>,
    seen: u64,
}
impl OriginWindow {
    /// `Some(true)` advances the origin; reordered fresh frames return false.
    pub(super) fn accept(&mut self, sequence: u64) -> Option<bool> {
        let Some(highest) = self.highest else {
            self.highest = Some(sequence);
            self.seen = 1;
            return Some(true);
        };
        if sequence > highest {
            let distance = sequence - highest;
            self.seen = if distance >= u64::from(u64::BITS) {
                1
            } else {
                (self.seen << distance) | 1
            };
            self.highest = Some(sequence);
            Some(true)
        } else {
            let distance = highest - sequence;
            if distance >= u64::from(u64::BITS) {
                return None;
            }
            let bit = 1u64 << distance;
            if self.seen & bit != 0 {
                return None;
            }
            self.seen |= bit;
            Some(false)
        }
    }
}

/// A viewer's reorder buffer (see the module doc). A frame decodes when it
/// is a keyframe or the frame its signed origin names as `depends_on` was
/// decoded, so dropping upper temporal layers leaves a clean chain.
pub(super) struct ReorderBuffer {
    max_bytes: usize,
    waiting_keyframe: bool,
    /// Frames behind a gap; while a keyframe is awaited, the newest
    /// [`EARLY_FRAMES`], which may yet decode from it.
    buffered: BTreeMap<u64, Arc<ShareFrame>>,
    bytes: usize,
    gap_since: Option<Instant>,
    /// How long a gap waits, from the parent's round trip.
    gap_wait: Duration,
    /// The sequences decoded since the last keyframe, pruned to a window.
    decoded: BTreeSet<u64>,
    newest: Option<u64>,
}

impl ReorderBuffer {
    /// Whether `sequence` is new here. However far ahead of the last decoded
    /// frame it is: a stream goes on numbering while this watch is hidden,
    /// skipped or cut off, and the keyframe that ends such a pause comes
    /// hundreds of frames later. What waits is bounded by bytes and by time.
    pub(super) fn admits(&self, sequence: u64) -> bool {
        !self.buffered.contains_key(&sequence)
    }
    pub(super) fn new() -> Self {
        Self {
            waiting_keyframe: true,
            max_bytes: REORDER_MAX_BYTES,
            buffered: BTreeMap::new(),
            bytes: 0,
            gap_since: None,
            gap_wait: GAP_WAIT,
            decoded: BTreeSet::new(),
            newest: None,
        }
    }

    /// Sizes the gap wait to the parent's round trip, `None` while it is
    /// unknown: [`GAP_WAIT_ROUND_TRIPS`] of it, within [`GAP_WAIT`] and
    /// [`GAP_WAIT_MAX`].
    pub(super) fn set_round_trip(&mut self, round_trip: Option<Duration>) {
        self.gap_wait = round_trip.map_or(GAP_WAIT, |round_trip| {
            round_trip
                .saturating_mul(GAP_WAIT_ROUND_TRIPS)
                .clamp(GAP_WAIT, GAP_WAIT_MAX)
        });
    }

    pub(super) fn set_limit(&mut self, bytes: usize) {
        self.max_bytes = bytes;
    }

    /// Forgets the encoding watched before: its frames, its decoded chain and
    /// the sequences it numbered. The next keyframe of the new encoding
    /// starts the watch again.
    pub(super) fn reset(&mut self) {
        self.waiting_keyframe = true;
        self.buffered.clear();
        self.bytes = 0;
        self.gap_since = None;
        self.decoded.clear();
        self.newest = None;
    }

    pub(super) fn waiting_for_keyframe(&self) -> bool {
        self.waiting_keyframe
    }

    /// When the current gap is given up, if one is open.
    pub(super) fn gap_deadline(&self) -> Option<Instant> {
        self.gap_since.map(|since| since + self.gap_wait)
    }

    pub(super) fn push(&mut self, frame: Arc<ShareFrame>, now: Instant) -> Reordered {
        let mut step = Reordered::default();
        let sequence = frame.sequence();
        if self
            .newest
            .is_some_and(|newest| sequence <= newest && self.decoded.contains(&sequence))
        {
            step.late = 1;
            return step;
        }
        if self.waiting_keyframe {
            if !frame.is_keyframe() {
                self.hold_early(frame, &mut step);
                return step;
            }
            self.jump_to_keyframe(&frame, &mut step);
        } else if frame.is_keyframe() && self.newest.is_none_or(|newest| sequence > newest) {
            self.jump_to_keyframe(&frame, &mut step);
        } else if self.newest.is_some_and(|newest| sequence <= newest)
            && (frame.is_keyframe() || !self.decoded.contains(&frame.origin.depends_on))
        {
            // Older than what was decoded and not decodable from it: a frame
            // a keyframe jumped over, or an older keyframe.
            step.late = 1;
        } else if frame.origin.depends_on == sequence
            || self.decoded.contains(&frame.origin.depends_on)
        {
            self.deliver(frame, &mut step);
            self.drain(&mut step);
        } else if self.buffered.contains_key(&sequence) {
            step.late = 1;
        } else {
            self.bytes = self.bytes.saturating_add(frame.len());
            self.buffered.insert(sequence, frame);
            if self.bytes > self.max_bytes {
                self.skip_to_keyframe(&mut step);
                return step;
            }
        }
        self.gap_since = if self.buffered.is_empty() {
            None
        } else {
            Some(self.gap_since.unwrap_or(now))
        };
        step
    }

    /// The gap was not filled in time: jumps to a keyframe already buffered,
    /// or waits for the next one.
    pub(super) fn expire_gap(&mut self) -> Reordered {
        let mut step = Reordered::default();
        self.gap_since = None;
        let keyframe = self
            .buffered
            .iter()
            .find(|(_, frame)| frame.is_keyframe())
            .map(|(sequence, _)| *sequence);
        match keyframe {
            Some(sequence) => {
                let frame = self.buffered.remove(&sequence).expect("the keyframe waits");
                self.bytes = self.buffered.values().map(|frame| frame.len()).sum();
                self.jump_to_keyframe(&frame, &mut step);
                if !self.buffered.is_empty() {
                    self.gap_since = Some(Instant::now());
                }
            }
            None => self.skip_to_keyframe(&mut step),
        }
        step
    }

    /// Drops everything waiting and waits for the next keyframe, as when the
    /// decoder could not take a frame.
    pub(super) fn skip_to_keyframe(&mut self, step: &mut Reordered) {
        let already_waiting = self.waiting_keyframe;
        self.count_given_up(step);
        self.buffered.clear();
        self.bytes = 0;
        self.gap_since = None;
        self.waiting_keyframe = true;
        step.wants_keyframe |= !already_waiting;
    }

    /// Starts again at `frame`: what waited before it is given up, and what
    /// overtook it decodes from it.
    fn jump_to_keyframe(&mut self, frame: &Arc<ShareFrame>, step: &mut Reordered) {
        let overtook = self.buffered.split_off(&frame.sequence());
        self.count_given_up(step);
        self.buffered = overtook;
        self.bytes = self.buffered.values().map(|frame| frame.len()).sum();
        self.gap_since = None;
        self.decoded.clear();
        self.waiting_keyframe = false;
        self.deliver(Arc::clone(frame), step);
        self.drain(step);
    }

    /// Counts what `buffered` holds now as skipped.
    fn count_given_up(&self, step: &mut Reordered) {
        let dropped = u16::try_from(self.buffered.len()).unwrap_or(u16::MAX);
        step.skipped = step.skipped.saturating_add(dropped);
    }

    /// Keeps a frame that came while a keyframe is awaited, the oldest giving
    /// way: the keyframe may still be on its way behind it. It counts as
    /// skipped once it is given up, not before: a share reads a skip as a
    /// viewer in trouble.
    fn hold_early(&mut self, frame: Arc<ShareFrame>, step: &mut Reordered) {
        self.bytes = self.bytes.saturating_add(frame.len());
        self.buffered.insert(frame.sequence(), frame);
        while self.buffered.len() > EARLY_FRAMES || self.bytes > self.max_bytes {
            let Some((_, oldest)) = self.buffered.pop_first() else {
                break;
            };
            self.bytes = self.bytes.saturating_sub(oldest.len());
            step.skipped = step.skipped.saturating_add(1);
        }
    }

    fn deliver(&mut self, frame: Arc<ShareFrame>, step: &mut Reordered) {
        let sequence = frame.sequence();
        self.newest = Some(self.newest.map_or(sequence, |newest| newest.max(sequence)));
        self.decoded.insert(sequence);
        if let Some(keep_from) = sequence.checked_sub(256) {
            self.decoded = self.decoded.split_off(&keep_from);
        }
        step.ready.push(frame);
    }

    fn drain(&mut self, step: &mut Reordered) {
        loop {
            let ready: Vec<u64> = self
                .buffered
                .iter()
                .filter(|(_, frame)| {
                    frame.origin.depends_on == frame.sequence()
                        || self.decoded.contains(&frame.origin.depends_on)
                })
                .map(|(sequence, _)| *sequence)
                .collect();
            if ready.is_empty() {
                return;
            }
            for sequence in ready {
                if let Some(frame) = self.buffered.remove(&sequence) {
                    self.bytes = self.bytes.saturating_sub(frame.len());
                    self.deliver(frame, step);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::{sync::Arc, time::Duration};

    use hub_core::{
        ids::{DeviceId, RoomChannelId, RoomId},
        video_media::{
            SignedVideoFrame, TrackKind, VideoFrameFlags, VideoFrameHeader, VideoFrameOrigin,
            video_payload_digest,
        },
        wire::{AudioCodecProfile, Ed25519Signature, WireVersion},
    };
    use tokio::{sync::mpsc, time::Instant};

    use super::{
        GAP_WAIT, GAP_WAIT_MAX, LINK_INBOUND_FRAMES, LinkInbound, ReorderBuffer, Reordered, deliver,
    };
    use crate::audio_runtime::screen_share::frame::ShareFrame;

    #[tokio::test(start_paused = true)]
    async fn a_stalled_read_and_a_reset_stream_leave_distinct_evidence() {
        let budget = Arc::new(tokio::sync::Semaphore::new(super::READ_BUDGET_BYTES));
        let (writer, reader) = tokio::io::duplex(64);
        let mut stream: hub_net::ScopedRecvStream = Box::pin(reader);
        assert!(matches!(
            super::read_frame(&mut stream, &budget).await,
            Err(super::ReadEnd::Timeout)
        ));
        drop(writer);
        assert!(matches!(
            super::read_frame(&mut stream, &budget).await,
            Err(super::ReadEnd::Incomplete)
        ));
    }

    /// Frame `sequence` of share 7, `len` payload bytes.
    fn frame(sequence: u64, keyframe: bool, len: usize) -> Arc<ShareFrame> {
        let payload = vec![0x42; len];
        let origin = VideoFrameOrigin {
            ext: Default::default(),
            version: WireVersion::new(),
            room_id: RoomId::from_bytes([1; 32]),
            channel_id: RoomChannelId::from_bytes([2; 32]),
            sharer_device_id: DeviceId::from_bytes([3; 32]),
            generation: 7,
            track: hub_core::video_media::TrackKind::SCREEN,
            encoding: 0,
            temporal: 0,
            sequence,
            depends_on: if keyframe {
                sequence
            } else {
                sequence.saturating_sub(1)
            },
            capture_timestamp_us: sequence,
            capture_unix_us: 1,
            flags: if keyframe {
                VideoFrameFlags::KEYFRAME
            } else {
                VideoFrameFlags::NONE
            },
            codec: AudioCodecProfile::H264_ANNEXB,
            payload_digest: video_payload_digest(&payload),
        };
        let signed = SignedVideoFrame {
            origin,
            signature: Ed25519Signature::from_bytes([9; 64]),
            payload,
        };
        Arc::new(ShareFrame::parse(signed.encode().unwrap()).unwrap())
    }

    fn small(sequence: u64, keyframe: bool) -> Arc<ShareFrame> {
        frame(sequence, keyframe, 16)
    }

    fn ready(step: &Reordered) -> Vec<u64> {
        step.ready.iter().map(|frame| frame.sequence()).collect()
    }

    /// A frame's opened header and plaintext, for [`deliver`].
    fn opened(track: TrackKind, sequence: u64) -> (VideoFrameHeader, Vec<u8>) {
        opened_codec(track, AudioCodecProfile::H264_ANNEXB, sequence)
    }

    fn opened_codec(
        track: TrackKind,
        codec: AudioCodecProfile,
        sequence: u64,
    ) -> (VideoFrameHeader, Vec<u8>) {
        let payload = vec![0x42; 16];
        let origin = VideoFrameOrigin {
            ext: Default::default(),
            version: WireVersion::new(),
            room_id: RoomId::from_bytes([1; 32]),
            channel_id: RoomChannelId::from_bytes([2; 32]),
            sharer_device_id: DeviceId::from_bytes([3; 32]),
            generation: 7,
            track,
            encoding: 0,
            temporal: 0,
            sequence,
            depends_on: sequence,
            capture_timestamp_us: sequence,
            capture_unix_us: 1,
            flags: VideoFrameFlags::KEYFRAME,
            codec,
            payload_digest: video_payload_digest(&payload),
        };
        let header = VideoFrameHeader {
            codec: origin.codec,
            flags: origin.flags,
            track: track.code(),
            encoding: origin.encoding,
            generation: origin.generation,
            key_epoch: 1,
            sequence,
            capture_timestamp_us: origin.capture_timestamp_us,
            ciphertext_len: 1,
        };
        let signed = SignedVideoFrame {
            origin,
            signature: Ed25519Signature::from_bytes([9; 64]),
            payload,
        };
        (header, signed.encode().unwrap())
    }

    #[test]
    fn a_frame_of_an_unknown_track_is_dropped() {
        let (queue, mut received) = mpsc::unbounded_channel();
        let inbound = LinkInbound::new(1, queue);
        let (header, plaintext) = opened(TrackKind::SCREEN, 1);
        deliver(header, plaintext, &inbound);
        assert!(received.try_recv().is_ok());
        let (header, plaintext) = opened(TrackKind::from_code(0x40).unwrap(), 2);
        deliver(header, plaintext, &inbound);
        assert!(received.try_recv().is_err());
    }

    #[test]
    fn a_flooding_link_fills_only_its_own_share_of_the_hubs_queue() {
        let (queue, mut received) = mpsc::unbounded_channel();
        let flooding = LinkInbound::new(1, queue.clone());
        let parent = LinkInbound::new(2, queue);
        for sequence in 0..=LINK_INBOUND_FRAMES as u64 {
            let (header, plaintext) = opened(TrackKind::SCREEN, sequence);
            deliver(header, plaintext, &flooding);
        }
        let (header, plaintext) = opened(TrackKind::SCREEN, 1_000);
        deliver(header, plaintext, &parent);
        let mut held = Vec::new();
        while let Ok(frame) = received.try_recv() {
            held.push(frame);
        }
        let serials = |serial| held.iter().filter(|frame| frame.serial == serial).count();
        assert_eq!(
            serials(1),
            LINK_INBOUND_FRAMES,
            "the flood stops at its share"
        );
        assert_eq!(serials(2), 1, "the parent's frame still gets in");
        // The hub done with a frame gives its place back.
        held.clear();
        let (header, plaintext) = opened(TrackKind::SCREEN, 2_000);
        deliver(header, plaintext, &flooding);
        assert_eq!(received.try_recv().map(|frame| frame.serial).ok(), Some(1));
    }

    #[test]
    fn the_link_reader_keeps_a_frame_of_a_codec_it_does_not_know() {
        let (queue, mut received) = mpsc::unbounded_channel();
        let inbound = LinkInbound::new(1, queue);
        let future = AudioCodecProfile::from_code(77).unwrap();
        let (header, plaintext) = opened_codec(TrackKind::CAMERA, future, 1);
        deliver(header, plaintext, &inbound);
        let frame = received.try_recv().expect("the relay takes the frame");
        assert_eq!(frame.frame.origin.codec, future);
    }

    #[test]
    fn a_viewer_starts_at_a_keyframe_and_delivers_in_order() {
        let now = Instant::now();
        let mut buffer = ReorderBuffer::new();
        let step = buffer.push(small(1, false), now);
        assert!(ready(&step).is_empty());
        let step = buffer.push(small(2, true), now);
        assert_eq!(ready(&step), [2]);
        assert_eq!(step.skipped, 1, "given up for the keyframe after it");
        assert_eq!(ready(&buffer.push(small(3, false), now)), [3]);
        assert_eq!(ready(&buffer.push(small(4, false), now)), [4]);
        assert_eq!(buffer.gap_deadline(), None);
    }

    /// A stable 300 ms round trip waits 600 ms for a lost frame's resend;
    /// a quick path keeps 300 ms and a very slow one stops at a second.
    #[test]
    fn the_gap_wait_follows_the_parents_round_trip() {
        let now = Instant::now();
        let mut buffer = ReorderBuffer::new();
        assert_eq!(ready(&buffer.push(small(10, true), now)), [10]);
        assert!(ready(&buffer.push(small(12, false), now)).is_empty());
        assert_eq!(buffer.gap_deadline(), Some(now + GAP_WAIT));
        buffer.set_round_trip(Some(Duration::from_millis(300)));
        assert_eq!(
            buffer.gap_deadline(),
            Some(now + Duration::from_millis(600))
        );
        buffer.set_round_trip(Some(Duration::from_millis(20)));
        assert_eq!(buffer.gap_deadline(), Some(now + GAP_WAIT));
        buffer.set_round_trip(Some(Duration::from_secs(2)));
        assert_eq!(buffer.gap_deadline(), Some(now + GAP_WAIT_MAX));
        buffer.set_round_trip(None);
        assert_eq!(buffer.gap_deadline(), Some(now + GAP_WAIT));
        // A new encoding keeps the path's wait.
        buffer.set_round_trip(Some(Duration::from_millis(300)));
        buffer.reset();
        assert_eq!(ready(&buffer.push(small(20, true), now)), [20]);
        assert!(ready(&buffer.push(small(22, false), now)).is_empty());
        assert_eq!(
            buffer.gap_deadline(),
            Some(now + Duration::from_millis(600))
        );
    }

    #[test]
    fn a_gap_waits_then_skips_to_the_next_keyframe() {
        let now = Instant::now();
        let mut buffer = ReorderBuffer::new();
        assert_eq!(ready(&buffer.push(small(10, true), now)), [10]);
        assert_eq!(ready(&buffer.push(small(11, false), now)), [11]);
        // 13 waits for 12, which fills the gap in time.
        assert!(ready(&buffer.push(small(13, false), now)).is_empty());
        assert_eq!(buffer.gap_deadline(), Some(now + GAP_WAIT));
        assert_eq!(ready(&buffer.push(small(12, false), now)), [12, 13]);
        assert_eq!(buffer.gap_deadline(), None);

        // 15 waits for 14, which never comes: skip to the next keyframe.
        assert!(ready(&buffer.push(small(15, false), now)).is_empty());
        let expired = buffer.expire_gap();
        assert!(expired.ready.is_empty());
        assert!(expired.wants_keyframe);
        assert_eq!(expired.skipped, 1);
        assert!(ready(&buffer.push(small(16, false), now)).is_empty());
        let step = buffer.push(small(17, true), now);
        assert_eq!(ready(&step), [17]);
        assert_eq!(step.skipped, 1);
        assert_eq!(ready(&buffer.push(small(18, false), now)), [18]);
    }

    #[test]
    fn a_later_keyframe_jumps_over_what_is_missing() {
        let now = Instant::now();
        let mut buffer = ReorderBuffer::new();
        assert_eq!(ready(&buffer.push(small(1, true), now)), [1]);
        assert!(ready(&buffer.push(small(3, false), now)).is_empty());
        let step = buffer.push(small(5, true), now);
        assert_eq!(ready(&step), [5]);
        assert_eq!(step.skipped, 1);
        assert_eq!(buffer.gap_deadline(), None);
    }

    /// The small frames behind a large keyframe can finish before it. They
    /// need it and nothing else, so none of them is lost to it.
    #[test]
    fn frames_that_overtook_a_keyframe_decode_from_it() {
        let now = Instant::now();
        let mut buffer = ReorderBuffer::new();
        assert_eq!(ready(&buffer.push(small(1, true), now)), [1]);
        // Frame 5 is the keyframe still on its way; 3 is left of what it
        // supersedes.
        for sequence in [3, 6, 7] {
            assert!(ready(&buffer.push(small(sequence, false), now)).is_empty());
        }
        let step = buffer.push(small(5, true), now);
        assert_eq!(ready(&step), [5, 6, 7]);
        assert_eq!(step.skipped, 1, "only what came before the keyframe");
        assert_eq!(buffer.gap_deadline(), None);
        assert_eq!(ready(&buffer.push(small(8, false), now)), [8]);
    }

    /// The same while the viewer waits for the keyframe it asked for, where
    /// losing them opened the next gap and asked for the next keyframe.
    #[test]
    fn frames_that_overtook_an_awaited_keyframe_decode_from_it() {
        let now = Instant::now();
        let mut buffer = ReorderBuffer::new();
        assert_eq!(ready(&buffer.push(small(1, true), now)), [1]);
        assert!(ready(&buffer.push(small(3, false), now)).is_empty());
        assert!(buffer.expire_gap().wants_keyframe);
        for sequence in [4, 6, 7, 9] {
            let step = buffer.push(small(sequence, false), now);
            assert!(step.ready.is_empty());
            assert_eq!(step.skipped, 0, "it may still decode");
        }
        assert_eq!(buffer.gap_deadline(), None, "no gap runs while it waits");
        let later = now + Duration::from_millis(50);
        let step = buffer.push(small(5, true), later);
        assert_eq!(ready(&step), [5, 6, 7]);
        assert_eq!(step.skipped, 1, "only 4 was lost");
        // 9 waits for 8 as behind any gap, from now on.
        assert_eq!(buffer.gap_deadline(), Some(later + GAP_WAIT));
        assert_eq!(ready(&buffer.push(small(8, false), later)), [8, 9]);
    }

    #[test]
    fn what_waits_for_a_keyframe_stays_bounded() {
        let now = Instant::now();
        let mut buffer = ReorderBuffer::new();
        let mut skipped = 0;
        for sequence in 1..1_000 {
            skipped += usize::from(buffer.push(small(sequence, false), now).skipped);
        }
        assert_eq!(buffer.buffered.len(), super::EARLY_FRAMES);
        assert_eq!(skipped, 999 - super::EARLY_FRAMES, "each one given up");
        buffer.set_limit(2 * 1024 * 1024);
        for sequence in 1_000..1_010 {
            buffer.push(frame(sequence, false, 1024 * 1024), now);
            assert!(buffer.bytes <= 2 * 1024 * 1024);
        }
    }

    /// A stream goes on numbering its frames while a watch gets none of them.
    #[test]
    fn a_frame_far_ahead_of_the_last_decoded_one_is_let_in() {
        let now = Instant::now();
        let mut buffer = ReorderBuffer::new();
        assert_eq!(ready(&buffer.push(small(1, true), now)), [1]);
        buffer.skip_to_keyframe(&mut Reordered::default());
        assert!(buffer.admits(258));
        assert!(buffer.admits(100_000));
        assert_eq!(ready(&buffer.push(small(100_000, true), now)), [100_000]);
        assert_eq!(ready(&buffer.push(small(100_001, false), now)), [100_001]);
    }

    #[test]
    fn late_and_duplicate_frames_are_dropped() {
        let now = Instant::now();
        let mut buffer = ReorderBuffer::new();
        assert_eq!(ready(&buffer.push(small(1, true), now)), [1]);
        assert_eq!(buffer.push(small(1, true), now).late, 1);
        assert!(ready(&buffer.push(small(3, false), now)).is_empty());
        assert_eq!(buffer.push(small(3, false), now).late, 1);
        assert_eq!(ready(&buffer.push(small(2, false), now)), [2, 3]);
        assert_eq!(buffer.push(small(2, false), now).late, 1);
    }

    #[test]
    fn frames_older_than_a_just_installed_keyframe_are_late_not_buffered() {
        let now = Instant::now();
        let mut buffer = ReorderBuffer::new();
        assert_eq!(ready(&buffer.push(small(1, true), now)), [1]);
        assert!(ready(&buffer.push(small(3, false), now)).is_empty());
        assert_eq!(ready(&buffer.push(small(100, true), now)), [100]);
        // Frames the keyframe jumped over arrive after it: late, no gap opens.
        let step = buffer.push(small(99, false), now);
        assert!(step.ready.is_empty());
        assert_eq!(step.late, 1);
        assert_eq!(buffer.gap_deadline(), None);
        // An older keyframe is never delivered after the newer one.
        let step = buffer.push(small(98, true), now);
        assert!(step.ready.is_empty());
        assert_eq!(step.late, 1);
        assert_eq!(ready(&buffer.push(small(101, false), now)), [101]);
        assert_eq!(buffer.gap_deadline(), None);
    }

    #[test]
    fn a_reorder_buffer_past_its_bound_skips_to_a_keyframe() {
        let now = Instant::now();
        let mut buffer = ReorderBuffer::new();
        assert_eq!(ready(&buffer.push(small(1, true), now)), [1]);
        let mut wants_keyframe = false;
        // Frame 2 never comes; 3 and on, a mebibyte each, pile up.
        for sequence in 3..=12 {
            let step = buffer.push(frame(sequence, false, 1024 * 1024), now);
            assert!(step.ready.is_empty());
            wants_keyframe |= step.wants_keyframe;
        }
        assert!(wants_keyframe, "eight mebibytes waiting skip to a keyframe");
        assert_eq!(ready(&buffer.push(small(20, true), now)), [20]);
    }
    /// Frame `sequence` with its own temporal layer and dependency.
    fn temporal_frame(
        sequence: u64,
        temporal: u8,
        depends_on: u64,
        keyframe: bool,
    ) -> Arc<ShareFrame> {
        let payload = vec![0x42; 16];
        let origin = VideoFrameOrigin {
            ext: Default::default(),
            version: WireVersion::new(),
            room_id: RoomId::from_bytes([1; 32]),
            channel_id: RoomChannelId::from_bytes([2; 32]),
            sharer_device_id: DeviceId::from_bytes([3; 32]),
            generation: 7,
            track: TrackKind::SCREEN,
            encoding: 0,
            temporal,
            sequence,
            depends_on,
            capture_timestamp_us: sequence,
            capture_unix_us: 1,
            flags: if keyframe {
                VideoFrameFlags::KEYFRAME
            } else {
                VideoFrameFlags::NONE
            },
            codec: AudioCodecProfile::H264_ANNEXB,
            payload_digest: video_payload_digest(&payload),
        };
        let signed = SignedVideoFrame {
            origin,
            signature: Ed25519Signature::from_bytes([9; 64]),
            payload,
        };
        Arc::new(ShareFrame::parse(signed.encode().unwrap()).unwrap())
    }

    #[test]
    fn a_t0_only_viewer_decodes_a_clean_chain() {
        let now = Instant::now();
        let mut buffer = ReorderBuffer::new();
        // L1T2: each T0 frame depends on the previous T0 frame.
        assert_eq!(ready(&buffer.push(temporal_frame(0, 0, 0, true), now)), [0]);
        assert_eq!(
            ready(&buffer.push(temporal_frame(2, 0, 0, false), now)),
            [2]
        );
        assert_eq!(
            ready(&buffer.push(temporal_frame(4, 0, 2, false), now)),
            [4]
        );
        assert_eq!(
            ready(&buffer.push(temporal_frame(6, 0, 4, false), now)),
            [6]
        );
    }

    #[test]
    fn a_missing_base_frame_asks_for_one_keyframe() {
        let now = Instant::now();
        let mut buffer = ReorderBuffer::new();
        assert_eq!(ready(&buffer.push(small(0, true), now)), [0]);
        // Frame 2 never came; 4 depends on it.
        let step = buffer.push(temporal_frame(4, 0, 2, false), now);
        assert!(step.ready.is_empty());
        let first = buffer.expire_gap();
        assert!(first.wants_keyframe);
        let second = buffer.expire_gap();
        assert!(!second.wants_keyframe);
    }

    #[test]
    fn camera_reorder_overflow_discards_the_gap_until_a_new_keyframe() {
        let mut buffer = ReorderBuffer::new();
        buffer.set_limit(2 * 1024 * 1024);
        let now = Instant::now();
        assert_eq!(ready(&buffer.push(small(0, true), now)), [0]);
        buffer.push(frame(2, false, 1_100_000), now);
        let overflow = buffer.push(frame(3, false, 1_100_000), now);
        assert!(overflow.wants_keyframe);
        assert!(buffer.buffered.is_empty());
        assert!(ready(&buffer.push(small(4, false), now)).is_empty());
        assert_eq!(ready(&buffer.push(small(5, true), now)), [5]);
    }
}
