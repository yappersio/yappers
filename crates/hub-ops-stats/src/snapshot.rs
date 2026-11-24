//! The JSON body both services expose on their loopback-only stats listener.

use serde::{Deserialize, Serialize};

use crate::Period;

/// Current stats body version.
pub const SNAPSHOT_VERSION: u16 = 1;

/// Whether a value accumulates since process start or is sampled now.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum CounterKind {
    /// A monotonic count since the process started.
    Counter,
    /// A value sampled at the snapshot time.
    Gauge,
}

impl CounterKind {
    /// Stable lowercase name used by the collector.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Counter => "counter",
            Self::Gauge => "gauge",
        }
    }
}

/// One named aggregate value.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CounterSample {
    /// Stable metric name.
    pub name: String,
    /// Physical unit, such as `items`, `bytes` or `percent`.
    pub unit: String,
    /// Counter or gauge semantics.
    pub kind: CounterKind,
    /// Current value; counters are cumulative since process start.
    pub value: u64,
}

impl CounterSample {
    /// Builds one sample.
    #[must_use]
    pub fn new(
        name: impl Into<String>,
        unit: impl Into<String>,
        kind: CounterKind,
        value: u64,
    ) -> Self {
        Self {
            name: name.into(),
            unit: unit.into(),
            kind,
            value,
        }
    }
}

/// One finalized or currently open unique estimate.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct UniqueEstimate {
    /// Stable metric name, such as `mailbox.unique.inboxes`.
    pub name: String,
    /// Day, week or month.
    pub period: Period,
    /// Inclusive period start in Unix milliseconds.
    pub start_ms: i64,
    /// Exclusive period end in Unix milliseconds.
    pub end_ms: i64,
    /// Rounded sketch estimate.
    pub estimate: u64,
}

/// Open and closed unique estimates.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct UniqueSnapshot {
    /// The current period's live estimate. The collector never stores it.
    pub current: Vec<UniqueEstimate>,
    /// Periods that ended since this process started. Their sketches are gone.
    pub finalized: Vec<UniqueEstimate>,
}

/// One country's aggregate count after the minimum threshold was applied.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CountrySample {
    /// ISO 3166-1 alpha-2 code, or `other`.
    pub country: String,
    /// Observations attributed to this country.
    pub count: u64,
}

/// The complete loopback stats response.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct StatsSnapshot {
    /// Schema version.
    pub version: u16,
    /// Service name, `mailbox` or `push-gateway`.
    pub service: String,
    /// Snapshot wall time in Unix milliseconds.
    pub generated_at_ms: i64,
    /// Process start in Unix milliseconds; lets the collector detect a restart.
    #[serde(default)]
    pub process_start_ms: i64,
    /// Named counters and gauges.
    pub counters: Vec<CounterSample>,
    /// Unique estimates.
    pub unique: UniqueSnapshot,
    /// Optional coarse country counts.
    pub countries: Vec<CountrySample>,
}

impl StatsSnapshot {
    /// Builds an empty snapshot for one service.
    #[must_use]
    pub fn new(service: &str, generated_at_ms: i64) -> Self {
        Self {
            version: SNAPSHOT_VERSION,
            service: service.to_owned(),
            generated_at_ms,
            process_start_ms: 0,
            counters: Vec::new(),
            unique: UniqueSnapshot::default(),
            countries: Vec::new(),
        }
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::indexing_slicing)]
    use super::*;
    use crate::Period;

    #[test]
    fn the_json_shape_names_counters_and_periods_plainly() {
        let mut snapshot = StatsSnapshot::new("mailbox", 1);
        snapshot.counters.push(CounterSample::new(
            "mailbox.items.accepted",
            "items",
            CounterKind::Counter,
            3,
        ));
        snapshot.unique.finalized.push(UniqueEstimate {
            name: "mailbox.unique.inboxes".into(),
            period: Period::Day,
            start_ms: 0,
            end_ms: 1,
            estimate: 2,
        });
        let value = serde_json::to_value(snapshot).unwrap();
        assert_eq!(value["version"], 1);
        assert_eq!(value["counters"][0]["kind"], "counter");
        assert_eq!(value["unique"]["finalized"][0]["period"], "day");
        assert_eq!(value["countries"], serde_json::json!([]));
    }
}
