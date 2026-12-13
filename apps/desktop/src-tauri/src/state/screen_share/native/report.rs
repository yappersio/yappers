//! A native capture's `video: pipeline report` (video-engine plan, step V0):
//! one JSON line every stats window and one when the capture stops, so a
//! run on real machines can be measured and compared with the next. Numbers
//! and closed words only.
//!
//! The share's own numbers (frames sent, keyframe requests by cause, lane
//! skips, each child's round trip and congestion window) are hub-app's
//! `video: sharer report`; a viewer's are hub-app's `video: viewer report`
//! and the page's `media: stats`.

use hub_app::VideoSummary;
use serde::Serialize;

/// The most samples one window keeps of each timing; past it the oldest
/// half is let go.
const MAX_SAMPLES: usize = 4_096;

/// Why a keyframe was encoded.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum KeyframeCause {
    /// The capture's first picture.
    Start,
    /// The share asked (a viewer, a join, a lane that skipped).
    Share,
    /// A frame the share turned back broke the chain.
    Refusal,
    /// The encoder made one nobody asked for (a fallback to software).
    Encoder,
}

/// How a step's picture was taken.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum WayUsed {
    Monitor,
    Crop,
    Window,
    /// A window whose own capture had no picture yet: the crop's last one held.
    Held,
    /// No picture (minimized, or nothing yet).
    None,
}

/// The parts of a step that are timed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Stage {
    /// The source's poll: the geometry, the cover test, the new frame.
    Poll,
    /// Crop, scale and convert on the GPU.
    Convert,
    /// The converted picture read back into memory.
    Read,
    /// The encoder's work on one picture.
    Encode,
    /// Handing the encoded frames to the share.
    Push,
    /// The whole step.
    Step,
}

#[derive(Debug, Default, Serialize)]
struct Ways {
    monitor: u64,
    crop: u64,
    window: u64,
    held: u64,
    none: u64,
}

#[derive(Debug, Default, Serialize)]
struct Keyframes {
    start: u32,
    share: u32,
    refusal: u32,
    encoder: u32,
}

#[derive(Debug, Default)]
struct Samples {
    poll: Vec<u32>,
    convert: Vec<u32>,
    read: Vec<u32>,
    encode: Vec<u32>,
    push: Vec<u32>,
    step: Vec<u32>,
}

impl Samples {
    fn of(&mut self, stage: Stage) -> &mut Vec<u32> {
        match stage {
            Stage::Poll => &mut self.poll,
            Stage::Convert => &mut self.convert,
            Stage::Read => &mut self.read,
            Stage::Encode => &mut self.encode,
            Stage::Push => &mut self.push,
            Stage::Step => &mut self.step,
        }
    }
}

/// What a capture counts over one window.
#[derive(Debug, Default)]
pub(crate) struct PipelineCounters {
    steps: u64,
    late_steps: u64,
    ways: Ways,
    last_way: Option<WayUsed>,
    switches: u32,
    cover_changes: u32,
    captured: u64,
    encoded: u64,
    repeated: u64,
    sent: u64,
    dropped_pressure: u64,
    dropped_chain: u64,
    push_refused: u64,
    keyframes: Keyframes,
    keyframe_bytes: Vec<u32>,
    delta_bytes: u64,
    deltas: u64,
    timings: Samples,
}

fn keep(samples: &mut Vec<u32>, value: u32) {
    if samples.len() >= MAX_SAMPLES {
        samples.drain(..MAX_SAMPLES / 2);
    }
    samples.push(value);
}

fn per_second(count: u64, window_ms: u32) -> f64 {
    let rate = count as f64 * 1_000.0 / f64::from(window_ms.max(1));
    (rate * 10.0).round() / 10.0
}

impl PipelineCounters {
    /// One step, taken the way `way`; `late` when it started past its time.
    pub(crate) fn step(&mut self, way: WayUsed, late: bool) {
        self.steps += 1;
        self.late_steps += u64::from(late);
        let slot = match way {
            WayUsed::Monitor => &mut self.ways.monitor,
            WayUsed::Crop => &mut self.ways.crop,
            WayUsed::Window => &mut self.ways.window,
            WayUsed::Held => &mut self.ways.held,
            WayUsed::None => &mut self.ways.none,
        };
        *slot += 1;
        // A switch is a change between two ways that each had a picture.
        if way != WayUsed::None {
            if self.last_way.is_some_and(|last| last != way) {
                self.switches += 1;
            }
            self.last_way = Some(way);
        }
    }

    pub(crate) fn cover_changed(&mut self) {
        self.cover_changes += 1;
    }

    pub(crate) fn time(&mut self, stage: Stage, micros: u64) {
        keep(
            self.timings.of(stage),
            u32::try_from(micros).unwrap_or(u32::MAX),
        );
    }

