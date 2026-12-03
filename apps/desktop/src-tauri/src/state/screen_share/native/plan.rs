//! What a native capture is set up with (`docs/design/screen-share.md`,
//! "Presets" and "Encoding"), the same rules the webview's encoder follows in
//! `src/features/screenShare/screenSharePresets.ts`:
//!
//! - the size: the source fitted into the size preset's cap, keeping its
//!   aspect, never upscaled, with even sides;
//! - the H.264 level: the smallest that carries that size at the frame rate
//!   (3.1 for 720p30, 4.0 for 1080p30, 4.2 for 1080p60, 5.0 for 1440p30, 5.1
//!   for 1440p60), always in the High profile;
//! - the bitrate: the share's target, with a ceiling of 1.6 times it;
//! - the frame rate the capture runs at is the quality's; the share may ask
//!   for less ([`hub_app::SharerEvent::Targets`]), which skips captured frames
//!   ([`FramePacer`]).

use hub_app::{ShareBestFor, ShareQuality, ShareResolution};

/// The H.264 levels a share uses (Table A-1 of the standard), smallest first.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum AvcLevel {
    L3_0,
    L3_1,
    L3_2,
    L4_0,
    L4_1,
    L4_2,
    L5_0,
    L5_1,
    L5_2,
}

impl AvcLevel {
    const ALL: [Self; 9] = [
        Self::L3_0,
        Self::L3_1,
        Self::L3_2,
        Self::L4_0,
        Self::L4_1,
        Self::L4_2,
        Self::L5_0,
        Self::L5_1,
        Self::L5_2,
    ];

    /// Macroblocks a second, and macroblocks in a frame, the level allows.
    const fn limits(self) -> (u64, u64) {
        match self {
            Self::L3_0 => (40_500, 1_620),
            Self::L3_1 => (108_000, 3_600),
            Self::L3_2 => (216_000, 5_120),
            Self::L4_0 => (245_760, 8_192),
            Self::L4_1 => (245_760, 8_192),
            Self::L4_2 => (522_240, 8_704),
            Self::L5_0 => (589_824, 22_080),
            Self::L5_1 => (983_040, 36_864),
            Self::L5_2 => (2_073_600, 36_864),
        }
    }

    /// The smallest level that carries `width` x `height` at `fps`; `None`
    /// for a size no level carries.
    pub(crate) fn of(width: u16, height: u16, fps: u8) -> Option<Self> {
        let frame = u64::from(width.div_ceil(16)) * u64::from(height.div_ceil(16));
        let per_second = frame * u64::from(fps);
        Self::ALL.into_iter().find(|level| {
            let (per_second_max, frame_max) = level.limits();
            frame <= frame_max && per_second <= per_second_max
        })
    }
}

/// `source` fitted into `cap`: the aspect kept, never upscaled, each side
/// even and at least 2.
pub(crate) fn fit_size(source: (u32, u32), cap: (u16, u16)) -> (u16, u16) {
    let (source_width, source_height) = (f64::from(source.0.max(1)), f64::from(source.1.max(1)));
    let (cap_width, cap_height) = (f64::from(cap.0), f64::from(cap.1));
    let scale = (cap_width / source_width)
        .min(cap_height / source_height)
        .min(1.0);
    let even = |side: f64, limit: f64| -> u16 {
        // Within `2..=limit`, and `limit` is a `u16`.
        let side = (side.round().min(limit) / 2.0).floor() * 2.0;
        side.max(2.0) as u16
    };
    (
        even(source_width * scale, cap_width),
        even(source_height * scale, cap_height),
    )
}

/// The bitrate and frame rate the encoder aims for now.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct RateTargets {
    pub(crate) bitrate_bps: u32,
    pub(crate) fps: u8,
}

impl RateTargets {
    /// What the encoder may not go past: 1.6 times the target.
    pub(crate) const fn ceiling_bps(self) -> u32 {
        self.bitrate_bps / 10 * 16
    }
}

/// How one native capture runs (see the module doc).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct CaptureConfig {
    /// The size the capture delivers and the encoder encodes.
    pub(crate) width: u16,
    pub(crate) height: u16,
    /// The frame rate the capture runs at: the quality's.
    pub(crate) capture_fps: u8,
    pub(crate) rate: RateTargets,
    pub(crate) level: AvcLevel,
    /// "Best for": the encoder's rate control follows it (Windows).
    pub(crate) best_for: ShareBestFor,
}

impl CaptureConfig {
    /// The capture of a `source`-sized source (in pixels) at `quality`,
    /// encoded at the size preset `resolution` (the quality's own, or one
    /// below it), aiming for `rate`. `None` for a size no H.264 level carries,
    /// which no preset reaches.
    pub(crate) fn of(
        source: (u32, u32),
        quality: ShareQuality,
        resolution: ShareResolution,
        rate: RateTargets,
    ) -> Option<Self> {
        let (width, height) = fit_size(source, resolution.size_cap());
        let capture_fps = quality.frame_rate.fps();
        Some(Self {
            width,
            height,
            capture_fps,
            rate: RateTargets {
                bitrate_bps: rate.bitrate_bps,
                fps: rate.fps.clamp(1, capture_fps),
            },
            level: AvcLevel::of(width, height, capture_fps)?,
            best_for: quality.best_for,
        })
    }
}

