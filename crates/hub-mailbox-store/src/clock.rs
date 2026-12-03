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
    /// First sample of the current run whose wall clock keeps one constant
    /// offset to the monotonic clock (SRV-05).
    run: ClockSample,
    /// MB-20: the process started with a wall clock far ahead of the stored
    /// floor. Nothing trusts that clock (no admission, no destructive expiry,
    /// no floor movement) until it has run steadily for [`BOOT_TRUST_MS`] (a
    /// bad RTC is normally corrected by NTP within minutes) or, for a jump
    /// past [`BOOT_ACK_JUMP_MS`], until an operator acknowledges it.
    boot_jump: BootJump,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum BootJump {
    None,
    /// More than 7 days off: the store refuses admission for one hour.
    Short,
    /// More than 30 days off: only `--acknowledge-clock-correction` trusts it.
    Long,
}

/// A start this far past the stored floor is a boot jump (MB-20): the store
/// refuses admission for one hour after more than 7 days off.
pub(crate) const BOOT_JUMP_MS: u64 = 7 * 86_400_000;
/// A start this far past the stored floor is never trusted on its own.
pub(crate) const BOOT_ACK_JUMP_MS: u64 = 30 * 86_400_000;
/// How long a short boot-jump clock must run steadily before it is trusted.
pub(crate) const BOOT_TRUST_MS: u64 = 60 * 60_000;

/// How long a frozen clock must tick steadily, wall and monotonic together,
/// before the store trusts it again on its own (SRV-05).
pub(crate) const CLOCK_SETTLE_MS: u64 = 15 * 60_000;
/// No wall clock before 2026-01-01 is ever trusted on its own: an unset RTC
/// stays frozen until an operator acknowledges it.
pub(crate) const EARLIEST_TRUSTED_WALL_MS: u64 = 1_767_225_600_000;
/// How far below the floor a settling clock may be. A replay fence outlives
/// its copy's `not_after` by only the allowed skew, and a sender may choose a
/// short `not_after`, so the shortest fence retention past expiry is that
/// skew. A larger step back could accept again a copy whose fence is gone;
/// it stays frozen until `--acknowledge-clock-correction`.
///
/// bound: object -- one clock settle step, not a count.
pub(crate) const MAX_SETTLE_DROP_MS: u64 = ALLOWED_CLOCK_SKEW_MS - 60_000;

impl ClockState {
    pub(crate) fn new(start: ClockSample, floor: u64) -> Self {
        Self {
            start,
            floor,
            run: start,
            boot_jump: if start.wall_ms > floor.saturating_add(BOOT_ACK_JUMP_MS) {
                BootJump::Long
            } else if start.wall_ms > floor.saturating_add(BOOT_JUMP_MS) {
                BootJump::Short
            } else {
                BootJump::None
            },
        }
    }

    /// Whether a boot-jump clock is still untrusted at `sample`.
    fn unverified(&self, sample: ClockSample) -> bool {
        match self.boot_jump {
            BootJump::None => false,
            BootJump::Long => true,
            BootJump::Short => {
                !(steady(self.run, sample)
                    && sample.monotonic_ms.saturating_sub(self.run.monotonic_ms) >= BOOT_TRUST_MS)
            }
        }
    }
    /// Follows the steady run: a sample whose wall/monotonic offset differs
    /// from the run's by more than the allowed skew starts a new run.
    pub(crate) fn track(&mut self, sample: ClockSample) {
        if !steady(self.run, sample) {
            self.run = sample;
        }
    }
    /// A frozen clock that has ticked steadily for [`CLOCK_SETTLE_MS`] at a
    /// plausible wall time no more than [`MAX_SETTLE_DROP_MS`] below the
    /// floor: a wall clock stepped while running (forward, or back within
    /// the fence slack) is re-anchored without an operator. A bogus floor
    /// far ahead stays frozen for the operator command.
    pub(crate) fn settled(&self, sample: ClockSample) -> bool {
        !self.healthy(sample)
            && !self.unverified(sample)
            && steady(self.run, sample)
            && sample.monotonic_ms.saturating_sub(self.run.monotonic_ms) >= CLOCK_SETTLE_MS
            && sample.wall_ms >= EARLIEST_TRUSTED_WALL_MS
            && self.floor.saturating_sub(sample.wall_ms) <= MAX_SETTLE_DROP_MS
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
            && !self.unverified(sample)
    }
    pub(crate) fn observe(&mut self, sample: ClockSample, admission: bool) -> Result<u64> {
        let expected = sample
            .monotonic_ms
            .checked_sub(self.start.monotonic_ms)
            .and_then(|delta| self.start.wall_ms.checked_add(delta));
        self.track(sample);
        let healthy = self.healthy(sample);
        if admission && !healthy {
            return Err(StoreError::Clock);
        }
        let now = if self.unverified(sample) {
            self.floor
        } else if healthy {
            sample.wall_ms
        } else {
            expected.unwrap_or(self.floor)
        };
        self.floor = self.floor.max(now);
        Ok(self.floor)
    }
}

/// Whether `sample` keeps `run`'s wall/monotonic offset within the skew.
fn steady(run: ClockSample, sample: ClockSample) -> bool {
    let wall = i128::from(sample.wall_ms) - i128::from(run.wall_ms);
    let monotonic = i128::from(sample.monotonic_ms) - i128::from(run.monotonic_ms);
    (wall - monotonic).unsigned_abs() <= u128::from(ALLOWED_CLOCK_SKEW_MS)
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
