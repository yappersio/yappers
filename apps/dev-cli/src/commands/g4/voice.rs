//! The voice measurement: both nodes join the Space's voice channel
//! through the product's own voice engine (`ScopedRoomUseCases::join_voice`
//! and `attach_voice_media`), fed by a synthetic source instead of a
//! device. The host sends a 400 ms voiced burst every two seconds; the
//! joiner answers every burst onset it hears with a burst of its own; the
//! host times burst to heard answer on its own clock, a two-way
//! mouth-to-ear round trip. Frame totals, loss and jitter come from the
//! voice session's receiver reports.

use std::{collections::VecDeque, time::Duration};

use hub_app::{
    AudioCaptureFrame, MediaQueuePush, ScopedVoiceLinkState, VoiceReceiveTotals,
    live_audio_media_channel,
};
use hub_net::HubTransportPath;
use serde::Serialize;
use tokio::{
    sync::watch,
    time::{Instant, MissedTickBehavior, interval},
};

use super::{
    ms_since,
    stats::{RttSummary, Transition},
    stopped,
    text::G4Space,
};

/// Samples in one 20 ms frame at 48 kHz, as `AudioCaptureFrame::new`
/// requires (hub-audio's `FRAME_SAMPLES_PER_CHANNEL`).
pub const FRAME_SAMPLES: usize = 960;
const SAMPLE_RATE_HZ: f64 = 48_000.0;
const FRAME_DURATION: Duration = Duration::from_millis(20);
/// Capture time between two frames (hub-audio's `FRAME_TIMESTAMP_STEP_US`).
const FRAME_TIMESTAMP_STEP_US: u64 = 20_000;
/// Frames from one host burst's start to the next: two seconds.
pub const MARKER_INTERVAL_FRAMES: u32 = 100;
/// Frames in one burst: 400 ms.
pub const BURST_FRAMES: u32 = 20;
/// The burst's fundamental, with five harmonics at falling levels: voiced
/// enough for the engine's voice processing to keep it.
const BURST_FUNDAMENTAL_HZ: f64 = 180.0;
const BURST_HARMONICS: u32 = 6;
const BURST_LEVEL: f64 = 4_000.0;
/// Samples faded in at a burst's start and out at its end.
const BURST_FADE_SAMPLES: usize = 480;
/// A played frame at least this loud (RMS) is a burst.
pub const ONSET_RMS: u32 = 800;
/// A loud frame starts a new burst only after this long without one.
pub const ONSET_MIN_GAP_MS: u64 = 700;
/// A heard answer matches a host burst started at most this long before.
pub const MARKER_MATCH_WINDOW_MS: u64 = 1_800;
/// Most unanswered burst starts kept.
const MAX_PENDING_MARKERS: usize = 64;
/// Most voice link transitions kept.
const MAX_VOICE_TRANSITIONS: usize = 200;

/// Which side of the burst exchange a node plays.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VoiceRole {
    /// Sends a burst every two seconds and times the answers.
    Marker,
    /// Answers every burst it hears.
    Echo,
}

/// The synthetic voice source.
#[derive(Debug, Default)]
pub struct BurstSynth {
    sample: u64,
}

impl BurstSynth {
    /// One frame: silence, or the `index`th frame of a burst.
    pub fn frame(&mut self, burst_frame: Option<u32>) -> Vec<i16> {
        let mut pcm = vec![0_i16; FRAME_SAMPLES];
        if let Some(index) = burst_frame {
            for (offset, value) in pcm.iter_mut().enumerate() {
                let time = (self.sample + offset as u64) as f64 / SAMPLE_RATE_HZ;
                let phase = std::f64::consts::TAU * BURST_FUNDAMENTAL_HZ * time;
                let mut level = 0.0;
                for harmonic in 1..=BURST_HARMONICS {
                    let harmonic = f64::from(harmonic);
                    level += (phase * harmonic).sin() / harmonic;
                }
                let position = index as usize * FRAME_SAMPLES + offset;
                let remaining = (BURST_FRAMES as usize * FRAME_SAMPLES).saturating_sub(position);
                let fade = position.min(remaining).min(BURST_FADE_SAMPLES) as f64
                    / BURST_FADE_SAMPLES as f64;
                *value = (level * BURST_LEVEL * fade) as i16;
            }
        }
        self.sample += FRAME_SAMPLES as u64;
        pcm
    }
}

/// Root mean square of one frame.
#[must_use]
pub fn frame_rms(pcm: &[i16]) -> u32 {
    if pcm.is_empty() {
        return 0;
    }
    let energy: f64 = pcm.iter().map(|sample| f64::from(*sample).powi(2)).sum();
    (energy / pcm.len() as f64).sqrt() as u32
}

