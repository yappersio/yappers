//! The system clock as Unix milliseconds: the one wall-clock read every crate shares.

use std::time::{SystemTime, UNIX_EPOCH};

/// Why the system clock could not be read as Unix milliseconds.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum ClockError {
    #[error("system clock is before the Unix epoch")]
    BeforeEpoch,
    #[error("system clock milliseconds do not fit in u64")]
    Overflow,
}

/// Milliseconds since the Unix epoch on the system clock.
pub fn unix_now_ms() -> Result<u64, ClockError> {
    let elapsed = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|_| ClockError::BeforeEpoch)?;
    u64::try_from(elapsed.as_millis()).map_err(|_| ClockError::Overflow)
}

/// Milliseconds in one UTC day.
pub const UTC_DAY_MS: u64 = 86_400_000;

/// The one-based UTC day number containing `unix_ms`: day 1 is 1970-01-01 and 0 is never a
/// real day, so a stored zero can mean "none".
#[must_use]
pub fn utc_day_number(unix_ms: u64) -> u32 {
    u32::try_from(unix_ms / UTC_DAY_MS)
        .unwrap_or(u32::MAX)
        .saturating_add(1)
}

/// [`unix_now_ms`] for a caller with no failure to report: `0` before the epoch and
/// `u64::MAX` when the milliseconds do not fit in `u64`.
#[must_use]
pub fn unix_now_ms_saturating() -> u64 {
    match unix_now_ms() {
        Ok(now_ms) => now_ms,
        Err(ClockError::BeforeEpoch) => 0,
        Err(ClockError::Overflow) => u64::MAX,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn both_readings_agree_on_a_plausible_clock() {
        let strict = unix_now_ms().expect("the test host clock is readable");
        let saturating = unix_now_ms_saturating();
        // 2020-09-13 in Unix milliseconds: no host clock under test is earlier.
        assert!(strict > 1_600_000_000_000);
        assert!(saturating >= strict);
        assert!(saturating - strict < 60_000);
    }
}
