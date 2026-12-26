//! The offline echo bench (`cargo test --release -p hub-audio-platform echo_bench -- --ignored
//! --nocapture`): a call on a laptop's speakers and microphone in virtual time (`sim`), from the
//! real playback pipeline, callback ring and voice processing and synthetic signals alone
//! (`signals`). Every way to give the canceller its reference hears the same call, and the table
//! says how much echo each one leaves and what it costs the near voice.
//!
//! The figures compare references with each other. They are not speech quality, and no real
//! device was heard.

mod signals;
mod sim;

use std::{
    cell::RefCell,
    collections::VecDeque,
    rc::Rc,
    time::{Duration, Instant},
};

use hub_audio::{
    AudioChannels, CaptureChain, EchoStats, FRAME_SAMPLES_PER_CHANNEL, PROCESSING_BLOCK_SAMPLES,
    VoiceProcessingConfig, VoiceProcessor,
};

use crate::echo_reference::ReferenceFeed;
use signals::{db, level, music, power, speech};
use sim::{Captured, Listener, MAC, MAC_44, Profile, Scene, WINDOWS};

type Block = [f32; PROCESSING_BLOCK_SAMPLES];

fn block(pcm: &[i16]) -> Block {
    let mut out = [0.0; PROCESSING_BLOCK_SAMPLES];
    for (out, &sample) in out.iter_mut().zip(pcm) {
        *out = f32::from(sample) / 32_768.0;
    }
    out
}

/// Where a canceller under test gets its reference.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Reference {
    /// The capture chain of 0.0.4: the mix at the session's tick, one block a capture block.
    Before,
    /// The capture chain itself with the mix alone, as a phone runs it.
    Mix,
    /// The capture chain itself with what the audio worker hands it: this app's own sound.
    Worker,
    /// The same with the tap of the system running.
    WorkerTap,
    /// What the output callback played of ours, handed over with the capture.
    Own,
    /// The whole system's output, handed over with the capture.
    System,
    /// Ours plus the other apps'.
    Both,
    /// None: the voice alone, without any echo in the microphone.
    Clean,
}

/// What a canceller made of the call.
#[derive(Default)]
struct Heard {
    out: Vec<f32>,
    spent: Duration,
    stats: Vec<(f64, EchoStats)>,
}

/// The capture chain as the voice session drives it.
struct Chain {
    reference: Reference,
    chain: CaptureChain,
    heard: Rc<RefCell<Heard>>,
}

impl Listener for Chain {
    fn tick(&mut self, mix: Option<&[i16]>) {
        self.chain
            .feed_render(mix.unwrap_or(&[0; FRAME_SAMPLES_PER_CHANNEL]));
    }

    fn capture(&mut self, frame: &Captured) {
        let started = Instant::now();
        let reference = match self.reference {
            Reference::Worker => Some(&frame.fed),
            Reference::WorkerTap => Some(&frame.fed_tap),
            _ => None,
        };
        let out = self
            .chain
            .process_with_reference(&frame.pcm, reference, frame.discontinuous)
            .unwrap();
        let mut heard = self.heard.borrow_mut();
        heard.spent += started.elapsed();
        heard
            .out
            .extend(out.pcm.iter().map(|&x| f32::from(x) / 32_768.0));
        if let Some(stats) = self
            .chain
            .take_echo_report()
            .and_then(|report| report.canceller)
        {
            heard.stats.push((frame.at, stats));
        }
    }
}

struct Canceller {
    reference: Reference,
    processor: VoiceProcessor,
    pending: VecDeque<Block>,
    /// The capture held back, so a reference that arrives late still comes first.
    delay: VecDeque<f32>,
    heard: Rc<RefCell<Heard>>,
}

