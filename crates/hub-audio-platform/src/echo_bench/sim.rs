//! One call on one laptop in virtual time: the session's 20 ms ticks, the real playback pipeline
//! and callback ring, an output and an input device on clocks of their own, a synthetic room
//! between them, and what a tap of the system's whole output would hand back.

use std::collections::VecDeque;

use hub_audio::{EchoReference, FRAME_SAMPLES_PER_CHANNEL, PROCESSING_BLOCK_SAMPLES};

use super::signals::{Noise, RATE, room};
use crate::{
    DesktopAudioPipeline, MonoResampler, callback_ring::CallbackRing, echo_reference::ReferenceFeed,
};

/// The devices of one kind of laptop: nominal rates, callback sizes and latencies.
#[derive(Clone, Copy)]
pub(super) struct Profile {
    pub(super) name: &'static str,
    pub(super) out_rate: u32,
    pub(super) out_period: usize,
    pub(super) in_rate: u32,
    pub(super) in_period: usize,
    pub(super) out_latency_ms: f64,
    pub(super) in_latency_ms: f64,
    /// How late the tap of the system's output delivers a block, after the callback made it.
    pub(super) tap_latency_ms: f64,
    /// The input device's clock against the output's.
    pub(super) drift_ppm: f64,
}

pub(super) const WINDOWS: Profile = Profile {
    name: "WASAPI 48 kHz, 10 ms",
    out_rate: 48_000,
    out_period: 480,
    in_rate: 48_000,
    in_period: 480,
    out_latency_ms: 22.0,
    in_latency_ms: 10.0,
    tap_latency_ms: 15.0,
    drift_ppm: 0.0,
};

pub(super) const MAC: Profile = Profile {
    name: "Core Audio 48 kHz, 512",
    out_rate: 48_000,
    out_period: 512,
    in_rate: 48_000,
    in_period: 512,
    out_latency_ms: 18.0,
    in_latency_ms: 6.0,
    tap_latency_ms: 15.0,
    drift_ppm: 0.0,
};

pub(super) const MAC_44: Profile = Profile {
    name: "Core Audio out 44.1 kHz, in 48 kHz",
    out_rate: 44_100,
    ..MAC
};

/// What happens in the call, in seconds.
#[derive(Clone, Default)]
pub(super) struct Scene {
    pub(super) seconds: f64,
    /// The call's mix at 48 kHz, one frame a tick.
    pub(super) far: Vec<f32>,
    /// The mix has nothing at all to play here (`playout` answers `None`).
    pub(super) far_absent: Vec<(f64, f64)>,
    /// What other apps play on the same output.
    pub(super) others: Vec<f32>,
    pub(super) near: Vec<f32>,
    /// Muted from, to, and how long the session still drops frames after the unmute.
    pub(super) muted: Vec<(f64, f64, f64)>,
    /// The input device delivers nothing: what it heard is lost.
    pub(super) capture_lost: Vec<(f64, f64)>,
    /// The session's thread stands still: its ticks are skipped.
    pub(super) session_stalls: Vec<(f64, f64)>,
    /// The system's tap delivers nothing.
    pub(super) tap_lost: Vec<(f64, f64)>,
    /// The system's tap delivers silence, as one the system refused does.
    pub(super) tap_silent: Vec<(f64, f64)>,
    /// How much quieter the microphone hears the speakers.
    pub(super) echo_loss_db: f32,
}

/// One 20 ms capture frame as it reaches the chain, with every reference a chain may choose.
pub(super) struct Captured {
    pub(super) at: f64,
    pub(super) pcm: Vec<i16>,
    pub(super) clean: Vec<i16>,
    pub(super) discontinuous: bool,
    /// What the output callback played of ours, since the last frame, in 10 ms blocks.
    pub(super) own: Vec<Vec<i16>>,
    /// The whole system's output; empty while its tap delivers nothing.
    pub(super) system: Vec<Vec<i16>>,
    /// Ours plus the others', the others' arriving as late as their tap.
    pub(super) both: Vec<Vec<i16>>,
    /// What the audio worker's own feed hands over, without a tap and with one.
    pub(super) fed: EchoReference,
    pub(super) fed_tap: EchoReference,
}

/// What hears the call: every canceller under test.
pub(super) trait Listener {
    fn tick(&mut self, mix: Option<&[i16]>);
    fn capture(&mut self, frame: &Captured);
}

/// Resamples a device's samples to 48 kHz and hands on whole 10 ms blocks.
struct Blocks {
    resampler: Option<MonoResampler>,
    input: Vec<f32>,
    out: VecDeque<f32>,
}

impl Blocks {
    fn new(rate: u32) -> Self {
        Self {
            resampler: (rate != 48_000).then(|| MonoResampler::capture_to_hub(rate).unwrap()),
            input: Vec::new(),
            out: VecDeque::new(),
        }
    }

    fn push(&mut self, samples: &[f32]) {
        let Some(resampler) = &mut self.resampler else {
            self.out.extend(samples);
            return;
        };
        self.input.extend_from_slice(samples);
        while self.input.len() >= resampler.input_frames_next() {
            let needed = resampler.input_frames_next();
            let input: Vec<f32> = self.input.drain(..needed).collect();
            self.out.extend(resampler.process(&input).unwrap());
        }
    }

