//! A voice audio backend with no device, for the bot swarm (test-only, under
//! `swarm-hooks`). It stands where `audio.rs`'s platform backend stands: the
//! voice state opens it on the very media handle a joined voice channel
//! attaches, so the real capture chain, Opus encode, framing, voice links,
//! receive, jitter buffer, decode and mix all run. Instead of a microphone it
//! submits synthetic 20 ms frames on a 20 ms clock while the device is a
//! designated speaker -- a voiced burst signal -- obeying the media's mute and
//! the push-to-talk gate exactly as the platform bridge does, and nothing
//! otherwise (a microphone that hears nothing); instead of a speaker it
//! drains the playback mix.
//!
//! Every 200 ms, and when a session ends, it appends one JSON line to its
//! stats file: what it sent (voiced frames the media queued), what the
//! session's receivers counted (`LiveAudioMediaHandle::receive_totals`,
//! summed from the transport's receiver reports: received, lost and late
//! frames by sequence number, and the worst jitter), what it played (frames,
//! loud frames, the longest gap between loud frames), and when bursts began
//! (sent) and were heard (played onsets), for the latency.

use hub_core::sync::LockExt;
use std::{
    io::Write,
    path::PathBuf,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    thread::JoinHandle,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use hub_app::{AudioCaptureFrame, LiveAudioMediaHandle, MediaQueuePush, VoiceTuning};

use crate::state::DesktopState;
use crate::voice_audio::{
    MicTestStreams, VoiceAudioBackend, VoiceAudioDevice, VoiceAudioDevices, VoiceAudioError,
    VoiceAudioFailure, VoiceAudioStreams, VoiceDeviceSelection, VoiceStreamFault,
    VoiceTransmitGate,
};

/// Samples in one 20 ms frame at 48 kHz (`hub_audio::FRAME_SAMPLES_PER_CHANNEL`).
pub const FRAME_SAMPLES: usize = 960;
const SAMPLE_RATE_HZ: f64 = 48_000.0;
const FRAME: Duration = Duration::from_millis(20);
const FRAME_TIMESTAMP_STEP_US: u64 = 20_000;
/// A speaker's pattern: a burst of [`VOICED_FRAMES`] then silence, every
/// [`PERIOD_FRAMES`] (1.6 s voiced, 0.4 s quiet, every 2 s). The quiet lets
/// a listener time each burst's onset; the engine sends nothing while quiet.
pub const PERIOD_FRAMES: u64 = 100;
pub const VOICED_FRAMES: u64 = 80;
/// The burst's fundamental and harmonics: voiced enough for the capture
/// chain to keep it (as the dev-cli G4 kit's burst).
const FUNDAMENTAL_HZ: f64 = 180.0;
const HARMONICS: u32 = 6;
const LEVEL: f64 = 4_000.0;
const FADE_SAMPLES: usize = 480;
/// A played frame at least this loud (RMS) carries the burst.
pub const LOUD_RMS: u32 = 800;
/// A loud frame starts a heard burst only after this long without one.
const ONSET_MIN_GAP_MS: u64 = 250;
/// Frames between two stats lines.
const LINE_FRAMES: u64 = 10;

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |elapsed| {
            u64::try_from(elapsed.as_millis()).unwrap_or(u64::MAX)
        })
}

/// The bot's handle on its synthetic voice.
#[derive(Clone)]
pub struct SyntheticVoice {
    shared: Arc<Shared>,
}

struct Shared {
    speaker: AtomicBool,
    stats: Mutex<Option<std::fs::File>>,
    next_session: AtomicU64,
    epoch: Instant,
    /// Process-wide totals for live reads (`SyntheticVoice::totals`): voiced
    /// frames sent, frames played and loud ones, and the receive totals of
    /// finished sessions plus the running one's latest.
    totals: Totals,
}

#[derive(Default)]
struct Totals {
    sent: AtomicU64,
    played: AtomicU64,
    loud: AtomicU64,
    done_rx: AtomicU64,
    done_lost: AtomicU64,
    done_late: AtomicU64,
    live_rx: AtomicU64,
    live_lost: AtomicU64,
    live_late: AtomicU64,
    max_jitter_ms: AtomicU64,
}

impl SyntheticVoice {
    /// Has `state`'s voice media open on the synthetic backend from now on,
    /// appending its stats lines to `stats_path`.
    pub fn install(state: &DesktopState, stats_path: PathBuf) -> Self {
        let file = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(stats_path)
            .ok();
        let shared = Arc::new(Shared {
            speaker: AtomicBool::new(false),
            stats: Mutex::new(file),
            next_session: AtomicU64::new(1),
            epoch: Instant::now(),
            totals: Totals::default(),
        });
        state.set_voice_audio_backend(Arc::new(SyntheticBackend {
            shared: Arc::clone(&shared),
        }));
        Self { shared }
    }

    /// Whether this device sends the burst signal (a designated speaker) or
    /// silence, from its next frame.
    pub fn set_speaker(&self, speaker: bool) {
        self.shared.speaker.store(speaker, Ordering::Release);
    }