impl Canceller {
    fn new(reference: Reference, delay_ms: usize) -> (Self, Rc<RefCell<Heard>>) {
        let heard = Rc::new(RefCell::new(Heard::default()));
        let canceller = Self {
            reference,
            processor: VoiceProcessor::new(
                VoiceProcessingConfig::default(),
                48_000,
                AudioChannels::Mono,
            )
            .unwrap(),
            pending: VecDeque::new(),
            delay: std::iter::repeat_n(0.0, delay_ms * 48).collect(),
            heard: Rc::clone(&heard),
        };
        (canceller, heard)
    }
}

impl Listener for Canceller {
    fn tick(&mut self, mix: Option<&[i16]>) {
        let mix = match (self.reference, mix) {
            (Reference::Before, Some(mix)) => mix,
            _ => return,
        };
        for half in mix.chunks_exact(PROCESSING_BLOCK_SAMPLES) {
            if self.pending.len() == 16 {
                self.pending.pop_front();
            }
            self.pending.push_back(block(half));
        }
    }

    fn capture(&mut self, frame: &Captured) {
        let started = Instant::now();
        let blocks = match self.reference {
            Reference::Own => &frame.own[..],
            Reference::System => &frame.system[..],
            Reference::Both => &frame.both[..],
            _ => &[],
        };
        if frame.discontinuous {
            self.pending.clear();
        }
        self.pending.extend(blocks.iter().map(|b| block(b)));
        let pcm = if self.reference == Reference::Clean {
            &frame.clean
        } else {
            &frame.pcm
        };
        let mut heard = self.heard.borrow_mut();
        for (index, half) in pcm.chunks_exact(PROCESSING_BLOCK_SAMPLES).enumerate() {
            let renders = match self.reference {
                Reference::Before | Reference::Clean => 1,
                _ if index == 0 => self.pending.len().div_ceil(2),
                _ => self.pending.len(),
            };
            for _ in 0..renders {
                let render = self.pending.pop_front().unwrap_or([0.0; 480]);
                self.processor.process_render_10ms(&render).unwrap();
            }
            self.delay.extend(block(half));
            let mut near = [0.0; PROCESSING_BLOCK_SAMPLES];
            for near in &mut near {
                *near = self.delay.pop_front().unwrap();
            }
            self.processor.process_capture_10ms(&mut near).unwrap();
            heard.out.extend(near);
        }
        heard.spent += started.elapsed();
        if let Some(stats) = self.processor.echo_stats() {
            heard.stats.push((frame.at, stats));
        }
    }
}

/// When each frame was, and the microphone with and without the echo.
type Recorded = (Vec<f64>, Vec<f32>, Vec<f32>);

/// The microphone itself.
struct Microphone(Rc<RefCell<Recorded>>);

impl Listener for Microphone {
    fn tick(&mut self, _mix: Option<&[i16]>) {}

    fn capture(&mut self, frame: &Captured) {
        let mut heard = self.0.borrow_mut();
        heard.0.push(frame.at);
        heard
            .1
            .extend(frame.pcm.iter().map(|&x| f32::from(x) / 32_768.0));
        heard
            .2
            .extend(frame.clean.iter().map(|&x| f32::from(x) / 32_768.0));
    }
}

/// What a window of the call is measured for.
#[derive(Clone, Copy, PartialEq)]
enum Window {
    /// Nobody speaks here: whatever leaves is echo.
    Echo,
    /// The near voice alone, or over the far end.
    Voice,
}

/// The echo left in `out` over `range`: what left beyond the clean chain's own noise, against
/// the echo at the microphone; its level; and how many frames were louder than -50 dBFS.
fn echo_left(out: &[f32], clean: &[f32], mic: &[f32], bare: &[f32]) -> (f64, f64, f64) {
    let echo: Vec<f32> = mic.iter().zip(bare).map(|(a, b)| a - b).collect();
    let left = (power(out) - power(clean)).max(1e-12);
    let frames = out.chunks_exact(FRAME_SAMPLES_PER_CHANNEL);
    let count = frames.len().max(1);
    let audible = frames.filter(|frame| db(power(frame)) > -50.0).count();
    (
        db(left) - db(power(&echo)),
        db(power(out)),
        100.0 * audible as f64 / count as f64,
    )
}

