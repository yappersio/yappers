//! Elapsed time a device credits between two clock samples, and a counter of it kept across
//! restarts ([`ElapsedCounter`]): the one mechanism queue clocks and inactivity timers share.
//!
//! Between two samples of one process the wall delta is credited, clamped to
//! `[monotonic delta, monotonic delta + max_step]`: the monotonic clock is the least that
//! passed, and a suspend, which some monotonic clocks skip, counts while the wall clock shows
//! it, up to `max_step`; a wall clock moved forward by hand gains at most `max_step`. A wall
//! clock stepped back credits nothing. Across a restart there is no monotonic sample: the wall
//! delta is credited, clamped to `[0, max_step]`.
//!
//! The counter file keeps three values: the total, the highest wall time seen, and the
//! recovery ceiling (0 when there is none, see [`CounterState`]), so a ceiling holds across a
//! restart as well as within a run.

use std::{
    path::PathBuf,
    sync::{Mutex, PoisonError},
    time::Instant,
};

/// One clock sample: the wall clock in Unix milliseconds and, within one process, the monotonic
/// instant it was read at.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Sample {
    pub wall_ms: u64,
    pub monotonic: Option<Instant>,
}

impl Sample {
    /// The clocks now, the wall clock lifted to the time floor ([`super::unix_now_ms`]).
    #[must_use]
    pub fn now() -> Self {
        Self {
            wall_ms: super::unix_now_ms_saturating(),
            monotonic: Some(Instant::now()),
        }
    }
}

/// The milliseconds credited between `last` and `now` (see the module doc).
#[must_use]
pub fn credited_elapsed_ms(last: Sample, now: Sample, max_step_ms: u64) -> u64 {
    let Some(wall_ms) = now.wall_ms.checked_sub(last.wall_ms) else {
        return 0;
    };
    match (last.monotonic, now.monotonic) {
        (Some(last_at), Some(now_at)) => {
            let monotonic_ms = u64::try_from(now_at.saturating_duration_since(last_at).as_millis())
                .unwrap_or(u64::MAX);
            wall_ms.clamp(monotonic_ms, monotonic_ms.saturating_add(max_step_ms))
        }
        _ => wall_ms.min(max_step_ms),
    }
}

/// How long the wall clock must stay below the highest wall time seen, on the monotonic clock
/// within one run, before that highest is taken for a wrong reading and comes down: an hour of
/// use, which a phone reaches, while a clock that boots wrong is set right by the network
/// within minutes.
pub const RECOVER_AFTER_MS: u64 = 60 * 60 * 1_000;

/// Elapsed time kept in a file of its own ([`super::persisted`]): the total and the highest
/// wall time any sample showed. Monotonic time between samples of one process always counts;
/// the wall clock adds only what it rises above the highest wall time seen, clamped as
/// [`credited_elapsed_ms`] clamps a delta. A wall clock that flips back and forward (a phone
/// whose dead RTC boots in 2000 until the network sets it) therefore earns nothing for the
/// flips, however often it boots.
#[derive(Debug)]
pub struct ElapsedCounter {
    path: PathBuf,
    context: &'static str,
    max_step_ms: u64,
    state: Mutex<CounterState>,
}

/// What one [`ElapsedCounter::advance`] credited: the new total, the monotonic part (time this
/// process saw pass) and the wall-only part (the wall clock's lead above the monotonic one, and
/// what a restart credits between runs), which a caller that keeps its own ledger may take
/// back on a later backward step; and the reason the count was not kept, if it was not.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Advance {
    pub total_ms: u64,
    pub monotonic_ms: u64,
    pub wall_only_ms: u64,
    pub kept: Option<std::io::ErrorKind>,
}

