//! Multi-party live media stages.
//!
//! One [`VoiceSender`] runs capture processing and a single Opus encode per
//! 20 ms frame for every link of a voice session; the caller wraps the one
//! [`EncodedVoiceFrame`] per recipient with that link's binding and key. One
//! [`VoiceReceiver`] per remote sender plays that sender's frames through
//! NetEq, and [`crate::VoiceMixer`] sums the receivers' output into one
//! playback frame. Nothing here knows about networks or keys.

use std::collections::BTreeMap;

use crate::{
    Adaptation, AdaptationError, CaptureChain, DIRECT_ROBUST_MIN_BITRATE_BPS, DecodedPlayout,
    EchoReference, EchoReport, EncoderSettings, FLAG_DISCONTINUOUS, FLAG_FEC, FLAG_RED,
    FRAME_TIMESTAMP_STEP_US, INITIAL_BITRATE_BPS, LiveCodecError, LiveEncoder, MAX_BITRATE_BPS,
    MIN_BITRATE_BPS, MediaBinding, MediaDatagram, MeterReading, NetEqPlayout, PlayoutProfile,
    PlayoutPush, PlayoutStats, ReceiverReport, SPACE_MAX_BITRATE_BPS, VoiceProcessingConfig,
    VoiceProcessingError, VoiceTuning, level_dbov, live_codec::DTX_PACKET_MAX_BYTES,
};

/// Frames a link stays dropped from sending the first time it is exhausted
/// at the bitrate floor, 10 seconds; every further drop doubles the wait.
pub const DROPPED_LINK_RETRY_FRAMES: u64 = 500;
/// Longest wait before a dropped link is tried again, 160 seconds.
/// Reports in a row naming send pressure before an exhausted link is dropped.
const DROP_PRESSED_REPORTS: u8 = 3;
const MAX_DROPPED_LINK_RETRY_FRAMES: u64 = 16 * DROPPED_LINK_RETRY_FRAMES;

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
            max_bps: SPACE_MAX_BITRATE_BPS,
        }
    }
}

/// One link an [`EncodedVoiceFrame`] goes to, with the frame flags of that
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
    /// The frame's level as RFC 6464 counts it ([`crate::level_dbov`]), which
    /// a large call's forwarders rank speakers by (P-VOICE-FORWARDERS).
    pub level: u8,
    /// The packet only says the sender fell silent: the first one discontinuous
    /// transmission leaves, which carries no speech.
    pub silence: bool,
    /// The frame's own flags, before any link adds its own discontinuity.
    pub flags: u16,
    pub payload: Vec<u8>,
    pub recipients: Vec<VoiceRecipient>,
}