/// Finds burst onsets in played frames: a loud frame after at least
/// [`ONSET_MIN_GAP_MS`] without one. Time, not a count of quiet frames,
/// since the engine plays nothing at all while the sender is silent.
#[derive(Debug, Default)]
pub struct BurstDetector {
    last_loud_ms: Option<u64>,
}

impl BurstDetector {
    pub fn push(&mut self, at_ms: u64, rms: u32) -> bool {
        if rms < ONSET_RMS {
            return false;
        }
        let onset = self
            .last_loud_ms
            .is_none_or(|last| at_ms.saturating_sub(last) >= ONSET_MIN_GAP_MS);
        self.last_loud_ms = Some(at_ms);
        onset
    }
}

/// The host's burst starts, each matched to at most one heard answer.
#[derive(Debug, Default)]
pub struct MarkerClock {
    starts: VecDeque<u64>,
}

impl MarkerClock {
    pub fn record_start(&mut self, at_ms: u64) {
        if self.starts.len() == MAX_PENDING_MARKERS {
            self.starts.pop_front();
        }
        self.starts.push_back(at_ms);
    }

    /// The round trip of the newest unanswered burst started at most
    /// [`MARKER_MATCH_WINDOW_MS`] before `at_ms`; that burst and every
    /// older one leave the clock.
    pub fn match_onset(&mut self, at_ms: u64) -> Option<u64> {
        let index = self
            .starts
            .iter()
            .rposition(|start| *start <= at_ms && at_ms - *start <= MARKER_MATCH_WINDOW_MS)?;
        let start = self.starts[index];
        self.starts.drain(..=index);
        Some(at_ms - start)
    }
}

#[derive(Clone, Debug, Default, Serialize)]
pub struct VoiceOutcome {
    pub joined: bool,
    /// From the measurement's start to the first connected voice link.
    pub link_connected_ms: Option<u64>,
    pub link_transitions: Vec<Transition>,
    pub frames_submitted: u64,
    pub frames_not_queued: u64,
    pub frames_played: u64,
    pub received_frames: u64,
    pub lost_frames: u64,
    pub late_frames: u64,
    pub max_jitter_ms: u16,
    pub bursts_sent: u32,
    pub onsets_heard: u32,
    pub marker_rtt: RttSummary,
    pub error: Option<String>,
}

impl VoiceOutcome {
    fn take_totals(&mut self, totals: VoiceReceiveTotals) {
        self.received_frames = totals.received_frames;
        self.lost_frames = totals.lost_frames;
        self.late_frames = totals.late_frames;
        self.max_jitter_ms = totals.max_jitter_ms;
    }
}

fn link_state_name(space: &G4Space) -> &'static str {
    let links = space.app.scoped_rooms().voice_links();
    let Some(link) = links.first() else {
        return "none";
    };
    match link.state {
        ScopedVoiceLinkState::Dialing => "dialing",
        ScopedVoiceLinkState::AwaitingPeer => "awaiting-peer",
        ScopedVoiceLinkState::Connected { path, .. } => match path {
            HubTransportPath::Direct => "connected-direct",
            HubTransportPath::Relay => "connected-relay",
            HubTransportPath::Unknown => "connected-unknown",
        },
        ScopedVoiceLinkState::Retrying { .. } => "retrying",
    }
}

