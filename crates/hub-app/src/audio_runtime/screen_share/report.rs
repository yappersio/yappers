//! The video pipeline's numbers (video-engine plan, step V0): what a
//! publication sent and what a watch received, one JSON line every
//! [`REPORT_EVERY`] and one when it ends, so a run on real machines can be
//! compared with the next. Numbers and closed words only: never an id, a key
//! or a payload.
//!
//! - `video: sharer report` (this crate, every publication, every platform):
//!   frames, bytes and keyframes sent, keyframe sizes, why keyframes were
//!   asked for, lane skips, the targets, and each own child's link (round
//!   trip, congestion window, path).
//! - `video: viewer report` (this crate, every watch): frames delivered to
//!   the app, the capture-to-arrival delay on the two devices' clocks, the
//!   longest gap between two delivered frames, skips and late frames, why
//!   this device asked for keyframes, how many requests one answered and how
//!   long each waited, and how often the app's queue was full.
//!
//! The desktop adds its capture's `video: pipeline report` (Windows native
//! capture) and the page's decode numbers (`media: stats`).

use std::time::Duration;

use serde::Serialize;
use tokio::time::Instant;

/// How often a running publication or watch reports.
pub(crate) const REPORT_EVERY: Duration = Duration::from_secs(10);
/// The most samples one report keeps; past it the oldest half is let go, so
/// a long window costs a bounded amount.
const MAX_SAMPLES: usize = 4_096;
/// A capture-to-arrival delay past this is a clock error, not a delay.
const MAX_ARRIVAL_US: u64 = 60_000_000;

/// The spread of a set of samples: how many, the median, the 95th
/// percentile and the largest (nearest-rank; all 0 without samples).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
pub struct VideoSummary {
    pub count: u32,
    pub p50: u32,
    pub p95: u32,
    pub max: u32,
}

impl VideoSummary {
    /// The summary of `samples`, which it sorts.
    #[must_use]
    pub fn of(samples: &mut [u32]) -> Self {
        if samples.is_empty() {
            return Self::default();
        }
        samples.sort_unstable();
        let rank = |percent: usize| {
            let index = (samples.len() * percent).div_ceil(100).saturating_sub(1);
            samples[index.min(samples.len() - 1)]
        };
        Self {
            count: u32::try_from(samples.len()).unwrap_or(u32::MAX),
            p50: rank(50),
            p95: rank(95),
            max: samples[samples.len() - 1],
        }
    }
}

/// Keeps a sample, letting the oldest half go once [`MAX_SAMPLES`] are kept.
pub(crate) fn keep_sample(samples: &mut Vec<u32>, value: u32) {
    if samples.len() >= MAX_SAMPLES {
        samples.drain(..MAX_SAMPLES / 2);
    }
    samples.push(value);
}

/// Why the publication asked its encoder for a keyframe.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum KeyframeCause {
    /// A viewer's decoder asked (a gap it could not fill).
    Viewer,
    /// An own child's lane could not keep up and skipped to a keyframe.
    Lane,
    /// A viewer joined, or was placed again.
    Join,
    /// A viewer changed its encoding, or showed its stage again.
    Switch,
}

/// The keyframe requests of one window, by cause.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
pub(super) struct KeyframeCauses {
    viewer: u32,
    lane: u32,
    join: u32,
    switch: u32,
}

impl KeyframeCauses {
    pub(super) fn count(&mut self, cause: KeyframeCause) {
        let slot = match cause {
            KeyframeCause::Viewer => &mut self.viewer,
            KeyframeCause::Lane => &mut self.lane,
            KeyframeCause::Join => &mut self.join,
            KeyframeCause::Switch => &mut self.switch,
        };
        *slot = slot.saturating_add(1);
    }
}

/// Why a watch asked its publisher for a keyframe.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum WatchKeyframeCause {
    /// A gap was not filled in time, or the reorder buffer was full.
    Gap,
    /// The application has room again after its queue was full.
    App,
    /// The publisher goes on, and nothing to show came for a while.
    Stall,
    /// The page asked: its decoder lost the chain, or its picture stands
    /// still.
    Page,
}

/// The keyframe requests of one watch's window, by cause.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
struct WatchKeyframeCauses {
    gap: u32,
    app: u32,
    stall: u32,
    page: u32,
}

