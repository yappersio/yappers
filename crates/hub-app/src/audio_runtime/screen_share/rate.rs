//! What a share aims for (`docs/design/screen-share.md`, "Presets" and
//! "Encoding"): the presets' bitrates, the sharer's adaptation, the one
//! keyframe a second, and how many children a node's upload feeds.
//!
//! ## Adapting
//!
//! Re-checked each second. The encoder follows the majority of the sharer's
//! own children: it moves down only when at least half of them, or the only
//! one, could not keep up that second -- its queue filled or dropped frames,
//! it reported skipped frames, or its link lost packets or saw its round
//! trip grow past its quickest (a queue building on the path, see
//! [`LinkSample`]). Down, in order: the bitrate a step at a time to half the
//! preset's target (its floor), at most one change every two seconds; then
//! what the content gives up first ([`ShareBestFor`], as WebRTC's
//! degradation preference): smooth motion keeps its frame rate and goes one
//! size preset down at most once every ten seconds, then halves its frame
//! rate (never below 15 fps); sharp text keeps its resolution and halves its
//! frame rate first (never below 5 fps), then goes down a size but never
//! below 1080p. After two healthy seconds it climbs back one step, the last
//! one down first, unless the relay tree would no longer fit at the higher
//! bitrate or a child's congestion window would not carry it. A watch the
//! tree has no place for lowers the bitrate a step at once (to 40% of the
//! target at most), which gives every node more places, before it is
//! refused as full.

use std::time::Duration;

use hub_core::limits::STREAM_MAX_CHILDREN;
use tokio::time::Instant;

use super::EncoderTargets;

/// Conservative advisory upload budget for a device that has not measured
/// its link yet. It seeds admission only; no encoding starts at it: every
/// encoding starts at half its target and climbs on measured delivery
/// (G-11, MD-01).
pub(crate) const ADVISORY_UPLOAD_ESTIMATE_BPS: u64 = 6_000_000;
/// The camera's low encoding target: 320x180 at 15 fps, for small tiles and
/// relayed viewers.
pub(crate) const CAMERA_LOW_BITRATE_BPS: u32 = 150_000;
/// One camera encoding's fixed shape, for the Go Live settings: the main
/// encoding's 720p30 preset, and the low encoding beside it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CameraEncoding {
    pub id: u8,
    pub width: u16,
    pub height: u16,
    pub fps: u8,
    pub bitrate_bps: u32,
    /// The bitrate the encoding never drops below: half its target.
    pub floor_bps: u32,
}

/// The camera's two encodings, main first.
#[must_use]
pub const fn camera_encodings() -> [CameraEncoding; 2] {
    [
        CameraEncoding {
            id: 0,
            width: 1_280,
            height: 720,
            fps: 30,
            bitrate_bps: 2_500_000,
            floor_bps: 1_250_000,
        },
        CameraEncoding {
            id: 1,
            width: CAMERA_LOW_WIDTH,
            height: CAMERA_LOW_HEIGHT,
            fps: CAMERA_LOW_FPS,
            bitrate_bps: CAMERA_LOW_BITRATE_BPS,
            floor_bps: CAMERA_LOW_BITRATE_BPS / 2,
        },
    ]
}

/// The camera's low encoding size and frame rate.
pub(crate) const CAMERA_LOW_WIDTH: u16 = 320;
pub(crate) const CAMERA_LOW_HEIGHT: u16 = 180;
pub(crate) const CAMERA_LOW_FPS: u8 = 15;

/// The camera's low encoding: 320x180 at 15 fps.
pub(super) const fn camera_low_encoding(_width: u16, _height: u16) -> CameraSize {
    CameraSize {
        width: CAMERA_LOW_WIDTH,
        height: CAMERA_LOW_HEIGHT,
        fps: CAMERA_LOW_FPS,
    }
}

/// One camera size: its pixels and frame rate.
pub(super) struct CameraSize {
    pub(super) width: u16,
    pub(super) height: u16,
    pub(super) fps: u8,
}
/// The share of a node's upload its video children may take; the rest stays
/// for voice, control and the node's own streams.
const UPLOAD_SHARE_PERCENT: u64 = 80;
/// The least time between two measured bitrate changes.
const BITRATE_CHANGE_INTERVAL: Duration = Duration::from_secs(2);
/// The least time between two size changes.
const SIZE_CHANGE_INTERVAL: Duration = Duration::from_secs(10);
/// How long the share stays healthy before it climbs one step.
const HEALTHY_CLIMB: Duration = Duration::from_secs(2);
/// The least time between two keyframes the share asks for.
pub(crate) const KEYFRAME_INTERVAL: Duration = Duration::from_secs(1);
/// The least frame rate adaptation leaves a motion share at.
const MIN_FPS: u8 = 15;
/// The least frame rate adaptation leaves a sharp-text share at: a page
/// changes rarely, its letters must stay sharp.
const MIN_TEXT_FPS: u8 = 5;
/// The smallest size adaptation takes a sharp-text share to.
const MIN_TEXT_RESOLUTION: ShareResolution = ShareResolution::P1080;
/// Packets lost past this share of what a link sent since its last reading, in percent, mean
/// congestion.
pub(super) const LOSS_PERCENT: u64 = 2;
/// The packet size losses are counted in.
pub(super) const PACKET_BYTES: u64 = 1_200;
/// Less sent than this since the last reading tells no loss from noise.
pub(super) const LOSS_MIN_SENT_BYTES: u64 = 32 * 1_024;
/// A round trip this far past the link's quickest means a queue is building on the path.
const RTT_GROWTH: Duration = Duration::from_millis(100);
/// How fast the quickest round trip follows a path that stays slower: this share of the
/// difference each reading, so a slower path becomes the floor within half a minute.
const RTT_FLOOR_RISE_DIVISOR: u32 = 16;
/// The room a congestion window must leave over the bitrate for a climb, in percent.
const WINDOW_ROOM_PERCENT: u64 = 125;