/// Lets captured frames through at no more than a frame rate (see the module
/// doc). A frame a little early still counts as on time, so a 60 fps capture
/// paced to 30 fps passes every other frame however its timestamps jitter.
#[cfg(any(target_os = "macos", test))]
#[derive(Debug)]
pub(crate) struct FramePacer {
    interval_us: u64,
    last_us: Option<u64>,
}

#[cfg(any(target_os = "macos", test))]
impl FramePacer {
    pub(crate) fn new(fps: u8) -> Self {
        Self {
            interval_us: Self::interval_of(fps),
            last_us: None,
        }
    }

    fn interval_of(fps: u8) -> u64 {
        1_000_000 / u64::from(fps.max(1))
    }

    /// From now on, at most `fps` frames a second.
    pub(crate) fn set_fps(&mut self, fps: u8) {
        self.interval_us = Self::interval_of(fps);
    }

    /// Whether the frame captured at `at_us` goes to the encoder.
    pub(crate) fn admit(&mut self, at_us: u64) -> bool {
        let due = self
            .last_us
            .is_none_or(|last| at_us.saturating_sub(last) >= self.interval_us * 3 / 4);
        if due {
            self.last_us = Some(at_us);
        }
        due
    }
}

#[cfg(test)]
mod tests {
    use hub_app::{ShareBestFor, ShareFrameRate};

    use super::*;

    fn quality(resolution: ShareResolution, frame_rate: ShareFrameRate) -> ShareQuality {
        ShareQuality {
            resolution,
            frame_rate,
            best_for: ShareBestFor::Motion,
        }
    }

    #[test]
    fn the_levels_match_the_webviews_presets() {
        assert_eq!(AvcLevel::of(1_280, 720, 30), Some(AvcLevel::L3_1));
        assert_eq!(AvcLevel::of(1_920, 1_080, 30), Some(AvcLevel::L4_0));
        assert_eq!(AvcLevel::of(1_920, 1_080, 60), Some(AvcLevel::L4_2));
        assert_eq!(AvcLevel::of(2_560, 1_440, 30), Some(AvcLevel::L5_0));
        assert_eq!(AvcLevel::of(2_560, 1_440, 60), Some(AvcLevel::L5_1));
        assert_eq!(AvcLevel::of(640, 360, 15), Some(AvcLevel::L3_0));
        assert_eq!(AvcLevel::of(8_192, 4_320, 60), None);
    }

    #[test]
    fn a_source_is_fitted_into_the_cap_keeping_its_aspect_with_even_sides() {
        // A Retina display at 3024 x 1964 pixels into 1080p.
        assert_eq!(fit_size((3_024, 1_964), (1_920, 1_080)), (1_662, 1_080));
        // A 16:9 display into 1440p.
        assert_eq!(fit_size((3_840, 2_160), (2_560, 1_440)), (2_560, 1_440));
        // A tall window.
        assert_eq!(fit_size((801, 1_201), (1_280, 720)), (480, 720));
    }

    #[test]
    fn a_small_source_is_never_upscaled_and_never_odd_or_empty() {
        assert_eq!(fit_size((1_001, 601), (1_920, 1_080)), (1_000, 600));
        assert_eq!(fit_size((1, 1), (1_920, 1_080)), (2, 2));
        assert_eq!(fit_size((0, 0), (1_920, 1_080)), (2, 2));
    }

    #[test]
    fn a_config_takes_the_presets_cap_the_qualitys_frame_rate_and_a_capped_rate() {
        let config = CaptureConfig::of(
            (3_840, 2_160),
            quality(ShareResolution::P1440, ShareFrameRate::Fps60),
            ShareResolution::P1080,
            RateTargets {
                bitrate_bps: 2_500_000,
                fps: 90,
            },
        )
        .unwrap();
        assert_eq!((config.width, config.height), (1_920, 1_080));
        assert_eq!(config.capture_fps, 60);
        assert_eq!(config.rate.fps, 60, "never above the capture's");
        assert_eq!(config.level, AvcLevel::L4_2);
        assert_eq!(config.rate.ceiling_bps(), 4_000_000);
    }

    #[test]
    fn a_paced_capture_passes_every_other_frame_at_half_the_rate() {
        let mut pacer = FramePacer::new(30);
        let frames = (0..12_u64).map(|index| index * 16_667 + index % 3 * 900);
        let passed: Vec<bool> = frames.map(|at| pacer.admit(at)).collect();
        assert_eq!(
            passed,
            [
                true, false, true, false, true, false, true, false, true, false, true, false
            ]
        );
    }

    #[test]
    fn the_pace_follows_a_new_frame_rate() {
        let mut pacer = FramePacer::new(30);
        assert!(pacer.admit(1_000));
        assert!(pacer.admit(34_400));
        pacer.set_fps(15);
        assert!(!pacer.admit(67_800));
        assert!(pacer.admit(101_200));
        pacer.set_fps(60);
        assert!(pacer.admit(118_000));
    }
}