    fn take(&mut self) -> Vec<Vec<i16>> {
        let count = self.out.len() / PROCESSING_BLOCK_SAMPLES;
        (0..count)
            .map(|_| {
                self.out
                    .drain(..PROCESSING_BLOCK_SAMPLES)
                    .map(|x| (x.clamp(-1.0, 1.0) * 32_767.0).round() as i16)
                    .collect()
            })
            .collect()
    }
}

fn inside(spans: &[(f64, f64)], t: f64) -> bool {
    spans.iter().any(|&(from, to)| (from..to).contains(&t))
}

/// `signal` at the fractional position `at`, by a 16-tap windowed sinc.
fn interpolate(signal: &[f32], at: f64) -> f32 {
    let base = at.floor();
    let fraction = (at - base) as f32;
    let base = base as i64;
    if fraction < 1e-6 {
        return usize::try_from(base)
            .ok()
            .and_then(|index| signal.get(index))
            .copied()
            .unwrap_or(0.0);
    }
    (-7..=8_i64)
        .map(|offset| {
            let Some(&sample) = usize::try_from(base + offset)
                .ok()
                .and_then(|index| signal.get(index))
            else {
                return 0.0;
            };
            let x = (offset as f32 - fraction) * std::f32::consts::PI;
            if x.abs() < 1e-5 {
                return sample;
            }
            sample * x.sin() / x * (0.5 + 0.5 * (x / 8.5).cos())
        })
        .sum()
}

/// What one run of the call did to the reference and the echo, before any canceller.
#[derive(Default)]
pub(super) struct Report {
    pub(super) playback_missing: u64,
    pub(super) playback_trimmed: u64,
}