    #[must_use]
    pub fn is_speaker(&self) -> bool {
        self.shared.speaker.load(Ordering::Acquire)
    }

    /// Cumulative counters over every voice session of this process:
    /// `(sent, played, loud, received, lost, late, max_jitter_ms)`.
    #[must_use]
    pub fn totals(&self) -> serde_json::Value {
        let t = &self.shared.totals;
        let get = |value: &AtomicU64| value.load(Ordering::Acquire);
        serde_json::json!({
            "speaker": self.is_speaker(),
            "sent": get(&t.sent),
            "played": get(&t.played),
            "loud": get(&t.loud),
            "received": get(&t.done_rx) + get(&t.live_rx),
            "lost": get(&t.done_lost) + get(&t.live_lost),
            "late": get(&t.done_late) + get(&t.live_late),
            "maxJitterMs": get(&t.max_jitter_ms),
        })
    }
}

struct SyntheticBackend {
    shared: Arc<Shared>,
}

impl VoiceAudioBackend for SyntheticBackend {
    fn devices(&self) -> Result<VoiceAudioDevices, VoiceAudioError> {
        Ok(VoiceAudioDevices {
            inputs: vec![VoiceAudioDevice {
                id: "swarm-synthetic-input".to_owned(),
                name: "Synthetic input".to_owned(),
                is_default: true,
            }],
            outputs: vec![VoiceAudioDevice {
                id: "swarm-synthetic-output".to_owned(),
                name: "Synthetic output".to_owned(),
                is_default: true,
            }],
        })
    }

    fn open(
        &self,
        _selection: &VoiceDeviceSelection,
        media: Arc<LiveAudioMediaHandle>,
        gate: Arc<VoiceTransmitGate>,
        fault: VoiceStreamFault,
    ) -> Result<Box<dyn VoiceAudioStreams>, VoiceAudioFailure> {
        let stop = Arc::new(AtomicBool::new(false));
        let shared = Arc::clone(&self.shared);
        let session = shared.next_session.fetch_add(1, Ordering::AcqRel);
        let thread_stop = Arc::clone(&stop);
        let thread = std::thread::Builder::new()
            .name("swarm-synthetic-audio".to_owned())
            .spawn(move || {
                // The fault channel stays open (never sent): no device fails.
                let _fault = fault;
                run(&shared, session, &media, &gate, &thread_stop);
            })
            .map_err(|_| VoiceAudioFailure::plain(VoiceAudioError::Failed))?;
        Ok(Box::new(SyntheticStreams {
            stop,
            thread: Some(thread),
        }))
    }

    fn open_mic_test(
        &self,
        _selection: &VoiceDeviceSelection,
        _tuning: VoiceTuning,
        _hearing: bool,
    ) -> Result<Box<dyn MicTestStreams>, VoiceAudioError> {
        Err(VoiceAudioError::Unsupported)
    }
}

struct SyntheticStreams {
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl VoiceAudioStreams for SyntheticStreams {
    fn shutdown(mut self: Box<Self>) -> Result<(), VoiceAudioError> {
        self.stop.store(true, Ordering::Release);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
        Ok(())
    }
}

impl Drop for SyntheticStreams {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
    }
}

/// One frame of the burst signal: the `index`th frame of the pattern.
fn burst_frame(sample: u64, index_in_period: u64) -> Vec<i16> {
    let mut pcm = vec![0_i16; FRAME_SAMPLES];
    if index_in_period >= VOICED_FRAMES {
        return pcm;
    }
    let burst_samples = usize::try_from(VOICED_FRAMES).unwrap_or(80) * FRAME_SAMPLES;
    for (offset, value) in pcm.iter_mut().enumerate() {
        #[allow(clippy::cast_precision_loss)]
        let time = (sample + offset as u64) as f64 / SAMPLE_RATE_HZ;
        let phase = std::f64::consts::TAU * FUNDAMENTAL_HZ * time;
        let mut level = 0.0;
        for harmonic in 1..=HARMONICS {
            let harmonic = f64::from(harmonic);
            level += (phase * harmonic).sin() / harmonic;
        }
        let position = usize::try_from(index_in_period).unwrap_or(0) * FRAME_SAMPLES + offset;
        let remaining = burst_samples.saturating_sub(position);
        #[allow(clippy::cast_precision_loss)]
        let fade = position.min(remaining).min(FADE_SAMPLES) as f64 / FADE_SAMPLES as f64;
        #[allow(clippy::cast_possible_truncation)]
        {
            *value = (level * LEVEL * fade) as i16;
        }
    }
    pcm
}

fn frame_rms(pcm: &[i16]) -> u32 {
    if pcm.is_empty() {
        return 0;
    }
    let energy: f64 = pcm.iter().map(|sample| f64::from(*sample).powi(2)).sum();
    #[allow(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        clippy::cast_precision_loss
    )]
    let rms = (energy / pcm.len() as f64).sqrt() as u32;
    rms
}

#[derive(Default)]
struct Counters {
    sent: u64,
    dropped: u64,
    muted: u64,
    played: u64,
    loud: u64,
    last_loud_ms: Option<u64>,
    max_gap_ms: u64,
    onsets: Vec<u64>,
    segments: Vec<u64>,
}

