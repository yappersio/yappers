//! One remote sender's playout (voice, or a screen share's sound) through WebRTC's NetEq (the `neteq` crate, a line-by-line port):
//! its adaptive jitter buffer, decision logic, time stretching (accelerate, pre-emptive
//! expand) and loss concealment (expand, merge), with Opus decoding and in-band FEC inside.
//!
//! A media frame becomes an RTP packet for NetEq: the sender's sequence, which follows its
//! capture clock one step per 20 ms whether or not the frame was sent, gives the RTP timestamp
//! (`sequence * 960`, 48 kHz). A pause in sending is thereby a timestamp jump, as RTP marks it,
//! and a restarted capture clock never moves the timeline back. The RTP sequence number counts
//! the frames the sender actually sent, as RTP's does: a pause never advances it, so no pause,
//! however long, can move it half its 16-bit range and make NetEq read new frames as old. NetEq measures arrival on its own playout clock, the
//! `get_audio` calls, so playout must run every 20 ms: each tick asks NetEq for two 10 ms
//! blocks.

use neteq::{
    AudioFrame, Config, NetEq, OutputSpeechType, RtpHeader, RtpPacketInfo, SdpAudioFormat,
};
use thiserror::Error;

use crate::{
    FLAG_DISCONTINUOUS, FLAG_RED, FRAME_DURATION_MS, FRAME_SAMPLES_PER_CHANNEL,
    FRAME_TIMESTAMP_STEP_US, MediaBinding, MediaDatagram, MediaDatagramError, ReceiveGain,
};

/// The RTP payload type the frames' Opus packets are inserted under.
pub const OPUS_PAYLOAD_TYPE: u8 = 111;
/// The RTP payload type of an RFC 2198 redundant frame ([`crate::FLAG_RED`]).
pub const RED_PAYLOAD_TYPE: u8 = 63;
/// RED's header ahead of the redundant block (F bit, payload type, 14-bit
/// timestamp offset, 10-bit block length), then the primary's one byte.
const RED_HEADER_BYTES: usize = 4;
/// Longest block RED's 10-bit length can name.
const RED_MAX_BLOCK_BYTES: usize = 1_023;

/// The RFC 2198 payload that carries `redundant`, the frame 20 ms before, ahead of `primary`;
/// `None` when the two do not fit one media frame.
#[must_use]
pub fn red_payload(redundant: &[u8], primary: &[u8]) -> Option<Vec<u8>> {
    let length = RED_HEADER_BYTES + 1 + redundant.len() + primary.len();
    if redundant.is_empty()
        || redundant.len() > RED_MAX_BLOCK_BYTES
        || length > crate::MAX_MEDIA_PAYLOAD_BYTES
    {
        return None;
    }
    let offset = FRAME_SAMPLES_PER_CHANNEL as u32;
    let header = (offset << 10) | u32::try_from(redundant.len()).ok()?;
    let mut payload = Vec::with_capacity(length);
    payload.push(0x80 | OPUS_PAYLOAD_TYPE);
    payload.extend_from_slice(&header.to_be_bytes()[1..]);
    payload.push(OPUS_PAYLOAD_TYPE);
    payload.extend_from_slice(redundant);
    payload.extend_from_slice(primary);
    Some(payload)
}
/// Samples of one 10 ms NetEq block, per channel.
const BLOCK_SAMPLES_PER_CHANNEL: usize = FRAME_SAMPLES_PER_CHANNEL / 2;

/// How much delay one sender's NetEq may keep: a voice may grow to cover a long-haul path's
/// jitter, a screen share's sound, which arrives in bursts beside video, starts deeper.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PlayoutProfile {
    pub channels: usize,
    /// The least delay NetEq keeps, in ms; 0 lets its delay estimate decide alone.
    pub min_delay_ms: u16,
    /// The most delay NetEq keeps, in ms.
    pub max_delay_ms: u16,
    /// The most packets it queues; more flushes the buffer.
    pub max_packets: u16,
    /// Each tick runs through WebRTC's AGC2 ([`ReceiveGain`]): a voice is
    /// levelled, a screen share's sound plays as it was mixed.
    pub level: bool,
}