    pub(crate) fn captured(&mut self) {
        self.captured += 1;
    }

    pub(crate) fn encoded(&mut self, repeat: bool) {
        self.encoded += 1;
        self.repeated += u64::from(repeat);
    }

    /// A step that had a picture to encode and did not: the share's queue
    /// was full (`pressure`), or the chain was broken until a keyframe.
    pub(crate) fn dropped(&mut self, pressure: bool) {
        if pressure {
            self.dropped_pressure += 1;
        } else {
            self.dropped_chain += 1;
        }
    }

    /// An encoded frame of `bytes` the share took.
    pub(crate) fn sent(&mut self, bytes: usize, keyframe: Option<KeyframeCause>) {
        self.sent += 1;
        let bytes = u32::try_from(bytes).unwrap_or(u32::MAX);
        match keyframe {
            Some(cause) => {
                let slot = match cause {
                    KeyframeCause::Start => &mut self.keyframes.start,
                    KeyframeCause::Share => &mut self.keyframes.share,
                    KeyframeCause::Refusal => &mut self.keyframes.refusal,
                    KeyframeCause::Encoder => &mut self.keyframes.encoder,
                };
                *slot += 1;
                keep(&mut self.keyframe_bytes, bytes);
            }
            None => {
                self.deltas += 1;
                self.delta_bytes += u64::from(bytes);
            }
        }
    }

    pub(crate) fn refused(&mut self) {
        self.push_refused += 1;
    }

    /// The report of this window of `window_ms`; the counters start again,
    /// the way in use kept so a switch across two windows counts.
    pub(crate) fn take(&mut self, window_ms: u32, shape: PipelineShape) -> PipelineReport {
        let mut taken = std::mem::take(self);
        self.last_way = taken.last_way;
        let timings = Timings {
            poll: VideoSummary::of(&mut taken.timings.poll),
            convert: VideoSummary::of(&mut taken.timings.convert),
            read: VideoSummary::of(&mut taken.timings.read),
            encode: VideoSummary::of(&mut taken.timings.encode),
            push: VideoSummary::of(&mut taken.timings.push),
            step: VideoSummary::of(&mut taken.timings.step),
        };
        PipelineReport {
            final_report: shape.final_report,
            source: shape.source,
            encoder: shape.encoder,
            width: shape.width,
            height: shape.height,
            target_bps: shape.target_bps,
            target_fps: shape.target_fps,
            gpu_priority_raised: shape.gpu_priority_raised,
            window_ms,
            steps: taken.steps,
            late_steps: taken.late_steps,
            ways: taken.ways,
            switches: taken.switches,
            cover_changes: taken.cover_changes,
            fps: Rates {
                captured: per_second(taken.captured, window_ms),
                encoded: per_second(taken.encoded, window_ms),
                repeated: per_second(taken.repeated, window_ms),
                sent: per_second(taken.sent, window_ms),
                dropped_pressure: per_second(taken.dropped_pressure, window_ms),
                dropped_chain: per_second(taken.dropped_chain, window_ms),
            },
            timings_us: timings,
            keyframes: taken.keyframes,
            keyframe_bytes: VideoSummary::of(&mut taken.keyframe_bytes),
            delta_bytes_mean: taken.delta_bytes.checked_div(taken.deltas).unwrap_or(0),
            push_refused: taken.push_refused,
        }
    }
}

/// What a report says beside its counters.
#[derive(Clone, Copy, Debug)]
pub(crate) struct PipelineShape {
    pub(crate) final_report: bool,
    /// `monitor` or `window`.
    pub(crate) source: &'static str,
    /// `hardware` or `software`.
    pub(crate) encoder: &'static str,
    pub(crate) width: u16,
    pub(crate) height: u16,
    pub(crate) target_bps: u32,
    pub(crate) target_fps: u8,
    /// Whether DXGI raised the capture device's GPU priority.
    pub(crate) gpu_priority_raised: bool,
}

#[derive(Debug, Serialize)]
struct Rates {
    captured: f64,
    encoded: f64,
    repeated: f64,
    sent: f64,
    dropped_pressure: f64,
    dropped_chain: f64,
}

#[derive(Debug, Serialize)]
struct Timings {
    poll: VideoSummary,
    convert: VideoSummary,
    read: VideoSummary,
    encode: VideoSummary,
    push: VideoSummary,
    step: VideoSummary,
}

/// One `video: pipeline report` line.
#[derive(Debug, Serialize)]
pub(crate) struct PipelineReport {
    #[serde(rename = "final")]
    final_report: bool,
    source: &'static str,
    encoder: &'static str,
    width: u16,
    height: u16,
    target_bps: u32,
    target_fps: u8,
    gpu_priority_raised: bool,
    window_ms: u32,
    steps: u64,
    late_steps: u64,
    ways: Ways,
    switches: u32,
    cover_changes: u32,
    fps: Rates,
    timings_us: Timings,
    keyframes: Keyframes,
    keyframe_bytes: VideoSummary,
    delta_bytes_mean: u64,
    push_refused: u64,
}