/// How much of the clean chain's voice is still in `out`, in dB lost, and how far everything
/// else in `out` lies below it: per band and 21 ms, so a gain that moves is a loss, not noise.
fn voice_kept(out: &[f32], clean: &[f32]) -> (f64, f64) {
    const SIZE: usize = 1_024;
    // Band edges in FFT bins (47 Hz each): 94 Hz to 8 kHz, wider with frequency.
    const BANDS: [usize; 17] = [
        2, 4, 6, 8, 11, 14, 18, 22, 27, 33, 41, 51, 63, 79, 100, 130, 170,
    ];
    let (mut voice, mut kept, mut rest) = (0.0, 0.0, 0.0);
    for (out, clean) in out.chunks_exact(SIZE).zip(clean.chunks_exact(SIZE)) {
        if db(power(clean)) < -45.0 {
            continue;
        }
        let (out, clean) = (spectrum(out), spectrum(clean));
        for band in BANDS.windows(2) {
            let bins = band[0]..band[1];
            let energy: f64 = clean[bins.clone()]
                .iter()
                .map(|c| c.0 * c.0 + c.1 * c.1)
                .sum();
            let common: f64 = out[bins.clone()]
                .iter()
                .zip(&clean[bins.clone()])
                .map(|(o, c)| o.0 * c.0 + o.1 * c.1)
                .sum();
            let gain = (common / energy.max(1e-12)).max(0.0);
            voice += energy;
            kept += gain * gain * energy;
            rest += out[bins.clone()]
                .iter()
                .zip(&clean[bins])
                .map(|(o, c)| (o.0 - gain * c.0).powi(2) + (o.1 - gain * c.1).powi(2))
                .sum::<f64>();
        }
    }
    (db(voice) - db(kept), db(kept) - db(rest))
}

/// The spectrum of `samples` (a power of two of them) under a Hann window.
fn spectrum(samples: &[f32]) -> Vec<(f64, f64)> {
    let size = samples.len();
    let bits = size.trailing_zeros();
    let mut bins = vec![(0.0, 0.0); size];
    for (index, &sample) in samples.iter().enumerate() {
        let window = 0.5 - 0.5 * (std::f64::consts::TAU * index as f64 / size as f64).cos();
        bins[index.reverse_bits() >> (usize::BITS - bits)].0 = f64::from(sample) * window;
    }
    let mut span = 2;
    while span <= size {
        for start in (0..size).step_by(span) {
            for offset in 0..span / 2 {
                let (sin, cos) = (-std::f64::consts::TAU * offset as f64 / span as f64).sin_cos();
                let (a, b) = (bins[start + offset], bins[start + offset + span / 2]);
                let turned = (b.0 * cos - b.1 * sin, b.0 * sin + b.1 * cos);
                bins[start + offset] = (a.0 + turned.0, a.1 + turned.1);
                bins[start + offset + span / 2] = (a.0 - turned.0, a.1 - turned.1);
            }
        }
        span *= 2;
    }
    bins
}

#[derive(Clone, Copy)]
struct Variant {
    name: &'static str,
    reference: Reference,
    delay_ms: usize,
}

const fn variant(name: &'static str, reference: Reference, delay_ms: usize) -> Variant {
    Variant {
        name,
        reference,
        delay_ms,
    }
}

const PHONE: Variant = variant("now, mix alone (phones)", Reference::Mix, 0);
const NOW: Variant = variant("now", Reference::Worker, 0);
const NOW_TAP: Variant = variant("now, with the tap", Reference::WorkerTap, 20);
const BEFORE: Variant = variant("before (0.0.4)", Reference::Before, 0);
const OWN: Variant = variant("own, at the device", Reference::Own, 0);
const SYSTEM: Variant = variant("system (a)", Reference::System, 0);
const SYSTEM_20: Variant = variant("system (a), +20 ms", Reference::System, 20);
const SYSTEM_40: Variant = variant("system (a), +40 ms", Reference::System, 40);
const BOTH: Variant = variant("own + others (b)", Reference::Both, 0);

