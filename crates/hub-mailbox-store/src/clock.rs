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

pub(crate) struct ClockState {
    start: ClockSample,
    last_monotonic: u64,
    floor: u64,
}
impl ClockState {
    pub(crate) fn new(start: ClockSample, floor: u64) -> Self {
        Self {
            start,
            last_monotonic: start.monotonic_ms,
            floor,
        }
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
            && sample.monotonic_ms >= self.last_monotonic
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
        self.last_monotonic = self.last_monotonic.max(sample.monotonic_ms);
        let now = if healthy {
            sample.wall_ms
        } else {
            expected.unwrap_or(self.floor)
        };
        self.floor = self.floor.max(now);
        Ok(self.floor)
    }
}
