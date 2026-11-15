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
//! [`LinkSample`]). Down, in order: the bitrate a step at a time to 40% of
//! the preset's target (its floor: a 720p30 camera never goes below 600
//! kbit/s), at most one change every five seconds; then one size preset
//! down, at most once every ten seconds; then half the frame rate, never
//! below 15 fps. After ten healthy seconds it climbs back one step, the last
//! one down first, unless the relay tree would no longer fit at the higher
//! bitrate or a child's congestion window would not carry it. A watch the
//! tree has no place for lowers the bitrate a step at once, which gives
//! every node more places, before it is refused as full.

use std::time::Duration;

use hub_core::limits::STREAM_MAX_CHILDREN;
use tokio::time::Instant;

use super::EncoderTargets;

/// Conservative advisory startup budget, enough for one 1080p30 child with
/// video's 80% reserve. This is not a measured upload or physical ceiling.
pub(crate) const DEFAULT_UPLOAD_ESTIMATE_BPS: u64 = 4_000_000;
/// The camera's low encoding target: 320x180 at 15 fps, for small tiles and
/// relayed viewers.
pub(crate) const CAMERA_LOW_BITRATE_BPS: u32 = 150_000;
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
/// What one node's video to children behind one relay server may take of
/// the relay's 2 MiB/s per client (`docs/operations/relay-deployment.md`),
/// sized when the limit was 1 MiB/s; not raised since.
pub(crate) const RELAY_VIDEO_BUDGET_BPS: u64 = 6_000_000;
/// The bitrate steps, in percent of the preset's target.
const BITRATE_STEPS_PERCENT: [u32; 5] = [100, 85, 70, 55, 40];
/// The least time between two bitrate changes.
const BITRATE_CHANGE_INTERVAL: Duration = Duration::from_secs(5);
/// The least time between two size changes.
const SIZE_CHANGE_INTERVAL: Duration = Duration::from_secs(10);
/// How long the share stays healthy before it climbs back one step.
const HEALTHY_CLIMB: Duration = Duration::from_secs(10);
/// The least time between two keyframes the share asks for.
pub(crate) const KEYFRAME_INTERVAL: Duration = Duration::from_secs(1);
/// The least frame rate adaptation leaves a share at.
const MIN_FPS: u8 = 15;
/// Packets lost past this share of what a link sent since its last reading, in percent, mean
/// congestion.
const LOSS_PERCENT: u64 = 2;
/// The packet size losses are counted in.
const PACKET_BYTES: u64 = 1_200;
/// Less sent than this since the last reading tells no loss from noise.
const LOSS_MIN_SENT_BYTES: u64 = 32 * 1_024;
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
    P720,
    P1080,
    P1440,
    /// The source's own size, up to 2560 x 1440.
    Source,
}

impl ShareResolution {
    /// The target bitrate at 30 fps.
    #[must_use]
    pub const fn target_bps_at_30_fps(self) -> u32 {
        match self {
            Self::P720 => 1_500_000,
            Self::P1080 => 2_500_000,
            Self::P1440 | Self::Source => 4_000_000,
        }
    }

    /// The largest size the preset encodes at, keeping the aspect and never
    /// upscaling.
    #[must_use]
    pub const fn size_cap(self) -> (u16, u16) {
        match self {
            Self::P720 => (1_280, 720),
            Self::P1080 => (1_920, 1_080),
            Self::P1440 | Self::Source => (2_560, 1_440),
        }
    }

    /// One preset smaller, if there is one.
    const fn smaller(self) -> Option<Self> {
        match self {
            Self::P720 => None,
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

    /// The factor on the resolution's 30 fps target, in percent.
    const fn factor_percent(self) -> u32 {
        match self {
            Self::Fps15 => 60,
            Self::Fps30 => 100,
            Self::Fps60 => 170,
        }
    }
}

/// The Go Live modal's quality: a resolution and a frame rate, chosen apart.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ShareQuality {
    pub resolution: ShareResolution,
    pub frame_rate: ShareFrameRate,
}

impl ShareQuality {
    /// The target bitrate: the resolution's 30 fps target times the frame
    /// rate's factor.
    #[must_use]
    pub const fn target_bps(self) -> u32 {
        target_bps(self.resolution, self.frame_rate)
    }

    /// The ceiling: 1.6 times the target.
    #[must_use]
    pub const fn ceiling_bps(self) -> u32 {
        self.target_bps() / 10 * 16
    }

