//! Measuring events on one device, and the budget rule.
//!
//! [`measure_events`] closes the device, probes it, reopens it, runs the
//! events, closes and probes it again: the probes' difference divided by
//! the event count is the store cost of one event. One open and close sits
//! inside the window; the settle cycle before the first probe absorbs what
//! a first reopen writes, so what remains is the event's own writes. The
//! first event after the reopen is the cold one (caches the app rebuilds
//! lazily, such as a Space's governance evaluator); the rest are warm. The
//! budget compares the fastest warm event, the estimate least disturbed by
//! the other tests generating on the same cores; the median is reported.

use std::{
    sync::Arc,
    time::{Duration, Instant},
};

use hub_app::HubApp;
use hub_room::AcceptedRoomAccountAuthority;

use crate::{
    LabResult,
    device::LabDevice,
    measure_lock,
    probe::{StoreProbe, TableChange, signed_difference},
};

/// Events every scenario runs: one cold, the rest warm.
pub const EVENTS: usize = 6;

/// The budget rule: for a path that must be O(1) per event, the cost at the
/// larger size over the cost at the smaller may be at most this.
pub const MAX_COST_RATIO: f64 = 1.5;

/// Added to both sides of a row ratio, so a path writing one or two rows
/// is not judged by a single row.
pub const ROW_FLOOR: f64 = 4.0;

/// Added to both sides of a stored-bytes ratio.
pub const BYTE_FLOOR: f64 = 4_096.0;

/// Added to both sides of a time ratio: below a few milliseconds the
/// scheduler's noise, not the path, decides the ratio.
pub const TIME_FLOOR_MS: f64 = 5.0;