#[derive(Debug)]
struct CounterState {
    total_ms: u64,
    highest_wall_ms: u64,
    monotonic: Option<Instant>,
    /// Monotonic time this run spent with the wall clock below the highest seen.
    below_ms: u64,
    /// After a recovery lowered the highest ([`RECOVER_AFTER_MS`]): the highest it came down
    /// from, kept moving with the monotonic clock. A wall rise up to it is the counter
    /// returning to a time it already counted (a clock that booted in the past and is set
    /// right later), so it earns only the monotonic time, never wall-only time: within this
    /// run, and between runs, where a restart on a clock past it credits only the rise past
    /// it. Cleared once the wall clock reaches it; kept in the file, so a restart after the
    /// clock is set right never credits the years a dead RTC fell behind.
    ceiling_ms: Option<u64>,
    /// The wall-only time this run may still credit: [`ElapsedCounter`]'s `max_step` at most,
    /// refilled at `max_step` per hour of monotonic time, so a wall clock stepped forward
    /// again and again gains at most one step per real hour, however often it is sampled.
    allowance_ms: u64,
}

impl CounterState {
    /// The values the counter file keeps: the total, the highest wall time, the ceiling (0
    /// for none).
    fn kept(&self) -> [u64; 3] {
        [
            self.total_ms,
            self.highest_wall_ms,
            self.ceiling_ms.unwrap_or(0),
        ]
    }
}

/// The monotonic time over which a spent wall-only allowance refills by one step.
pub const WALL_ALLOWANCE_REFILL_MS: u64 = 60 * 60 * 1_000;

impl ElapsedCounter {
    /// The counter kept at `path` in `context`, sampled first at `now` (whose monotonic instant
    /// does not carry across the restart). With no file, or a damaged one, the count starts at
    /// zero from `recovery_floor_ms` when the caller has one (the newest time its stored data
    /// references, at most `now`'s wall time), else from `now`'s wall time; the time since then
    /// counts as a restart's does.
    #[must_use]
    pub fn open(
        path: PathBuf,
        context: &'static str,
        max_step_ms: u64,
        now: Sample,
        recovery_floor_ms: Option<u64>,
    ) -> Self {
        let (total_ms, highest_wall_ms, ceiling_ms) =
            super::persisted::read(&path, context, 3, |_| true).map_or(
                (
                    0,
                    recovery_floor_ms.map_or(now.wall_ms, |floor_ms| floor_ms.min(now.wall_ms)),
                    None,
                ),
                |kept| (kept[0], kept[1], (kept[2] != 0).then_some(kept[2])),
            );
        let counter = Self {
            path,
            context,
            max_step_ms,
            state: Mutex::new(CounterState {
                total_ms,
                highest_wall_ms,
                monotonic: None,
                below_ms: 0,
                ceiling_ms,
                allowance_ms: max_step_ms,
            }),
        };
        let _ = counter.advance(now);
        counter
    }