/// One table to make: its title, devices, call, windows and variants.
struct Job {
    title: String,
    profile: Profile,
    scene: Scene,
    windows: &'static [(&'static str, f64, f64, Window)],
    variants: &'static [Variant],
}

fn job(
    title: impl Into<String>,
    profile: Profile,
    scene: Scene,
    windows: &'static [(&'static str, f64, f64, Window)],
    variants: &'static [Variant],
) -> Job {
    Job {
        title: title.into(),
        profile,
        scene,
        windows,
        variants,
    }
}

/// Makes the tables three at a time and prints them in order.
fn print_all(jobs: &[Job]) {
    for jobs in jobs.chunks(3) {
        std::thread::scope(|scope| {
            let running: Vec<_> = jobs.iter().map(|job| scope.spawn(|| table(job))).collect();
            for table in running {
                println!("{}", table.join().unwrap());
            }
        });
    }
}

/// Runs one job and writes each window's figures, a row a variant.
fn table(job: &Job) -> String {
    let microphone = Rc::new(RefCell::default());
    let (clean, clean_heard) = Canceller::new(Reference::Clean, 0);
    let mut listeners: Vec<Box<dyn Listener>> = vec![
        Box::new(Microphone(Rc::clone(&microphone))),
        Box::new(clean),
    ];
    let mut heard = Vec::new();
    for variant in job.variants {
        if matches!(
            variant.reference,
            Reference::Mix | Reference::Worker | Reference::WorkerTap
        ) {
            let out = Rc::new(RefCell::new(Heard::default()));
            listeners.push(Box::new(Chain {
                reference: variant.reference,
                chain: CaptureChain::new(VoiceProcessingConfig::default()).unwrap(),
                heard: Rc::clone(&out),
            }));
            heard.push(out);
        } else {
            let (canceller, out) = Canceller::new(variant.reference, variant.delay_ms);
            listeners.push(Box::new(canceller));
            heard.push(out);
        }
    }
    let report = sim::run(job.profile, &job.scene, &mut listeners);
    let microphone = microphone.borrow();
    let (times, mic, bare) = &*microphone;
    let clean = &clean_heard.borrow().out;
    let mut text = format!(
        "### {} -- {} (missing {}, trimmed {})\n| reference |",
        job.title, job.profile.name, report.playback_missing, report.playback_trimmed
    );
    for (name, _, _, kind) in job.windows {
        text += &match kind {
            Window::Echo => format!(" {name}: echo left dB / sent dBFS / audible % |"),
            Window::Voice => format!(" {name}: voice lost dB / rest below dB |"),
        };
    }
    text += " us a frame | ERL/ERLE dB, delay ms |\n";
    for (variant, heard) in job.variants.iter().zip(&heard) {
        let heard = heard.borrow();
        let shift = variant.delay_ms * 48;
        text += &format!("| {} |", variant.name);
        for &(_, from, to, kind) in job.windows {
            let index = |t: f64| times.partition_point(|&at| at < t) * FRAME_SAMPLES_PER_CHANNEL;
            let (from, to) = (index(from), index(to).saturating_sub(shift));
            let out = &heard.out[from + shift..to + shift];
            text += &match kind {
                Window::Echo => {
                    let (left, sent, audible) =
                        echo_left(out, &clean[from..to], &mic[from..to], &bare[from..to]);
                    format!(" {left:.0} / {sent:.0} / {audible:.0} |")
                }
                Window::Voice => {
                    let (lost, rest) = voice_kept(out, &clean[from..to]);
                    format!(" {lost:.1} / {rest:.1} |")
                }
            };
        }
        let frames = (heard.out.len() / FRAME_SAMPLES_PER_CHANNEL).max(1);
        text += &format!(" {:.0} |", heard.spent.as_secs_f64() * 1e6 / frames as f64);
        text += &match heard.stats.last() {
            Some((_, stats)) => format!(
                " {:.0}/{:.0}, {} |\n",
                stats.return_loss_db, stats.enhancement_db, stats.delay_ms
            ),
            None => " - |\n".to_owned(),
        };
    }
    text
}