/// One event's timing: the time the budget judges, and named parts reported
/// beside it (an author's own time, a read the UI does next).
#[derive(Clone, Debug, Default)]
pub struct Timed {
    pub total: Duration,
    pub parts: Vec<(&'static str, Duration)>,
}

impl Timed {
    #[must_use]
    pub fn with(mut self, part: &'static str, time: Duration) -> Self {
        self.parts.push((part, time));
        self
    }
}

impl From<Duration> for Timed {
    fn from(total: Duration) -> Self {
        Self {
            total,
            parts: Vec::new(),
        }
    }
}

/// Times `work`.
pub fn timed<T>(work: impl FnOnce() -> LabResult<T>) -> LabResult<(T, Duration)> {
    let start = Instant::now();
    let value = work()?;
    Ok((value, start.elapsed()))
}

/// What one event cost a device, averaged over a run's events.
#[derive(Clone, Debug)]
pub struct EventCost {
    /// The run: the size or history it measured.
    pub label: String,
    pub events: usize,
    /// Net rows written per event, every table together.
    pub rows_per_event: f64,
    pub stored_bytes_per_event: f64,
    /// The database file's growth per event; page-granular, so reported and
    /// never judged.
    pub file_bytes_per_event: f64,
    pub cold_ms: f64,
    /// The median warm event.
    pub warm_ms: f64,
    /// The fastest warm event, which the budget judges.
    pub best_ms: f64,
    /// Each named part's median over the warm events.
    pub parts: Vec<(&'static str, f64)>,
    /// Every table that changed, over the whole run.
    pub tables: Vec<TableChange>,
}

impl EventCost {
    fn from_run(label: String, times: &[Timed], before: &StoreProbe, after: &StoreProbe) -> Self {
        let events = times.len().max(1) as f64;
        let warm = if times.len() > 1 { &times[1..] } else { times };
        let mut names: Vec<&'static str> = Vec::new();
        for timed in warm {
            for (name, _) in &timed.parts {
                if !names.contains(name) {
                    names.push(*name);
                }
            }
        }
        let parts = names
            .into_iter()
            .map(|name| {
                let samples: Vec<Duration> = warm
                    .iter()
                    .filter_map(|timed| {
                        timed
                            .parts
                            .iter()
                            .find(|(part, _)| *part == name)
                            .map(|(_, time)| *time)
                    })
                    .collect();
                (name, median_ms(&samples))
            })
            .collect();
        let totals: Vec<Duration> = warm.iter().map(|timed| timed.total).collect();
        let rows = signed_difference(after.rows(), before.rows()) as f64;
        let stored_bytes = signed_difference(after.stored_bytes(), before.stored_bytes()) as f64;
        let file_bytes = signed_difference(after.file_bytes, before.file_bytes) as f64;
        Self {
            label,
            events: times.len(),
            rows_per_event: rows / events,
            stored_bytes_per_event: stored_bytes / events,
            file_bytes_per_event: file_bytes / events,
            cold_ms: times.first().map_or(0.0, |timed| ms(timed.total)),
            warm_ms: median_ms(&totals),
            best_ms: totals.iter().min().copied().map_or(0.0, ms),
            parts,
            tables: after.table_changes(before),
        }
    }
}

fn ms(duration: Duration) -> f64 {
    duration.as_secs_f64() * 1_000.0
}

fn median_ms(samples: &[Duration]) -> f64 {
    if samples.is_empty() {
        return 0.0;
    }
    let mut sorted = samples.to_vec();
    sorted.sort();
    ms(sorted[sorted.len() / 2])
}

/// Runs `events` events on `device` between two probes. `event` gets the
/// device's open app and the event's index, does its untimed preparation
/// itself and returns the event's timing. The device is open again, with
/// `authorities` registered, when this returns.
pub fn measure_events(
    device: &mut LabDevice,
    authorities: &[Arc<AcceptedRoomAccountAuthority>],
    label: String,
    events: usize,
    mut event: impl FnMut(&Arc<HubApp>, usize) -> LabResult<Timed>,
) -> LabResult<EventCost> {
    device.close()?;
    device.reopen()?;
    device.close()?;
    let before = device.probe()?;
    device.reopen()?;
    device.register(authorities)?;
    let mut times = Vec::with_capacity(events);
    {
        let app = Arc::clone(device.app()?);
        let _measuring = measure_lock();
        for index in 0..events {
            times.push(event(&app, index)?);
        }
    }
    device.close()?;
    let after = device.probe()?;
    device.reopen()?;
    device.register(authorities)?;
    Ok(EventCost::from_run(label, &times, &before, &after))
}

/// A start of `device`, `starts` times: open the store, unlock the vault,
/// then `first_read`, the read a start shows first. The judged time is the
/// open plus that read; the unlock, a fixed Argon2id cost, is a part beside
/// it. Registering `authorities` after the unlock stands in for the
/// authority exchange and is not timed.
pub fn measure_starts(
    device: &mut LabDevice,
    authorities: &[Arc<AcceptedRoomAccountAuthority>],
    label: String,
    starts: usize,
    mut first_read: impl FnMut(&Arc<HubApp>) -> LabResult<Duration>,
) -> LabResult<EventCost> {
    device.close()?;
    let before = device.probe()?;
    let mut times = Vec::with_capacity(starts);
    {
        let _measuring = measure_lock();
        for _ in 0..starts {
            let open = device.reopen()?;
            let unlock = device.unlock()?;
            device.register(authorities)?;
            let read = first_read(device.app()?)?;
            device.close()?;
            times.push(
                Timed::from(open + read)
                    .with("open", open)
                    .with("unlock", unlock)
                    .with("first read", read),
            );
        }
    }
    let after = device.probe()?;
    device.reopen()?;
    device.register(authorities)?;
    Ok(EventCost::from_run(label, &times, &before, &after))
}

/// The budget rule's verdict on `small` and `large`: every way the larger
/// run costs more than [`MAX_COST_RATIO`] times the smaller, empty when
/// the path held its budget. Rows, stored bytes and the fastest warm event
/// are judged, each with its floor.
#[must_use]
pub fn budget_violations(small: &EventCost, large: &EventCost) -> Vec<String> {
    let checks = [
        (
            "rows/event",
            small.rows_per_event,
            large.rows_per_event,
            ROW_FLOOR,
        ),
        (
            "stored bytes/event",
            small.stored_bytes_per_event,
            large.stored_bytes_per_event,
            BYTE_FLOOR,
        ),
        ("best warm ms", small.best_ms, large.best_ms, TIME_FLOOR_MS),
    ];
    checks
        .into_iter()
        .filter_map(|(name, small_value, large_value, floor)| {
            let ratio = (large_value.max(0.0) + floor) / (small_value.max(0.0) + floor);
            (ratio > MAX_COST_RATIO).then(|| {
                format!(
                    "{name}: {large_value:.2} at {} against {small_value:.2} at {} \
                     (ratio {ratio:.2} with floor {floor}, budget {MAX_COST_RATIO})",
                    large.label, small.label
                )
            })
        })
        .collect()
}

/// Panics unless `large` holds the budget against `small`.
pub fn assert_budget(scenario: &str, small: &EventCost, large: &EventCost) {
    let violations = budget_violations(small, large);
    assert!(
        violations.is_empty(),
        "{scenario} grew past its budget:\n{}",
        violations.join("\n")
    );
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use super::*;
    use crate::probe::TableSize;

    fn close(actual: f64, expected: f64) -> bool {
        (actual - expected).abs() < 1e-9
    }

    fn cost(rows: f64, stored_bytes: f64, best_ms: f64) -> EventCost {
        EventCost {
            label: "run".to_owned(),
            events: EVENTS,
            rows_per_event: rows,
            stored_bytes_per_event: stored_bytes,
            file_bytes_per_event: 0.0,
            cold_ms: best_ms,
            warm_ms: best_ms,
            best_ms,
            parts: Vec::new(),
            tables: Vec::new(),
        }
    }

    fn probe(tables: &[(&str, u64, u64)], file_bytes: u64) -> StoreProbe {
        StoreProbe {
            tables: tables
                .iter()
                .map(|(name, rows, stored_bytes)| {
                    let size = TableSize {
                        rows: *rows,
                        stored_bytes: *stored_bytes,
                    };
                    ((*name).to_owned(), size)
                })
                .collect::<BTreeMap<_, _>>(),
            file_bytes,
        }
    }

    #[test]
    fn a_run_reports_its_cold_event_warm_times_and_per_event_costs() {
        let before = probe(&[("a", 10, 100)], 4_096);
        let after = probe(&[("a", 16, 160), ("b", 6, 60)], 8_192);
        let times = [30, 5, 3, 4].map(|ms| {
            Timed::from(Duration::from_millis(ms)).with("part", Duration::from_millis(ms * 2))
        });
        let cost = EventCost::from_run("run".to_owned(), &times, &before, &after);
        assert_eq!(cost.events, 4);
        assert!(close(cost.rows_per_event, 3.0));
        assert!(close(cost.stored_bytes_per_event, 30.0));
        assert!(close(cost.file_bytes_per_event, 1_024.0));
        assert!(close(cost.cold_ms, 30.0));
        assert!(close(cost.warm_ms, 4.0));
        assert!(close(cost.best_ms, 3.0));
        assert_eq!(cost.parts.len(), 1);
        assert_eq!(cost.parts[0].0, "part");
        assert!(close(cost.parts[0].1, 8.0));
        assert_eq!(cost.tables.len(), 2);
    }

    #[test]
    fn a_path_that_stays_flat_holds_its_budget() {
        let small = cost(10.0, 2_000.0, 3.0);
        let large = cost(14.0, 2_500.0, 6.0);
        assert!(budget_violations(&small, &large).is_empty());
    }

    #[test]
    fn a_path_growing_with_size_breaks_its_budget_on_what_grew() {
        let small = cost(10.0, 2_000.0, 3.0);
        let large = cost(100.0, 2_000.0, 3.0);
        let violations = budget_violations(&small, &large);
        assert_eq!(violations.len(), 1);
        assert!(violations[0].starts_with("rows/event"));
    }

    #[test]
    fn the_floors_keep_a_tiny_path_from_failing_on_noise() {
        let small = cost(0.0, 0.0, 0.2);
        let large = cost(2.0, 1_000.0, 2.0);
        assert!(budget_violations(&small, &large).is_empty());
    }
}
