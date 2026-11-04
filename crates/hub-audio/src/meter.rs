//! The capture chain's input level (test round 1, T27): what the microphone
//! test and the voice settings' meter show. The chain records every frame it
//! processes; one reader takes what came in since it last looked, about
//! twenty times a second, so a peak between two looks is never missed and a
//! chain that processes nothing reads as silence.

use std::sync::atomic::{AtomicBool, AtomicU16, Ordering};

/// The meter's resolution: a level is kept in thousandths.
const LEVEL_SCALE: f32 = 1_000.0;

/// What one look at a [`CaptureMeter`] found.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct MeterReading {
    /// The loudest frame since the last look, `0.0..=1.0` on the scale of
    /// [`crate::frame_level`].
    pub level: f32,
    /// The voice gate let a frame through since the last look.
    pub open: bool,
}

/// The input level of one capture chain, written by the chain and read by
/// one other thread (see the module doc).
#[derive(Debug, Default)]
pub struct CaptureMeter {
    peak: AtomicU16,
    open: AtomicBool,
}

impl CaptureMeter {
    #[must_use]
    pub const fn new() -> Self {
        Self {
            peak: AtomicU16::new(0),
            open: AtomicBool::new(false),
        }
    }

    /// Records one processed frame: its `level` and whether the voice gate
    /// let it through.
    pub fn record(&self, level: f32, open: bool) {
        let scaled = (level.clamp(0.0, 1.0) * LEVEL_SCALE).round() as u16;
        self.peak.fetch_max(scaled, Ordering::Relaxed);
        if open {
            self.open.store(true, Ordering::Relaxed);
        }
    }

    /// What came in since the last look. Silence, with the gate closed,
    /// when no frame did.
    pub fn read(&self) -> MeterReading {
        MeterReading {
            level: f32::from(self.peak.swap(0, Ordering::Relaxed)) / LEVEL_SCALE,
            open: self.open.swap(false, Ordering::Relaxed),
        }
    }
}

/// The audio level a frame states for a forwarder to rank speakers by
/// (P-VOICE-FORWARDERS), as RFC 6464 counts it: -dBov rounded, from 0, the
/// loudest, to 127, silence. Input is the normalized processed PCM mean square,
/// independent of the UI meter returned by [`crate::frame_level`].
#[must_use]
pub fn level_dbov(mean_square: f32) -> u8 {
    if mean_square.is_nan() || mean_square <= 0.0 {
        return 127;
    }
    let dbov = -10.0 * mean_square.min(1.0).log10();
    dbov.round().clamp(0.0, 127.0) as u8
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_level_counts_down_from_zero_dbov_to_silence() {
        assert_eq!(level_dbov(1.0), 0);
        assert_eq!(level_dbov(7.0), 0);
        assert_eq!(level_dbov(0.01), 20);
        assert_eq!(level_dbov(0.0001), 40);
        assert_eq!(level_dbov(0.0), 127);
        assert_eq!(level_dbov(-1.0), 127);
        assert_eq!(level_dbov(f32::NAN), 127);
        assert_eq!(level_dbov(1e-15), 127);
    }

    #[test]
    fn a_look_takes_the_loudest_frame_since_the_last_one() {
        let meter = CaptureMeter::new();
        assert_eq!(meter.read(), MeterReading::default());

        meter.record(0.25, false);
        meter.record(0.75, true);
        meter.record(0.5, false);
        let reading = meter.read();
        assert!((reading.level - 0.75).abs() < 0.001);
        assert!(reading.open);
    }

    #[test]
    fn a_chain_that_processes_nothing_reads_as_silence() {
        let meter = CaptureMeter::new();
        meter.record(0.9, true);
        assert!(meter.read().level > 0.8);
        assert_eq!(
            meter.read(),
            MeterReading::default(),
            "the frame counted once"
        );
    }

    #[test]
    fn a_level_beyond_the_scale_is_held_to_it() {
        let meter = CaptureMeter::new();
        meter.record(7.0, false);
        assert!((meter.read().level - 1.0).abs() < 0.001);
        meter.record(-3.0, false);
        assert_eq!(meter.read().level, 0.0);
        meter.record(f32::NAN, false);
        assert_eq!(meter.read().level, 0.0);
    }
}