fn run(
    shared: &Shared,
    session: u64,
    media: &LiveAudioMediaHandle,
    gate: &VoiceTransmitGate,
    stop: &AtomicBool,
) {
    let started = Instant::now();
    let base_us = u64::try_from(shared.epoch.elapsed().as_micros())
        .unwrap_or(0)
        .saturating_add(1_000_000);
    let mut counters = Counters::default();
    let mut frame: u64 = 0;
    loop {
        if stop.load(Ordering::Acquire) || media.is_stopped() {
            break;
        }
        let speaker = shared.speaker.load(Ordering::Acquire);
        let index_in_period = frame % PERIOD_FRAMES;
        let voiced = speaker && index_in_period < VOICED_FRAMES;
        let pcm = if speaker {
            burst_frame(frame * FRAME_SAMPLES as u64, index_in_period)
        } else {
            vec![0_i16; FRAME_SAMPLES]
        };
        let muted = media.is_muted() || !gate.transmits();
        if !speaker {
            // A listener's microphone hears nothing at all: it submits no
            // capture, so the receive totals of everyone else in the channel
            // count the speaker's frames alone.
        } else if muted {
            if voiced {
                counters.muted += 1;
            }
        } else if let Ok(capture) =
            AudioCaptureFrame::new(pcm, base_us + frame * FRAME_TIMESTAMP_STEP_US)
        {
            match media.submit_capture(capture) {
                MediaQueuePush::Queued => {
                    if voiced {
                        counters.sent += 1;
                        shared.totals.sent.fetch_add(1, Ordering::AcqRel);
                        if index_in_period == 0 {
                            counters.segments.push(now_ms());
                        }
                    }
                }
                MediaQueuePush::DroppedStale => counters.dropped += 1,
                MediaQueuePush::IgnoredMuted => {
                    if voiced {
                        counters.muted += 1;
                    }
                }
            }
        }
        while let Some(played) = media.try_next_playout() {
            counters.played += 1;
            shared.totals.played.fetch_add(1, Ordering::AcqRel);
            if frame_rms(played.pcm()) >= LOUD_RMS {
                let at = now_ms();
                counters.loud += 1;
                shared.totals.loud.fetch_add(1, Ordering::AcqRel);
                match counters.last_loud_ms {
                    Some(last) => {
                        let gap = at.saturating_sub(last);
                        counters.max_gap_ms = counters.max_gap_ms.max(gap);
                        if gap >= ONSET_MIN_GAP_MS {
                            counters.onsets.push(at);
                        }
                    }
                    None => counters.onsets.push(at),
                }
                counters.last_loud_ms = Some(at);
            }
        }
        frame += 1;
        if frame.is_multiple_of(LINE_FRAMES) {
            write_line(shared, session, media, speaker, &mut counters, false);
        }
        let next = started + FRAME * u32::try_from(frame).unwrap_or(u32::MAX);
        let now = Instant::now();
        if next > now {
            std::thread::sleep(next - now);
        }
    }
    let speaker = shared.speaker.load(Ordering::Acquire);
    write_line(shared, session, media, speaker, &mut counters, true);
}

fn write_line(
    shared: &Shared,
    session: u64,
    media: &LiveAudioMediaHandle,
    speaker: bool,
    counters: &mut Counters,
    end: bool,
) {
    let totals = media.receive_totals();
    let live = &shared.totals;
    if end {
        live.done_rx
            .fetch_add(totals.received_frames, Ordering::AcqRel);
        live.done_lost
            .fetch_add(totals.lost_frames, Ordering::AcqRel);
        live.done_late
            .fetch_add(totals.late_frames, Ordering::AcqRel);
        live.live_rx.store(0, Ordering::Release);
        live.live_lost.store(0, Ordering::Release);
        live.live_late.store(0, Ordering::Release);
    } else {
        live.live_rx
            .store(totals.received_frames, Ordering::Release);
        live.live_lost.store(totals.lost_frames, Ordering::Release);
        live.live_late.store(totals.late_frames, Ordering::Release);
    }
    live.max_jitter_ms
        .fetch_max(u64::from(totals.max_jitter_ms), Ordering::AcqRel);
    let line = serde_json::json!({
        "t": now_ms(),
        "pid": std::process::id(),
        "s": session,
        "spk": speaker,
        "sent": counters.sent,
        "drop": counters.dropped,
        "mut": counters.muted,
        "rx": totals.received_frames,
        "lost": totals.lost_frames,
        "late": totals.late_frames,
        "jit": totals.max_jitter_ms,
        "play": counters.played,
        "loud": counters.loud,
        "gap": counters.max_gap_ms,
        "on": std::mem::take(&mut counters.onsets),
        "seg": std::mem::take(&mut counters.segments),
        "end": end,
    });
    counters.max_gap_ms = 0;
    let Ok(mut text) = serde_json::to_string(&line) else {
        return;
    };
    text.push('\n');
    if let Some(file) = shared.stats.lock_unpoisoned().as_mut() {
        let _ = file.write_all(text.as_bytes());
    }
}