fn silence_outside(signal: &mut [f32], spans: &[(f64, f64)]) {
    for (index, sample) in signal.iter_mut().enumerate() {
        let t = index as f64 / signals::RATE as f64;
        if !spans.iter().any(|&(from, to)| (from..to).contains(&t)) {
            *sample = 0.0;
        }
    }
}

const SECONDS: f64 = 75.0;
const FAR: [(f64, f64); 2] = [(0.5, 20.0), (30.0, 75.0)];
const NEAR: [(f64, f64); 2] = [(20.0, 30.0), (45.0, 60.0)];
const TALK: [(&str, f64, f64, Window); 5] = [
    ("start 1-6 s", 1.0, 6.0, Window::Echo),
    ("steady 8-20 s", 8.0, 20.0, Window::Echo),
    ("near alone", 20.5, 30.0, Window::Voice),
    ("later 31-45 s", 31.0, 45.0, Window::Echo),
    ("double talk", 46.0, 60.0, Window::Voice),
];

/// A call as laptops hear it: the far voice at -20 dBFS, the near at -26, the echo `echo_loss_db`
/// below what the speakers got.
fn talk() -> Scene {
    let mut far = speech(SECONDS as f32, 118.0, 11);
    silence_outside(&mut far, &FAR);
    level(&mut far, -20.0);
    let mut near = speech(SECONDS as f32, 195.0, 23);
    silence_outside(&mut near, &NEAR);
    level(&mut near, -26.0);
    Scene {
        seconds: SECONDS,
        far,
        near,
        echo_loss_db: 6.0,
        ..Scene::default()
    }
}

fn with_music(mut scene: Scene, spans: &[(f64, f64)]) -> Scene {
    let mut others = music(SECONDS as f32, 5);
    silence_outside(&mut others, spans);
    level(&mut others, -20.0);
    scene.others = others;
    scene
}

const AFTER: [(&str, f64, f64, Window); 3] = [
    ("8-14 s", 8.0, 14.0, Window::Echo),
    ("0-3 s after", 15.0, 18.0, Window::Echo),
    ("3 s on", 18.0, 45.0, Window::Echo),
];

/// The far voice alone for 46 s.
fn far_alone() -> Scene {
    let mut far = speech(46.0, 118.0, 11);
    level(&mut far, -20.0);
    Scene {
        seconds: 46.0,
        far,
        echo_loss_db: 6.0,
        ..Scene::default()
    }
}

#[test]
#[ignore = "a bench, run by hand in release"]
fn own_sound() {
    let rows = &[BEFORE, PHONE, NOW, NOW_TAP];
    let mut jobs: Vec<Job> = [WINDOWS, MAC, MAC_44]
        .into_iter()
        .map(|profile| job("our voices only", profile, talk(), &TALK, rows))
        .collect();
    for drift_ppm in [-100.0, 30.0, 100.0] {
        jobs.push(job(
            format!("our voices, input clock {drift_ppm:+} ppm"),
            Profile { drift_ppm, ..MAC },
            talk(),
            &TALK,
            rows,
        ));
    }
    print_all(&jobs);
}

