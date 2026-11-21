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
//! - `native_measure_window`: the window whose handle is in
//!   `HUB_MEASURE_WINDOW`, through the full capture.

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
        _picture: &Nv12,
        timestamp_us: u64,
        keyframe: bool,
    ) -> windows::core::Result<Vec<NativeFrame>> {
        Ok(vec![NativeFrame {
            keyframe,
            timestamp_us,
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
    let Ok(window) = std::env::var("HUB_MEASURE_WINDOW") else {
        println!("HUB_MEASURE_WINDOW is not set");
        return;
    };
    let window: isize = window.parse().unwrap();
    let client = sources::geometry(window).map_or(Rect::new(0, 0, 1280, 720), |each| each.client);
    run(
        Target::Window(window),
        (
            client.width().unsigned_abs().max(2),
            client.height().unsigned_abs().max(2),
        ),
    );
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
        let step = pump.step(now_us, fresh, true);
        if !matches!(step, Step::Idle)
            && let Ok(Some(texture)) = duplicator.picture(&gpu)
        {
            let began = Instant::now();
            converter.convert(&gpu, &texture, region).unwrap();
            converter.read(&gpu, &mut picture).unwrap();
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