/// One own child's link as the report shows it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub(super) struct ChildLink {
    pub(super) relayed: bool,
    pub(super) rtt_ms: Option<u32>,
    pub(super) cwnd_bytes: Option<u64>,
}

/// What one publication counted since its last report.
#[derive(Debug)]
pub(super) struct SharerCounters {
    started: Instant,
    frames: u64,
    bytes: u64,
    keyframes: u64,
    keyframe_bytes: Vec<u32>,
    lane_skips: u64,
    requests: KeyframeCauses,
}

impl SharerCounters {
    pub(super) fn new(now: Instant) -> Self {
        Self {
            started: now,
            frames: 0,
            bytes: 0,
            keyframes: 0,
            keyframe_bytes: Vec::new(),
            lane_skips: 0,
            requests: KeyframeCauses::default(),
        }
    }

    pub(super) fn sent(&mut self, bytes: usize, keyframe: bool) {
        self.frames += 1;
        self.bytes = self.bytes.saturating_add(bytes as u64);
        if keyframe {
            self.keyframes += 1;
            keep_sample(
                &mut self.keyframe_bytes,
                u32::try_from(bytes).unwrap_or(u32::MAX),
            );
        }
    }

    pub(super) fn lane_skipped(&mut self) {
        self.lane_skips += 1;
    }

    pub(super) fn keyframe_asked(&mut self, cause: KeyframeCause) {
        self.requests.count(cause);
    }

    /// Whether the window is over at `now`.
    pub(super) fn due(&self, now: Instant) -> bool {
        now.duration_since(self.started) >= REPORT_EVERY
    }

    /// The report of this window at `now`; the counters start again.
    pub(super) fn take(&mut self, now: Instant, shape: SharerShape) -> SharerReport {
        let window = now.duration_since(self.started);
        let window_ms = u32::try_from(window.as_millis()).unwrap_or(u32::MAX).max(1);
        let seconds = f64::from(window_ms) / 1_000.0;
        let delta_bytes = self.bytes.saturating_sub(self.keyframe_bytes_total());
        let delta_frames = self.frames.saturating_sub(self.keyframes);
        let report = SharerReport {
            final_report: shape.final_report,
            track: shape.track,
            generation: shape.generation,
            window_ms,
            frames: self.frames,
            fps: round1(self.frames as f64 / seconds),
            sent_bps: (self.bytes as f64 * 8.0 / seconds) as u64,
            keyframes: self.keyframes,
            keyframe_bytes: VideoSummary::of(&mut self.keyframe_bytes),
            delta_bytes_mean: delta_bytes.checked_div(delta_frames).unwrap_or(0),
            keyframe_requests: self.requests,
            lane_skips: self.lane_skips,
            target_bps: shape.target_bps,
            target_fps: shape.target_fps,
            viewers: shape.viewers,
            children: shape.children,
        };
        *self = Self::new(now);
        report
    }

    fn keyframe_bytes_total(&self) -> u64 {
        self.keyframe_bytes
            .iter()
            .map(|each| u64::from(*each))
            .sum()
    }
}

/// What a sharer report says beside its counters.
pub(super) struct SharerShape {
    pub(super) final_report: bool,
    pub(super) track: &'static str,
    pub(super) generation: u64,
    pub(super) target_bps: u32,
    pub(super) target_fps: u8,
    pub(super) viewers: usize,
    pub(super) children: Vec<ChildLink>,
}

/// One `video: sharer report` line.
#[derive(Debug, Serialize)]
pub(super) struct SharerReport {
    #[serde(rename = "final")]
    final_report: bool,
    track: &'static str,
    generation: u64,
    window_ms: u32,
    frames: u64,
    fps: f64,
    sent_bps: u64,
    keyframes: u64,
    keyframe_bytes: VideoSummary,
    delta_bytes_mean: u64,
    keyframe_requests: KeyframeCauses,
    lane_skips: u64,
    target_bps: u32,
    target_fps: u8,
    viewers: usize,
    children: Vec<ChildLink>,
}

impl SharerReport {
    pub(super) fn log(&self) {
        let report = serde_json::to_string(self).unwrap_or_default();
        tracing::info!(report = %report, "video: sharer report");
    }
}

/// What one watch counted since its last report.
#[derive(Debug)]
pub(super) struct ViewerCounters {
    started: Instant,
    frames: u64,
    keyframes: u64,
    bytes: u64,
    arrival_ms: Vec<u32>,
    last_at: Option<Instant>,
    longest_gap: Duration,
    requests: WatchKeyframeCauses,
    /// The first request no keyframe answered yet.
    asked_at: Option<Instant>,
    /// How long each answered request waited.
    keyframe_wait_ms: Vec<u32>,
    app_skips: u32,
}