/// The size a share is encoded at.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum ShareResolution {
    /// A camera's main encoding at 640 x 360, for small tiles.
    P360,
    P720,
    P1080,
    P1440,
    /// The source's own size, up to 2560 x 1440.
    Source,
}

impl ShareResolution {
    /// The largest size the preset encodes at, keeping the aspect and never
    /// upscaling.
    #[must_use]
    pub const fn size_cap(self) -> (u16, u16) {
        match self {
            Self::P360 => (640, 360),
            Self::P720 => (1_280, 720),
            Self::P1080 => (1_920, 1_080),
            Self::P1440 | Self::Source => (2_560, 1_440),
        }
    }

    /// One preset smaller, if there is one. `P360` is the camera's small
    /// main shape, chosen by the audience, never a step down from `P720`.
    const fn smaller(self) -> Option<Self> {
        match self {
            Self::P360 | Self::P720 => None,
            Self::P1080 => Some(Self::P720),
            Self::P1440 | Self::Source => Some(Self::P1080),
        }
    }
}

/// The frame rate a share is encoded at.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum ShareFrameRate {
    Fps15,
    Fps30,
    Fps60,
}

impl ShareFrameRate {
    #[must_use]
    pub const fn fps(self) -> u8 {
        match self {
            Self::Fps15 => 15,
            Self::Fps30 => 30,
            Self::Fps60 => 60,
        }
    }
}

/// The screen's "Best for" choice: Smooth motion for games and video, Sharp
/// text for documents and code. It picks the bitrate column of the preset
/// table (design 4.6).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ShareBestFor {
    #[default]
    Motion,
    Text,
}

/// The Go Live modal's quality: a resolution, a frame rate and the bitrate
/// column, chosen apart.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ShareQuality {
    pub resolution: ShareResolution,
    pub frame_rate: ShareFrameRate,
    pub best_for: ShareBestFor,
}

impl ShareQuality {
    /// The target bitrate: the resolution's 30 fps target in the chosen column
    /// times the frame rate's factor.
    #[must_use]
    pub const fn target_bps(self) -> u32 {
        target_bps(self.resolution, self.frame_rate, self.best_for)
    }

    /// The target bitrate of the other column at the same size and rate.
    #[must_use]
    pub const fn sharp_text_bps(self) -> u32 {
        target_bps(self.resolution, self.frame_rate, ShareBestFor::Text)
    }

    /// The ceiling: 1.5 times the target.
    #[must_use]
    pub const fn ceiling_bps(self) -> u32 {
        self.target_bps() / 10 * 15
    }

    /// How many viewers an upload of `upload_bps` feeds directly at this
    /// quality, for the Go Live modal's estimate.
    #[must_use]
    pub fn direct_viewers(self, upload_bps: u64) -> u8 {
        children_for(upload_bps, u64::from(self.target_bps()))
    }
}

const fn target_bps(
    resolution: ShareResolution,
    frame_rate: ShareFrameRate,
    best_for: ShareBestFor,
) -> u32 {
    match best_for {
        ShareBestFor::Motion => match (resolution, frame_rate) {
            (ShareResolution::P360, ShareFrameRate::Fps15) => 360_000,
            (ShareResolution::P360, ShareFrameRate::Fps30) => 600_000,
            (ShareResolution::P360, ShareFrameRate::Fps60) => 900_000,
            (ShareResolution::P720, ShareFrameRate::Fps15) => 1_500_000,
            (ShareResolution::P720, ShareFrameRate::Fps30) => 2_500_000,
            (ShareResolution::P720, ShareFrameRate::Fps60) => 4_000_000,
            (ShareResolution::P1080, ShareFrameRate::Fps15) => 2_700_000,
            (ShareResolution::P1080, ShareFrameRate::Fps30) => 4_500_000,
            (ShareResolution::P1080, ShareFrameRate::Fps60) => 7_000_000,
            (_, ShareFrameRate::Fps15) => 4_200_000,
            (_, ShareFrameRate::Fps30) => 7_000_000,
            (_, ShareFrameRate::Fps60) => 10_000_000,
        },
        // Sharp text: the design's text column, 15 fps at 0.6 times its 30 fps
        // figure.
        ShareBestFor::Text => match (resolution, frame_rate) {
            (_, ShareFrameRate::Fps15) => match resolution {
                ShareResolution::P360 => 360_000,
                ShareResolution::P720 => 900_000,
                ShareResolution::P1080 => 1_500_000,
                _ => 2_400_000,
            },
            (ShareResolution::P360, ShareFrameRate::Fps30) => 600_000,
            (ShareResolution::P360, ShareFrameRate::Fps60) => 900_000,
            (ShareResolution::P720, ShareFrameRate::Fps30) => 1_500_000,
            (ShareResolution::P720, ShareFrameRate::Fps60) => 2_500_000,
            (ShareResolution::P1080, ShareFrameRate::Fps30) => 2_500_000,
            (ShareResolution::P1080, ShareFrameRate::Fps60) => 4_000_000,
            (_, ShareFrameRate::Fps30) => 4_000_000,
            (_, ShareFrameRate::Fps60) => 6_000_000,
        },
    }
}