impl PlayoutProfile {
    /// A voice: as little delay as the network's jitter allows, at most 300 ms. The 2026-12-04
    /// sweep over a real path (`_targets/audio-lab`, argentina, wifi and 5 % loss profiles)
    /// found 300 ms the smallest cap that cost no speech quality against 500 ms (PESQ within
    /// 0.1, concealment within 0.2 %); 200 ms lost up to 0.6 PESQ on the wifi profile. Up to
    /// 100 packets, 2 s of frames (half WebRTC's default of 200): a long stall's backlog
    /// arriving at once fits without flushing the buffer.
    pub const VOICE: Self = Self {
        channels: 1,
        min_delay_ms: 0,
        max_delay_ms: 300,
        max_packets: 100,
        level: true,
    };

    /// A screen share's stereo sound beside its video.
    pub const STREAM: Self = Self {
        channels: 2,
        min_delay_ms: 80,
        max_delay_ms: 1_000,
        max_packets: 100,
        level: false,
    };
}

/// What one 20 ms tick played: the most disruptive of its two 10 ms NetEq operations.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum PlayoutSource {
    /// Decoded audio played as it is.
    Packet,
    /// Decoded audio shortened in time (accelerate): a backlog is played off.
    Accelerated,
    /// Decoded audio stretched in time (pre-emptive expand): the buffer grows before it runs
    /// dry.
    Decelerated,
    /// Comfort noise.
    ComfortNoise,
    /// The end of a concealment joined smoothly to the packet that arrived (merge).
    Merge,
    /// Concealment of a lost or late packet (expand).
    Concealed,
}

/// One 20 ms tick of playout.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum DecodedPlayout<'a> {
    /// Nothing to play: before the sender's first frame, or after a pause long enough that
    /// NetEq faded its concealment out (its muted state).
    Waiting,
    /// 20 ms of audio, interleaved when stereo, and how it was made.
    Frame {
        pcm: &'a [i16],
        source: PlayoutSource,
    },
}

/// What became of a frame handed to the playout.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PlayoutPush {
    Queued,
    /// A copy of a frame already received (a second path, a retransmission).
    Duplicate,
}

/// Running totals of one sender's playout, for the end-of-call report.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct PlayoutStats {
    pub silent_ticks: u64,
    pub packet_ticks: u64,
    pub accelerated_ticks: u64,
    pub decelerated_ticks: u64,
    pub comfort_noise_ticks: u64,
    pub merge_ticks: u64,
    pub concealed_ticks: u64,
    /// Samples NetEq concealed, and of those, ones played as near silence.
    pub concealed_samples: u64,
    pub silent_concealed_samples: u64,
    /// Frames recovered from the next packet's in-band FEC.
    pub fec_packets_received: u64,
    /// Frames that arrived after NetEq had played past their time; it drops them.
    pub late_packets: u64,
    /// 10 ms blocks NetEq failed to produce (an undecodable packet), played as silence.
    pub failed_blocks: u64,
    /// NetEq's delay target and its smoothed buffer level as of the last tick, in ms.
    pub target_delay_ms: u16,
    pub current_delay_ms: u16,
    pub max_target_delay_ms: u16,
    /// NetEq's smoothed playout delay summed over every tick that played audio, and the most
    /// it reached: the receive side's share of mouth-to-ear delay.
    pub delay_ms_total: u64,
    pub max_delay_ms: u16,
}