impl ViewerCounters {
    pub(super) fn new(now: Instant) -> Self {
        Self {
            started: now,
            frames: 0,
            keyframes: 0,
            bytes: 0,
            arrival_ms: Vec::new(),
            last_at: None,
            longest_gap: Duration::ZERO,
            requests: WatchKeyframeCauses::default(),
            asked_at: None,
            keyframe_wait_ms: Vec::new(),
            app_skips: 0,
        }
    }

    /// The watch asked for a keyframe at `now`.
    pub(super) fn keyframe_asked(&mut self, now: Instant, cause: WatchKeyframeCause) {
        let slot = match cause {
            WatchKeyframeCause::Gap => &mut self.requests.gap,
            WatchKeyframeCause::App => &mut self.requests.app,
            WatchKeyframeCause::Stall => &mut self.requests.stall,
            WatchKeyframeCause::Page => &mut self.requests.page,
        };
        *slot = slot.saturating_add(1);
        self.asked_at.get_or_insert(now);
    }

    /// The application's queue was full: its watch skips to a keyframe.
    pub(super) fn app_skipped(&mut self) {
        self.app_skips = self.app_skips.saturating_add(1);
    }

    /// A frame handed to the app at `now`, captured at `capture_unix_us` on
    /// the sharer's clock, read against `now_unix_us` on this one.
    pub(super) fn delivered(
        &mut self,
        now: Instant,
        bytes: usize,
        keyframe: bool,
        capture_unix_us: u64,
        now_unix_us: Option<u64>,
    ) {
        self.frames += 1;
        self.bytes = self.bytes.saturating_add(bytes as u64);
        if keyframe {
            self.keyframes += 1;
            if let Some(asked) = self.asked_at.take() {
                let waited = now.duration_since(asked).as_millis();
                keep_sample(
                    &mut self.keyframe_wait_ms,
                    u32::try_from(waited).unwrap_or(u32::MAX),
                );
            }
        }
        if let Some(delay) = now_unix_us
            .and_then(|now_us| now_us.checked_sub(capture_unix_us))
            .filter(|delay| capture_unix_us != 0 && *delay <= MAX_ARRIVAL_US)
        {
            keep_sample(
                &mut self.arrival_ms,
                u32::try_from(delay / 1_000).unwrap_or(u32::MAX),
            );
        }
        if let Some(last) = self.last_at {
            self.longest_gap = self.longest_gap.max(now.duration_since(last));
        }
        self.last_at = Some(now);
    }

    pub(super) fn due(&self, now: Instant) -> bool {
        now.duration_since(self.started) >= REPORT_EVERY
    }

    /// The report of this window at `now`; the counters start again, the
    /// last delivery and the unanswered request kept so the next window's
    /// first gap and its keyframe count.
    pub(super) fn take(&mut self, now: Instant, shape: ViewerShape) -> ViewerReport {
        let window_ms = u32::try_from(now.duration_since(self.started).as_millis())
            .unwrap_or(u32::MAX)
            .max(1);
        let seconds = f64::from(window_ms) / 1_000.0;
        // A watch that stopped receiving: the time since the last frame counts.
        let open_gap = self
            .last_at
            .map_or(Duration::ZERO, |last| now.duration_since(last));
        let report = ViewerReport {
            final_report: shape.final_report,
            track: shape.track,
            window_ms,
            frames: self.frames,
            fps: round1(self.frames as f64 / seconds),
            received_bps: (self.bytes as f64 * 8.0 / seconds) as u64,
            keyframes: self.keyframes,
            arrival_ms: VideoSummary::of(&mut self.arrival_ms),
            longest_gap_ms: u32::try_from(self.longest_gap.max(open_gap).as_millis())
                .unwrap_or(u32::MAX),
            keyframe_requests: self.requests,
            keyframe_wait_ms: VideoSummary::of(&mut self.keyframe_wait_ms),
            keyframe_owed: self.asked_at.is_some(),
            app_skips: self.app_skips,
            skipped_frames: shape.skipped_frames,
            late_frames: shape.late_frames,
            parent_rtt_ms: shape.parent_rtt_ms,
            relayed: shape.relayed,
            depth: shape.depth,
        };
        let (last_at, asked_at) = (self.last_at, self.asked_at);
        *self = Self::new(now);
        self.last_at = last_at;
        self.asked_at = asked_at;
        report
    }
}