#[test]
#[ignore = "a bench, run by hand in release"]
fn disturbed() {
    let rows = &[BEFORE, PHONE, NOW, NOW_TAP];
    let mut jobs = Vec::new();
    for profile in [WINDOWS, MAC] {
        let mut add = |title: &str, scene: Scene| {
            jobs.push(job(title, profile, scene, &AFTER, rows));
        };
        add(
            "a mute of 0.8 s, its recheck 200 ms",
            Scene {
                muted: vec![(14.0, 14.8, 0.2)],
                ..far_alone()
            },
        );
        add(
            "200 ms of capture lost",
            Scene {
                capture_lost: vec![(14.5, 14.7)],
                ..far_alone()
            },
        );
        add(
            "the session stalls 400 ms",
            Scene {
                session_stalls: vec![(14.5, 14.9)],
                ..far_alone()
            },
        );
        add(
            "nothing to play for 1 s",
            Scene {
                far_absent: vec![(14.0, 15.0)],
                ..far_alone()
            },
        );
    }
    print_all(&jobs);
}

#[test]
#[ignore = "a bench, run by hand in release"]
fn tap_fails() {
    let rows = &[BEFORE, NOW, NOW_TAP];
    let jobs = [
        job(
            "the tap stops for good at 14.5 s",
            MAC,
            Scene {
                tap_lost: vec![(14.5, 99.0)],
                ..far_alone()
            },
            &AFTER,
            rows,
        ),
        job(
            "the tap stops at 9 s and is back at 14.5 s",
            MAC,
            Scene {
                tap_lost: vec![(9.0, 14.5)],
                ..far_alone()
            },
            &AFTER,
            rows,
        ),
        job(
            "the tap turns silent at 14.5 s (refused)",
            MAC,
            Scene {
                tap_silent: vec![(14.5, 99.0)],
                ..far_alone()
            },
            &AFTER,
            rows,
        ),
        job(
            "the tap was refused from the start",
            MAC,
            Scene {
                tap_silent: vec![(0.0, 99.0)],
                ..far_alone()
            },
            &AFTER,
            rows,
        ),
    ];
    print_all(&jobs);
}

#[test]
#[ignore = "a bench, run by hand in release"]
fn long_call() {
    const LATE: [(&str, f64, f64, Window); 3] = [
        ("minute 1", 10.0, 60.0, Window::Echo),
        ("minute 10", 540.0, 600.0, Window::Echo),
        ("minute 20", 1_140.0, 1_199.0, Window::Echo),
    ];
    let jobs: Vec<Job> = [-100.0, -30.0, 30.0]
        .into_iter()
        .map(|drift_ppm| {
            let mut far = speech(1_200.0, 118.0, 11);
            level(&mut far, -20.0);
            job(
                format!("20 minutes, input clock {drift_ppm:+} ppm"),
                Profile { drift_ppm, ..MAC },
                Scene {
                    seconds: 1_200.0,
                    far,
                    echo_loss_db: 6.0,
                    ..Scene::default()
                },
                &LATE,
                &[BEFORE, PHONE, NOW, NOW_TAP],
            )
        })
        .collect();
    print_all(&jobs);
}

#[test]
#[ignore = "a bench, run by hand in release"]
fn other_apps() {
    let rows = &[BEFORE, NOW, NOW_TAP, BOTH];
    let mut jobs = Vec::new();
    for profile in [WINDOWS, MAC] {
        let mut alone = talk();
        alone.far = Vec::new();
        jobs.push(job(
            "other apps' music only",
            profile,
            with_music(alone, &FAR),
            &TALK,
            rows,
        ));
        jobs.push(job(
            "music and our voices together",
            profile,
            with_music(talk(), &FAR),
            &TALK,
            rows,
        ));
    }
    print_all(&jobs);
}