/// The receive side of one sender's reports (RFC 3550 style): frames received and lost since
/// the last report, late arrivals and the interarrival jitter.
///
/// A missing frame counts as lost only once it falls a reorder window behind the newest frame
/// ([`ReceiveCounter::new`]), never at the report that happens to fall between it and a newer
/// frame: jitter reorders frames, and a frame overtaken across a report's boundary that still
/// arrives is late, not lost. Counting it lost would make jitter lower the sender's bitrate and
/// turn its FEC on, which only real loss may do. A frame that turns up after its window closed
/// was lost to playout and stays counted so, besides being received.
#[derive(Debug)]
struct ReceiveCounter {
    highest: Option<u64>,
    /// Which of the 128 sequences up to `highest` arrived; bit 0 is `highest` itself.
    seen: u128,
    /// Which sequences inside the reorder window were sent as far as the receiver can tell
    /// (no marked pause skipped them) and are not settled yet; bit 0 is `highest`.
    pending: u64,
    /// How far behind the newest frame a missing one is still awaited, in frames.
    window: u32,
    received: u32,
    lost: u32,
    late: u32,
    previous_transit_us: Option<i128>,
    jitter_us: u64,
}

/// The counts of one receiver report interval.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct ReceiveInterval {
    pub received: u32,
    pub lost: u32,
    pub late: u32,
    pub highest_sequence: u64,
}

impl ReceiveCounter {
    /// A counter that awaits a missing frame until it falls `max_delay_ms`, NetEq's delay cap,
    /// behind the newest one: a frame further behind can no longer play.
    fn new(max_delay_ms: u16) -> Self {
        let window = u32::from(max_delay_ms / FRAME_DURATION_MS).clamp(1, u64::BITS);
        Self {
            highest: None,
            seen: 0,
            pending: 0,
            window,
            received: 0,
            lost: 0,
            late: 0,
            previous_transit_us: None,
            jitter_us: 0,
        }
    }

    /// The bits of the reorder window's positions at or after `from` (bit 0 is the newest).
    fn window_from(&self, from: u64) -> u64 {
        let below_window = if self.window >= u64::BITS {
            u64::MAX
        } else {
            (1_u64 << self.window) - 1
        };
        let below_from = if from >= u64::from(u64::BITS) {
            u64::MAX
        } else {
            (1_u64 << from) - 1
        };
        below_window & !below_from
    }

    /// Moves the newest frame `step` sequences on: frames still missing that fall out of the
    /// reorder window are lost, and the skipped ones join it unless a marked pause skipped them.
    fn advance(&mut self, step: u64, discontinuous: bool) {
        let window = u64::from(self.window);
        let leaving =
            u128::from(self.pending & self.window_from(window.saturating_sub(step))) & !self.seen;
        self.lost = self.lost.saturating_add(leaving.count_ones());
        let skipped = step - 1;
        self.pending = if step >= window {
            0
        } else {
            (self.pending << step) & self.window_from(0)
        };
        self.seen = if step >= 128 { 0 } else { self.seen << step };
        if !discontinuous && skipped > 0 {
            // Skipped frames past the window are lost at once; the rest are awaited.
            let beyond = skipped.saturating_sub(window - 1);
            self.lost = self
                .lost
                .saturating_add(u32::try_from(beyond).unwrap_or(u32::MAX));
            self.pending |= self.window_from(1) & !self.window_from(step);
        }
        self.seen |= 1;
        self.pending |= 1;
    }

