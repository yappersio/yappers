//! The system clock as Unix milliseconds: the one wall-clock read every crate shares.
//!
//! CLK-A20: a reading is never below the time floor: the later of when this binary was built
//! ([`BUILD_FLOOR_MS`]) and the last time our servers agreed this device's clock was at least
//! ([`TimeFloor`], kept by the app across restarts), moved on by the monotonic clock
//! since. A device whose clock reset to 1970, or to before the app existed, therefore keeps
//! working on a time near the real one instead of failing or stamping 0; the clock notice tells
//! its user ([`raw_clock_behind_floor_ms`]). A clock that is right is always past the floor, so
//! the floor never moves it.

use std::{
    sync::{Mutex, PoisonError},
    time::{Instant, SystemTime, UNIX_EPOCH},
};

pub mod elapsed;
pub mod persisted;

/// When this binary was built, Unix milliseconds (`build.rs`).
pub const BUILD_FLOOR_MS: u64 = parse_ms(env!("HUB_BUILD_FLOOR_MS"));

const fn parse_ms(digits: &str) -> u64 {
    let bytes = digits.as_bytes();
    let mut value: u64 = 0;
    let mut index = 0;
    while index < bytes.len() {
        value = value * 10 + (bytes[index] - b'0') as u64;
        index += 1;
    }
    value
}

/// CLK-A20: a time floor: a Unix time known to have passed and the monotonic instant it was
/// known at, so the floor moves on with the monotonic clock. Never below [`BUILD_FLOOR_MS`].
#[derive(Debug, Default)]
pub struct TimeFloor {
    known: Mutex<Option<(u64, Instant)>>,
}

impl TimeFloor {
    /// A floor at the build time.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            known: Mutex::new(None),
        }
    }

    /// The floor now: its time plus the monotonic time since it was known.
    #[must_use]
    pub fn now_ms(&self) -> u64 {
        let mut known = self.known.lock().unwrap_or_else(PoisonError::into_inner);
        let (floor_ms, at) = *known.get_or_insert_with(|| (BUILD_FLOOR_MS, Instant::now()));
        floor_ms.saturating_add(u64::try_from(at.elapsed().as_millis()).unwrap_or(u64::MAX))
    }

    /// Records that the Unix time `known_ms` has passed: the floor rises to it.
    pub fn raise(&self, known_ms: u64) {
        let current = self.now_ms();
        if known_ms > current {
            *self.known.lock().unwrap_or_else(PoisonError::into_inner) =
                Some((known_ms, Instant::now()));
        }
    }

    /// Lowers the floor to `at_most_ms` when it stands above it (a plausible server round
    /// showed the time is earlier), never below the build time.
    pub fn lower(&self, at_most_ms: u64) {
        let current = self.now_ms();
        if at_most_ms < current {
            *self.known.lock().unwrap_or_else(PoisonError::into_inner) =
                Some((at_most_ms.max(BUILD_FLOOR_MS), Instant::now()));
        }
    }

    /// `raw_ms`, a clock reading, lifted to this floor when it is below it.
    #[must_use]
    pub fn lift(&self, raw_ms: u64) -> u64 {
        raw_ms.max(self.now_ms())
    }
}

/// The process's time floor, which every clock reading here respects.
static FLOOR: TimeFloor = TimeFloor::new();

/// The process's time floor ([`TimeFloor`]): the app raises it from what it kept and from
/// agreed server rounds.
#[must_use]
pub fn time_floor() -> &'static TimeFloor {
    &FLOOR
}

/// `raw_ms`, the system clock as read, lifted to the process's time floor when it is below it.
#[must_use]
pub fn lift_to_floor(raw_ms: u64) -> u64 {
    FLOOR.lift(raw_ms)
}

/// The system clock as read, not lifted to the floor: 0 before the epoch, `None` past `u64`.
#[must_use]
pub fn system_clock_ms() -> Option<u64> {
    raw_system_ms().ok()
}

/// CLK-A20: how far the system clock reads below the time floor, if it does: the clock notice
/// tells the user to set it.
#[must_use]
pub fn raw_clock_behind_floor_ms() -> Option<u64> {
    let raw_ms = raw_system_ms().ok()?;
    let floor_ms = FLOOR.now_ms();
    (raw_ms < floor_ms).then(|| floor_ms - raw_ms)
}