/// What a viewer report says beside its counters.
pub(super) struct ViewerShape {
    pub(super) final_report: bool,
    pub(super) track: &'static str,
    /// Totals since the watch started.
    pub(super) skipped_frames: u64,
    pub(super) late_frames: u64,
    pub(super) parent_rtt_ms: Option<u32>,
    pub(super) relayed: bool,
    pub(super) depth: u8,
}

/// One `video: viewer report` line.
#[derive(Debug, Serialize)]
pub(super) struct ViewerReport {
    #[serde(rename = "final")]
    final_report: bool,
    track: &'static str,
    window_ms: u32,
    frames: u64,
    fps: f64,
    received_bps: u64,
    keyframes: u64,
    /// The sharer's capture to this device's app, on the two clocks: their
    /// offset is in it.
    arrival_ms: VideoSummary,
    longest_gap_ms: u32,
    /// The keyframes this device asked for, by cause.
    keyframe_requests: WatchKeyframeCauses,
    /// From the first unanswered request to the keyframe that answered it;
    /// its count is how many keyframes answered one.
    keyframe_wait_ms: VideoSummary,
    /// A request still waits for its keyframe.
    keyframe_owed: bool,
    /// How often the application's queue was full.
    app_skips: u32,
    skipped_frames: u64,
    late_frames: u64,
    parent_rtt_ms: Option<u32>,
    relayed: bool,
    depth: u8,
}

impl ViewerReport {
    pub(super) fn log(&self) {
        let report = serde_json::to_string(self).unwrap_or_default();
        tracing::info!(report = %report, "video: viewer report");
    }
}