/// How many children an upload of `upload_bps` feeds at `bitrate_bps`: its
/// video share over the bitrate, at most [`STREAM_MAX_CHILDREN`].
pub(crate) fn children_for(upload_bps: u64, bitrate_bps: u64) -> u8 {
    let feeds = upload_bps.saturating_mul(UPLOAD_SHARE_PERCENT) / 100 / bitrate_bps.max(1);
    u8::try_from(feeds.min(u64::from(STREAM_MAX_CHILDREN))).unwrap_or(STREAM_MAX_CHILDREN)
}

/// The sharer's adaptation (see the module doc): G-11, from measured
/// delivery. Every encoding starts at half its target; congestion sets the
/// bitrate to 85% of what the link completed in the last second, and a clean
/// share climbs 8% of its target every two seconds.
pub(super) struct RateControl {
    quality: ShareQuality,
    bitrate_bps: u32,
    fps_halved: bool,
    /// How many size presets below the quality's.
    size_drops: u8,
    last_bitrate_change: Option<Instant>,
    last_size_change: Option<Instant>,
    healthy_since: Option<Instant>,
}

/// What a share gives up at its bitrate floor.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Degrade {
    Size,
    FrameRate,
}

/// What one second's check changed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum RateChange {
    Down,
    Up,
}

impl RateControl {
    pub(super) fn new(quality: ShareQuality) -> Self {
        Self {
            quality,
            bitrate_bps: quality.target_bps() / 2,
            fps_halved: false,
            size_drops: 0,
            last_bitrate_change: None,
            last_size_change: None,
            healthy_since: None,
        }
    }

    /// A new quality from the sharer: every step is taken back, and the
    /// encoding starts again at half its target.
    pub(super) fn set_quality(&mut self, quality: ShareQuality) {
        *self = Self::new(quality);
    }

    /// The size the encoding aims at now, after any size drops.
    pub(super) fn resolution(&self) -> ShareResolution {
        self.targets().resolution
    }

    /// A camera's main size follows its audience (design 4.6): the count of
    /// size drops is taken back and the encoding starts again at half the new
    /// target. A screen's quality comes from the modal, never from here.
    pub(super) fn set_resolution(&mut self, resolution: ShareResolution) {
        if self.quality.resolution == resolution {
            return;
        }
        self.quality.resolution = resolution;
        self.bitrate_bps =
            target_bps(resolution, self.quality.frame_rate, self.quality.best_for) / 2;
        self.size_drops = 0;
        self.last_size_change = None;
        self.healthy_since = None;
    }

    pub(super) fn bitrate_bps(&self) -> u32 {
        self.bitrate_bps
    }

    fn floor_bps(&self) -> u32 {
        self.quality.target_bps() / 2
    }

    fn ceiling_bps(&self) -> u32 {
        self.quality.target_bps() / 10 * 15
    }

    fn climb_step_bps(&self) -> u32 {
        (self.quality.target_bps() / 100 * 8).max(1)
    }

    pub(super) fn targets(&self) -> EncoderTargets {
        let full_fps = self.quality.frame_rate.fps();
        let mut resolution = self.quality.resolution;
        for _ in 0..self.size_drops {
            resolution = resolution.smaller().unwrap_or(resolution);
        }
        EncoderTargets {
            encoding: 0,
            bitrate_bps: self.bitrate_bps,
            fps: if self.fps_halved {
                (full_fps / 2).max(1)
            } else {
                full_fps
            },
            resolution,
        }
    }

    /// The bitrate one climb would bring, `None` at the ceiling.
    pub(super) fn bitrate_after_climb(&self) -> Option<u32> {
        let next = self
            .bitrate_bps
            .saturating_add(self.climb_step_bps())
            .min(self.ceiling_bps());
        (next > self.bitrate_bps).then_some(next)
    }