    /// How many viewers an upload of `upload_bps` feeds directly at this
    /// quality, for the Go Live modal's estimate.
    #[must_use]
    pub fn direct_viewers(self, upload_bps: u64) -> u8 {
        children_for(upload_bps, u64::from(self.target_bps()))
    }
}

const fn target_bps(resolution: ShareResolution, frame_rate: ShareFrameRate) -> u32 {
    resolution.target_bps_at_30_fps() / 100 * frame_rate.factor_percent()
}

/// How many children an upload of `upload_bps` feeds at `bitrate_bps`: its
/// video share over the bitrate, at most [`STREAM_MAX_CHILDREN`].
pub(crate) fn children_for(upload_bps: u64, bitrate_bps: u64) -> u8 {
    let feeds = upload_bps.saturating_mul(UPLOAD_SHARE_PERCENT) / 100 / bitrate_bps.max(1);
    u8::try_from(feeds.min(u64::from(STREAM_MAX_CHILDREN))).unwrap_or(STREAM_MAX_CHILDREN)
}

/// How many children behind a relay one node feeds at `bitrate_bps`: the
/// relay budget less what its voice forwarding sends over relays,
/// `voice_relay_bps`, over the bitrate, at most [`STREAM_MAX_CHILDREN`]. 2
/// at 1080p30, 4 at 720p30, with no voice relayed.
pub(crate) fn relayed_children_for(bitrate_bps: u64, voice_relay_bps: u64) -> u8 {
    children_for(
        RELAY_VIDEO_BUDGET_BPS.saturating_sub(voice_relay_bps) * 100 / UPLOAD_SHARE_PERCENT,
        bitrate_bps,
    )
}

/// The sharer's adaptation (see the module doc).
pub(super) struct RateControl {
    quality: ShareQuality,
    /// Index into [`BITRATE_STEPS_PERCENT`].
    bitrate_step: usize,
    fps_halved: bool,
    /// How many size presets below the quality's.
    size_drops: u8,
    last_bitrate_change: Option<Instant>,
    last_size_change: Option<Instant>,
    healthy_since: Option<Instant>,
}

/// What one second's check changed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum RateChange {
    Down,
    Up,
}

impl RateControl {
    pub(super) const fn new(quality: ShareQuality) -> Self {
        Self {
            quality,
            bitrate_step: 0,
            fps_halved: false,
            size_drops: 0,
            last_bitrate_change: None,
            last_size_change: None,
            healthy_since: None,
        }
    }

    /// A new quality from the sharer: every step is taken back.
    pub(super) fn set_quality(&mut self, quality: ShareQuality) {
        *self = Self::new(quality);
    }

    /// The bitrate at this step. Half the frame rate keeps it: the floor stands, and each frame
    /// gets more of it.
    pub(super) fn bitrate_bps(&self) -> u32 {
        let target = self.quality.target_bps();
        let percent = BITRATE_STEPS_PERCENT[self.bitrate_step];
        let bitrate = u64::from(target) * u64::from(percent) / 100;
        u32::try_from(bitrate).unwrap_or(u32::MAX)
    }

    pub(super) fn targets(&self) -> EncoderTargets {
        let full_fps = self.quality.frame_rate.fps();
        let mut resolution = self.quality.resolution;
        for _ in 0..self.size_drops {
            resolution = resolution.smaller().unwrap_or(resolution);
        }
        EncoderTargets {
            bitrate_bps: self.bitrate_bps(),
            fps: if self.fps_halved {
                (full_fps / 2).max(1)
            } else {
                full_fps
            },
            resolution,
        }
    }

    /// The bitrate one step up would bring, `None` at the top.
    pub(super) fn bitrate_after_climb(&self) -> Option<u32> {
        if self.fps_halved || self.size_drops > 0 {
            return Some(self.bitrate_bps());
        }
        let mut climbed = Self::new(self.quality);
        climbed.bitrate_step = self.bitrate_step.checked_sub(1)?;
        Some(climbed.bitrate_bps())
    }

    /// One second's check: `congested` when the majority of the sharer's
    /// children could not keep up; `may_climb` when the tree still fits at
    /// [`Self::bitrate_after_climb`].
    pub(super) fn tick(
        &mut self,
        congested: bool,
        may_climb: bool,
        now: Instant,
    ) -> Option<RateChange> {
        if congested {
            self.healthy_since = None;
            return self.step_down(now).then_some(RateChange::Down);
        }
        let since = *self.healthy_since.get_or_insert(now);
        if now.duration_since(since) < HEALTHY_CLIMB || !may_climb {
            return None;
        }
        self.healthy_since = Some(now);
        self.step_up(now).then_some(RateChange::Up)
    }

