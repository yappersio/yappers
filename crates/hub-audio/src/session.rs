//! Multi-party live media stages.
//!
//! One [`VoiceSender`] runs capture processing and a single Opus encode per
//! 20 ms frame for every link of a voice session; the caller wraps the one
//! [`EncodedVoiceFrame`] per recipient with that link's binding and key. One
//! [`VoiceReceiver`] per remote sender buffers and decodes that sender's
//! frames, and [`crate::VoiceMixer`] sums the receivers' output into one
//! playback frame. Nothing here knows about networks or keys.

use std::collections::{BTreeMap, VecDeque};

use crate::{
    Adaptation, AdaptationError, AudioChannels, DecodedPlayout, EncoderSettings,
    FLAG_DISCONTINUOUS, FLAG_FEC, FRAME_SAMPLES_PER_CHANNEL, FRAME_TIMESTAMP_STEP_US,
    INITIAL_BITRATE_BPS, JitterPush, LiveCodecError, LiveEncoder, LivePlayoutEngine,
    LivePlayoutError, MAX_BITRATE_BPS, MIN_BITRATE_BPS, MediaBinding, MediaDatagram,
    OpusFrameAssembler, PROCESSING_BLOCK_SAMPLES, PlayoutSource, ReceiverReport, SAMPLE_RATE_HZ,
    VoiceProcessingConfig, VoiceProcessingError, VoiceProcessor, live_codec::DTX_PACKET_MAX_BYTES,
    pcm16_to_float,
};

/// Frames a link stays dropped from sending the first time it is exhausted
/// at the bitrate floor, 10 seconds; every further drop doubles the wait.
pub const DROPPED_LINK_RETRY_FRAMES: u64 = 500;
/// Longest wait before a dropped link is tried again, 160 seconds.
const MAX_DROPPED_LINK_RETRY_FRAMES: u64 = 16 * DROPPED_LINK_RETRY_FRAMES;
/// Pending 10 ms far-end reference blocks the echo canceller may lag behind
/// playout by, 160 ms.
const RENDER_FIFO_BLOCKS: usize = 16;

/// One link of a voice session as the media stages see it: an opaque key
/// the caller assigns and never reuses within the session.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct VoiceLinkId(u64);

impl VoiceLinkId {
    #[must_use]
    pub const fn new(value: u64) -> Self {
        Self(value)
    }
}

/// The encoder bitrate range of a voice session. Adaptation never leaves it,
/// and `min_bps` is the floor a slow link may pull everyone down to.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct VoiceBitrate {
    pub initial_bps: u32,
    pub min_bps: u32,
    pub max_bps: u32,
}

impl VoiceBitrate {
    pub fn validate(self) -> Result<(), AdaptationError> {
        if self.min_bps < MIN_BITRATE_BPS
            || self.max_bps > MAX_BITRATE_BPS
            || self.min_bps > self.initial_bps
            || self.initial_bps > self.max_bps
        {
            return Err(AdaptationError::InvalidProfile);
        }
        Ok(())
    }
}

impl Default for VoiceBitrate {
    fn default() -> Self {
        Self {
            initial_bps: INITIAL_BITRATE_BPS,
            min_bps: MIN_BITRATE_BPS,
            max_bps: MAX_BITRATE_BPS,
        }
    }
}

/// One link an [`EncodedVoiceFrame`] goes to, with the HAU1 flags of that
/// link's copy.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct VoiceRecipient {
    pub link: VoiceLinkId,
    pub flags: u16,
}

/// One encoded 20 ms frame and every link it is sent to.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct EncodedVoiceFrame {
    pub sequence: u64,
    pub capture_timestamp_us: u64,
    pub payload: Vec<u8>,
    pub recipients: Vec<VoiceRecipient>,
}

impl EncodedVoiceFrame {
    /// The HAU1 frame for one recipient under that link's binding.
    #[must_use]
    pub fn datagram(&self, recipient: VoiceRecipient, binding: MediaBinding) -> MediaDatagram {
        MediaDatagram {
            binding,
            flags: recipient.flags,
            sequence: self.sequence,
            capture_timestamp_us: self.capture_timestamp_us,
            payload: self.payload.clone(),
        }
    }
}