    /// One second's check: `congested` when the majority of the sharer's
    /// children could not keep up, `delivered_bps` what the busiest child
    /// completed in the last second; `may_climb` when the tree still fits at
    /// [`Self::bitrate_after_climb`].
    pub(super) fn tick(
        &mut self,
        congested: bool,
        may_climb: bool,
        now: Instant,
        delivered_bps: Option<u32>,
    ) -> Option<RateChange> {
        if congested {
            self.healthy_since = None;
            return self
                .step_down(now, delivered_bps)
                .then_some(RateChange::Down);
        }
        let since = *self.healthy_since.get_or_insert(now);
        if now.duration_since(since) < HEALTHY_CLIMB {
            return None;
        }
        if self.restore_step(now) {
            self.healthy_since = Some(now);
            return Some(RateChange::Up);
        }
        if self.size_drops > 0 || !may_climb {
            return None;
        }
        let next = self.bitrate_after_climb()?;
        self.bitrate_bps = next;
        self.last_bitrate_change = Some(now);
        self.healthy_since = Some(now);
        Some(RateChange::Up)
    }

    /// What the content gives up first, then second (see the module doc).
    fn degradation_order(&self) -> [Degrade; 2] {
        match self.quality.best_for {
            ShareBestFor::Motion => [Degrade::Size, Degrade::FrameRate],
            ShareBestFor::Text => [Degrade::FrameRate, Degrade::Size],
        }
    }

    /// Whether the frame rate may still be halved.
    fn may_halve_fps(&self) -> bool {
        let least = match self.quality.best_for {
            ShareBestFor::Motion => MIN_FPS,
            ShareBestFor::Text => MIN_TEXT_FPS,
        };
        !self.fps_halved && self.quality.frame_rate.fps() / 2 >= least
    }

    /// Whether the size may still go one preset down.
    fn may_shrink(&self) -> bool {
        self.targets().resolution.smaller().is_some_and(|smaller| {
            self.quality.best_for == ShareBestFor::Motion || smaller >= MIN_TEXT_RESOLUTION
        })
    }

    /// A healthy share takes back the last step down first (the content's
    /// second sacrifice before its first), a size at most every
    /// [`SIZE_CHANGE_INTERVAL`]. `true` when a step came back; the bitrate
    /// climbs only once none is left.
    fn restore_step(&mut self, now: Instant) -> bool {
        let [first, second] = self.degradation_order();
        for step in [second, first] {
            match step {
                Degrade::FrameRate if self.fps_halved => {
                    self.fps_halved = false;
                    return true;
                }
                Degrade::Size if self.size_drops > 0 => {
                    if elapsed(self.last_size_change, now, SIZE_CHANGE_INTERVAL) {
                        self.size_drops -= 1;
                        self.last_size_change = Some(now);
                        return true;
                    }
                    return false;
                }
                _ => {}
            }
        }
        false
    }

    /// On congestion, one step to 85% of what the link completed (or of the
    /// current bitrate when no delivery was measured), never below the floor
    /// or above the ceiling. At the floor, one size down every ten seconds,
    /// then half the frame rate.
    fn step_down(&mut self, now: Instant, delivered_bps: Option<u32>) -> bool {
        if elapsed(self.last_bitrate_change, now, BITRATE_CHANGE_INTERVAL) {
            let measured = delivered_bps
                .map(|bps| bps.saturating_mul(85) / 100)
                .unwrap_or_else(|| self.bitrate_bps.saturating_mul(85) / 100);
            let next = measured.clamp(self.floor_bps(), self.ceiling_bps());
            if next < self.bitrate_bps {
                self.bitrate_bps = next;
                self.last_bitrate_change = Some(now);
                return true;
            }
        }
        if self.bitrate_bps <= self.floor_bps() {
            for step in self.degradation_order() {
                match step {
                    Degrade::Size if self.may_shrink() => {
                        if elapsed(self.last_size_change, now, SIZE_CHANGE_INTERVAL) {
                            self.size_drops += 1;
                            self.last_size_change = Some(now);
                            return true;
                        }
                        return false;
                    }
                    Degrade::FrameRate if self.may_halve_fps() => {
                        self.fps_halved = true;
                        return true;
                    }
                    _ => {}
                }
            }
        }
        false
    }

    /// Lowers the bitrate a step at once so the tree gains places; `false`
    /// at the floor.
    pub(super) fn step_down_for_room(&mut self, now: Instant) -> bool {
        // Admission may take the bitrate below the encoder's comfort floor
        // to make room, but never below 40% of the target.
        let admission_floor = self.quality.target_bps() / 10 * 4;
        let next = self
            .bitrate_bps
            .saturating_sub(self.quality.target_bps() / 100 * 15)
            .max(admission_floor);
        if next >= self.bitrate_bps {
            return false;
        }
        self.bitrate_bps = next;
        self.last_bitrate_change = Some(now);
        self.healthy_since = None;
        true
    }
}

fn elapsed(last: Option<Instant>, now: Instant, interval: Duration) -> bool {
    last.is_none_or(|last| now.duration_since(last) >= interval)
}

