//! Privacy-safe aggregate counters for the local operations collector.
//!
//! The types here keep every identifier in memory only. Unique counts use a
//! HyperLogLog sketch keyed by a fresh random salt for each day, ISO week and
//! calendar month. When a period ends the sketch is replaced: only the rounded
//! estimate is kept, and the old registers and salt are dropped.
//!
//! Country counts are optional and use a caller-provided local GeoIP table.
//! A snapshot emits only countries with at least ten observations; the rest
//! are folded into `other`.

#![deny(missing_docs)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

mod country;
mod hll;
mod period;
mod snapshot;
mod unique;

pub use country::{CoarseAddress, CountryCounts, CountryError, GeoIp};
pub use hll::Hll;
pub use period::{Period, day_start_ms, month_start_ms, period_window, week_start_ms};
pub use snapshot::{
    CounterKind, CounterSample, CountrySample, SNAPSHOT_VERSION, StatsSnapshot, UniqueEstimate,
    UniqueSnapshot,
};
pub use unique::UniqueSeries;