    /// Credits the time since the last sample up to `now`, keeps the count, and returns what
    /// it credited ([`Advance`]). The total stands in memory when it cannot be kept. Each call
    /// writes the file, flushed and renamed, under the counter's lock: no call for a hot path.
    /// A wall clock that stays below the highest wall time seen for [`RECOVER_AFTER_MS`] of
    /// monotonic time shows that reading was wrong (a clock set right after one far ahead),
    /// so the highest comes down to it: one reading far ahead never holds every later
    /// restart's credit until real time passes it, while a clock that only boots wrong (a dead
    /// RTC set right by the network within minutes) still earns nothing for its flips.
    pub fn advance(&self, now: Sample) -> Advance {
        let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        let rise_ms = now.wall_ms.saturating_sub(state.highest_wall_ms);
        let (monotonic_ms, wall_only_ms) = match (state.monotonic, now.monotonic) {
            (Some(last_at), Some(now_at)) => {
                let monotonic_ms =
                    u64::try_from(now_at.saturating_duration_since(last_at).as_millis())
                        .unwrap_or(u64::MAX);
                let refill = u64::try_from(
                    u128::from(monotonic_ms) * u128::from(self.max_step_ms)
                        / u128::from(WALL_ALLOWANCE_REFILL_MS),
                )
                .unwrap_or(u64::MAX);
                state.allowance_ms = state
                    .allowance_ms
                    .saturating_add(refill)
                    .min(self.max_step_ms);
                let mut lead_ms = rise_ms.saturating_sub(monotonic_ms);
                if let Some(ceiling_ms) = state.ceiling_ms {
                    // Only a rise past what was already counted, moved on by the time that
                    // passed since, is new wall time.
                    let ceiling_ms = ceiling_ms.saturating_add(monotonic_ms);
                    lead_ms = lead_ms.min(now.wall_ms.saturating_sub(ceiling_ms));
                    state.ceiling_ms = (now.wall_ms < ceiling_ms).then_some(ceiling_ms);
                }
                let wall_only_ms = lead_ms.min(self.max_step_ms).min(state.allowance_ms);
                state.allowance_ms -= wall_only_ms;
                (monotonic_ms, wall_only_ms)
            }
            _ => {
                // Between runs, a clock at or past the ceiling was set right after a recovery
                // from a reading behind it: only its rise past the ceiling is new, and the
                // ceiling is done. A clock still below it either still reads wrong (the next
                // run's rise up to it earns only monotonic time) or the ceiling was a reading
                // far ahead: the rise counts as before and the ceiling stays, which can only
                // under-credit.
                let mut rise_ms = rise_ms;
                if let Some(ceiling_ms) = state.ceiling_ms
                    && now.wall_ms >= ceiling_ms
                {
                    rise_ms = rise_ms.min(now.wall_ms - ceiling_ms);
                    state.ceiling_ms = None;
                }
                (0, rise_ms.min(self.max_step_ms))
            }
        };
        state.total_ms = state
            .total_ms
            .saturating_add(monotonic_ms)
            .saturating_add(wall_only_ms);
        if now.wall_ms < state.highest_wall_ms {
            // Real time is at least the highest seen plus what passed since, so a wall clock
            // set right later is not credited again for the time counted here.
            state.highest_wall_ms = state.highest_wall_ms.saturating_add(monotonic_ms);
            state.below_ms = state.below_ms.saturating_add(monotonic_ms);
            if state.below_ms >= RECOVER_AFTER_MS {
                // The highest it comes down from stays the ceiling of this run's wall credit.
                state.ceiling_ms = Some(state.highest_wall_ms.max(state.ceiling_ms.unwrap_or(0)));
                state.highest_wall_ms = now.wall_ms;
                state.below_ms = 0;
            }
        } else {
            state.highest_wall_ms = now.wall_ms;
            state.below_ms = 0;
        }
        state.monotonic = now.monotonic;
        let kept = state.kept();
        // Written under the lock, so two callers never interleave their writes of one file.
        let written = super::persisted::write(&self.path, self.context, &kept);
        drop(state);
        Advance {
            total_ms: kept[0],
            monotonic_ms,
            wall_only_ms,
            kept: written.err().map(|error| error.kind()),
        }
    }

    /// Raises the total to `floor_ms` when it is lower, and keeps it: a caller whose stored
    /// data carries stamps of this counter (a queue's enqueue times) passes the newest, so a
    /// counter file lost or damaged never starts below them and every age stays.
    pub fn raise_total_to(&self, floor_ms: u64) {
        let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        if state.total_ms >= floor_ms {
            return;
        }
        state.total_ms = floor_ms;
        let kept = state.kept();
        let _ = super::persisted::write(&self.path, self.context, &kept);
    }