/// The sending half of a voice session: capture processing with the
/// playback mix as echo reference, then one Opus encode per frame with
/// discontinuous transmission on, shared by every link.
///
/// Sequence numbers follow the capture clock, one per 20 ms whether or not
/// the frame is sent, so a receiver can tell a pause from loss. Frames left
/// to discontinuous transmission are not sent, and the first frame after
/// any pause (DTX, mute, dropped capture) carries [`FLAG_DISCONTINUOUS`].
///
/// Each link's receiver reports drive that link's own adaptation, and the
/// shared encoder follows the worst link still sending. A link congested
/// with its bitrate already at the floor is dropped from sending while
/// another link remains, so it cannot drag the rest below the floor, and is
/// tried again at the floor after [`DROPPED_LINK_RETRY_FRAMES`], doubling
/// each time it fails.
pub struct VoiceSender {
    capture: CaptureProcessing,
    encoder: LiveEncoder,
    bitrate: VoiceBitrate,
    links: BTreeMap<VoiceLinkId, SenderLink>,
    last_frame: Option<(u64, u64)>,
    suppressed: bool,
}

struct SenderLink {
    transport_epoch: u32,
    adaptation: Adaptation,
    dropped_until: Option<u64>,
    retry_frames: u64,
}

impl SenderLink {
    /// This link's copy of the frame at `sequence`, or `None` while the link
    /// is dropped. The first frame after a drop marks the discontinuity.
    fn recipient(
        &mut self,
        link: VoiceLinkId,
        sequence: u64,
        flags: u16,
    ) -> Option<VoiceRecipient> {
        let mut flags = flags;
        if let Some(until) = self.dropped_until {
            if sequence < until {
                return None;
            }
            self.dropped_until = None;
            flags |= FLAG_DISCONTINUOUS;
        }
        Some(VoiceRecipient { link, flags })
    }
}

impl VoiceSender {
    pub fn new(
        processing: VoiceProcessingConfig,
        bitrate: VoiceBitrate,
    ) -> Result<Self, VoiceMediaError> {
        bitrate.validate()?;
        let settings = EncoderSettings {
            bitrate_bps: bitrate.initial_bps,
            fec: false,
            packet_loss_percent: 0,
        };
        Ok(Self {
            capture: CaptureProcessing::new(processing)?,
            encoder: LiveEncoder::new(settings)?,
            bitrate,
            links: BTreeMap::new(),
            last_frame: None,
            suppressed: false,
        })
    }

    /// Starts sending to `link`. Its adaptation starts at the current shared
    /// bitrate, so a joining link never raises or lowers it by itself.
    pub fn add_link(
        &mut self,
        link: VoiceLinkId,
        transport_epoch: u32,
    ) -> Result<(), VoiceMediaError> {
        if self.links.contains_key(&link) {
            return Err(VoiceMediaError::DuplicateLink);
        }
        let adaptation = Adaptation::negotiated(
            transport_epoch,
            self.encoder.settings().bitrate_bps,
            self.bitrate.min_bps,
            self.bitrate.max_bps,
        )?;
        self.links.insert(
            link,
            SenderLink {
                transport_epoch,
                adaptation,
                dropped_until: None,
                retry_frames: DROPPED_LINK_RETRY_FRAMES,
            },
        );
        Ok(())
    }

    /// Stops sending to `link`; a slow link leaving frees the shared bitrate.
    /// Links dropped for being slow resume with the next frame once no other
    /// link is left for them to drag.
    pub fn remove_link(&mut self, link: VoiceLinkId) -> Result<(), VoiceMediaError> {
        self.links
            .remove(&link)
            .ok_or(VoiceMediaError::UnknownLink)?;
        if self
            .links
            .values()
            .all(|state| state.dropped_until.is_some())
        {
            for state in self.links.values_mut() {
                state.dropped_until = Some(0);
            }
        }
        self.apply_shared_settings()
    }

    /// Queues the playback mix about to reach the speaker as the echo
    /// canceller's far-end reference for the next capture frames. Anything
    /// but one 20 ms frame is ignored: a malformed mix is a playback
    /// problem, not a capture one.
    pub fn feed_render(&mut self, playback: &[i16]) {
        self.capture.feed_render(playback);
    }