/// What a child's link reports now (its `VoiceLinkStats`): whether it runs through a relay, its
/// round trip and congestion window while a path is selected, and its running loss and send
/// counters.
#[derive(Clone, Copy, Debug)]
pub(super) struct LinkReading {
    pub(super) relayed: bool,
    pub(super) rtt: Option<Duration>,
    pub(super) congestion_window_bytes: Option<u64>,
    pub(super) lost_packets: u64,
    pub(super) sent_bytes: u64,
}

impl LinkReading {
    /// Whether the congestion window carries `bitrate_bps` with room: the window's bytes once
    /// each round trip. A link that reports neither carries it.
    pub(super) fn carries(self, bitrate_bps: u32) -> bool {
        let (Some(window), Some(rtt)) = (self.congestion_window_bytes, self.rtt) else {
            return true;
        };
        let rtt_us = u64::try_from(rtt.as_micros()).unwrap_or(u64::MAX).max(1);
        let carried_bps = window.saturating_mul(8).saturating_mul(1_000_000) / rtt_us;
        carried_bps.saturating_mul(100)
            >= u64::from(bitrate_bps).saturating_mul(WINDOW_ROOM_PERCENT)
    }
}

/// A child's link as the sharer last read it: the counters its next reading is measured
/// against, and the quickest round trip of its path, which follows a path that stays slower
/// and starts again on a new path.
#[derive(Clone, Copy, Debug, Default)]
pub(super) struct LinkSample {
    relayed: bool,
    lost_packets: u64,
    sent_bytes: u64,
    floor_rtt: Option<Duration>,
}

impl LinkSample {
    /// Reads `reading` against this sample: whether the link is congested -- it lost more than
    /// [`LOSS_PERCENT`] of what it sent, or its round trip grew [`RTT_GROWTH`] past its quickest
    /// -- and the sample the next reading is measured against.
    pub(super) fn read(self, reading: LinkReading) -> (bool, Self) {
        let sent = reading.sent_bytes.saturating_sub(self.sent_bytes);
        let lost = reading.lost_packets.saturating_sub(self.lost_packets);
        let lossy = sent >= LOSS_MIN_SENT_BYTES
            && lost.saturating_mul(PACKET_BYTES).saturating_mul(100)
                > sent.saturating_mul(LOSS_PERCENT);
        let floor = if reading.relayed == self.relayed {
            self.floor_rtt
        } else {
            None
        };
        let queued = reading
            .rtt
            .zip(floor)
            .is_some_and(|(rtt, floor)| rtt >= floor + RTT_GROWTH);
        let floor_rtt = match (floor, reading.rtt) {
            (Some(floor), Some(rtt)) if rtt < floor => Some(rtt),
            (Some(floor), Some(rtt)) => Some(floor + (rtt - floor) / RTT_FLOOR_RISE_DIVISOR),
            (floor, rtt) => floor.or(rtt),
        };
        let next = Self {
            relayed: reading.relayed,
            lost_packets: reading.lost_packets,
            sent_bytes: reading.sent_bytes,
            floor_rtt,
        };
        (lossy || queued, next)
    }
}

/// At most one forced keyframe per encoding interval across every viewer of
/// it, and that one serves everyone waiting (see the module doc).
#[derive(Default)]
pub(super) struct KeyframeLimiter {
    last_asked: Option<Instant>,
    /// A keyframe is wanted as soon as the limit allows.
    pending: bool,
    /// The least time between two forced keyframes of this encoding. It
    /// grows with the audience (MD-11).
    interval: Option<Duration>,
}

impl KeyframeLimiter {
    fn interval(&self) -> Duration {
        self.interval.unwrap_or(KEYFRAME_INTERVAL)
    }

    /// Grows the forced-keyframe interval with the audience (MD-11).
    pub(super) fn set_interval(&mut self, interval: Duration) {
        self.interval = Some(interval);
    }

    /// A viewer needs a keyframe: `true` when the encoder is to be asked
    /// now; otherwise it is asked at [`Self::due`].
    pub(super) fn request(&mut self, now: Instant) -> bool {
        if elapsed(self.last_asked, now, self.interval()) {
            self.last_asked = Some(now);
            self.pending = false;
            return true;
        }
        self.pending = true;
        false
    }

    /// When a waiting request is to be asked, if one waits.
    pub(super) fn due(&self) -> Option<Instant> {
        self.pending
            .then(|| self.last_asked.map(|last| last + self.interval()))
            .flatten()
    }

    /// The waiting request fell due: `true` when the encoder is to be asked.
    pub(super) fn fire(&mut self, now: Instant) -> bool {
        self.pending && self.request(now)
    }