    /// The total credited so far.
    #[must_use]
    pub fn total_ms(&self) -> u64 {
        self.state
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .total_ms
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;

    const HOUR: u64 = 60 * 60 * 1_000;

    fn sample(wall_ms: u64, at: Option<Instant>) -> Sample {
        Sample {
            wall_ms,
            monotonic: at,
        }
    }

    #[test]
    fn the_wall_delta_is_clamped_to_the_monotonic_one_and_the_step() {
        let start = Instant::now();
        let later = start + Duration::from_millis(1_000);
        let last = sample(10 * HOUR, Some(start));
        // Agreeing clocks: the delta.
        assert_eq!(
            credited_elapsed_ms(last, sample(10 * HOUR + 1_000, Some(later)), HOUR),
            1_000
        );
        // A wall clock moved forward by a day gains at most the step.
        assert_eq!(
            credited_elapsed_ms(last, sample(34 * HOUR, Some(later)), HOUR),
            1_000 + HOUR
        );
        // A wall clock behind the monotonic delta (a small step back) still credits the latter.
        assert_eq!(
            credited_elapsed_ms(last, sample(10 * HOUR + 10, Some(later)), HOUR),
            1_000
        );
    }

    #[test]
    fn a_suspended_gap_counts_up_to_the_step() {
        let start = Instant::now();
        let later = start + Duration::from_millis(1_000);
        let last = sample(10 * HOUR, Some(start));
        // The monotonic clock skipped half an hour of suspend the wall clock shows.
        assert_eq!(
            credited_elapsed_ms(last, sample(10 * HOUR + HOUR / 2, Some(later)), HOUR),
            HOUR / 2
        );
    }

    #[test]
    fn a_backward_step_credits_nothing() {
        let start = Instant::now();
        let later = start + Duration::from_millis(1_000);
        let last = sample(10 * HOUR, Some(start));
        assert_eq!(
            credited_elapsed_ms(last, sample(9 * HOUR, Some(later)), HOUR),
            0
        );
        assert_eq!(credited_elapsed_ms(last, sample(9 * HOUR, None), HOUR), 0);
    }

    #[test]
    fn across_a_restart_the_wall_delta_is_clamped_to_the_step() {
        let last = sample(10 * HOUR, None);
        assert_eq!(
            credited_elapsed_ms(last, sample(10 * HOUR + 5_000, Some(Instant::now())), HOUR),
            5_000
        );
        assert_eq!(
            credited_elapsed_ms(last, sample(40 * HOUR, Some(Instant::now())), HOUR),
            HOUR
        );
    }

    const CONTEXT: &str = "hub.elapsed-test.v1";

    #[test]
    fn the_counter_keeps_its_total_across_a_restart() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("elapsed");
        let start = Instant::now();
        let counter = ElapsedCounter::open(
            path.clone(),
            CONTEXT,
            HOUR,
            sample(10 * HOUR, Some(start)),
            None,
        );
        assert_eq!(counter.total_ms(), 0);
        let advance = counter.advance(sample(
            10 * HOUR + 2_000,
            Some(start + Duration::from_millis(2_000)),
        ));
        assert_eq!(advance.total_ms, 2_000);
        assert_eq!(advance.kept, None);
        drop(counter);
        // Restarted three hours later on the wall clock: one step at most is credited.
        let reopened = ElapsedCounter::open(
            path.clone(),
            CONTEXT,
            HOUR,
            sample(13 * HOUR, Some(Instant::now())),
            None,
        );
        assert_eq!(reopened.total_ms(), 2_000 + HOUR);
        // A damaged file starts over from the caller's floor, never from the raw clock alone.
        std::fs::write(&path, "1 2 0000000000000000").unwrap();
        let fresh =
            ElapsedCounter::open(path.clone(), CONTEXT, HOUR, sample(14 * HOUR, None), None);
        assert_eq!(fresh.total_ms(), 0);
        std::fs::write(&path, "1 2 0000000000000000").unwrap();
        let recovered = ElapsedCounter::open(
            path,
            CONTEXT,
            HOUR,
            sample(14 * HOUR, None),
            Some(14 * HOUR - 1_000),
        );
        assert_eq!(
            recovered.total_ms(),
            1_000,
            "counted from the stored data's newest time"
        );
    }