impl PipelineReport {
    /// Idle pictures and single long frames are not local overload. Check
    /// the median work per step against the actual requested frame period.
    pub(crate) fn local_overrun(&self) -> bool {
        u64::from(self.timings_us.step.p50) * u64::from(self.target_fps) > 1_000_000
    }

    pub(crate) fn log(&self) {
        let report = serde_json::to_string(self).unwrap_or_default();
        tracing::info!(report = %report, "video: pipeline report");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn shape() -> PipelineShape {
        PipelineShape {
            final_report: false,
            source: "window",
            encoder: "hardware",
            width: 1920,
            height: 1080,
            target_bps: 7_000_000,
            target_fps: 60,
            gpu_priority_raised: false,
        }
    }

    #[test]
    fn local_overrun_uses_the_live_cadence_and_ignores_isolated_spikes() {
        let mut counters = PipelineCounters::default();
        for micros in [6_000, 7_000, 50_000] {
            counters.time(Stage::Step, micros);
        }
        assert!(!counters.take(10_000, shape()).local_overrun());
        for fps in [15, 30] {
            let mut settings = shape();
            settings.target_fps = fps;
            for _ in 0..100 {
                counters.time(Stage::Step, 40_000);
            }
            assert_eq!(counters.take(10_000, settings).local_overrun(), fps == 30);
        }
    }

    #[test]
    fn a_report_counts_ways_switches_rates_keyframes_and_timings() {
        let mut counters = PipelineCounters::default();
        for way in [
            WayUsed::Crop,
            WayUsed::Crop,
            WayUsed::None,
            WayUsed::Held,
            WayUsed::Window,
            WayUsed::Crop,
        ] {
            counters.step(way, false);
        }
        counters.step(WayUsed::Crop, true);
        counters.cover_changed();
        for _ in 0..10 {
            counters.captured();
            counters.encoded(false);
        }
        counters.encoded(true);
        counters.dropped(true);
        counters.dropped(false);
        counters.sent(90_000, Some(KeyframeCause::Start));
        counters.sent(30_000, Some(KeyframeCause::Refusal));
        counters.sent(10_000, None);
        counters.sent(20_000, None);
        counters.refused();
        for micros in [1_000, 2_000, 3_000, 40_000] {
            counters.time(Stage::Read, micros);
        }
        let report = counters.take(1_000, shape());
        let json: serde_json::Value =
            serde_json::from_str(&serde_json::to_string(&report).unwrap()).unwrap();
        assert_eq!(json["steps"], 7);
        assert_eq!(json["late_steps"], 1);
        assert_eq!(json["ways"]["crop"], 4);
        assert_eq!(json["ways"]["held"], 1);
        assert_eq!(json["ways"]["none"], 1);
        // crop -> held -> window -> crop: the gap with no picture is no switch.
        assert_eq!(json["switches"], 3);
        assert_eq!(json["cover_changes"], 1);
        assert_eq!(json["fps"]["captured"], 10.0);
        assert_eq!(json["fps"]["encoded"], 11.0);
        assert_eq!(json["fps"]["repeated"], 1.0);
        assert_eq!(json["fps"]["sent"], 4.0);
        assert_eq!(json["fps"]["dropped_pressure"], 1.0);
        assert_eq!(json["fps"]["dropped_chain"], 1.0);
        assert_eq!(json["keyframes"]["start"], 1);
        assert_eq!(json["keyframes"]["refusal"], 1);
        assert_eq!(json["keyframe_bytes"]["max"], 90_000);
        assert_eq!(json["delta_bytes_mean"], 15_000);
        assert_eq!(json["push_refused"], 1);
        assert_eq!(json["timings_us"]["read"]["p50"], 2_000);
        assert_eq!(json["timings_us"]["read"]["max"], 40_000);
        assert_eq!(json["timings_us"]["poll"]["count"], 0);
        assert_eq!(json["final"], false);
        assert_eq!(json["source"], "window");
        assert_eq!(json["gpu_priority_raised"], false);
    }

    #[test]
    fn the_next_window_starts_empty_but_remembers_the_way() {
        let mut counters = PipelineCounters::default();
        counters.step(WayUsed::Crop, false);
        counters.sent(1_000, None);
        let _ = counters.take(10_000, shape());
        counters.step(WayUsed::Window, false);
        let report = counters.take(10_000, shape());
        let json: serde_json::Value =
            serde_json::from_str(&serde_json::to_string(&report).unwrap()).unwrap();
        assert_eq!(json["steps"], 1);
        assert_eq!(json["fps"]["sent"], 0.0);
        assert_eq!(json["switches"], 1);
    }
}