    /// Processes and encodes one 20 ms capture frame for every link still
    /// sending. Returns `None` for a frame left to discontinuous
    /// transmission; the sequence advances either way.
    pub fn encode(
        &mut self,
        pcm: &[i16],
        capture_timestamp_us: u64,
        discontinuous: bool,
    ) -> Result<Option<EncodedVoiceFrame>, VoiceMediaError> {
        if capture_timestamp_us == 0 {
            return Err(VoiceMediaError::CaptureTimestamp);
        }
        let processed = self.capture.process(pcm)?;
        let (sequence, gap) = self.next_sequence(capture_timestamp_us)?;
        self.last_frame = Some((sequence, capture_timestamp_us));
        let payload = self.encoder.encode(&processed)?;
        if payload.len() <= DTX_PACKET_MAX_BYTES {
            self.suppressed = true;
            return Ok(None);
        }

        let mut flags = if self.encoder.settings().fec {
            FLAG_FEC
        } else {
            0
        };
        if discontinuous || gap || self.suppressed {
            flags |= FLAG_DISCONTINUOUS;
        }
        self.suppressed = false;
        let dropped_before = self.dropped_links();
        let recipients = self
            .links
            .iter_mut()
            .filter_map(|(link, state)| state.recipient(*link, sequence, flags))
            .collect();
        if self.dropped_links() != dropped_before {
            self.apply_shared_settings()?;
        }
        Ok(Some(EncodedVoiceFrame {
            sequence,
            capture_timestamp_us,
            payload,
            recipients,
        }))
    }

    /// Applies one link's receiver report to that link's adaptation and the
    /// shared encoder settings.
    pub fn apply_receiver_report(
        &mut self,
        link: VoiceLinkId,
        report: ReceiverReport,
    ) -> Result<(), VoiceMediaError> {
        let others_sending = self
            .links
            .iter()
            .any(|(other, state)| *other != link && state.dropped_until.is_none());
        let next_sequence = self
            .last_frame
            .map_or(1, |(sequence, _)| sequence.saturating_add(1));
        let bitrate = self.bitrate;
        let state = self
            .links
            .get_mut(&link)
            .ok_or(VoiceMediaError::UnknownLink)?;
        state.adaptation.update(report)?;
        if state.dropped_until.is_none() && state.adaptation.is_exhausted() && others_sending {
            state.dropped_until = Some(next_sequence.saturating_add(state.retry_frames));
            state.retry_frames = state
                .retry_frames
                .saturating_mul(2)
                .min(MAX_DROPPED_LINK_RETRY_FRAMES);
            state.adaptation = Adaptation::negotiated(
                state.transport_epoch,
                bitrate.min_bps,
                bitrate.min_bps,
                bitrate.max_bps,
            )?;
        }
        self.apply_shared_settings()
    }

    /// Whether frames currently go to `link`.
    #[must_use]
    pub fn is_sending_to(&self, link: VoiceLinkId) -> bool {
        self.links
            .get(&link)
            .is_some_and(|state| state.dropped_until.is_none())
    }

    #[must_use]
    pub const fn encoder_settings(&self) -> EncoderSettings {
        self.encoder.settings()
    }

    /// The sequence of the frame captured at `capture_timestamp_us` and
    /// whether frames were skipped since the previous one: a pause, a
    /// dropped capture frame or a capture clock that went backwards.
    fn next_sequence(&self, capture_timestamp_us: u64) -> Result<(u64, bool), VoiceMediaError> {
        let Some((sequence, previous_us)) = self.last_frame else {
            return Ok((1, false));
        };
        let elapsed_frames = capture_timestamp_us
            .checked_sub(previous_us)
            .map_or(0, |elapsed| {
                elapsed.saturating_add(FRAME_TIMESTAMP_STEP_US / 2) / FRAME_TIMESTAMP_STEP_US
            });
        let step = elapsed_frames.max(1);
        let next = sequence
            .checked_add(step)
            .ok_or(VoiceMediaError::SequenceExhausted)?;
        Ok((next, elapsed_frames != 1))
    }