    /// Self-heal review: fifteen boots whose wall clock starts in 2000 and is then set right
    /// earn the monotonic time and at most one step in all, not a step per flip.
    #[test]
    fn a_flapping_wall_clock_earns_nothing_for_its_flips() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("elapsed");
        let year_2000 = 946_684_800_000;
        let real = 20 * 365 * 24 * HOUR;
        let mut monotonic_total = 0;
        for boot in 0..15_u64 {
            let start = Instant::now();
            let counter = ElapsedCounter::open(
                path.clone(),
                CONTEXT,
                HOUR,
                sample(year_2000, Some(start)),
                None,
            );
            // A minute on the wrong clock before the network sets it right.
            counter.advance(sample(
                year_2000 + 60_000,
                Some(start + Duration::from_millis(60_000)),
            ));
            let set_right = sample(
                real + boot * 61_000 + 61_000,
                Some(start + Duration::from_millis(61_000)),
            );
            counter.advance(set_right);
            monotonic_total += 61_000;
        }
        let counter = ElapsedCounter::open(path, CONTEXT, HOUR, sample(year_2000, None), None);
        assert!(
            counter.total_ms() <= monotonic_total + HOUR,
            "earned {} for {monotonic_total} ms of monotonic time",
            counter.total_ms()
        );
    }

    /// Deadhand review: each advance says how much was monotonic and how much wall-only: the
    /// wall clock's lead above the monotonic clock, and what a restart credits.
    #[test]
    fn an_advance_breaks_its_credit_into_monotonic_and_wall_only() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("elapsed");
        let start = Instant::now();
        let counter = ElapsedCounter::open(
            path.clone(),
            CONTEXT,
            HOUR,
            sample(10 * HOUR, Some(start)),
            None,
        );
        // One second passed on both clocks, and the wall clock half an hour more (a suspend).
        let advance = counter.advance(sample(
            10 * HOUR + 1_000 + HOUR / 2,
            Some(start + Duration::from_millis(1_000)),
        ));
        assert_eq!(
            (advance.monotonic_ms, advance.wall_only_ms),
            (1_000, HOUR / 2)
        );
        // A wall clock stepped back: the monotonic second still counts, nothing wall-only.
        let advance = counter.advance(sample(9 * HOUR, Some(start + Duration::from_millis(2_000))));
        assert_eq!((advance.monotonic_ms, advance.wall_only_ms), (1_000, 0));
        assert_eq!(advance.total_ms, 2_000 + HOUR / 2);
        drop(counter);
        // Between runs, everything credited is wall-only.
        let reopened = ElapsedCounter::open(path, CONTEXT, HOUR, sample(11 * HOUR, None), None);
        let advance = reopened.advance(sample(11 * HOUR + 5_000, None));
        assert_eq!((advance.monotonic_ms, advance.wall_only_ms), (0, 5_000));
    }

    /// Shared-helper review: after one reading ten years ahead, a clock set right counts
    /// within the run, and once it stayed right for a step, across a restart too; a recovery
    /// floor ahead of the clock is clamped to it.
    #[test]
    fn one_reading_far_ahead_never_pins_the_count() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("elapsed");
        let start = Instant::now();
        let counter = ElapsedCounter::open(
            path.clone(),
            CONTEXT,
            HOUR,
            sample(10 * HOUR, Some(start)),
            None,
        );
        let ten_years = 10 * 365 * 24 * HOUR;
        let ahead = counter.advance(sample(
            10 * HOUR + ten_years,
            Some(start + Duration::from_millis(1_000)),
        ));
        assert_eq!(ahead.total_ms, 1_000 + HOUR);
        // Set right: the monotonic time counts, and after a step below the far reading the
        // highest wall time comes down.
        let right = counter.advance(sample(
            11 * HOUR + 2_000,
            Some(start + Duration::from_millis(1_000 + HOUR)),
        ));
        assert_eq!(right.monotonic_ms, HOUR);
        drop(counter);
        // Restarted on a right clock three hours later: the restart still credits a step.
        let reopened = ElapsedCounter::open(
            path.clone(),
            CONTEXT,
            HOUR,
            sample(13 * HOUR + 2_000, None),
            None,
        );
        assert_eq!(
            reopened.total_ms(),
            1_000 + 3 * HOUR,
            "the restart counts after the far reading"
        );
        // A recovery floor ten years ahead counts from the clock instead.
        std::fs::remove_file(&path).unwrap();
        let recovered = ElapsedCounter::open(
            path.clone(),
            CONTEXT,
            HOUR,
            sample(14 * HOUR, None),
            Some(14 * HOUR + ten_years),
        );
        drop(recovered);
        let later =
            ElapsedCounter::open(path, CONTEXT, HOUR, sample(14 * HOUR + 5_000, None), None);
        assert_eq!(later.total_ms(), 5_000);
    }

    /// 5A-1: a desktop with a dead CMOS battery boots years in the past and stays offline
    /// for more than an hour, so the counter recovers down to that wrong time; when NTP then
    /// sets the clock right, the years in between are no wall-only credit: only the time
    /// that really passed counts (an inactivity timer is never armed by it).
    #[test]
    fn a_clock_set_right_after_a_recovery_earns_no_wall_credit_for_the_gap() {
        let week = 7 * 24 * HOUR;
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("elapsed");
        let real = 20_000 * 24 * HOUR;
        let counter = ElapsedCounter::open(path.clone(), CONTEXT, week, sample(real, None), None);
        drop(counter);
        // The next boot: the clock reads 2000, two hours of use go by offline.
        let year_2000 = 946_684_800_000;
        let start = Instant::now();
        let counter =
            ElapsedCounter::open(path, CONTEXT, week, sample(year_2000, Some(start)), None);
        let before = counter.total_ms();
        let mut at = Duration::ZERO;
        for _ in 0..8 {
            at += Duration::from_millis(15 * 60 * 1_000);
            let elapsed = u64::try_from(at.as_millis()).unwrap();
            counter.advance(sample(year_2000 + elapsed, Some(start + at)));
        }
        // NTP sets the clock right: real time plus the two hours that passed.
        at += Duration::from_millis(1_000);
        let elapsed = u64::try_from(at.as_millis()).unwrap();
        let set_right = counter.advance(sample(real + elapsed, Some(start + at)));
        assert_eq!(set_right.wall_only_ms, 0, "the gap is no wall-only time");
        assert_eq!(
            counter.total_ms() - before,
            elapsed,
            "only the real time counted"
        );
        // Later suspends count again once the clock is past what was counted.
        at += Duration::from_millis(1_000);
        let after = counter.advance(sample(real + elapsed + HOUR, Some(start + at)));
        assert_eq!(after.wall_only_ms, HOUR - 1_000);
    }

    /// Round-1 review of 5A-1: the recovery ceiling survives a restart. A dead CMOS battery
    /// boots in 2000, the desktop stays offline for more than an hour (the counter recovers
    /// down to the wrong clock), the app quits, NTP sets the clock right and the app starts
    /// again: with an unbounded step (the deadhand's) the years in between are still no credit.
    #[test]
    fn the_recovery_ceiling_survives_a_restart() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("elapsed");
        let real = 20_000 * 24 * HOUR;
        drop(ElapsedCounter::open(
            path.clone(),
            CONTEXT,
            u64::MAX,
            sample(real, None),
            None,
        ));
        let year_2000 = 946_684_800_000;
        let start = Instant::now();
        let counter = ElapsedCounter::open(
            path.clone(),
            CONTEXT,
            u64::MAX,
            sample(year_2000, Some(start)),
            None,
        );
        let mut at = Duration::ZERO;
        for _ in 0..8 {
            at += Duration::from_millis(15 * 60 * 1_000);
            let elapsed = u64::try_from(at.as_millis()).unwrap();
            counter.advance(sample(year_2000 + elapsed, Some(start + at)));
        }
        let before_quit = counter.total_ms();
        drop(counter);
        // Quit; NTP sets the clock right (real time plus the two hours); the app starts again.
        let reopened = ElapsedCounter::open(
            path.clone(),
            CONTEXT,
            u64::MAX,
            sample(real + 2 * HOUR + 60_000, Some(Instant::now())),
            None,
        );
        assert!(
            reopened.total_ms() - before_quit <= HOUR,
            "credited {} ms across the restart",
            reopened.total_ms() - before_quit
        );
        // Once the clock is past what was already counted, a restart credits again.
        let total = reopened.total_ms();
        drop(reopened);
        let later = ElapsedCounter::open(
            path,
            CONTEXT,
            u64::MAX,
            sample(real + 30 * HOUR, None),
            None,
        );
        assert!(later.total_ms() - total >= 20 * HOUR);
    }

    /// 5A-3: a wall clock stepped forward again and again gains at most one step per real
    /// hour of monotonic time, not one step per sample.
    #[test]
    fn wall_only_credit_is_bounded_per_real_hour_not_per_call() {
        let day = 24 * HOUR;
        let directory = tempfile::tempdir().unwrap();
        let start = Instant::now();
        let counter = ElapsedCounter::open(
            directory.path().join("elapsed"),
            CONTEXT,
            day,
            sample(10 * day, Some(start)),
            None,
        );
        let mut wall_only = 0;
        for step in 1..=30_u64 {
            let advance = counter.advance(sample(
                10 * day + step * day,
                Some(start + Duration::from_millis(step * 1_000)),
            ));
            wall_only += advance.wall_only_ms;
        }
        // One step, plus the refill thirty seconds earn.
        assert!(wall_only <= day + day * 30_000 / WALL_ALLOWANCE_REFILL_MS);
        assert!(wall_only >= day - 30_000);
        // An hour of real time later, one more step is available.
        let advance = counter.advance(sample(
            100 * day,
            Some(start + Duration::from_millis(30_000 + HOUR)),
        ));
        assert_eq!(advance.wall_only_ms, day);
    }

    /// A pinned phone recovers after an hour of use, even when its step is a day.
    #[test]
    fn an_hour_below_a_far_reading_brings_it_down() {
        let day = 24 * HOUR;
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("elapsed");
        let start = Instant::now();
        let counter = ElapsedCounter::open(
            path.clone(),
            CONTEXT,
            day,
            sample(10 * HOUR, Some(start)),
            None,
        );
        counter.advance(sample(
            10 * 365 * day,
            Some(start + Duration::from_millis(1_000)),
        ));
        counter.advance(sample(
            11 * HOUR + 1_000,
            Some(start + Duration::from_millis(1_000 + HOUR)),
        ));
        let total = counter.total_ms();
        drop(counter);
        let reopened =
            ElapsedCounter::open(path, CONTEXT, day, sample(13 * HOUR + 1_000, None), None);
        assert_eq!(
            reopened.total_ms(),
            total + 2 * HOUR,
            "the restart counts again"
        );
    }

    /// Shared-helper review: two threads advancing one counter together leave a readable file.
    #[test]
    fn concurrent_advances_keep_a_readable_file() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("elapsed");
        let counter = std::sync::Arc::new(ElapsedCounter::open(
            path.clone(),
            CONTEXT,
            HOUR,
            Sample::now(),
            None,
        ));
        let threads: Vec<_> = (0..2)
            .map(|_| {
                let counter = std::sync::Arc::clone(&counter);
                std::thread::spawn(move || {
                    for _ in 0..25 {
                        assert_eq!(counter.advance(Sample::now()).kept, None);
                    }
                })
            })
            .collect();
        for thread in threads {
            thread.join().unwrap();
        }
        let kept = super::super::persisted::read(&path, CONTEXT, 3, |_| true).expect("readable");
        assert_eq!(kept[0], counter.total_ms());
    }
}
