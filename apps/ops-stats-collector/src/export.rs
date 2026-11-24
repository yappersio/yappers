//! `export --since ... --resolution ...` JSON over the local database.

use std::{
    collections::BTreeMap,
    time::{SystemTime, UNIX_EPOCH},
};

use clap::ValueEnum;
use hub_ops_stats::{CounterKind, UniqueEstimate};
use serde::Serialize;
use time::{OffsetDateTime, format_description::well_known::Rfc3339};

use crate::db::{DAY, HOUR, MINUTE, ReadDb, read_range, read_unique};

/// Stored sample table to read.
#[derive(Clone, Copy, Debug, PartialEq, Eq, ValueEnum)]
pub enum Resolution {
    /// 60-second rows, retained 48 hours.
    Minute,
    /// Hourly rollups, retained 400 days.
    Hour,
    /// Daily rollups, retained forever.
    Day,
}

impl Resolution {
    fn table(self) -> redb::TableDefinition<'static, &'static [u8], &'static [u8]> {
        match self {
            Self::Minute => MINUTE,
            Self::Hour => HOUR,
            Self::Day => DAY,
        }
    }

    /// Stable lowercase name.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Minute => "minute",
            Self::Hour => "hour",
            Self::Day => "day",
        }
    }
}

#[derive(Serialize)]
struct ExportJson {
    since: String,
    until: String,
    resolution: &'static str,
    metrics: Vec<ExportMetric>,
    unique: Vec<ExportUnique>,
}

#[derive(Serialize)]
struct ExportMetric {
    name: String,
    unit: String,
    kind: CounterKind,
    points: Vec<ExportPoint>,
}

#[derive(Serialize)]
struct ExportPoint {
    t: String,
    value: f64,
    #[serde(skip_serializing_if = "Option::is_none")]
    min: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    max: Option<f64>,
}

#[derive(Serialize)]
struct ExportUnique {
    metric: String,
    period: hub_ops_stats::Period,
    start: String,
    estimate: u64,
}

/// Builds the JSON export string.
pub fn export_json(
    db: &ReadDb,
    since: &str,
    resolution: Resolution,
    metrics: Option<&str>,
) -> Result<String, String> {
    let now = now_ms();
    let since_ms = parse_since(since, now)?;
    let filter = MetricFilter::parse(metrics);
    let rows = read_range(db, resolution.table(), since_ms, now.saturating_add(1))?;
    let mut grouped: BTreeMap<String, (String, CounterKind, Vec<ExportPoint>)> = BTreeMap::new();
    for (timestamp, metric, point) in rows {
        if !filter.matches(&metric) {
            continue;
        }
        let entry = grouped
            .entry(metric)
            .or_insert_with(|| (point.unit.clone(), point.kind, Vec::new()));
        entry.2.push(ExportPoint {
            t: rfc3339(timestamp)?,
            value: point.value,
            min: point.min,
            max: point.max,
        });
    }
    let metrics = grouped
        .into_iter()
        .map(|(name, (unit, kind, points))| ExportMetric {
            name,
            unit,
            kind,
            points,
        })
        .collect();
    let unique = read_unique(db)?
        .into_iter()
        .filter(|estimate| estimate.end_ms >= since_ms && filter.matches(&estimate.name))
        .map(unique_export)
        .collect::<Result<Vec<_>, _>>()?;
    serde_json::to_string_pretty(&ExportJson {
        since: rfc3339(since_ms)?,
        until: rfc3339(now)?,
        resolution: resolution.as_str(),
        metrics,
        unique,
    })
    .map_err(|error| error.to_string())
}

fn unique_export(estimate: UniqueEstimate) -> Result<ExportUnique, String> {
    Ok(ExportUnique {
        metric: estimate.name,
        period: estimate.period,
        start: rfc3339(estimate.start_ms)?,
        estimate: estimate.estimate,
    })
}

struct MetricFilter {
    exact: Vec<String>,
    prefixes: Vec<String>,
}

impl MetricFilter {
    fn parse(value: Option<&str>) -> Self {
        let mut exact = Vec::new();
        let mut prefixes = Vec::new();
        for part in value.unwrap_or("").split(',').map(str::trim) {
            if part.is_empty() {
                continue;
            }
            if let Some(prefix) = part.strip_suffix('*') {
                prefixes.push(prefix.to_owned());
            } else {
                exact.push(part.to_owned());
            }
        }
        Self { exact, prefixes }
    }