    /// Counts one arrival; `false` for a copy of a frame already counted.
    fn observe(&mut self, sequence: u64, discontinuous: bool, arrival_us: u64) -> bool {
        match self.highest {
            None => {
                self.highest = Some(sequence);
                self.seen = 1;
                self.pending = 1;
            }
            Some(highest) if sequence > highest => {
                // A gap before a frame that resumes after a pause was the sender's silence.
                self.advance(sequence - highest, discontinuous);
                self.highest = Some(sequence);
            }
            Some(highest) => {
                let back = highest - sequence;
                if back < 128 {
                    let bit = 1_u128 << back;
                    if self.seen & bit != 0 {
                        return false;
                    }
                    self.seen |= bit;
                }
            }
        }
        self.received = self.received.saturating_add(1);
        let transit = i128::from(arrival_us)
            - i128::from(sequence).saturating_mul(i128::from(FRAME_TIMESTAMP_STEP_US));
        if discontinuous {
            self.previous_transit_us = None;
        }
        if let Some(previous) = self.previous_transit_us {
            let delta = u64::try_from(transit.abs_diff(previous)).unwrap_or(u64::MAX);
            if delta >= self.jitter_us {
                self.jitter_us = self.jitter_us.saturating_add((delta - self.jitter_us) / 16);
            } else {
                self.jitter_us -= (self.jitter_us - delta) / 16;
            }
        }
        self.previous_transit_us = Some(transit);
        true
    }

    fn take(&mut self) -> ReceiveInterval {
        let interval = ReceiveInterval {
            received: self.received,
            lost: self.lost,
            late: self.late,
            highest_sequence: self.highest.unwrap_or(0),
        };
        self.received = 0;
        self.lost = 0;
        self.late = 0;
        interval
    }
}

/// One sender's NetEq (see the module doc).
pub struct NetEqPlayout {
    binding: MediaBinding,
    channels: usize,
    neteq: NetEq,
    block: AudioFrame,
    pcm: Box<[i16]>,
    started: bool,
    /// The newest RTP timestamp NetEq has decoded and played.
    played_until: Option<u32>,
    gain: Option<ReceiveGain>,
    timeline: Timeline,
    counter: ReceiveCounter,
    stats: PlayoutStats,
}

impl NetEqPlayout {
    /// A voice ([`PlayoutProfile::VOICE`]).
    pub fn voice(binding: MediaBinding) -> Result<Self, NetEqPlayoutError> {
        Self::new(binding, PlayoutProfile::VOICE)
    }

    /// A screen share's stereo sound ([`PlayoutProfile::STREAM`]).
    pub fn stereo_stream(binding: MediaBinding) -> Result<Self, NetEqPlayoutError> {
        Self::new(binding, PlayoutProfile::STREAM)
    }

    pub fn new(binding: MediaBinding, profile: PlayoutProfile) -> Result<Self, NetEqPlayoutError> {
        binding.validate()?;
        if !(1..=2).contains(&profile.channels) {
            return Err(NetEqPlayoutError::Setup);
        }
        let config = Config {
            sample_rate_hz: 48_000,
            max_packets_in_buffer: usize::from(profile.max_packets),
            max_delay_ms: i32::from(profile.max_delay_ms),
            min_delay_ms: i32::from(profile.min_delay_ms),
            enable_muted_state: true,
            ..Config::default()
        };
        let mut neteq = NetEq::builder(config).build();
        let mut parameters = neteq::api::audio_format::CodecParameterMap::new();
        if profile.channels == 2 {
            parameters.insert("stereo".into(), "1".into());
        }
        let opus = SdpAudioFormat::with_parameters("opus", 48_000, 2, parameters);
        let red = SdpAudioFormat::new("red", 48_000, 2);
        if !neteq.register_payload_type(i32::from(OPUS_PAYLOAD_TYPE), &opus)
            || !neteq.register_payload_type(i32::from(RED_PAYLOAD_TYPE), &red)
            || !neteq.create_decoder(i32::from(OPUS_PAYLOAD_TYPE))
        {
            return Err(NetEqPlayoutError::Setup);
        }
        if profile.min_delay_ms > 0 && !neteq.set_minimum_delay(i32::from(profile.min_delay_ms)) {
            return Err(NetEqPlayoutError::Setup);
        }
        Ok(Self {
            binding,
            channels: profile.channels,
            neteq,
            block: AudioFrame::new(),
            pcm: vec![0; FRAME_SAMPLES_PER_CHANNEL * profile.channels].into_boxed_slice(),
            started: false,
            played_until: None,
            gain: (profile.level && profile.channels == 1).then(ReceiveGain::new),
            timeline: Timeline::default(),
            counter: ReceiveCounter::new(profile.max_delay_ms),
            stats: PlayoutStats::default(),
        })
    }

