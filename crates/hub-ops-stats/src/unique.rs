//! Per-period HyperLogLog sketches with a salt that exists only for its period.

use std::{collections::VecDeque, sync::Mutex};

use crate::{
    Hll, Period,
    period::period_window,
    snapshot::{UniqueEstimate, UniqueSnapshot},
};

const PERIODS: [Period; 3] = [Period::Day, Period::Week, Period::Month];
const FINALIZED_KEEP: usize = 32;

#[derive(Default)]
struct PeriodState {
    start_ms: i64,
    end_ms: i64,
    sketch: Option<Hll>,
}

/// One named unique-count series across day, week and month windows.
pub struct UniqueSeries {
    name: &'static str,
    state: Mutex<State>,
}

#[derive(Default)]
struct State {
    periods: [PeriodState; 3],
    finalized: VecDeque<UniqueEstimate>,
}

impl UniqueSeries {
    /// Creates an empty series with a stable metric name.
    #[must_use]
    pub fn new(name: &'static str) -> Self {
        Self {
            name,
            state: Mutex::new(State::default()),
        }
    }

    /// Adds one identifier to each period's sketch.
    ///
    /// A changed period finalizes the old sketch immediately: its estimate is
    /// retained, and its registers and salt are dropped. A fresh salt starts
    /// the new period. A restart mid-period therefore starts a new salt and
    /// undercounts that period, as required.
    pub fn observe(&self, now_ms: i64, identifier: &[u8]) {
        let Ok(mut state) = self.state.lock() else {
            return;
        };
        let State { periods, finalized } = &mut *state;
        for (index, period) in PERIODS.iter().enumerate() {
            let Some(period_state) = periods.get_mut(index) else {
                continue;
            };
            rotate(period_state, *period, now_ms, self.name, finalized);
            if let Some(sketch) = period_state.sketch.as_mut() {
                sketch.insert(identifier);
            }
        }
    }

    /// Finalizes and zeroes any period that has ended, even without new ids.
    pub fn rotate(&self, now_ms: i64) {
        let Ok(mut state) = self.state.lock() else {
            return;
        };
        let State { periods, finalized } = &mut *state;
        for (index, period) in PERIODS.iter().enumerate() {
            if let Some(period_state) = periods.get_mut(index) {
                rotate(period_state, *period, now_ms, self.name, finalized);
            }
        }
    }

    /// Returns the live and finalized estimates, rotating any ended period.
    #[must_use]
    pub fn snapshot(&self, now_ms: i64) -> UniqueSnapshot {
        let Ok(mut state) = self.state.lock() else {
            return UniqueSnapshot::default();
        };
        let State { periods, finalized } = &mut *state;
        for (index, period) in PERIODS.iter().enumerate() {
            if let Some(period_state) = periods.get_mut(index) {
                rotate(period_state, *period, now_ms, self.name, finalized);
            }
        }
        let mut current = Vec::with_capacity(PERIODS.len());
        for (index, period) in PERIODS.iter().enumerate() {
            let Some(period_state) = state.periods.get(index) else {
                continue;
            };
            if period_state.start_ms == 0 && period_state.sketch.is_none() {
                continue;
            }
            let estimate = period_state.sketch.as_ref().map_or(0, Hll::estimate);
            current.push(UniqueEstimate {
                name: self.name.to_owned(),
                period: *period,
                start_ms: period_state.start_ms,
                end_ms: period_state.end_ms,
                estimate,
            });
        }
        UniqueSnapshot {
            current,
            finalized: state.finalized.iter().cloned().collect(),
        }
    }

    #[cfg(test)]
    fn salts(&self) -> Vec<[u8; 32]> {
        let Ok(state) = self.state.lock() else {
            return Vec::new();
        };
        state
            .periods
            .iter()
            .filter_map(|period| period.sketch.as_ref().map(Hll::salt))
            .collect()
    }
}

fn rotate(
    state: &mut PeriodState,
    period: Period,
    now_ms: i64,
    name: &'static str,
    finalized: &mut VecDeque<UniqueEstimate>,
) {
    let (start_ms, end_ms) = period_window(period, now_ms);
    if state.start_ms == start_ms && state.sketch.is_some() {
        return;
    }
    if let Some(sketch) = state.sketch.take() {
        let estimate = sketch.into_estimate();
        if state.start_ms != 0 || state.end_ms != 0 {
            finalized.push_back(UniqueEstimate {
                name: name.to_owned(),
                period,
                start_ms: state.start_ms,
                end_ms: state.end_ms,
                estimate,
            });
            while finalized.len() > FINALIZED_KEEP {
                finalized.pop_front();
            }
        }
    }
    state.start_ms = start_ms;
    state.end_ms = end_ms;
    state.sketch = Hll::random();
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;
    use crate::period::DAY_MS;

    #[test]
    fn a_period_end_finalizes_and_drops_the_old_salt() {
        let series = UniqueSeries::new("test.unique");
        let day_one = 20_000 * DAY_MS;
        series.observe(day_one, b"inbox-a");
        series.observe(day_one, b"inbox-b");
        let before = series.salts();
        assert_eq!(before.len(), 3);

        let snapshot = series.snapshot(day_one + 40 * DAY_MS);
        assert_eq!(snapshot.finalized.len(), 3, "day, week and month estimates");
        assert!(snapshot.finalized.iter().all(|entry| entry.estimate >= 2));
        let after = series.salts();
        assert!(
            after.iter().all(|salt| !before.contains(salt)),
            "the old period salt must not survive the rollover"
        );
        assert_eq!(snapshot.current.len(), 3);
        assert!(snapshot.current.iter().all(|entry| entry.estimate == 0));
    }

    #[test]
    fn periodic_rotation_drops_the_old_salt_without_a_new_observation() {
        let series = UniqueSeries::new("test.unique");
        let day = 20_000 * DAY_MS;
        series.observe(day, b"inbox-a");
        let old = series.salts();
        series.rotate(day + DAY_MS);
        let new = series.salts();
        assert_ne!(new.first(), old.first());
        assert!(
            old.first().is_some_and(|salt| !new.contains(salt)),
            "the old day salt must be gone"
        );
        assert!(
            series
                .snapshot(day + DAY_MS)
                .finalized
                .iter()
                .any(|estimate| estimate.period == Period::Day)
        );
    }

    #[test]
    fn every_period_has_a_fresh_salt_and_a_restart_never_reuses_one() {
        let first = UniqueSeries::new("test.unique");
        first.observe(0, b"same-inbox");
        let first_salts = first.salts();
        assert_eq!(first_salts.len(), 3);
        assert!(
            first_salts
                .windows(2)
                .all(|pair| pair.first() != pair.last())
        );

        let restarted = UniqueSeries::new("test.unique");
        restarted.observe(0, b"same-inbox");
        assert!(
            restarted
                .salts()
                .iter()
                .all(|salt| !first_salts.contains(salt))
        );
    }
}