/// The system clock as read: 0 before the epoch.
fn raw_system_ms() -> Result<u64, ClockError> {
    match SystemTime::now().duration_since(UNIX_EPOCH) {
        Ok(elapsed) => u64::try_from(elapsed.as_millis()).map_err(|_| ClockError::Overflow),
        Err(_) => Ok(0),
    }
}

#[cfg(feature = "swarm-hooks")]
static SWARM_CLOCK_OFFSET_MS: std::sync::atomic::AtomicI64 =
    std::sync::atomic::AtomicI64::new(i64::MIN);

/// Why the system clock could not be read as Unix milliseconds. A clock before the epoch is no
/// error: it reads as the time floor.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum ClockError {
    #[error("system clock milliseconds do not fit in u64")]
    Overflow,
}

/// Milliseconds since the Unix epoch on the system clock, never below the time floor.
pub fn unix_now_ms() -> Result<u64, ClockError> {
    let now = lift_to_floor(raw_system_ms()?);
    #[cfg(feature = "swarm-hooks")]
    let now = shift_with_harness_offset(now);
    Ok(now)
}

/// Runtime harness only: the offset one client's clock takes from
/// `HUB_E2E_CLOCK_OFFSET_MS` (milliseconds, negative moves it back). A product or swarm
/// process has no offset.
#[cfg(feature = "swarm-hooks")]
fn shift_with_harness_offset(now_ms: u64) -> u64 {
    use std::sync::atomic::Ordering;

    let mut offset = SWARM_CLOCK_OFFSET_MS.load(Ordering::Acquire);
    if offset == i64::MIN {
        offset = std::env::var("HUB_E2E_CLOCK_OFFSET_MS")
            .ok()
            .and_then(|value| value.parse().ok())
            .unwrap_or(0);
        SWARM_CLOCK_OFFSET_MS.store(offset, Ordering::Release);
    }
    shift(now_ms, offset)
}

/// Runtime harness only: moves this client's clock by `offset_ms` (negative
/// moves it back). A swarm bot sets it per process before the actions it
/// wants skewed; a product process never calls this.
#[cfg(feature = "swarm-hooks")]
pub fn set_swarm_clock_offset_ms(offset_ms: i64) {
    SWARM_CLOCK_OFFSET_MS.store(offset_ms, std::sync::atomic::Ordering::Release);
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

/// [`unix_now_ms`] for a caller with no failure to report: `u64::MAX` when the milliseconds do
/// not fit in `u64`.
#[must_use]
pub fn unix_now_ms_saturating() -> u64 {
    unix_now_ms().unwrap_or(u64::MAX)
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

    /// CLK-A20: a clock reading 1970 (or before) is lifted to the build time at least, and a
    /// raised floor holds it higher still; a right clock is never moved; a floor lowered by a
    /// server round comes down, never below the build time.
    #[test]
    fn a_clock_before_the_floor_reads_as_the_floor() {
        const _: () = assert!(
            BUILD_FLOOR_MS > 1_600_000_000_000,
            "the build floor is baked in"
        );
        assert!(lift_to_floor(0) >= BUILD_FLOOR_MS);
        let now = unix_now_ms().unwrap();
        assert_eq!(lift_to_floor(now + 60_000), now + 60_000);
        let floor = TimeFloor::new();
        floor.raise(BUILD_FLOOR_MS + 1_000);
        assert!(floor.lift(0) >= BUILD_FLOOR_MS + 1_000);
        floor.raise(1);
        assert!(
            floor.lift(0) >= BUILD_FLOOR_MS + 1_000,
            "raising never lowers"
        );
        let year = 365 * 24 * 60 * 60 * 1_000;
        floor.raise(BUILD_FLOOR_MS + 10 * year);
        floor.lower(BUILD_FLOOR_MS + 2_000);
        assert!(
            floor.lift(0) < BUILD_FLOOR_MS + year,
            "a round brings it down"
        );
        floor.lower(1);
        assert!(
            floor.lift(0) >= BUILD_FLOOR_MS,
            "never below the build time"
        );
        assert_eq!(
            raw_clock_behind_floor_ms(),
            None,
            "this host's clock is right"
        );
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