    /// Hands NetEq one frame as it arrives, `arrival_timestamp_us` on the receiver's clock.
    pub fn push_at(
        &mut self,
        frame: &MediaDatagram,
        arrival_timestamp_us: u64,
    ) -> Result<PlayoutPush, NetEqPlayoutError> {
        frame.validate()?;
        if frame.binding != self.binding {
            return Err(NetEqPlayoutError::WrongBinding);
        }
        let discontinuous = frame.flags & FLAG_DISCONTINUOUS != 0;
        let (timestamp, sequence_number) =
            self.timeline
                .rtp(frame.sequence, frame.capture_timestamp_us, discontinuous);
        if !self
            .counter
            .observe(frame.sequence, discontinuous, arrival_timestamp_us)
        {
            return Ok(PlayoutPush::Duplicate);
        }
        // A frame NetEq already played past arrived after its time: NetEq drops it as too old.
        if self
            .played_until
            .is_some_and(|played| (timestamp.wrapping_sub(played) as i32) <= 0)
        {
            self.counter.late = self.counter.late.saturating_add(1);
            self.stats.late_packets = self.stats.late_packets.saturating_add(1);
        }
        let header = RtpHeader {
            marker_bit: discontinuous,
            payload_type: if frame.flags & FLAG_RED != 0 {
                RED_PAYLOAD_TYPE
            } else {
                OPUS_PAYLOAD_TYPE
            },
            sequence_number,
            timestamp,
            ssrc: 0,
        };
        let info = RtpPacketInfo::new(
            &header,
            Some(i64::try_from(arrival_timestamp_us).unwrap_or(i64::MAX)),
        );
        // A packet NetEq refuses (an undecodable payload) is a lost one, as on any network.
        if self
            .neteq
            .insert_packet(&header, &frame.payload, info)
            .is_ok()
        {
            self.started = true;
        }
        Ok(PlayoutPush::Queued)
    }