    fn dropped_links(&self) -> usize {
        self.links
            .values()
            .filter(|state| state.dropped_until.is_some())
            .count()
    }

    /// Follows the worst link still sending: its lowest bitrate, its highest
    /// expected loss and forward error correction if any link needs it.
    /// Keeps the current settings when no link is sending.
    fn apply_shared_settings(&mut self) -> Result<(), VoiceMediaError> {
        let mut sending = self
            .links
            .values()
            .filter(|state| state.dropped_until.is_none())
            .map(|state| state.adaptation.settings());
        let Some(first) = sending.next() else {
            return Ok(());
        };
        let settings = sending.fold(first, |shared, link| EncoderSettings {
            bitrate_bps: shared.bitrate_bps.min(link.bitrate_bps),
            fec: shared.fec || link.fec,
            packet_loss_percent: shared.packet_loss_percent.max(link.packet_loss_percent),
        });
        if settings != self.encoder.settings() {
            self.encoder.apply_settings(settings)?;
        }
        Ok(())
    }
}

/// The receiving half of a voice session for one remote sender: its own
/// jitter buffer and decoder with forward error correction and loss
/// concealment. A pause in the sender's transmission fades out through a
/// concealed underrun, then plays as silence; neither is counted as loss nor
/// reported.
pub struct VoiceReceiver {
    binding: MediaBinding,
    playout: LivePlayoutEngine,
    report_received: u16,
    report_lost: u16,
    report_late: u16,
    report_highest_sequence: u64,
}

impl VoiceReceiver {
    pub fn new(binding: MediaBinding) -> Result<Self, VoiceMediaError> {
        binding.validate()?;
        Ok(Self {
            binding,
            playout: LivePlayoutEngine::new(binding)?,
            report_received: 0,
            report_lost: 0,
            report_late: 0,
            report_highest_sequence: 0,
        })
    }

    pub fn ingest(
        &mut self,
        frame: MediaDatagram,
        arrival_timestamp_us: u64,
    ) -> Result<JitterPush, VoiceMediaError> {
        let push = self.playout.push_at(frame, arrival_timestamp_us)?;
        if push == JitterPush::Late {
            self.report_late = self.report_late.saturating_add(1);
        }
        Ok(push)
    }

    pub fn playout(&mut self) -> Result<DecodedPlayout, VoiceMediaError> {
        let playout = self.playout.pop()?;
        if let DecodedPlayout::Frame {
            sequence, source, ..
        } = &playout
        {
            self.count_playout(*sequence, *source);
        }
        Ok(playout)
    }

    /// Counts one tick into the next report: a merged tick played two
    /// received frames, and a concealed underrun none of the sender's.
    fn count_playout(&mut self, sequence: u64, source: PlayoutSource) {
        let (received, lost) = match source {
            PlayoutSource::Packet => (1, 0),
            PlayoutSource::Merged => (2, 0),
            PlayoutSource::ForwardErrorCorrection | PlayoutSource::PacketLossConcealment => (0, 1),
            PlayoutSource::UnderrunConcealment => return,
        };
        self.report_highest_sequence = self.report_highest_sequence.max(sequence);
        let observed = self.report_received.saturating_add(self.report_lost);
        let room = crate::RECEIVER_REPORT_MAX_FRAMES.saturating_sub(observed);
        let received = received.min(room);
        self.report_received += received;
        self.report_lost += lost.min(room - received);
    }

    /// The report of the frames played since the last one, or `None` when
    /// nothing played. Send pressure and round-trip time are the sender's
    /// own observations and stay zero here.
    pub fn take_receiver_report(&mut self) -> Option<ReceiverReport> {
        let observed = self.report_received.saturating_add(self.report_lost);
        if observed == 0 || self.report_highest_sequence == 0 {
            return None;
        }
        let report = ReceiverReport {
            transport_epoch: self.binding.transport_epoch,
            highest_sequence: self.report_highest_sequence,
            received_frames: self.report_received,
            lost_frames: self.report_lost,
            late_frames: self.report_late.min(observed),
            jitter_ms: u16::try_from(self.playout.interarrival_jitter_us().div_ceil(1_000))
                .unwrap_or(u16::MAX)
                .min(crate::RECEIVER_REPORT_MAX_JITTER_MS),
            queue_frames: u8::try_from(self.playout.queued_frames()).unwrap_or(u8::MAX),
            send_pressure_drops: 0,
            rtt_ms: 0,
            interval_ms: crate::RECEIVER_REPORT_INTERVAL_MS,
        };
        self.report_received = 0;
        self.report_lost = 0;
        self.report_late = 0;
        Some(report)
    }
}