    /// The encoder produced a keyframe of its own: nobody waits any more.
    pub(super) fn keyframe_sent(&mut self) {
        self.pending = false;
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use tokio::time::Instant;

    use super::{
        EncoderTargets, KeyframeLimiter, LinkReading, LinkSample, RateChange, RateControl,
        ShareBestFor, ShareFrameRate, ShareQuality, ShareResolution, children_for,
    };

    const P1080_30: ShareQuality = ShareQuality {
        resolution: ShareResolution::P1080,
        frame_rate: ShareFrameRate::Fps30,
        best_for: ShareBestFor::Motion,
    };

    #[test]
    fn presets_follow_the_design_table() {
        let quality = |resolution, frame_rate| ShareQuality {
            resolution,
            frame_rate,
            best_for: ShareBestFor::Motion,
        };
        assert_eq!(
            quality(ShareResolution::P720, ShareFrameRate::Fps30).target_bps(),
            2_500_000
        );
        assert_eq!(P1080_30.target_bps(), 4_500_000);
        assert_eq!(P1080_30.ceiling_bps(), 6_750_000);
        assert_eq!(
            quality(ShareResolution::P1440, ShareFrameRate::Fps30).target_bps(),
            7_000_000
        );
        assert_eq!(
            quality(ShareResolution::Source, ShareFrameRate::Fps30).target_bps(),
            7_000_000
        );
        assert_eq!(
            quality(ShareResolution::P1080, ShareFrameRate::Fps60).target_bps(),
            7_000_000
        );
        assert_eq!(
            quality(ShareResolution::P1080, ShareFrameRate::Fps15).target_bps(),
            2_700_000
        );
        assert_eq!(ShareResolution::P720.size_cap(), (1_280, 720));
        assert_eq!(ShareResolution::Source.size_cap(), (2_560, 1_440));

        // A 10 Mbit/s upload feeds one 1080p30 viewer directly at the new target.
        assert_eq!(P1080_30.direct_viewers(10_000_000), 1);
        assert_eq!(
            children_for(1_000_000_000, 2_500_000),
            8,
            "never past eight"
        );
        assert_eq!(children_for(1_000_000, 2_500_000), 0);
    }

    #[test]
    fn the_sharp_text_column_follows_the_design_and_keeps_the_same_ceiling_and_floor() {
        let quality = |resolution, frame_rate, best_for| ShareQuality {
            resolution,
            frame_rate,
            best_for,
        };
        let text = ShareBestFor::Text;
        let motion = ShareBestFor::Motion;
        assert_eq!(
            quality(ShareResolution::P720, ShareFrameRate::Fps30, text).target_bps(),
            1_500_000
        );
        assert_eq!(
            quality(ShareResolution::P720, ShareFrameRate::Fps60, text).target_bps(),
            2_500_000
        );
        assert_eq!(
            quality(ShareResolution::P1080, ShareFrameRate::Fps30, text).target_bps(),
            2_500_000
        );
        assert_eq!(
            quality(ShareResolution::P1080, ShareFrameRate::Fps60, text).target_bps(),
            4_000_000
        );
        assert_eq!(
            quality(ShareResolution::P1440, ShareFrameRate::Fps30, text).target_bps(),
            4_000_000
        );
        assert_eq!(
            quality(ShareResolution::P1440, ShareFrameRate::Fps60, text).target_bps(),
            6_000_000
        );
        // 15 fps is 0.6 times the 30 fps text figure.
        assert_eq!(
            quality(ShareResolution::P1080, ShareFrameRate::Fps15, text).target_bps(),
            1_500_000
        );
        // The same preset in Smooth motion: 4.5 Mbit/s, not 2.5.
        assert_eq!(
            quality(ShareResolution::P1080, ShareFrameRate::Fps30, motion).target_bps(),
            4_500_000
        );
        // Ceiling 1.5 times the chosen target, floor half of it.
        let sharp = quality(ShareResolution::P1080, ShareFrameRate::Fps30, text);
        assert_eq!(sharp.ceiling_bps(), 3_750_000);
        assert_eq!(sharp.target_bps() / 2, 1_250_000);
        // The camera's 640x360 main shape.
        assert_eq!(ShareResolution::P360.size_cap(), (640, 360));
        assert_eq!(
            quality(ShareResolution::P360, ShareFrameRate::Fps30, motion).target_bps(),
            600_000
        );
    }

    #[test]
    fn a_cameras_main_size_starts_again_at_half_the_new_target() {
        let mut rate = RateControl::new(P720_30);
        assert_eq!(rate.resolution(), ShareResolution::P720);
        rate.set_resolution(ShareResolution::P360);
        assert_eq!(rate.resolution(), ShareResolution::P360);
        assert_eq!(
            rate.targets(),
            EncoderTargets {
                encoding: 0,
                bitrate_bps: 300_000,
                fps: 30,
                resolution: ShareResolution::P360,
            }
        );
        rate.set_resolution(ShareResolution::P720);
        assert_eq!(rate.bitrate_bps(), 1_250_000);
    }

    #[test]
    fn the_rate_starts_at_half_its_target_and_climbs_on_clean_seconds() {
        let start = Instant::now();
        let at = |seconds: u64| start + Duration::from_secs(seconds);
        let mut rate = RateControl::new(P1080_30);
        assert_eq!(rate.bitrate_bps(), 2_250_000, "half the 4.5 Mbit/s target");

        // Two clean seconds climb 8% of the target; a tree that would not
        // fit holds the bitrate.
        assert_eq!(rate.tick(false, true, at(0), None), None);
        assert_eq!(rate.tick(false, false, at(1), None), None);
        assert_eq!(rate.tick(false, true, at(2), None), Some(RateChange::Up));
        assert_eq!(rate.bitrate_bps(), 2_610_000);
        assert_eq!(rate.bitrate_after_climb(), Some(2_970_000));

        // Congestion sets the bitrate from what the link completed: 85% of
        // 3 Mbit/s is above the current one, so it is no lowering.
        assert_eq!(rate.tick(true, true, at(3), Some(3_000_000)), None);
        // 85% of 2 Mbit/s = 1.7 Mbit/s, below the 2.25 Mbit/s floor.
        assert_eq!(
            rate.tick(true, true, at(5), Some(2_000_000)),
            Some(RateChange::Down)
        );
        assert_eq!(rate.bitrate_bps(), 2_250_000);
        // At the floor, one size down every ten seconds, then half the rate.
        assert_eq!(
            rate.tick(true, true, at(15), Some(1_000_000)),
            Some(RateChange::Down)
        );
        assert_eq!(rate.targets().resolution, ShareResolution::P720);
        assert_eq!(
            rate.tick(true, true, at(25), Some(1_000_000)),
            Some(RateChange::Down)
        );
        assert_eq!(rate.targets().fps, 15);
        assert_eq!(rate.bitrate_bps(), 2_250_000);
    }

    #[test]
    fn a_recovered_share_takes_back_its_frame_rate_then_its_size_then_climbs() {
        let start = Instant::now();
        let at = |seconds: u64| start + Duration::from_secs(seconds);
        let mut rate = RateControl::new(P1080_30);
        // At the floor: one size down, then half the frame rate.
        assert_eq!(
            rate.tick(true, true, at(0), Some(1_000_000)),
            Some(RateChange::Down)
        );
        assert_eq!(
            rate.tick(true, true, at(10), Some(1_000_000)),
            Some(RateChange::Down)
        );
        assert_eq!(rate.targets().resolution, ShareResolution::P720);
        assert_eq!(rate.targets().fps, 15);

        // Healthy again: the last step down comes back first.
        assert_eq!(rate.tick(false, true, at(11), None), None);
        assert_eq!(rate.tick(false, true, at(13), None), Some(RateChange::Up));
        assert_eq!(rate.targets().fps, 30);
        assert_eq!(rate.targets().resolution, ShareResolution::P720);
        assert_eq!(rate.bitrate_bps(), 2_250_000);
        assert_eq!(rate.tick(false, true, at(15), None), Some(RateChange::Up));
        assert_eq!(rate.targets().resolution, ShareResolution::P1080);
        assert_eq!(rate.bitrate_bps(), 2_250_000);
        // Only then the bitrate climbs.
        assert_eq!(rate.tick(false, true, at(17), None), Some(RateChange::Up));
        assert_eq!(rate.bitrate_bps(), 2_610_000);
    }

    #[test]
    fn sharp_text_keeps_its_resolution_first_and_never_goes_below_1080p() {
        let start = Instant::now();
        let at = |seconds: u64| start + Duration::from_secs(seconds);
        let mut rate = RateControl::new(ShareQuality {
            resolution: ShareResolution::P1440,
            frame_rate: ShareFrameRate::Fps30,
            best_for: ShareBestFor::Text,
        });
        // At the floor: half the frame rate first, then one size down.
        assert_eq!(
            rate.tick(true, true, at(0), Some(500_000)),
            Some(RateChange::Down)
        );
        assert_eq!(rate.targets().fps, 15);
        assert_eq!(rate.targets().resolution, ShareResolution::P1440);
        assert_eq!(
            rate.tick(true, true, at(10), Some(500_000)),
            Some(RateChange::Down)
        );
        assert_eq!(rate.targets().resolution, ShareResolution::P1080);
        // Never below 1080p.
        assert_eq!(rate.tick(true, true, at(20), Some(500_000)), None);
        assert_eq!(rate.targets().resolution, ShareResolution::P1080);

        // Healthy again: the size comes back first, then the frame rate.
        assert_eq!(rate.tick(false, true, at(21), None), None);
        assert_eq!(rate.tick(false, true, at(23), None), Some(RateChange::Up));
        assert_eq!(rate.targets().resolution, ShareResolution::P1440);
        assert_eq!(rate.targets().fps, 15);
        assert_eq!(rate.tick(false, true, at(25), None), Some(RateChange::Up));
        assert_eq!(rate.targets().fps, 30);

        // A 15 fps page still halves, down to 7 fps.
        let mut slow = RateControl::new(ShareQuality {
            resolution: ShareResolution::P1080,
            frame_rate: ShareFrameRate::Fps15,
            best_for: ShareBestFor::Text,
        });
        assert_eq!(
            slow.tick(true, true, at(0), Some(500_000)),
            Some(RateChange::Down)
        );
        assert_eq!(slow.targets().fps, 7);
        assert_eq!(slow.targets().resolution, ShareResolution::P1080);
    }

    const P720_30: ShareQuality = ShareQuality {
        resolution: ShareResolution::P720,
        frame_rate: ShareFrameRate::Fps30,
        best_for: ShareBestFor::Motion,
    };

    #[test]
    fn a_camera_keeps_its_floor_and_never_drops_below_fifteen_fps() {
        let start = Instant::now();
        let at = |seconds: u64| start + Duration::from_secs(seconds);
        let mut rate = RateControl::new(P720_30);
        assert_eq!(rate.bitrate_bps(), 1_250_000);
        assert_eq!(P720_30.ceiling_bps(), 3_750_000);
        // A 720p camera has no smaller preset: at its floor it halves the
        // frame rate, and never more.
        assert_eq!(
            rate.tick(true, true, at(0), Some(1_000_000)),
            Some(RateChange::Down)
        );
        assert_eq!(rate.targets().fps, 15);
        assert_eq!(rate.targets().resolution, ShareResolution::P720);
        assert_eq!(rate.bitrate_bps(), 1_250_000);
        assert_eq!(rate.tick(true, true, at(5), Some(1_000_000)), None);
        assert_eq!(rate.targets().fps, 15);

        // A 15 fps share never halves its frame rate.
        let mut slow = RateControl::new(ShareQuality {
            resolution: ShareResolution::P720,
            frame_rate: ShareFrameRate::Fps15,
            best_for: ShareBestFor::Motion,
        });
        assert_eq!(
            slow.tick(true, true, at(0), Some(1_000_000)),
            None,
            "at the floor with no size and no half frame rate left"
        );
        assert_eq!(slow.targets().fps, 15);
    }

    fn reading(rtt_ms: u64, lost_packets: u64, sent_bytes: u64) -> LinkReading {
        LinkReading {
            relayed: false,
            rtt: Some(Duration::from_millis(rtt_ms)),
            congestion_window_bytes: None,
            lost_packets,
            sent_bytes,
        }
    }

    #[test]
    fn a_link_is_congested_by_its_losses_or_a_growing_round_trip() {
        let (congested, sample) = LinkSample::default().read(reading(40, 0, 0));
        assert!(!congested, "the first reading only sets the floor");
        // A second's camera at 1.5 Mbit/s with 1% loss: within the limit.
        let (congested, sample) = sample.read(reading(42, 2, 187_500));
        assert!(!congested);
        // 5% loss.
        let (congested, sample) = sample.read(reading(42, 10, 375_000));
        assert!(congested);
        // Too little sent to tell loss from noise.
        let (congested, sample) = sample.read(reading(42, 20, 380_000));
        assert!(!congested);
        // The round trip 100 ms past its quickest: a queue builds.
        let (congested, sample) = sample.read(reading(145, 20, 600_000));
        assert!(congested);
        // A new path starts its floor again.
        let relayed = LinkReading {
            relayed: true,
            ..reading(160, 20, 800_000)
        };
        let (congested, sample) = sample.read(relayed);
        assert!(!congested);
        let (congested, _) = sample.read(LinkReading {
            relayed: true,
            ..reading(170, 20, 1_000_000)
        });
        assert!(!congested);
    }

    #[test]
    fn a_climb_waits_for_a_congestion_window_that_carries_it() {
        let window = |bytes: u64, rtt_ms: u64| LinkReading {
            congestion_window_bytes: Some(bytes),
            ..reading(rtt_ms, 0, 0)
        };
        // 40 KB each 100 ms carries 3.2 Mbit/s: 2.5 Mbit/s fits with room, 3 Mbit/s does not.
        assert!(window(40_000, 100).carries(2_500_000));
        assert!(!window(40_000, 100).carries(3_000_000));
        assert!(reading(100, 0, 0).carries(u32::MAX), "no window: no limit");
    }

    #[test]
    fn a_full_tree_lowers_the_bitrate_to_its_admission_floor() {
        let mut rate = RateControl::new(P1080_30);
        let now = Instant::now();
        assert_eq!(rate.bitrate_bps(), 2_250_000);
        assert!(rate.step_down_for_room(now));
        assert_eq!(rate.bitrate_bps(), 1_800_000, "40% of the target");
        assert!(!rate.step_down_for_room(now));
        // A new quality starts again at half its target.
        rate.set_quality(P1080_30);
        assert_eq!(rate.bitrate_bps(), 2_250_000);
    }

    #[test]
    fn one_keyframe_a_second_serves_everyone_waiting() {
        let start = Instant::now();
        let at = |millis: u64| start + Duration::from_millis(millis);
        let mut limiter = KeyframeLimiter::default();
        assert_eq!(limiter.due(), None);
        assert!(limiter.request(at(0)));
        // Every request within the second waits for one keyframe.
        assert!(!limiter.request(at(100)));
        assert!(!limiter.request(at(900)));
        assert_eq!(limiter.due(), Some(at(1_000)));
        assert!(limiter.fire(at(1_000)));
        assert_eq!(limiter.due(), None);
        assert!(!limiter.fire(at(1_100)));
        // A keyframe the encoder made on its own serves a waiting request.
        assert!(!limiter.request(at(1_500)));
        limiter.keyframe_sent();
        assert_eq!(limiter.due(), None);
        assert!(limiter.request(at(2_000)));
    }
}