    /// Plays one 20 ms tick.
    pub fn pop(&mut self) -> Result<DecodedPlayout<'_>, NetEqPlayoutError> {
        if !self.started {
            self.stats.silent_ticks = self.stats.silent_ticks.saturating_add(1);
            return Ok(DecodedPlayout::Waiting);
        }
        let mut source = PlayoutSource::Packet;
        let mut muted = true;
        let block_len = BLOCK_SAMPLES_PER_CHANNEL * self.channels;
        for half in 0..2 {
            let out = &mut self.pcm[half * block_len..(half + 1) * block_len];
            // A packet that fails to decode (a malformed or hostile payload), or a block of
            // another shape, fails that block only: it plays as silence and NetEq goes on with
            // the next, as WebRTC's does.
            let result = self.neteq.get_audio(&mut self.block, None);
            let Some(result) = result.ok().filter(|_| {
                self.block.samples_per_channel == BLOCK_SAMPLES_PER_CHANNEL
                    && self.block.num_channels == self.channels
            }) else {
                out.fill(0);
                muted = false;
                source = PlayoutSource::Concealed;
                self.stats.failed_blocks = self.stats.failed_blocks.saturating_add(1);
                continue;
            };
            out.copy_from_slice(self.block.data());
            for packet in &self.block.packet_infos {
                if self
                    .played_until
                    .is_none_or(|played| (packet.rtp_timestamp.wrapping_sub(played) as i32) > 0)
                {
                    self.played_until = Some(packet.rtp_timestamp);
                }
            }
            muted &= result.muted;
            source = source.max(block_source(self.neteq.last_operation(), &self.block));
        }
        let lifetime = self.neteq.lifetime_statistics();
        self.stats.concealed_samples = lifetime.concealed_samples;
        self.stats.silent_concealed_samples = lifetime.silent_concealed_samples;
        self.stats.fec_packets_received = lifetime.fec_packets_received;
        self.stats.target_delay_ms = u16::try_from(self.neteq.target_delay_ms()).unwrap_or(0);
        self.stats.current_delay_ms =
            u16::try_from(self.neteq.filtered_current_delay_ms()).unwrap_or(0);
        self.stats.max_target_delay_ms = self
            .stats
            .max_target_delay_ms
            .max(self.stats.target_delay_ms);
        if muted {
            self.stats.silent_ticks = self.stats.silent_ticks.saturating_add(1);
            return Ok(DecodedPlayout::Waiting);
        }
        let ticks = match source {
            PlayoutSource::Packet => &mut self.stats.packet_ticks,
            PlayoutSource::Accelerated => &mut self.stats.accelerated_ticks,
            PlayoutSource::Decelerated => &mut self.stats.decelerated_ticks,
            PlayoutSource::ComfortNoise => &mut self.stats.comfort_noise_ticks,
            PlayoutSource::Merge => &mut self.stats.merge_ticks,
            PlayoutSource::Concealed => &mut self.stats.concealed_ticks,
        };
        *ticks = ticks.saturating_add(1);
        self.stats.delay_ms_total = self
            .stats
            .delay_ms_total
            .saturating_add(u64::from(self.stats.current_delay_ms));
        self.stats.max_delay_ms = self.stats.max_delay_ms.max(self.stats.current_delay_ms);
        // Comfort noise plays as the sender's NetEq made it: levelling it would lift a silent
        // person's noise floor to speech level, and costs a gain pass per silent peer.
        if let Some(gain) = &mut self.gain
            && source != PlayoutSource::ComfortNoise
        {
            gain.process(&mut self.pcm)?;
        }
        Ok(DecodedPlayout::Frame {
            pcm: &self.pcm,
            source,
        })
    }

    #[must_use]
    pub const fn stats(&self) -> PlayoutStats {
        self.stats
    }

    /// The counts since the last call, for a receiver report.
    pub fn take_receive_interval(&mut self) -> ReceiveInterval {
        self.counter.take()
    }

    /// The RFC 3550 interarrival jitter of the sender's frames, in microseconds.
    #[must_use]
    pub const fn interarrival_jitter_us(&self) -> u64 {
        self.counter.jitter_us
    }

    /// Audio waiting to play in NetEq's packet and sync buffers, in whole frames.
    #[must_use]
    pub fn queued_frames(&self) -> usize {
        let buffered = self
            .neteq
            .current_network_statistics()
            .current_buffer_size_ms;
        usize::from(buffered) / usize::from(FRAME_DURATION_MS)
    }

    /// NetEq's delay target now, in ms.
    #[must_use]
    pub fn target_delay_ms(&self) -> u16 {
        u16::try_from(self.neteq.target_delay_ms()).unwrap_or(0)
    }
}

/// The longest pause a resuming frame moves the timeline by, 30 s: NetEq restarts on a longer
/// jump anyway, and a hostile capture time cannot push the timeline further.
const MAX_PAUSE_FRAMES: u64 = 1_500;

/// The most a single unmarked gap moves the RTP sequence number: a gap longer than a second
/// of frames is a blackout or a pause whose marked frame was lost, and NetEq needs the order,
/// not the count, of what follows.
const MAX_SEQUENCE_GAP: u64 = 50;

