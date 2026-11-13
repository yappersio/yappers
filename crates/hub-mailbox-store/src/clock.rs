//! Injected server wall/monotonic samples gate admission and destructive expiry.

use crate::{Result, StoreError};
use hub_core::limits::ALLOWED_CLOCK_SKEW_MS;

/// A sample from the dedicated service's clock, not from a request body.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ClockSample {
    /// Unix wall-clock milliseconds.
    pub wall_ms: u64,
    /// Process-relative monotonic milliseconds including normal server idle time.
    pub monotonic_ms: u64,
}

/// Operator-visible clock state; adapters log transitions into and out of a freeze.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ClockHealth {
    /// Whether new admission and destructive expiry must remain frozen.
    pub admission_frozen: bool,
    /// Highest effective time observed before an explicit operator correction.
    pub floor_ms: u64,
    /// Wall time predicted from the current monotonic anchor, if representable.
    pub expected_wall_ms: Option<u64>,
}

/// The clock is judged per sample: its wall time against the time its own
/// monotonic reading predicts, and against the floor. A sample is never
/// unhealthy for being older than one another thread already observed (MS-2):
/// samples taken on several threads reach the store in any order, and an
/// older one says nothing about the clock.
pub(crate) struct ClockState {
    start: ClockSample,
    floor: u64,
}
impl ClockState {
    pub(crate) fn new(start: ClockSample, floor: u64) -> Self {
        Self { start, floor }
    }
    pub(crate) fn health(&self, sample: ClockSample) -> ClockHealth {
        ClockHealth {
            admission_frozen: !self.healthy(sample),
            floor_ms: self.floor,
            expected_wall_ms: sample
                .monotonic_ms
                .checked_sub(self.start.monotonic_ms)
                .and_then(|delta| self.start.wall_ms.checked_add(delta)),
        }
    }
    pub(crate) fn healthy(&self, sample: ClockSample) -> bool {
        let expected = sample
            .monotonic_ms
            .checked_sub(self.start.monotonic_ms)
            .and_then(|delta| self.start.wall_ms.checked_add(delta));
        expected.is_some_and(|expected| expected.abs_diff(sample.wall_ms) <= ALLOWED_CLOCK_SKEW_MS)
            && sample.wall_ms.saturating_add(ALLOWED_CLOCK_SKEW_MS) >= self.floor
    }
    pub(crate) fn observe(&mut self, sample: ClockSample, admission: bool) -> Result<u64> {
        let expected = sample
            .monotonic_ms
            .checked_sub(self.start.monotonic_ms)
            .and_then(|delta| self.start.wall_ms.checked_add(delta));
        let healthy = self.healthy(sample);
        if admission && !healthy {
            return Err(StoreError::Clock);
        }
        let now = if healthy {
            sample.wall_ms
        } else {
            expected.unwrap_or(self.floor)
        };
        self.floor = self.floor.max(now);
        Ok(self.floor)
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    /// MS-2: a sample older than one already observed is still healthy, and
    /// the floor never moves back for it.
    #[test]
    fn an_older_sample_is_not_an_unhealthy_one() {
        let start = ClockSample {
            wall_ms: 1_800_000_000_000,
            monotonic_ms: 5_000,
        };
        let mut clock = ClockState::new(start, start.wall_ms);
        let older = ClockSample {
            wall_ms: start.wall_ms + 100,
            monotonic_ms: start.monotonic_ms + 100,
        };
        let newer = ClockSample {
            wall_ms: start.wall_ms + 200,
            monotonic_ms: start.monotonic_ms + 200,
        };
        assert_eq!(clock.observe(newer, true).unwrap(), newer.wall_ms);
        assert!(clock.healthy(older));
        assert_eq!(clock.observe(older, true).unwrap(), newer.wall_ms);
        // A wall clock far off its monotonic prediction still freezes admission.
        let stepped = ClockSample {
            wall_ms: newer.wall_ms + ALLOWED_CLOCK_SKEW_MS + 1_000,
            monotonic_ms: newer.monotonic_ms,
        };
        assert!(matches!(
            clock.observe(stepped, true),
            Err(StoreError::Clock)
        ));
    }
}