/// Runs the call and tells `listeners` everything in order.
pub(super) fn run(profile: Profile, scene: &Scene, listeners: &mut [Box<dyn Listener>]) -> Report {
    let taps: Vec<f32> = room(0.25, 77).into_iter().rev().collect();
    let echo_gain = 10.0_f32.powf(-scene.echo_loss_db / 20.0);
    let out_rate = f64::from(profile.out_rate);
    let in_rate = f64::from(profile.in_rate) * (1.0 + profile.drift_ppm * 1e-6);
    let ring = CallbackRing::new(profile.out_rate as usize / 5);
    let mut pipeline = DesktopAudioPipeline::new(profile.in_rate, profile.out_rate).unwrap();
    let mut clean_pipeline = DesktopAudioPipeline::new(profile.in_rate, profile.out_rate).unwrap();
    let mut playout: VecDeque<Vec<i16>> = VecDeque::new();
    let mut own = Blocks::new(profile.out_rate);
    let mut system = Blocks::new(profile.out_rate);
    let mut both = Blocks::new(profile.out_rate);
    let mut feed = ReferenceFeed::new(profile.out_rate).unwrap();
    let mut feed_tap = ReferenceFeed::new(profile.out_rate).unwrap();
    // Blocks of the system tap on their way: when they arrive, the whole mix, the others alone.
    let mut tapped: VecDeque<(f64, Vec<f32>, Vec<f32>)> = VecDeque::new();
    let mut others_waiting: VecDeque<f32> = VecDeque::new();
    let mut speaker: Vec<f32> = vec![0.0; taps.len() - 1];
    let mut echo: Vec<f32> = Vec::new();
    let mut hiss = Noise::new(4_242);
    let mut jitter = Noise::new(99);

    let (mut tick, mut out_call, mut in_call) = (0_usize, 0_usize, 0_usize);
    let mut discontinuous = true;
    let mut waiting = Waiting::default();
    let mut buffer = vec![0.0_f32; profile.out_period];
    let mut last_tick_at = 0.0_f64;
    loop {
        let tick_at =
            (0.02 * (tick + 1) as f64 + f64::from(jitter.next().abs()) * 0.000_3).max(last_tick_at);
        let out_at = (out_call * profile.out_period) as f64 / out_rate + 0.003;
        let in_end = ((in_call + 1) * profile.in_period) as f64 / in_rate;
        let in_at = in_end + profile.in_latency_ms / 1_000.0;
        let now = tick_at.min(out_at).min(in_at);
        if now >= scene.seconds {
            break;
        }
        if now == tick_at {
            last_tick_at = tick_at;
            let index = tick;
            tick += 1;
            if inside(&scene.session_stalls, now) {
                continue;
            }
            let mix = (!inside(&scene.far_absent, now)).then(|| {
                let from = index * FRAME_SAMPLES_PER_CHANNEL;
                (from..from + FRAME_SAMPLES_PER_CHANNEL)
                    .map(|at| (scene.far.get(at).copied().unwrap_or(0.0) * 32_767.0) as i16)
                    .collect::<Vec<_>>()
            });
            for listener in listeners.iter_mut() {
                listener.tick(mix.as_deref());
            }
            if let Some(mix) = mix {
                if playout.len() == 8 {
                    playout.pop_front();
                }
                playout.push_back(mix);
            }
        } else if now == out_at {
            ring.fill_interleaved(&mut buffer, 1);
            own.push(&buffer);
            feed.played(&buffer).unwrap();
            feed_tap.played(&buffer).unwrap();
            let from = out_call * profile.out_period;
            let others: Vec<f32> = (from..from + profile.out_period)
                .map(|at| scene.others.get(at).copied().unwrap_or(0.0))
                .collect();
            let whole: Vec<f32> = buffer.iter().zip(&others).map(|(a, b)| a + b).collect();
            for &sample in &whole {
                let x = sample.clamp(-1.0, 1.0);
                // A small speaker bends a little at its loudest.
                speaker.push(x - 0.1 * x * x * x);
                let window = &speaker[speaker.len() - taps.len()..];
                echo.push(dot(window, &taps));
            }
            // Ours now, the others' from what their tap delivered so far.
            let summed: Vec<f32> = buffer
                .iter()
                .map(|a| a + others_waiting.pop_front().unwrap_or(0.0))
                .collect();
            both.push(&summed);
            if !inside(&scene.tap_lost, now) {
                let whole = if inside(&scene.tap_silent, now) {
                    vec![0.0; whole.len()]
                } else {
                    whole
                };
                tapped.push_back((now + profile.tap_latency_ms / 1_000.0, whole, others));
            }
            out_call += 1;
        } else {
            let first = in_call * profile.in_period;
            in_call += 1;
            let lost = inside(&scene.capture_lost, now);
            let mut heard = Vec::with_capacity(profile.in_period);
            let mut clean = Vec::with_capacity(profile.in_period);
            for index in first..first + profile.in_period {
                let t = index as f64 / in_rate;
                let voice = interpolate(
                    &scene.near,
                    index as f64 * RATE as f64 / f64::from(profile.in_rate),
                ) + hiss.next() * 0.000_5;
                assert!(voice.is_finite());
                let back = interpolate(
                    &echo,
                    (t - 0.003 - profile.out_latency_ms / 1_000.0) * out_rate,
                );
                heard.push(voice + back * echo_gain);
                clean.push(voice);
            }
            while tapped.front().is_some_and(|(at, ..)| *at <= now) {
                let (_, whole, others) = tapped.pop_front().unwrap();
                system.push(&whole);
                others_waiting.extend(others);
            }
            // The worker's pass, woken by the capture.
            let muted = scene
                .muted
                .iter()
                .any(|&(from, to, _)| (from..to).contains(&now));
            let held = scene
                .muted
                .iter()
                .any(|&(_, to, hold)| (to..to + hold).contains(&now));
            waiting.0.extend(own.take());
            let from_tap = system.take();
            for block in &from_tap {
                let block: Vec<f32> = block.iter().map(|&x| f32::from(x) / 32_767.0).collect();
                feed_tap.tapped(&block);
            }
            waiting.1.extend(from_tap);
            waiting.2.extend(both.take());
            if muted {
                heard.fill(0.0);
                clean.fill(0.0);
            }
            if lost {
                discontinuous = true;
            } else {
                pipeline.push_capture(&heard).unwrap();
                clean_pipeline.push_capture(&clean).unwrap();
            }
            loop {
                let ready = pipeline.capture_frames_ready();
                let Some(pcm) = pipeline.next_capture_frame() else {
                    break;
                };
                let clean = clean_pipeline.next_capture_frame().unwrap();
                let (own, system, both) = std::mem::take(&mut waiting);
                let (fed, fed_tap) = (feed.take(ready), feed_tap.take(ready));
                if muted {
                    discontinuous = true;
                } else {
                    let frame = Captured {
                        at: now,
                        pcm,
                        clean,
                        discontinuous: std::mem::take(&mut discontinuous),
                        own,
                        system,
                        both,
                        fed,
                        fed_tap,
                    };
                    if !held {
                        for listener in listeners.iter_mut() {
                            listener.capture(&frame);
                        }
                    }
                }
            }
            for _ in 0..4 {
                let Some(mix) = playout.pop_front() else {
                    break;
                };
                pipeline.queue_playout(&mix).unwrap();
            }
            let samples = pipeline.drain_playback_for_device(ring.len()).unwrap();
            ring.push(&samples);
        }
    }
    Report {
        playback_missing: ring.report().missing,
        playback_trimmed: pipeline.report().playback_samples_trimmed,
    }
}

/// Reference blocks played since the last whole capture frame: ours, the system's, both.
type Waiting = (Vec<Vec<i16>>, Vec<Vec<i16>>, Vec<Vec<i16>>);

fn dot(a: &[f32], b: &[f32]) -> f32 {
    let mut lanes = [0.0_f32; 16];
    for (a, b) in a.chunks_exact(16).zip(b.chunks_exact(16)) {
        for (lane, (a, b)) in lanes.iter_mut().zip(a.iter().zip(b)) {
            *lane += a * b;
        }
    }
    let done = a.len() / 16 * 16;
    lanes.iter().sum::<f32>()
        + a[done..]
            .iter()
            .zip(&b[done..])
            .map(|(a, b)| a * b)
            .sum::<f32>()
}