    fn step_down(&mut self, now: Instant) -> bool {
        if self.bitrate_step + 1 < BITRATE_STEPS_PERCENT.len() {
            if elapsed(self.last_bitrate_change, now, BITRATE_CHANGE_INTERVAL) {
                self.bitrate_step += 1;
                self.last_bitrate_change = Some(now);
                return true;
            }
            return false;
        }
        if self.targets().resolution.smaller().is_some() {
            if elapsed(self.last_size_change, now, SIZE_CHANGE_INTERVAL) {
                self.size_drops += 1;
                self.last_size_change = Some(now);
                return true;
            }
            return false;
        }
        if !self.fps_halved && self.quality.frame_rate.fps() / 2 >= MIN_FPS {
            self.fps_halved = true;
            return true;
        }
        false
    }

    fn step_up(&mut self, now: Instant) -> bool {
        if self.fps_halved {
            self.fps_halved = false;
            return true;
        }
        if self.size_drops > 0 {
            if elapsed(self.last_size_change, now, SIZE_CHANGE_INTERVAL) {
                self.size_drops -= 1;
                self.last_size_change = Some(now);
                return true;
            }
            return false;
        }
        if self.bitrate_step > 0 && elapsed(self.last_bitrate_change, now, BITRATE_CHANGE_INTERVAL)
        {
            self.bitrate_step -= 1;
            self.last_bitrate_change = Some(now);
            return true;
        }
        false
    }

    /// Lowers the bitrate a step at once so the tree gains places; `false`
    /// at 40% of the target already.
    pub(super) fn step_down_for_room(&mut self, now: Instant) -> bool {
        if self.bitrate_step + 1 >= BITRATE_STEPS_PERCENT.len() {
            return false;
        }
        self.bitrate_step += 1;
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
        KeyframeLimiter, LinkReading, LinkSample, RateChange, RateControl, ShareFrameRate,
        ShareQuality, ShareResolution, children_for, relayed_children_for,
    };

    const P1080_30: ShareQuality = ShareQuality {
        resolution: ShareResolution::P1080,
        frame_rate: ShareFrameRate::Fps30,
    };

    #[test]
    fn presets_follow_the_design_table() {
        let quality = |resolution, frame_rate| ShareQuality {
            resolution,
            frame_rate,
        };
        assert_eq!(
            quality(ShareResolution::P720, ShareFrameRate::Fps30).target_bps(),
            1_500_000
        );
        assert_eq!(P1080_30.target_bps(), 2_500_000);
        assert_eq!(P1080_30.ceiling_bps(), 4_000_000);
        assert_eq!(
            quality(ShareResolution::P1440, ShareFrameRate::Fps30).target_bps(),
            4_000_000
        );
        assert_eq!(
            quality(ShareResolution::Source, ShareFrameRate::Fps30).target_bps(),
            4_000_000
        );
        assert_eq!(
            quality(ShareResolution::P1080, ShareFrameRate::Fps60).target_bps(),
            4_250_000
        );
        assert_eq!(
            quality(ShareResolution::P1080, ShareFrameRate::Fps15).target_bps(),
            1_500_000
        );
        assert_eq!(ShareResolution::P720.size_cap(), (1_280, 720));
        assert_eq!(ShareResolution::Source.size_cap(), (2_560, 1_440));

        // The relay budget: 2 relayed children at 1080p30, 4 at 720p30.
        assert_eq!(relayed_children_for(2_500_000, 0), 2);
        assert_eq!(relayed_children_for(1_500_000, 0), 4);
        // Voice forwarded over relays goes first: a full voice relay budget
        // leaves half of it.
        assert_eq!(relayed_children_for(2_500_000, 3_000_000), 1);
        assert_eq!(relayed_children_for(1_500_000, 3_000_000), 2);
        assert_eq!(relayed_children_for(1_500_000, u64::MAX), 0);
        // A 10 Mbit/s upload feeds three 1080p30 viewers directly.
        assert_eq!(P1080_30.direct_viewers(10_000_000), 3);
        assert_eq!(
            children_for(1_000_000_000, 2_500_000),
            8,
            "never past eight"
        );
        assert_eq!(children_for(1_000_000, 2_500_000), 0);
    }

