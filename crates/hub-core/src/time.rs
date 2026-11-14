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
    let now = u64::try_from(elapsed.as_millis()).map_err(|_| ClockError::Overflow)?;
    #[cfg(feature = "swarm-hooks")]
    let now = shift_with_harness_offset(now);
    Ok(now)
}

/// Runtime harness only: the offset one client's clock takes from
/// `HUB_E2E_CLOCK_OFFSET_MS` (milliseconds, negative moves it back). A product or swarm
/// process has no offset.
#[cfg(feature = "swarm-hooks")]
fn shift_with_harness_offset(now_ms: u64) -> u64 {
    use std::sync::OnceLock;

    static OFFSET: OnceLock<i64> = OnceLock::new();
    shift(
        now_ms,
        *OFFSET.get_or_init(|| {
            std::env::var("HUB_E2E_CLOCK_OFFSET_MS")
                .ok()
                .and_then(|value| value.parse().ok())
                .unwrap_or(0)
        }),
    )
}

/// Moves `now_ms` by `offset_ms`, saturating at zero.
#[cfg(feature = "swarm-hooks")]
fn shift(now_ms: u64, offset_ms: i64) -> u64 {
    now_ms.saturating_add_signed(offset_ms)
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

    #[cfg(feature = "swarm-hooks")]
    #[test]
    fn the_harness_offset_moves_a_reading_and_saturates() {
        assert_eq!(shift(1_000, 0), 1_000);
        assert_eq!(shift(1_000, 500), 1_500);
        assert_eq!(shift(1_000, -500), 500);
        assert_eq!(shift(1_000, -5_000), 0);
    }
}
