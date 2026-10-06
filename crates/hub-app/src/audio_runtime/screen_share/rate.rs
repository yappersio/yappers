//! What a share aims for (`docs/design/screen-share.md`, "Presets" and
//! "Encoding"): the presets' bitrates, the sharer's adaptation, the one
//! keyframe a second, and how many children a node's upload feeds.
//!
//! ## Adapting
//!
//! Re-checked each second. The encoder follows the majority of the sharer's
//! own children: it moves down only when at least half of them, or the only
//! one, could not keep up that second. Down, in order: the bitrate a step
//! at a time to 40% of the preset's target, at most one change every five
//! seconds; then half the frame rate; then one size preset down, at most
//! once every ten seconds. After ten healthy seconds it climbs back one
//! step, the last one down first, unless the relay tree would no longer fit
//! at the higher bitrate. A watch the tree has no place for lowers the
//! bitrate a step at once, which gives every node more places, before it is
//! refused as full.

use std::time::Duration;

use hub_core::limits::STREAM_MAX_CHILDREN;
use tokio::time::Instant;

use super::EncoderTargets;

/// Conservative advisory startup budget, enough for one 1080p30 child with
/// video's 80% reserve. This is not a measured upload or physical ceiling.
pub(crate) const DEFAULT_UPLOAD_ESTIMATE_BPS: u64 = 4_000_000;
/// The share of a node's upload its video children may take; the rest stays
/// for voice, control and the node's own streams.
const UPLOAD_SHARE_PERCENT: u64 = 80;
/// What one node's video to children behind one relay server may take of
/// the relay's 1 MiB/s per client (`docs/operations/relay-deployment.md`).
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

    pub(super) fn bitrate_bps(&self) -> u32 {
        let target = self.quality.target_bps();
        let percent = BITRATE_STEPS_PERCENT[self.bitrate_step];
        let bitrate = u64::from(target) * u64::from(percent) / 100;
        let bitrate = if self.fps_halved {
            bitrate / 2
        } else {
            bitrate
        };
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
        let mut climbed = Self::new(self.quality);
        climbed.bitrate_step = self.bitrate_step;
        climbed.fps_halved = self.fps_halved;
        if self.size_drops > 0 {
            return Some(self.bitrate_bps());
        }
        if self.fps_halved {
            climbed.fps_halved = false;
        } else if self.bitrate_step > 0 {
            climbed.bitrate_step -= 1;
        } else {
            return None;
        }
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
        if !self.fps_halved {
            self.fps_halved = true;
            return true;
        }
        let smaller = self.targets().resolution.smaller().is_some();
        if smaller && elapsed(self.last_size_change, now, SIZE_CHANGE_INTERVAL) {
            self.size_drops += 1;
            self.last_size_change = Some(now);
            return true;
        }
        false
    }

    fn step_up(&mut self, now: Instant) -> bool {
        if self.size_drops > 0 {
            if elapsed(self.last_size_change, now, SIZE_CHANGE_INTERVAL) {
                self.size_drops -= 1;
                self.last_size_change = Some(now);
                return true;
            }
            return false;
        }
        if self.fps_halved {
            self.fps_halved = false;
            return true;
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

/// At most one forced keyframe a second across every viewer, and that one
/// serves everyone waiting (see the module doc).
#[derive(Default)]
pub(super) struct KeyframeLimiter {
    last_asked: Option<Instant>,
    /// A keyframe is wanted as soon as the limit allows.
    pending: bool,
}

impl KeyframeLimiter {
    /// A viewer needs a keyframe: `true` when the encoder is to be asked
    /// now; otherwise it is asked at [`Self::due`].
    pub(super) fn request(&mut self, now: Instant) -> bool {
        if elapsed(self.last_asked, now, KEYFRAME_INTERVAL) {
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
            .then(|| self.last_asked.map(|last| last + KEYFRAME_INTERVAL))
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
        KeyframeLimiter, RateChange, RateControl, ShareFrameRate, ShareQuality, ShareResolution,
        children_for, relayed_children_for,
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
        // Then half the frame rate, then one size down, and no further.
        assert_eq!(rate.tick(true, true, at(16)), Some(RateChange::Down));
        assert_eq!(rate.targets().fps, 15);
        assert_eq!(rate.targets().resolution, ShareResolution::P1080);
        assert_eq!(rate.tick(true, true, at(17)), Some(RateChange::Down));
        assert_eq!(rate.targets().resolution, ShareResolution::P720);
        assert_eq!(rate.tick(true, true, at(18)), None);

        // Ten healthy seconds climb back one step, the last one down first.
        assert_eq!(rate.tick(false, true, at(19)), None);
        assert_eq!(rate.tick(false, true, at(28)), None);
        assert_eq!(rate.tick(false, true, at(29)), Some(RateChange::Up));
        assert_eq!(rate.targets().resolution, ShareResolution::P1080);
        assert_eq!(rate.tick(false, true, at(39)), Some(RateChange::Up));
        assert_eq!(rate.targets().fps, 30);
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