/// Echo cancellation, noise suppression, AGC2 and high-pass processing for
/// the capture path, plus the 10 ms far-end reference blocks it needs ahead
/// of each capture block.
struct CaptureProcessing {
    processor: VoiceProcessor,
    assembler: OpusFrameAssembler,
    render_fifo: VecDeque<[f32; PROCESSING_BLOCK_SAMPLES]>,
}

impl CaptureProcessing {
    fn new(config: VoiceProcessingConfig) -> Result<Self, VoiceProcessingError> {
        Ok(Self {
            processor: VoiceProcessor::new(config, SAMPLE_RATE_HZ, AudioChannels::Mono)?,
            assembler: OpusFrameAssembler::new(),
            render_fifo: VecDeque::with_capacity(RENDER_FIFO_BLOCKS),
        })
    }

    fn feed_render(&mut self, pcm: &[i16]) {
        if pcm.len() != FRAME_SAMPLES_PER_CHANNEL {
            return;
        }
        for half in pcm.chunks_exact(PROCESSING_BLOCK_SAMPLES) {
            if self.render_fifo.len() == RENDER_FIFO_BLOCKS {
                self.render_fifo.pop_front();
            }
            self.render_fifo.push_back(to_float_block(half));
        }
    }

    /// Processes one 20 ms capture frame as its two 10 ms blocks, each after
    /// its far-end reference block (silence when playback queued none).
    fn process(
        &mut self,
        pcm: &[i16],
    ) -> Result<[i16; FRAME_SAMPLES_PER_CHANNEL], VoiceProcessingError> {
        if pcm.len() != FRAME_SAMPLES_PER_CHANNEL {
            return Err(VoiceProcessingError::BlockLength {
                expected: FRAME_SAMPLES_PER_CHANNEL,
                actual: pcm.len(),
            });
        }
        let mut frame = None;
        for half in pcm.chunks_exact(PROCESSING_BLOCK_SAMPLES) {
            let render = self
                .render_fifo
                .pop_front()
                .unwrap_or([0.0; PROCESSING_BLOCK_SAMPLES]);
            let mut block = to_float_block(half);
            self.processor.process_render_10ms(&render)?;
            self.processor.process_capture_10ms(&mut block)?;
            frame = self.assembler.push_block(&block)?;
        }
        Ok(frame.unwrap_or([0; FRAME_SAMPLES_PER_CHANNEL]))
    }
}

fn to_float_block(pcm: &[i16]) -> [f32; PROCESSING_BLOCK_SAMPLES] {
    let mut block = [0.0_f32; PROCESSING_BLOCK_SAMPLES];
    for (dest, &sample) in block.iter_mut().zip(pcm) {
        *dest = pcm16_to_float(sample);
    }
    block
}

#[derive(Debug, thiserror::Error, Eq, PartialEq)]
pub enum VoiceMediaError {
    #[error("live media capture timestamp cannot be zero")]
    CaptureTimestamp,
    #[error("live media sequence exhausted")]
    SequenceExhausted,
    #[error("voice link is already part of this session")]
    DuplicateLink,
    #[error("voice link is not part of this session")]
    UnknownLink,
    #[error("mixed frame has {0} samples instead of 960")]
    MixFrameSize(usize),
    #[error(transparent)]
    Media(#[from] crate::MediaDatagramError),
    #[error(transparent)]
    Codec(#[from] LiveCodecError),
    #[error(transparent)]
    Playout(#[from] LivePlayoutError),
    #[error(transparent)]
    Adaptation(#[from] AdaptationError),
    #[error(transparent)]
    Processing(#[from] VoiceProcessingError),
}