/// A headset: the microphone hears nothing of what plays, however loud, and the voice must not
/// pay for a reference that has no echo.
#[test]
#[ignore = "a bench, run by hand in release"]
fn headset() {
    const VOICE: [(&str, f64, f64, Window); 3] = [
        ("0-2 s", 0.0, 2.0, Window::Voice),
        ("2-8 s", 2.0, 8.0, Window::Voice),
        ("8-60 s", 8.0, 60.0, Window::Voice),
    ];
    let always = [(0.0, 60.0)];
    let mut near = speech(60.0, 195.0, 23);
    level(&mut near, -26.0);
    let scene = |echo_loss_db: f32, far_too: bool| {
        let mut scene = Scene {
            seconds: 60.0,
            near: near.clone(),
            echo_loss_db,
            ..Scene::default()
        };
        if far_too {
            scene.far = speech(60.0, 118.0, 11);
            level(&mut scene.far, -20.0);
        }
        scene
    };
    let rows = &[BEFORE, NOW, NOW_TAP];
    print_all(&[
        job(
            "headset, music all the time",
            WINDOWS,
            with_music(scene(120.0, false), &always),
            &VOICE,
            rows,
        ),
        job(
            "headset, a voice all the time",
            WINDOWS,
            scene(120.0, true),
            &VOICE,
            rows,
        ),
        job(
            "headset that leaks a little (45 dB), music all the time",
            WINDOWS,
            with_music(scene(45.0, false), &always),
            &VOICE,
            rows,
        ),
    ]);
}

/// What one 20 ms frame costs, one chain at a time on an otherwise idle thread.
#[test]
#[ignore = "a bench, run by hand in release"]
fn cost() {
    const EACH: [&[Variant]; 4] = [&[BEFORE], &[PHONE], &[NOW], &[NOW_TAP]];
    for variant in EACH {
        let mut scene = with_music(far_alone(), &[(0.0, 46.0)]);
        scene.near = speech(46.0, 195.0, 23);
        level(&mut scene.near, -26.0);
        let text = table(&job("cost", MAC_44, scene, &[], variant));
        println!("{}", text.lines().last().unwrap());
    }
    // The worker's feed beside it, which resamples where the output is not at 48 kHz.
    for rate_hz in [48_000_usize, 44_100] {
        let mut feed = ReferenceFeed::new(u32::try_from(rate_hz).unwrap()).unwrap();
        let device = speech(1.0, 118.0, 11);
        let tapped = vec![0.1; PROCESSING_BLOCK_SAMPLES];
        let started = Instant::now();
        const FRAMES: usize = 5_000;
        let mut handed = 0;
        for frame in 0..FRAMES {
            for _ in 0..2 {
                let from = frame % 40 * 441;
                feed.played(&device[from..from + rate_hz / 100]).unwrap();
                feed.tapped(&tapped);
            }
            handed += feed.take(1).pcm().len();
        }
        assert!(handed > 0);
        println!(
            "| the worker's feed, output at {rate_hz} Hz | {:.0} |",
            started.elapsed().as_secs_f64() * 1e6 / FRAMES as f64
        );
    }
}

#[test]
#[ignore = "a bench, run by hand in release"]
fn other_apps_levels() {
    let mut jobs = Vec::new();
    for echo_loss_db in [6.0, 14.0, 22.0] {
        let mut music_only = Scene {
            echo_loss_db,
            ..talk()
        };
        music_only.far = Vec::new();
        let voices = Scene {
            echo_loss_db,
            ..talk()
        };
        jobs.push(job(
            format!("music only, echo loss {echo_loss_db} dB"),
            MAC,
            with_music(music_only, &FAR),
            &TALK,
            &[BEFORE, SYSTEM, SYSTEM_20, BOTH],
        ));
        jobs.push(job(
            format!("our voices only, echo loss {echo_loss_db} dB"),
            MAC,
            voices,
            &TALK,
            &[BEFORE, OWN],
        ));
    }
    print_all(&jobs);
}

#[test]
#[ignore = "a bench, run by hand in release"]
fn tap_latency() {
    let jobs: Vec<Job> = [15.0, 30.0, 45.0, 60.0]
        .into_iter()
        .map(|tap_latency_ms| {
            job(
                format!("our voices, the tap {tap_latency_ms} ms late"),
                Profile {
                    tap_latency_ms,
                    ..MAC
                },
                talk(),
                &TALK,
                &[OWN, SYSTEM, SYSTEM_20, SYSTEM_40, NOW_TAP],
            )
        })
        .collect();
    print_all(&jobs);
}