/// Joins the voice channel, runs the burst exchange until stopped, and
/// leaves again.
pub async fn run_voice(
    space: &G4Space,
    role: VoiceRole,
    mut stop: watch::Receiver<bool>,
    start: Instant,
) -> VoiceOutcome {
    let mut outcome = VoiceOutcome::default();
    let rooms = space.app.scoped_rooms();
    if let Err(error) = rooms.join_voice(&space.device, space.room_id, space.voice_channel) {
        outcome.error = Some(format!("join voice: {error}"));
        return outcome;
    }
    let (handle, media) = live_audio_media_channel();
    if let Err(error) = rooms.attach_voice_media(media) {
        outcome.error = Some(format!("attach voice media: {error}"));
        let _ = rooms.leave_voice();
        return outcome;
    }
    outcome.joined = true;

    let mut synth = BurstSynth::default();
    let mut detector = BurstDetector::default();
    let mut clock = MarkerClock::default();
    let mut rtts = Vec::new();
    let mut frame_tick = interval(FRAME_DURATION);
    frame_tick.set_missed_tick_behavior(MissedTickBehavior::Skip);
    let mut status_tick = interval(Duration::from_secs(1));
    status_tick.set_missed_tick_behavior(MissedTickBehavior::Delay);
    let mut last_state = "";
    let mut connected = false;
    let mut burst_left = 0_u32;
    let mut frames_since_burst = 0_u32;
    let mut playout_open = true;
    loop {
        tokio::select! {
            biased;
            () = stopped(&mut stop) => break,
            frame = handle.next_playout(), if playout_open => {
                let Some(frame) = frame else {
                    playout_open = false;
                    continue;
                };
                outcome.frames_played += 1;
                let at_ms = ms_since(start);
                if !detector.push(at_ms, frame_rms(frame.pcm())) {
                    continue;
                }
                outcome.onsets_heard += 1;
                match role {
                    VoiceRole::Marker => rtts.extend(clock.match_onset(at_ms)),
                    VoiceRole::Echo if burst_left == 0 => {
                        burst_left = BURST_FRAMES;
                        outcome.bursts_sent += 1;
                    }
                    VoiceRole::Echo => {}
                }
            }
            _ = status_tick.tick() => {
                let state = link_state_name(space);
                if state != last_state && outcome.link_transitions.len() < MAX_VOICE_TRANSITIONS {
                    outcome.link_transitions.push(Transition {
                        at_ms: ms_since(start),
                        state,
                    });
                }
                last_state = state;
                connected = state.starts_with("connected");
                if connected && outcome.link_connected_ms.is_none() {
                    outcome.link_connected_ms = Some(ms_since(start));
                }
            }
            _ = frame_tick.tick() => {
                if handle.is_stopped() {
                    outcome.error = Some("the voice session stopped by itself".to_owned());
                    break;
                }
                frames_since_burst = frames_since_burst.saturating_add(1);
                let due = frames_since_burst >= MARKER_INTERVAL_FRAMES;
                if role == VoiceRole::Marker && connected && due && burst_left == 0 {
                    frames_since_burst = 0;
                    burst_left = BURST_FRAMES;
                    outcome.bursts_sent += 1;
                    clock.record_start(ms_since(start));
                }
                let burst_frame = (burst_left > 0).then(|| BURST_FRAMES - burst_left);
                burst_left = burst_left.saturating_sub(1);
                let pcm = synth.frame(burst_frame);
                // Capture time advances exactly one frame per frame, as the desktop's audio
                // worker stamps it; the receiver's jitter buffer rejects wall-clock jitter.
                let timestamp_us = FRAME_TIMESTAMP_STEP_US
                    .saturating_mul(outcome.frames_submitted + outcome.frames_not_queued + 1);
                let queued = AudioCaptureFrame::new(pcm, timestamp_us)
                    .map(|frame| handle.submit_capture(frame) == MediaQueuePush::Queued);
                if matches!(queued, Ok(true)) {
                    outcome.frames_submitted += 1;
                } else {
                    outcome.frames_not_queued += 1;
                }
            }
        }
    }
    outcome.take_totals(handle.receive_totals());
    outcome.marker_rtt = RttSummary::from_samples(rtts);
    handle.stop();
    let left = rooms.leave_voice();
    if outcome.error.is_none() {
        outcome.error = left.err().map(|error| format!("leave voice: {error}"));
    }
    outcome
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn g4_synth_frames_are_silent_or_loud_bursts() {
        let mut synth = BurstSynth::default();
        let silence = synth.frame(None);
        assert_eq!(silence.len(), FRAME_SAMPLES);
        assert_eq!(frame_rms(&silence), 0);
        for index in 0..BURST_FRAMES {
            let frame = synth.frame(Some(index));
            assert_eq!(frame.len(), FRAME_SAMPLES);
            let rms = frame_rms(&frame);
            assert!(rms >= 2 * ONSET_RMS, "burst frame {index} too quiet: {rms}");
            assert!(rms < 10_000, "burst frame {index} too loud: {rms}");
        }
    }

    #[test]
    fn g4_detector_finds_onsets_only_after_a_gap() {
        let mut detector = BurstDetector::default();
        assert!(!detector.push(0, 10));
        assert!(detector.push(20, ONSET_RMS));
        assert!(!detector.push(40, 5_000), "the same burst");
        assert!(!detector.push(400, 5_000), "still the same burst");
        assert!(!detector.push(900, 100), "quiet frames never start one");
        assert!(detector.push(400 + ONSET_MIN_GAP_MS, 3_000));
    }

    #[test]
    fn g4_marker_clock_matches_the_newest_burst_once() {
        let mut clock = MarkerClock::default();
        clock.record_start(1_000);
        clock.record_start(3_000);
        assert_eq!(clock.match_onset(3_250), Some(250));
        assert_eq!(clock.match_onset(3_300), None, "each burst answers once");
        clock.record_start(5_000);
        assert_eq!(
            clock.match_onset(5_000 + MARKER_MATCH_WINDOW_MS + 1),
            None,
            "too late to be this burst's answer"
        );
        assert_eq!(clock.match_onset(900), None, "before every burst");
    }

    #[test]
    fn g4_marker_clock_stays_bounded() {
        let mut clock = MarkerClock::default();
        for start in 0..(MAX_PENDING_MARKERS as u64 + 10) {
            clock.record_start(start * 2_000);
        }
        assert_eq!(clock.starts.len(), MAX_PENDING_MARKERS);
    }
}