fn round1(value: f64) -> f64 {
    (value * 10.0).round() / 10.0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_summary_takes_nearest_rank_percentiles() {
        assert_eq!(VideoSummary::of(&mut []), VideoSummary::default());
        let mut samples: Vec<u32> = (1..=100).rev().collect();
        assert_eq!(
            VideoSummary::of(&mut samples),
            VideoSummary {
                count: 100,
                p50: 50,
                p95: 95,
                max: 100
            }
        );
        assert_eq!(
            VideoSummary::of(&mut [7]),
            VideoSummary {
                count: 1,
                p50: 7,
                p95: 7,
                max: 7
            }
        );
    }

    #[test]
    fn kept_samples_stay_bounded() {
        let mut samples = Vec::new();
        for value in 0..(MAX_SAMPLES as u32 * 3) {
            keep_sample(&mut samples, value);
        }
        assert!(samples.len() <= MAX_SAMPLES);
        assert_eq!(samples.last().copied(), Some(MAX_SAMPLES as u32 * 3 - 1));
    }

    fn shape(final_report: bool) -> SharerShape {
        SharerShape {
            final_report,
            track: "screen",
            generation: 7,
            target_bps: 4_000_000,
            target_fps: 60,
            viewers: 2,
            children: vec![ChildLink {
                relayed: false,
                rtt_ms: Some(40),
                cwnd_bytes: Some(120_000),
            }],
        }
    }

    #[tokio::test(start_paused = true)]
    async fn a_sharer_report_counts_frames_keyframes_and_causes_then_starts_again() {
        let start = Instant::now();
        let mut counters = SharerCounters::new(start);
        counters.sent(100_000, true);
        for _ in 0..9 {
            counters.sent(10_000, false);
        }
        counters.lane_skipped();
        counters.keyframe_asked(KeyframeCause::Viewer);
        counters.keyframe_asked(KeyframeCause::Viewer);
        counters.keyframe_asked(KeyframeCause::Join);
        let later = start + REPORT_EVERY;
        assert!(counters.due(later));
        let report = counters.take(later, shape(false));
        assert_eq!(report.frames, 10);
        assert_eq!(report.keyframes, 1);
        assert_eq!(report.keyframe_bytes.max, 100_000);
        assert_eq!(report.delta_bytes_mean, 10_000);
        assert_eq!(report.lane_skips, 1);
        assert_eq!(report.fps, 1.0);
        assert_eq!(report.sent_bps, 152_000);
        let json: serde_json::Value =
            serde_json::from_str(&serde_json::to_string(&report).unwrap()).unwrap();
        assert_eq!(json["keyframe_requests"]["viewer"], 2);
        assert_eq!(json["keyframe_requests"]["join"], 1);
        assert_eq!(json["final"], false);
        assert_eq!(json["children"][0]["rtt_ms"], 40);
        // The next window starts empty.
        let next = counters.take(later + REPORT_EVERY, shape(true));
        assert_eq!((next.frames, next.keyframes, next.lane_skips), (0, 0, 0));
    }

    #[tokio::test(start_paused = true)]
    async fn a_viewer_report_measures_arrival_and_the_longest_gap() {
        let start = Instant::now();
        let mut counters = ViewerCounters::new(start);
        let capture = 1_765_000_000_000_000;
        counters.delivered(start, 1_000, true, capture, Some(capture + 80_000));
        counters.delivered(
            start + Duration::from_millis(20),
            500,
            false,
            capture,
            Some(capture + 120_000),
        );
        // No clock reading, a zero stamp and an impossible delay count no arrival.
        counters.delivered(
            start + Duration::from_millis(520),
            500,
            false,
            capture,
            None,
        );
        counters.delivered(start + Duration::from_millis(540), 500, false, 0, Some(1));
        counters.delivered(
            start + Duration::from_millis(560),
            500,
            false,
            capture,
            Some(capture + MAX_ARRIVAL_US + 1),
        );
        let report = counters.take(
            start + Duration::from_secs(1),
            ViewerShape {
                final_report: false,
                track: "screen",
                skipped_frames: 3,
                late_frames: 1,
                parent_rtt_ms: Some(30),
                relayed: false,
                depth: 1,
            },
        );
        assert_eq!(report.frames, 5);
        assert_eq!(report.keyframes, 1);
        assert_eq!(report.arrival_ms.count, 2);
        assert_eq!(report.arrival_ms.max, 120);
        assert_eq!(report.longest_gap_ms, 500);
        // A watch that stopped receiving shows the open gap in its next window.
        let quiet = counters.take(
            start + Duration::from_secs(3),
            ViewerShape {
                final_report: true,
                track: "screen",
                skipped_frames: 3,
                late_frames: 1,
                parent_rtt_ms: None,
                relayed: false,
                depth: 1,
            },
        );
        assert_eq!(quiet.frames, 0);
        assert_eq!(quiet.longest_gap_ms, 2_440);
    }

    /// A freeze reads from one line: what asked, what was answered and how
    /// long it took, and a request that still waits.
    #[tokio::test(start_paused = true)]
    async fn a_viewer_report_tells_each_keyframe_asked_and_how_long_it_waited() {
        let start = Instant::now();
        let at = |ms| start + Duration::from_millis(ms);
        let shape = || ViewerShape {
            final_report: false,
            track: "screen",
            skipped_frames: 0,
            late_frames: 0,
            parent_rtt_ms: None,
            relayed: true,
            depth: 1,
        };
        let mut counters = ViewerCounters::new(start);
        // A keyframe nobody asked for answers nothing.
        counters.delivered(at(0), 1, true, 0, None);
        counters.keyframe_asked(at(100), WatchKeyframeCause::Gap);
        counters.keyframe_asked(at(400), WatchKeyframeCause::Page);
        counters.delivered(at(450), 1, false, 0, None);
        counters.delivered(at(700), 1, true, 0, None);
        counters.app_skipped();
        counters.keyframe_asked(at(9_900), WatchKeyframeCause::Stall);
        let report = counters.take(at(10_000), shape());
        let json: serde_json::Value =
            serde_json::from_str(&serde_json::to_string(&report).unwrap()).unwrap();
        assert_eq!(
            json["keyframe_requests"],
            serde_json::json!({"gap": 1, "app": 0, "stall": 1, "page": 1})
        );
        assert_eq!(json["keyframe_wait_ms"]["count"], 1);
        assert_eq!(json["keyframe_wait_ms"]["max"], 600, "from the first ask");
        assert_eq!(json["keyframe_owed"], true);
        assert_eq!(json["app_skips"], 1);
        // The request left open is answered in the next window.
        counters.delivered(at(12_400), 1, true, 0, None);
        let next = counters.take(at(20_000), shape());
        assert_eq!(next.keyframe_wait_ms.max, 2_500);
        assert!(!next.keyframe_owed);
        assert_eq!(next.keyframe_requests, WatchKeyframeCauses::default());
    }
}
