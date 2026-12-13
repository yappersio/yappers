//! Measurements of the native capture on this machine, run by hand (they
//! are ignored): `cargo test -p hub-desktop --lib native_measure -- --ignored
//! --nocapture`. Each prints one JSON line a second. Nothing is shown on the
//! screen; a window is only read.
//!
//! - `native_measure_monitor`: the whole primary monitor through the full
//!   capture, encoder replaced by a counter.
//! - `native_measure_region`: Desktop Duplication cropped to a region of the
//!   primary monitor (`HUB_MEASURE_REGION=left,top,right,bottom`, default
//!   1280x720 at the origin), the crop path a window share takes.
//! - `native_measure_window`: the animated game window whose handle is in
//!   `HUB_MEASURE_WINDOW`. Resize and cover it during the run to exercise
//!   both the monitor crop and Windows Graphics Capture.
//! - `native_measure_live_resize`: run alone on an unlocked desktop. Measures
//!   the pump through a live 1080p30 -> 720p15 -> 1080p30 change.
//! - `native_measure_encoded`: the whole primary monitor through the full
//!   capture and Media Foundation's encoder: frames, keyframes and bytes a
//!   second, and whether every keyframe carries its parameter sets.

use std::{
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

use hub_app::{ShareBestFor, ShareFrameRate, ShareQuality, ShareResolution};

use super::super::{
    CaptureConfig, CaptureEnd, CaptureSink, FrameVerdict, NativeFrame, RateTargets,
};
use super::capture::{self, Encode, Target};
use super::gpu::{Converter, Duplicator, Gpu, Nv12};
use super::pump::{Pump, Step};
use super::select::Rect;
use super::sources;

const SECONDS: u64 = 10;

/// An encoder that only counts: one empty frame per picture.
struct Counter;

impl Encode for Counter {
    fn encode(
        &mut self,
        _input: super::encoder::Input<'_>,
        timestamp_us: u64,
        keyframe: bool,
    ) -> windows::core::Result<Vec<NativeFrame>> {
        Ok(vec![NativeFrame {
            keyframe,
            timestamp_us,
            capture_unix_us: 0,
            payload: Vec::new(),
        }])
    }

    fn set_rate(&mut self, _rate: RateTargets) {}
}

#[derive(Default)]
struct Ended(Mutex<Option<CaptureEnd>>);

impl CaptureSink for Ended {
    fn video(&self, _frame: NativeFrame) -> FrameVerdict {
        FrameVerdict::Taken
    }

    fn ended(&self, end: CaptureEnd) {
        *self.0.lock().unwrap() = Some(end);
    }
}

fn config(source: (u32, u32)) -> CaptureConfig {
    let quality = ShareQuality {
        resolution: ShareResolution::P1080,
        frame_rate: ShareFrameRate::Fps60,
        best_for: ShareBestFor::Motion,
    };
    CaptureConfig::of(
        source,
        quality,
        ShareResolution::P1080,
        RateTargets {
            bitrate_bps: quality.target_bps(),
            fps: 60,
        },
    )
    .unwrap()
}

fn run(target: Target, source: (u32, u32)) {
    let sink = Arc::new(Ended::default());
    let started = capture::start(
        target,
        config(source),
        Arc::clone(&sink) as Arc<dyn CaptureSink>,
        Box::new(|_, _| Ok(Box::new(Counter) as Box<dyn Encode>)),
    );
    let capture = match started {
        Ok(capture) => capture,
        Err(failure) => {
            println!("{{\"started\":false,\"failure\":\"{failure:?}\"}}");
            return;
        }
    };
    let control = capture.control();
    for second in 1..=SECONDS {
        std::thread::sleep(Duration::from_secs(1));
        let counts = control.take_counts();
        println!(
            "{{\"s\":{second},\"captured\":{},\"encoded\":{},\"repeated\":{},\"sent\":{},\"cropped\":{}}}",
            counts.captured, counts.encoded, counts.repeated, counts.sent, counts.cropped
        );
    }
    drop(capture);
    println!("{{\"ended\":\"{:?}\"}}", sink.0.lock().unwrap());
}

#[test]
#[ignore = "a measurement on this machine's screen"]
fn native_measure_monitor() {
    let monitor = sources::monitors().first().copied().unwrap().monitor;
    let desktop = monitor.desktop;
    run(
        Target::Monitor(monitor),
        (
            desktop.width().unsigned_abs(),
            desktop.height().unsigned_abs(),
        ),
    );
}

#[test]
#[ignore = "a measurement on this machine's screen"]
fn native_measure_window() {
    use super::RunningCapture;
    use std::sync::atomic::Ordering::Relaxed;
    let Ok(window) = std::env::var("HUB_MEASURE_WINDOW") else {
        println!("HUB_MEASURE_WINDOW is not set");
        return;
    };
    let window: isize = window.parse().unwrap();
    let client = sources::geometry(window).expect("live game window").client;
    let sink = Arc::new(Encoded::default());
    let capture = capture::start(
        Target::Window(window),
        config((
            client.width().unsigned_abs().max(2),
            client.height().unsigned_abs().max(2),
        )),
        Arc::clone(&sink) as Arc<dyn CaptureSink>,
        Box::new(|gpu, config| {
            Ok(Box::new(super::encoder::MfEncoder::new(config, gpu)?) as Box<dyn Encode>)
        }),
    )
    .unwrap();
    let mut last = None;
    let mut changes = 0;
    let _ = capture.take_preview();
    for second in 1..=SECONDS {
        std::thread::sleep(Duration::from_secs(1));
        let counts = capture.control().take_counts();
        let sample = capture.take_preview();
        if let Some(bytes) = sample {
            assert_eq!(bytes.len(), 256 * 144 * 3 / 2);
            if bytes.iter().take(256 * 144).any(|y| *y > 20) {
                if last.as_ref().is_some_and(|previous| previous != &bytes) {
                    changes += 1;
                }
                last = Some(bytes);
            }
        }
        println!(
            "{{\"s\":{second},\"fresh\":{},\"cropped\":{},\"sent\":{},\"changes\":{changes}}}",
            counts.captured, counts.cropped, counts.sent
        );
    }
    assert!(changes > 0, "no changing non-black game pictures");
    assert!(sink.frames.load(Relaxed) > 0);
    assert!(sink.keyframes.load(Relaxed) > 0);
    assert_eq!(sink.keyframes_without_sets.load(Relaxed), 0);
}

#[test]
#[ignore = "a measurement on this machine's screen"]
fn native_measure_region() {
    let region = std::env::var("HUB_MEASURE_REGION")
        .ok()
        .and_then(|value| {
            let sides: Vec<i32> = value
                .split(',')
                .filter_map(|side| side.parse().ok())
                .collect();
            (sides.len() == 4).then(|| Rect::new(sides[0], sides[1], sides[2], sides[3]))
        })
        .unwrap_or(Rect::new(0, 0, 1280, 720));
    let monitor = sources::monitors().first().copied().unwrap().monitor;
    let gpu = Gpu::on_adapter(monitor.adapter).unwrap();
    let mut duplicator = Duplicator::new(&gpu, monitor).unwrap();
    let mut converter =
        Converter::new(&gpu, region.width() as u32, region.height() as u32).unwrap();
    let mut picture = Nv12::default();
    let mut pump = Pump::new(60);
    let epoch = Instant::now();
    let mut deadline = Instant::now();
    let (mut fresh_count, mut encoded, mut repeated, mut busy) = (0, 0, 0, Duration::ZERO);
    let mut second = 1;
    loop {
        let now = Instant::now();
        let now_us = now.duration_since(epoch).as_micros() as u64;
        let fresh = duplicator
            .poll(&gpu, region)
            .map(|polled| polled.fresh)
            .unwrap_or(false);
        fresh_count += u32::from(fresh);
        let step = pump.step(now_us, fresh, true, false);
        if !matches!(step, Step::Idle)
            && let Ok(Some(texture)) = duplicator.picture(&gpu)
        {
            let began = Instant::now();
            assert!(
                converter
                    .convert(&gpu, &texture, region, monitor.rotation)
                    .unwrap()
            );
            // The measurement reads at once: the cost of one whole read.
            converter.submit(&gpu, 0);
            converter.read(&gpu, 0, true, &mut picture).unwrap();
            busy += began.elapsed();
            encoded += 1;
            repeated += u32::from(matches!(step, Step::Repeat { .. }));
        }
        if now.duration_since(epoch) >= Duration::from_secs(second) {
            println!(
                "{{\"s\":{second},\"captured\":{fresh_count},\"encoded\":{encoded},\"repeated\":{repeated},\"convertMs\":{:.2}}}",
                if encoded == 0 {
                    0.0
                } else {
                    busy.as_secs_f64() * 1_000.0 / f64::from(encoded)
                }
            );
            (fresh_count, encoded, repeated, busy) = (0, 0, 0, Duration::ZERO);
            second += 1;
            if second > SECONDS {
                return;
            }
        }
        deadline += Duration::from_micros(pump.interval_us());
        std::thread::sleep(deadline.saturating_duration_since(Instant::now()));
    }
}

/// A sink that counts what the encoder made.
#[derive(Default)]
struct Encoded {
    frames: std::sync::atomic::AtomicU64,
    keyframes: std::sync::atomic::AtomicU64,
    bytes: std::sync::atomic::AtomicU64,
    keyframes_without_sets: std::sync::atomic::AtomicU64,
    stats: Mutex<Vec<super::super::NativeStats>>,
}

impl CaptureSink for Encoded {
    fn video(&self, frame: NativeFrame) -> FrameVerdict {
        use std::sync::atomic::Ordering::Relaxed;
        self.frames.fetch_add(1, Relaxed);
        self.bytes.fetch_add(frame.payload.len() as u64, Relaxed);
        if frame.keyframe {
            self.keyframes.fetch_add(1, Relaxed);
            if !super::encoder::nal_types(&frame.payload).contains(&7) {
                self.keyframes_without_sets.fetch_add(1, Relaxed);
            }
        }
        FrameVerdict::Taken
    }

    fn ended(&self, _end: CaptureEnd) {}

    fn stats(&self, stats: super::super::NativeStats) {
        self.stats.lock().unwrap().push(stats);
    }
}

#[test]
#[ignore = "a measurement on this machine's screen"]
fn native_measure_encoded() {
    use std::sync::atomic::Ordering::Relaxed;
    let monitor = sources::monitors().first().copied().unwrap().monitor;
    let desktop = monitor.desktop;
    let sink = Arc::new(Encoded::default());
    let capture = capture::start(
        Target::Monitor(monitor),
        config((
            desktop.width().unsigned_abs(),
            desktop.height().unsigned_abs(),
        )),
        Arc::clone(&sink) as Arc<dyn CaptureSink>,
        Box::new(|gpu, config| {
            Ok(Box::new(super::encoder::MfEncoder::new(config, gpu)?) as Box<dyn Encode>)
        }),
    )
    .unwrap();
    let mut last = (0, 0, 0);
    for second in 1..=12 {
        std::thread::sleep(Duration::from_secs(1));
        let now = (
            sink.frames.load(Relaxed),
            sink.keyframes.load(Relaxed),
            sink.bytes.load(Relaxed),
        );
        println!(
            "{{\"s\":{second},\"frames\":{},\"keyframes\":{},\"kbit\":{}}}",
            now.0 - last.0,
            now.1 - last.1,
            (now.2 - last.2) * 8 / 1_000
        );
        last = now;
    }
    drop(capture);
    println!(
        "{{\"keyframesWithoutSets\":{},\"stats\":\"{:?}\"}}",
        sink.keyframes_without_sets.load(Relaxed),
        sink.stats.lock().unwrap()
    );
    assert!(sink.frames.load(Relaxed) > 0);
    assert_eq!(sink.keyframes_without_sets.load(Relaxed), 0);
}

#[tokio::test]
#[ignore = "requires exclusive access to an unlocked Windows monitor"]
async fn native_measure_live_resize() {
    use super::{PickedSource, RunningCapture, SurfaceDto};
    use std::sync::atomic::Ordering::Relaxed;
    use tokio::time::{sleep, timeout};

    let monitor = sources::monitors().first().unwrap().monitor;
    let target = Target::Monitor(monitor);
    let source = PickedSource {
        title: String::new(),
        number: None,
        surface: SurfaceDto::Monitor,
        width: monitor.desktop.width().unsigned_abs(),
        height: monitor.desktop.height().unsigned_abs(),
        monitor: None,
        content: Arc::new(target),
    };
    let quality = ShareQuality {
        resolution: ShareResolution::P1080,
        frame_rate: ShareFrameRate::Fps30,
        best_for: ShareBestFor::Motion,
    };
    let output = |resolution, fps, bitrate_bps| {
        CaptureConfig::of(
            (source.width, source.height),
            quality,
            resolution,
            RateTargets { bitrate_bps, fps },
        )
        .unwrap()
    };
    let high = output(ShareResolution::P1080, 30, quality.target_bps());
    let low = output(ShareResolution::P720, 15, 1_800_000);
    let sink = Arc::new(Encoded::default());
    let capture = capture::start(
        target,
        high,
        Arc::clone(&sink) as Arc<dyn CaptureSink>,
        Box::new(|gpu, config| {
            Ok(Box::new(super::encoder::MfEncoder::new(config, gpu)?) as Box<dyn Encode>)
        }),
    )
    .unwrap();
    let control = capture.control();
    for (index, config) in [high, low, high].into_iter().enumerate() {
        let before = if index == 0 {
            0
        } else {
            let ready = capture
                .prepare_resize(&source, config)
                .expect("same output");
            let commit = timeout(Duration::from_secs(10), ready)
                .await
                .unwrap()
                .unwrap();
            let previous = sink.keyframes.load(Relaxed);
            commit(config.rate).unwrap();
            previous
        };
        timeout(Duration::from_secs(10), async {
            while sink.keyframes.load(Relaxed) == before {
                sleep(Duration::from_millis(20)).await;
            }
        })
        .await
        .expect("keyframe from the live encoder");
        let start = Instant::now();
        let steps = control.steps();
        sleep(Duration::from_secs(3)).await;
        let hz = (control.steps() - steps) as f64 / start.elapsed().as_secs_f64();
        let fps = config.rate.fps;
        println!("{{\"target\":{fps},\"steps_per_second\":{hz:.2}}}");
        assert!(
            (hz - f64::from(fps)).abs() <= 2.0,
            "requested {fps}, measured {hz}"
        );
    }
    assert_eq!(sink.keyframes_without_sets.load(Relaxed), 0);
}