    fn matches(&self, name: &str) -> bool {
        (self.exact.is_empty() && self.prefixes.is_empty())
            || self.exact.iter().any(|value| value == name)
            || self.prefixes.iter().any(|prefix| name.starts_with(prefix))
    }
}

/// Parses an RFC3339 instant or a whole-second/whole-day duration.
pub fn parse_since(value: &str, now_ms: i64) -> Result<i64, String> {
    if let Ok(parsed) = OffsetDateTime::parse(value, &Rfc3339) {
        let nanos = parsed.unix_timestamp_nanos();
        return i64::try_from(nanos / 1_000_000)
            .map_err(|_| "since is outside the supported range".to_owned());
    }
    let split = value
        .char_indices()
        .next_back()
        .map_or(0, |(index, _)| index);
    let (number, unit) = value.split_at(split);
    let amount: i64 = number
        .parse()
        .map_err(|_| "since must be RFC3339 or a duration such as 48h".to_owned())?;
    let width = match unit {
        "s" => 1_000,
        "m" => 60_000,
        "h" => 3_600_000,
        "d" => 86_400_000,
        "w" => 7 * 86_400_000,
        _ => return Err("duration unit must be s, m, h, d or w".to_owned()),
    };
    amount
        .checked_mul(width)
        .and_then(|duration| now_ms.checked_sub(duration))
        .ok_or_else(|| "since is outside the supported range".to_owned())
}

/// Formats Unix milliseconds as UTC RFC3339.
pub fn rfc3339(ms: i64) -> Result<String, String> {
    let nanos = i128::from(ms) * 1_000_000;
    OffsetDateTime::from_unix_timestamp_nanos(nanos)
        .map_err(|error| error.to_string())?
        .format(&Rfc3339)
        .map_err(|error| error.to_string())
}

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |duration| {
            i64::try_from(duration.as_millis()).unwrap_or(i64::MAX)
        })
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::indexing_slicing)]
    use super::*;
    use crate::db::{StatsDb, StoredPoint};
    use hub_ops_stats::Period;

    use tempfile::TempDir;

    #[test]
    fn since_accepts_rfc3339_and_durations() {
        let now = 1_700_000_000_000;
        assert_eq!(parse_since("1h", now).unwrap(), now - 3_600_000);
        assert_eq!(parse_since("2d", now).unwrap(), now - 172_800_000);
        assert_eq!(
            parse_since("2023-11-14T22:13:20Z", now).unwrap(),
            1_700_000_000_000
        );
        assert!(parse_since("yesterday", now).is_err());
        assert!(parse_since("1é", now).is_err());
    }

    #[test]
    fn export_has_the_documented_shape_and_honours_metric_filter() {
        let directory = TempDir::new().unwrap();
        let path = directory.path().join("stats.redb");
        let mut db = StatsDb::open(&path).unwrap();
        let now = now_ms();
        db.add_minute(
            now - 60_000,
            "mailbox.items.accepted",
            &StoredPoint::scalar("mailbox", "items", CounterKind::Counter, 3.0),
        )
        .unwrap();
        db.add_minute(
            now - 60_000,
            "push.wake.requests.apns.message",
            &StoredPoint::scalar("push-gateway", "items", CounterKind::Counter, 1.0),
        )
        .unwrap();
        db.insert_unique(&UniqueEstimate {
            name: "mailbox.unique.inboxes".into(),
            period: Period::Day,
            start_ms: now - 3_600_000,
            end_ms: now,
            estimate: 12,
        })
        .unwrap();
        db.rollup(now).unwrap();
        drop(db);
        let read = ReadDb::open(&path).unwrap();
        let json = export_json(&read, "2h", Resolution::Minute, Some("mailbox.*")).unwrap();
        let value: serde_json::Value = serde_json::from_str(&json).unwrap();
        assert_eq!(value["resolution"], "minute");
        assert_eq!(value["metrics"].as_array().unwrap().len(), 1);
        assert_eq!(value["metrics"][0]["name"], "mailbox.items.accepted");
        assert_eq!(value["metrics"][0]["points"][0]["value"], 3.0);
        assert_eq!(value["unique"][0]["period"], "day");
        assert_eq!(value["unique"][0]["estimate"], 12);
    }
}