    #[test]
    fn the_rate_steps_down_in_order_and_climbs_back_after_healthy_seconds() {
        let start = Instant::now();
        let at = |seconds: u64| start + Duration::from_secs(seconds);
        let mut rate = RateControl::new(P1080_30);
        assert_eq!(rate.bitrate_bps(), 2_500_000);

        // The bitrate first, one step each five seconds at most.
        assert_eq!(rate.tick(true, true, at(0)), Some(RateChange::Down));
        assert_eq!(rate.bitrate_bps(), 2_125_000);
        assert_eq!(rate.tick(true, true, at(1)), None);
        for (second, bitrate) in [(5, 1_750_000), (10, 1_375_000), (15, 1_000_000)] {
            assert_eq!(rate.tick(true, true, at(second)), Some(RateChange::Down));
            assert_eq!(rate.bitrate_bps(), bitrate);
        }
        // Then one size down, then half the frame rate (the bitrate stays at its floor), and no
        // further.
        assert_eq!(rate.tick(true, true, at(16)), Some(RateChange::Down));
        assert_eq!(rate.targets().resolution, ShareResolution::P720);
        assert_eq!(rate.targets().fps, 30);
        assert_eq!(rate.tick(true, true, at(17)), Some(RateChange::Down));
        assert_eq!(rate.targets().fps, 15);
        assert_eq!(rate.bitrate_bps(), 1_000_000);
        assert_eq!(rate.tick(true, true, at(18)), None);

        // Ten healthy seconds climb back one step, the last one down first.
        assert_eq!(rate.tick(false, true, at(19)), None);
        assert_eq!(rate.tick(false, true, at(28)), None);
        assert_eq!(rate.tick(false, true, at(29)), Some(RateChange::Up));
        assert_eq!(rate.targets().fps, 30);
        assert_eq!(rate.tick(false, true, at(39)), Some(RateChange::Up));
        assert_eq!(rate.targets().resolution, ShareResolution::P1080);
        assert_eq!(rate.tick(false, true, at(49)), Some(RateChange::Up));
        assert_eq!(rate.bitrate_bps(), 1_375_000);
        // A congested second starts the healthy count again.
        assert_eq!(rate.tick(true, true, at(55)), Some(RateChange::Down));
        assert_eq!(rate.tick(false, true, at(56)), None);
        assert_eq!(rate.tick(false, true, at(65)), None);
        // A tree that would not fit a step up holds the bitrate.
        assert_eq!(rate.bitrate_after_climb(), Some(1_375_000));
        assert_eq!(rate.tick(false, false, at(66)), None);
        assert_eq!(rate.tick(false, false, at(80)), None);
        assert_eq!(rate.bitrate_bps(), 1_000_000);
        assert_eq!(rate.tick(false, true, at(81)), Some(RateChange::Up));
        assert_eq!(rate.bitrate_bps(), 1_375_000);
        assert_eq!(RateControl::new(P1080_30).bitrate_after_climb(), None);
    }

    const P720_30: ShareQuality = ShareQuality {
        resolution: ShareResolution::P720,
        frame_rate: ShareFrameRate::Fps30,
    };

    #[test]
    fn a_camera_keeps_its_floor_and_never_drops_below_fifteen_fps() {
        let start = Instant::now();
        let at = |seconds: u64| start + Duration::from_secs(seconds);
        let mut rate = RateControl::new(P720_30);
        assert_eq!(rate.bitrate_bps(), 1_500_000);
        assert_eq!(P720_30.ceiling_bps(), 2_400_000);
        for second in [0, 5, 10, 15] {
            assert_eq!(rate.tick(true, true, at(second)), Some(RateChange::Down));
        }
        assert_eq!(rate.bitrate_bps(), 600_000);
        // No size below 720p: the frame rate halves to 15 fps, the bitrate stays at its floor.
        assert_eq!(rate.tick(true, true, at(16)), Some(RateChange::Down));
        assert_eq!(rate.targets().fps, 15);
        assert_eq!(rate.targets().resolution, ShareResolution::P720);
        assert_eq!(rate.bitrate_bps(), 600_000);
        assert_eq!(rate.tick(true, true, at(30)), None);
        assert_eq!(rate.targets().fps, 15);

        // A 15 fps share never halves its frame rate.
        let mut slow = RateControl::new(ShareQuality {
            resolution: ShareResolution::P720,
            frame_rate: ShareFrameRate::Fps15,
        });
        for second in [0, 5, 10, 15] {
            assert_eq!(slow.tick(true, true, at(second)), Some(RateChange::Down));
        }
        assert_eq!(slow.tick(true, true, at(20)), None);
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
    fn a_full_tree_lowers_the_bitrate_to_forty_percent_at_most() {
        let mut rate = RateControl::new(P1080_30);
        let now = Instant::now();
        for _ in 0..4 {
            assert!(rate.step_down_for_room(now));
        }
        assert_eq!(rate.bitrate_bps(), 1_000_000);
        assert!(!rate.step_down_for_room(now));
        // A new quality takes every step back.
        rate.set_quality(P1080_30);
        assert_eq!(rate.bitrate_bps(), 2_500_000);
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