impl EncodedVoiceFrame {
    /// The frame for one recipient under that link's binding.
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

/// The sending half of a voice session: the capture chain (see
/// [`CaptureChain`]) with the playback mix as echo reference, then one Opus
/// encode per frame with discontinuous transmission on, shared by every link.
///
/// Sequence numbers follow the capture clock, one per 20 ms whether or not
/// the frame is sent, so a receiver can tell a pause from loss. Of the frames
/// left to discontinuous transmission only the first is sent (see
/// [`EncodedVoiceFrame::silence`]), and the first frame after any pause (DTX,
/// mute, dropped capture) carries [`FLAG_DISCONTINUOUS`].
///
/// Each link's receiver reports drive that link's own adaptation, and the
/// shared encoder follows the worst link still sending. While another link
/// remains, a link that stays congested with its bitrate already at the floor
/// no longer drags the rest there:
///
/// - Losing frames alone, it is set aside: it goes on receiving, with the
///   error correction its loss asks for, but the bitrate no longer follows it
///   until its own has recovered to the shared one.
/// - Under send pressure (this device cannot get its frames out), it is
///   dropped from sending and tried again at the floor after
///   [`DROPPED_LINK_RETRY_FRAMES`], doubling each time until it recovers.
pub struct VoiceSender {
    capture: CaptureChain,
    encoder: LiveEncoder,
    bitrate: VoiceBitrate,
    links: BTreeMap<VoiceLinkId, SenderLink>,
    last_frame: Option<(u64, u64)>,
    suppressed: bool,
    /// What the capture chain made of the last frame.
    last_capture: MeterReading,
    /// Each frame carries the one before it again (RFC 2198), on a direct call.
    redundancy: bool,
    /// The last frame's sequence and Opus packet, for the next frame's redundancy.
    previous: Option<(u64, Vec<u8>)>,
    last_capture_speech: bool,
}

struct SenderLink {
    transport_epoch: u32,
    adaptation: Adaptation,
    dropped_until: Option<u64>,
    retry_frames: u64,
    /// It loses frames even at the floor: the shared bitrate no longer follows it.
    set_aside: bool,
    /// Reports in a row that named send pressure.
    pressed_reports: u8,
}

impl SenderLink {
    /// Whether the shared bitrate follows this link.
    fn leads(&self) -> bool {
        self.dropped_until.is_none() && !self.set_aside
    }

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
            capture: CaptureChain::new(processing)?,
            encoder: LiveEncoder::new(settings)?,
            bitrate,
            links: BTreeMap::new(),
            last_frame: None,
            suppressed: false,
            last_capture: MeterReading::default(),
            last_capture_speech: false,
            redundancy: false,
            previous: None,
        })
    }

    /// Sends each frame's Opus packet again with the next frame (RFC 2198
    /// RED), so a receiver recovers a single lost frame whole, as WebRTC's
    /// audio RED does. Doubles the audio payload: for direct calls, not for a
    /// large call's forwarders. A call with redundancy sheds load when its
    /// floor is not enough: first the redundancy, then the floor down to
    /// [`DIRECT_ROBUST_MIN_BITRATE_BPS`] (see [`Adaptation`]).
    pub fn set_redundancy(&mut self, redundancy: bool) -> Result<(), VoiceMediaError> {
        self.redundancy = redundancy;
        self.previous = None;
        let shedding = self.shedding();
        for state in self.links.values_mut() {
            state.adaptation.set_shedding(shedding)?;
        }
        self.apply_shared_settings()
    }

    /// The robust floor a link's adaptation may shed down to: only with
    /// redundancy on, never above the session's own floor.
    fn shedding(&self) -> Option<u32> {
        self.redundancy
            .then(|| DIRECT_ROBUST_MIN_BITRATE_BPS.min(self.bitrate.min_bps))
    }

    /// A link's adaptation from `initial_bps`, shedding as the session does.
    fn link_adaptation(
        &self,
        transport_epoch: u32,
        initial_bps: u32,
    ) -> Result<Adaptation, VoiceMediaError> {
        let mut adaptation = Adaptation::negotiated(
            transport_epoch,
            initial_bps,
            self.bitrate.min_bps,
            self.bitrate.max_bps,
        )?;
        adaptation.set_shedding(self.shedding())?;
        Ok(adaptation)
    }

    /// Whether frames carry redundancy (RED) now, for the end-of-call report.
    #[must_use]
    pub fn redundancy_on(&self) -> bool {
        self.carries_redundancy()
    }

    /// Whether this frame carries redundancy: asked for, and no link still
    /// sending has shed it.
    fn carries_redundancy(&self) -> bool {
        self.redundancy
            && self
                .links
                .values()
                .filter(|state| state.dropped_until.is_none())
                .all(|state| state.adaptation.allows_redundancy())
    }

    /// Retunes the capture chain while the session runs (the AI noise
    /// suppression and the voice gate's sensitivity); nothing changes that
    /// already is as asked.
    pub fn set_tuning(&mut self, tuning: VoiceTuning) -> Result<(), VoiceMediaError> {
        self.capture.set_tuning(tuning)?;
        Ok(())
    }

    /// How the capture chain is tuned now.
    #[must_use]
    pub const fn tuning(&self) -> VoiceTuning {
        self.capture.tuning()
    }

    /// The level and gate of the last frame [`Self::encode`] processed.
    #[must_use]
    pub const fn last_capture(&self) -> MeterReading {
        self.last_capture
    }

    /// Actual DSP speech in the last processed capture; unrelated to Opus packet emission.
    #[must_use]
    pub const fn last_capture_speech(&self) -> bool {
        self.last_capture_speech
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
        let adaptation =
            self.link_adaptation(transport_epoch, self.encoder.settings().bitrate_bps)?;
        self.links.insert(
            link,
            SenderLink {
                transport_epoch,
                adaptation,
                dropped_until: None,
                retry_frames: DROPPED_LINK_RETRY_FRAMES,
                set_aside: false,
                pressed_reports: 0,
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

    /// The playback mix of every tick, silent ones as silence, for capture frames that bring no
    /// echo reference of their own (see [`CaptureChain::feed_render`]).
    pub fn feed_render(&mut self, playback: &[i16]) {
        self.capture.feed_render(playback);
    }

    /// How the echo canceller did since the last report (see [`CaptureChain::take_echo_report`]).
    pub fn take_echo_report(&mut self) -> Option<EchoReport> {
        self.capture.take_echo_report()
    }

    /// [`Self::encode_with_reference`] against the mix fed so far.
    pub fn encode(
        &mut self,
        pcm: &[i16],
        capture_timestamp_us: u64,
        discontinuous: bool,
    ) -> Result<Option<EncodedVoiceFrame>, VoiceMediaError> {
        self.encode_with_reference(pcm, None, capture_timestamp_us, discontinuous)
    }

    /// Processes and encodes one 20 ms capture frame for every link still
    /// sending, its echo taken off by `reference`, what the speakers played
    /// meanwhile. Returns `None` for a frame left to discontinuous
    /// transmission; the sequence advances either way.
    pub fn encode_with_reference(
        &mut self,
        pcm: &[i16],
        reference: Option<&EchoReference>,
        capture_timestamp_us: u64,
        discontinuous: bool,
    ) -> Result<Option<EncodedVoiceFrame>, VoiceMediaError> {
        if capture_timestamp_us == 0 {
            return Err(VoiceMediaError::CaptureTimestamp);
        }
        let processed = self
            .capture
            .process_with_reference(pcm, reference, discontinuous)?;
        self.last_capture_speech = processed.speech;
        self.last_capture = MeterReading {
            level: processed.level,
            open: processed.open,
        };
        let (sequence, gap) = self.next_sequence(capture_timestamp_us)?;
        self.last_frame = Some((sequence, capture_timestamp_us));
        let payload = self.encoder.encode(&processed.pcm)?;
        // The first packet discontinuous transmission leaves goes out, as WebRTC sends it: it
        // tells the receiver's NetEq the sender fell silent, so it plays comfort noise instead
        // of concealing loss. The rest of the pause is not sent.
        let silence = payload.len() <= DTX_PACKET_MAX_BYTES;
        if silence && self.suppressed {
            return Ok(None);
        }

        let mut flags = if self.encoder.settings().fec {
            FLAG_FEC
        } else {
            0
        };
        let previous = std::mem::take(&mut self.previous);
        let redundancy = self.carries_redundancy();
        let payload = match previous {
            Some((last, redundant)) if redundancy && !silence && last + 1 == sequence => {
                match crate::red_payload(&redundant, &payload) {
                    Some(red) => {
                        flags |= FLAG_RED;
                        self.previous = Some((sequence, payload));
                        red
                    }
                    None => {
                        self.previous = Some((sequence, payload.clone()));
                        payload
                    }
                }
            }
            _ => {
                if redundancy && !silence {
                    self.previous = Some((sequence, payload.clone()));
                }
                payload
            }
        };
        if discontinuous || gap || self.suppressed {
            flags |= FLAG_DISCONTINUOUS;
        }
        self.suppressed = silence;
        let dropped_before = self.dropped_links();
        let recipients = self
            .links
            .iter_mut()
            .filter_map(|(link, state)| state.recipient(*link, sequence, flags))
            .collect();
        if self.dropped_links() != dropped_before {
            self.apply_shared_settings()?;
        }
        let mean_square = processed
            .pcm
            .iter()
            .map(|&sample| {
                let normalized = f32::from(sample) / 32768.0;
                normalized * normalized
            })
            .sum::<f32>()
            / processed.pcm.len() as f32;
        Ok(Some(EncodedVoiceFrame {
            sequence,
            capture_timestamp_us,
            level: level_dbov(mean_square),
            silence,
            flags,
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
        let state = self
            .links
            .get_mut(&link)
            .ok_or(VoiceMediaError::UnknownLink)?;
        match state.adaptation.update(report) {
            Ok(_) => {}
            // A frame overtaken on the way can be all an interval received, so its report
            // names no newer frame. It says nothing new and is no fault of the link.
            Err(AdaptationError::StaleReport) => return Ok(()),
            Err(error) => return Err(error.into()),
        }
        state.pressed_reports = if report.send_pressure_drops > 0 {
            state.pressed_reports.saturating_add(1)
        } else {
            0
        };
        let exhausted = state.adaptation.is_exhausted() && others_sending;
        let pressed = state.pressed_reports >= DROP_PRESSED_REPORTS;
        if state.dropped_until.is_none() && exhausted && !pressed {
            state.set_aside = true;
        }
        if state.dropped_until.is_none() && exhausted && pressed {
            state.set_aside = false;
            state.pressed_reports = 0;
            state.dropped_until = Some(next_sequence.saturating_add(state.retry_frames));
            state.retry_frames = state
                .retry_frames
                .saturating_mul(2)
                .min(MAX_DROPPED_LINK_RETRY_FRAMES);
            let transport_epoch = state.transport_epoch;
            let adaptation = self.link_adaptation(transport_epoch, self.bitrate.min_bps)?;
            if let Some(state) = self.links.get_mut(&link) {
                state.adaptation = adaptation;
            }
        }
        self.rejoin_recovered(link);
        self.apply_shared_settings()
    }

    /// Lets the shared bitrate follow `link` again, and forgets its earlier drops, once its own
    /// bitrate has recovered to what the other links run at.
    fn rejoin_recovered(&mut self, link: VoiceLinkId) {
        let others = self
            .links
            .iter()
            .filter(|(other, state)| **other != link && state.leads())
            .map(|(_, state)| state.adaptation.settings().bitrate_bps)
            .min();
        let floor = self.bitrate.min_bps;
        if let Some(state) = self.links.get_mut(&link) {
            let own = state.adaptation.settings().bitrate_bps;
            if state.dropped_until.is_none()
                && others.is_none_or(|others| own >= others)
                && (own > floor || !state.adaptation.is_exhausted())
            {
                state.set_aside = false;
                state.retry_frames = DROPPED_LINK_RETRY_FRAMES;
            }
        }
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
    /// expected loss and forward error correction if any link needs it. A link set aside has
    /// no say in the bitrate while another leads.
    /// Keeps the current settings when no link is sending.
    fn apply_shared_settings(&mut self) -> Result<(), VoiceMediaError> {
        let any_leads = self.links.values().any(SenderLink::leads);
        let mut sending = self
            .links
            .values()
            .filter(|state| state.dropped_until.is_none())
            .map(|state| {
                let settings = state.adaptation.settings();
                let bitrate = (!any_leads || state.leads()).then_some(settings.bitrate_bps);
                (bitrate, settings)
            });
        let Some(first) = sending.next() else {
            return Ok(());
        };
        let (bitrate, shared) = sending.fold(first, |(bitrate, shared), (own, link)| {
            let bitrate = match (bitrate, own) {
                (Some(bitrate), Some(own)) => Some(bitrate.min(own)),
                (bitrate, own) => bitrate.or(own),
            };
            let shared = EncoderSettings {
                bitrate_bps: shared.bitrate_bps,
                fec: shared.fec || link.fec,
                packet_loss_percent: shared.packet_loss_percent.max(link.packet_loss_percent),
            };
            (bitrate, shared)
        });
        let settings = EncoderSettings {
            bitrate_bps: bitrate.unwrap_or(shared.bitrate_bps),
            ..shared
        };
        if settings != self.encoder.settings() {
            self.encoder.apply_settings(settings)?;
        }
        Ok(())
    }
}

/// The receiving half of a voice session for one remote sender: its NetEq
/// ([`NetEqPlayout`]), which buffers, decodes with in-band FEC, conceals loss
/// and stretches time to follow the network's delay. A pause in the sender's
/// transmission fades out through NetEq's concealment, then plays as
/// silence; neither is counted as loss nor reported.
pub struct VoiceReceiver {
    binding: MediaBinding,
    playout: NetEqPlayout,
}

impl VoiceReceiver {
    pub fn new(binding: MediaBinding) -> Result<Self, VoiceMediaError> {
        Self::with_profile(binding, PlayoutProfile::VOICE)
    }

    /// A receiver whose NetEq keeps `profile`'s delay bounds instead of a
    /// voice's: the audio lab sweeps them.
    pub fn with_profile(
        binding: MediaBinding,
        profile: PlayoutProfile,
    ) -> Result<Self, VoiceMediaError> {
        binding.validate()?;
        Ok(Self {
            binding,
            playout: NetEqPlayout::new(binding, profile)?,
        })
    }

    pub fn ingest(
        &mut self,
        frame: &MediaDatagram,
        arrival_timestamp_us: u64,
    ) -> Result<PlayoutPush, VoiceMediaError> {
        Ok(self.playout.push_at(frame, arrival_timestamp_us)?)
    }

    /// Plays one 20 ms tick.
    pub fn playout(&mut self) -> Result<DecodedPlayout<'_>, VoiceMediaError> {
        Ok(self.playout.pop()?)
    }

    /// The playout's running totals and NetEq's delay target.
    #[must_use]
    pub const fn stats(&self) -> PlayoutStats {
        self.playout.stats()
    }

    /// The report of the frames received and lost since the last one, or
    /// `None` when there were none. Send pressure and round-trip time are the
    /// sender's own observations and stay zero here.
    ///
    /// Loss is counted as frames resume: the first frames after a blackout
    /// arrive with the whole gap behind them. A report holds at most
    /// [`crate::RECEIVER_REPORT_MAX_FRAMES`]; more are scaled down to it with
    /// their ratio kept, so neither a blackout's loss nor a stall's backlog is
    /// hidden by the bound.
    pub fn take_receiver_report(&mut self) -> Option<ReceiverReport> {
        let interval = self.playout.take_receive_interval();
        if interval.highest_sequence == 0 {
            return None;
        }
        let (received, lost, late) =
            report_counts(interval.received, interval.lost, interval.late)?;
        Some(ReceiverReport {
            transport_epoch: self.binding.transport_epoch,
            highest_sequence: interval.highest_sequence,
            received_frames: received,
            lost_frames: lost,
            late_frames: late,
            jitter_ms: u16::try_from(self.playout.interarrival_jitter_us().div_ceil(1_000))
                .unwrap_or(u16::MAX)
                .min(crate::RECEIVER_REPORT_MAX_JITTER_MS),
            queue_frames: u8::try_from(self.playout.queued_frames())
                .unwrap_or(u8::MAX)
                .min(crate::RECEIVER_REPORT_MAX_QUEUE_FRAMES),
            send_pressure_drops: 0,
            rtt_ms: 0,
            interval_ms: crate::RECEIVER_REPORT_INTERVAL_MS,
        })
    }
}

/// One interval's received, lost and late frames as a report states them: at
/// most [`crate::RECEIVER_REPORT_MAX_FRAMES`] received and lost together, more
/// scaled down to it with the share of loss kept (rounded up, so loss never
/// scales away) and late frames scaled alike. `None` for an empty interval.
fn report_counts(received: u32, lost: u32, late: u32) -> Option<(u16, u16, u16)> {
    let max = u64::from(crate::RECEIVER_REPORT_MAX_FRAMES);
    let total = u64::from(received) + u64::from(lost);
    if total == 0 {
        return None;
    }
    let (received, lost, late) = if total <= max {
        (u64::from(received), u64::from(lost), u64::from(late))
    } else {
        let lost = (u64::from(lost) * max).div_ceil(total).min(max);
        let late = (u64::from(late) * max).div_ceil(total);
        (max - lost, lost, late)
    };
    let observed = received + lost;
    Some((
        u16::try_from(received).ok()?,
        u16::try_from(lost).ok()?,
        u16::try_from(late.min(observed)).ok()?,
    ))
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
    Playout(#[from] crate::NetEqPlayoutError),
    #[error(transparent)]
    Adaptation(#[from] AdaptationError),
    #[error(transparent)]
    Processing(#[from] VoiceProcessingError),
}