/// Maps a sender's frames onto RTP: a timestamp of 960 samples per sequence step, wrapping as
/// RTP's 32-bit timestamp does, and a sequence number that counts the frames sent.
///
/// A voice's sequence already runs on through a pause. A sender whose sequence counts only the
/// frames it sent (a screen share's sound) marks the frame after a pause
/// [`FLAG_DISCONTINUOUS`]; its capture time then says how long the pause was, and the timeline
/// jumps by it, so NetEq hears a pause and not a late stream.
///
/// The RTP sequence number steps once per frame sent: the frames a marked frame resumes after
/// were never sent, so the marked frame follows the last one sent; an unmarked gap is loss and
/// moves it by the frames lost, at most [`MAX_SEQUENCE_GAP`]. A frame from before a jump that
/// arrives after it keeps the timestamp and sequence number it was sent with.
#[derive(Debug, Default)]
struct Timeline {
    highest: Option<(u64, u64)>,
    anchor: u64,
    offset: u32,
    previous_offset: u32,
    /// What the sender's sequence is moved by to give the RTP sequence number, from the anchor
    /// on and before it.
    sequence_offset: u64,
    previous_sequence_offset: u64,
}

impl Timeline {
    /// The RTP timestamp and sequence number of the frame at `sequence`.
    fn rtp(&mut self, sequence: u64, capture_us: u64, discontinuous: bool) -> (u32, u16) {
        if let Some((highest, highest_us)) = self.highest
            && sequence > highest
        {
            let step = sequence - highest;
            let expected_us =
                highest_us.saturating_add(step.saturating_mul(FRAME_TIMESTAMP_STEP_US));
            let pause = if discontinuous
                && capture_us > expected_us.saturating_add(FRAME_TIMESTAMP_STEP_US)
            {
                let pause = (capture_us - expected_us + FRAME_TIMESTAMP_STEP_US / 2)
                    / FRAME_TIMESTAMP_STEP_US;
                u32::try_from(pause.min(MAX_PAUSE_FRAMES)).unwrap_or(0)
            } else {
                0
            };
            let skipped = if discontinuous {
                step - 1
            } else {
                step.saturating_sub(MAX_SEQUENCE_GAP)
            };
            if pause > 0 || skipped > 0 {
                self.previous_offset = self.offset;
                self.offset = self
                    .offset
                    .wrapping_add(pause.wrapping_mul(FRAME_SAMPLES_PER_CHANNEL as u32));
                self.previous_sequence_offset = self.sequence_offset;
                self.sequence_offset = self.sequence_offset.wrapping_add(skipped);
                self.anchor = sequence;
            }
        }
        if self.highest.is_none_or(|(highest, _)| sequence > highest) {
            self.highest = Some((sequence, capture_us));
        }
        let (offset, sequence_offset) = if sequence >= self.anchor {
            (self.offset, self.sequence_offset)
        } else {
            (self.previous_offset, self.previous_sequence_offset)
        };
        let timestamp = (sequence as u32)
            .wrapping_mul(FRAME_SAMPLES_PER_CHANNEL as u32)
            .wrapping_add(offset);
        (timestamp, sequence.wrapping_sub(sequence_offset) as u16)
    }
}

fn block_source(operation: neteq::Operation, block: &AudioFrame) -> PlayoutSource {
    use neteq::Operation;
    match operation {
        Operation::Expand => PlayoutSource::Concealed,
        Operation::Merge => PlayoutSource::Merge,
        Operation::Accelerate | Operation::FastAccelerate => PlayoutSource::Accelerated,
        Operation::PreemptiveExpand => PlayoutSource::Decelerated,
        Operation::Rfc3389Cng | Operation::Rfc3389CngNoPacket | Operation::CodecInternalCng => {
            PlayoutSource::ComfortNoise
        }
        Operation::Normal | Operation::Dtmf | Operation::Undefined => match block.speech_type {
            OutputSpeechType::Plc | OutputSpeechType::PlcCng | OutputSpeechType::CodecPlc => {
                PlayoutSource::Concealed
            }
            OutputSpeechType::Cng => PlayoutSource::ComfortNoise,
            OutputSpeechType::NormalSpeech | OutputSpeechType::Undefined => PlayoutSource::Packet,
        },
    }
}

#[derive(Clone, Debug, Error, Eq, PartialEq)]
pub enum NetEqPlayoutError {
    #[error("NetEq could not be set up for Opus")]
    Setup,
    #[error("invalid media frame: {0}")]
    InvalidFrame(#[from] MediaDatagramError),
    #[error("media frame belongs to a different session or transport epoch")]
    WrongBinding,
    #[error(transparent)]
    Gain(#[from] crate::VoiceProcessingError),
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Review N6: the RTP sequence number steps once per frame sent: a marked pause never
    /// advances it, an unmarked gap moves it by the frames lost up to `MAX_SEQUENCE_GAP`, and a
    /// frame from before a jump keeps the number it was sent with.
    #[test]
    fn the_rtp_sequence_number_counts_frames_sent() {
        let mut timeline = Timeline::default();
        let at = |sequence: u64| 1_000_000 + sequence * FRAME_TIMESTAMP_STEP_US;
        assert_eq!(timeline.rtp(1, at(1), false).1, 1);
        assert_eq!(timeline.rtp(2, at(2), false).1, 2);
        // A pause of 40 000 frames, then the marked frame that resumes after it.
        let (timestamp, sequence) = timeline.rtp(40_003, at(40_003), true);
        assert_eq!(sequence, 3);
        assert_eq!(timestamp, 40_003 * 960);
        assert_eq!(timeline.rtp(40_004, at(40_004), false).1, 4);
        // Frame 40 006 lost on the way: one number skipped, as RTP's sequence shows loss.
        assert_eq!(timeline.rtp(40_006, at(40_006), false).1, 6);
        // A late frame from before the gap keeps its number.
        assert_eq!(timeline.rtp(40_005, at(40_005), false).1, 5);
        // A 10 000-frame blackout whose marked frame was lost moves it by 50 at most.
        assert_eq!(timeline.rtp(50_006, at(50_006), false).1, 56);
        assert_eq!(timeline.rtp(50_006, at(50_006), false).0, 50_006 * 960);
    }

    /// Jitter reorders frames across a report's boundary: the overtaken frame still arrives,
    /// so it is late, never lost. Only a frame that falls the reorder window (NetEq's 300 ms
    /// voice cap, 15 frames) behind the newest is lost, and a marked pause never is.
    #[test]
    fn a_frame_overtaken_across_a_report_is_not_lost_and_a_missing_one_is_once_settled() {
        let mut counter = ReceiveCounter::new(PlayoutProfile::VOICE.max_delay_ms);
        let at = |sequence: u64| 1_000_000 + sequence * FRAME_TIMESTAMP_STEP_US;
        for sequence in 1..=24 {
            assert!(counter.observe(sequence, false, at(sequence)));
        }
        // Frame 25 is overtaken by 26..=28, and the report falls between them.
        for sequence in 26..=28 {
            assert!(counter.observe(sequence, false, at(sequence)));
        }
        let first = counter.take();
        assert_eq!((first.received, first.lost), (27, 0));
        assert!(counter.observe(25, false, at(25) + 80_000));
        assert!(!counter.observe(25, false, at(25) + 90_000), "a copy");
        // Frame 30 never arrives: it is lost once the newest frame is 15 past it, at frame 45.
        for sequence in (29..=44).filter(|sequence| *sequence != 30) {
            assert!(counter.observe(sequence, false, at(sequence)));
        }
        assert_eq!(counter.take().lost, 0, "frame 30 may still arrive");
        assert!(counter.observe(45, false, at(45)));
        let settled = counter.take();
        assert_eq!(settled.lost, 1);
        assert_eq!(settled.highest_sequence, 45);
        // A marked pause from 45 to 200 is the sender's silence, an unmarked gap of 100 is loss.
        assert!(counter.observe(200, true, at(200)));
        assert!(counter.observe(301, false, at(301)));
        for sequence in 302..=320 {
            assert!(counter.observe(sequence, false, at(sequence)));
        }
        assert_eq!(counter.take().lost, 100);
    }
}
