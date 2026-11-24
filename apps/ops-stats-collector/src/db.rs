//! redb layout: per-resolution sample tables, last raw counters and unique rows.

use std::{collections::BTreeMap, path::Path};

use hub_ops_stats::{CounterKind, Period, UniqueEstimate};
use redb::{Database, ReadableDatabase, ReadableTable, TableDefinition};

pub const MINUTE: TableDefinition<'static, &'static [u8], &'static [u8]> =
    TableDefinition::new("samples.minute");
pub const HOUR: TableDefinition<'static, &'static [u8], &'static [u8]> =
    TableDefinition::new("samples.hour");
pub const DAY: TableDefinition<'static, &'static [u8], &'static [u8]> =
    TableDefinition::new("samples.day");
pub const RAW: TableDefinition<'static, &'static [u8], &'static [u8]> =
    TableDefinition::new("raw.last");
pub const UNIQUE: TableDefinition<'static, &'static [u8], &'static [u8]> =
    TableDefinition::new("unique.finalized");
const META: TableDefinition<'static, &'static [u8], &'static [u8]> = TableDefinition::new("meta");
const SCHEMA_KEY: &[u8] = b"schema";
const SCHEMA_VERSION: &[u8] = b"1";

/// One aggregate value stored at a resolution boundary.
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct StoredPoint {
    /// Source service, `relay`, `mailbox`, `push-gateway` or `host`.
    pub source: String,
    /// Physical unit.
    pub unit: String,
    /// Counter or gauge semantics.
    pub kind: CounterKind,
    /// Counter sum or gauge average.
    pub value: f64,
    /// Gauge minimum over the bucket.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub min: Option<f64>,
    /// Gauge maximum over the bucket.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub max: Option<f64>,
}

/// Last cumulative counter plus the app process start that produced it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct RawCounter {
    /// Cumulative value.
    pub value: u64,
    /// App process start in Unix milliseconds, when the source has one.
    pub process_start_ms: Option<i64>,
}

impl StoredPoint {
    /// A single scalar sample.
    #[must_use]
    pub fn scalar(
        source: impl Into<String>,
        unit: impl Into<String>,
        kind: CounterKind,
        value: f64,
    ) -> Self {
        Self {
            source: source.into(),
            unit: unit.into(),
            kind,
            value,
            min: if kind == CounterKind::Gauge {
                Some(value)
            } else {
                None
            },
            max: if kind == CounterKind::Gauge {
                Some(value)
            } else {
                None
            },
        }
    }
}

/// The writable collector database.
pub struct StatsDb {
    database: Database,
}

/// A read-only handle used by `export`.
pub struct ReadDb {
    database: redb::ReadOnlyDatabase,
}

impl StatsDb {
    /// Opens or creates the database and its table set.
    pub fn open(path: &Path) -> Result<Self, String> {
        if let Some(parent) = path.parent()
            && !parent.as_os_str().is_empty()
        {
            std::fs::create_dir_all(parent).map_err(|error| error.to_string())?;
        }
        let database = Database::create(path).map_err(|error| error.to_string())?;
        {
            let write = database.begin_write().map_err(|error| error.to_string())?;
            {
                for table in [MINUTE, HOUR, DAY, RAW, UNIQUE, META] {
                    write.open_table(table).map_err(|error| error.to_string())?;
                }
                let mut meta = write.open_table(META).map_err(|error| error.to_string())?;
                if meta
                    .get(SCHEMA_KEY)
                    .map_err(|error| error.to_string())?
                    .is_none()
                {
                    meta.insert(SCHEMA_KEY, SCHEMA_VERSION)
                        .map_err(|error| error.to_string())?;
                }
            }
            write.commit().map_err(|error| error.to_string())?;
        }
        Ok(Self { database })
    }

    /// Adds one raw scrape to a minute row. Counters add; gauges replace.
    pub fn add_minute(
        &mut self,
        timestamp_ms: i64,
        metric: &str,
        point: &StoredPoint,
    ) -> Result<(), String> {
        let key = sample_key(timestamp_ms, metric);
        let value = serde_json::to_vec(point).map_err(|error| error.to_string())?;
        let write = self
            .database
            .begin_write()
            .map_err(|error| error.to_string())?;
        {
            let mut table = write
                .open_table(MINUTE)
                .map_err(|error| error.to_string())?;
            let merged = match table
                .get(key.as_slice())
                .map_err(|error| error.to_string())?
            {
                Some(existing) => {
                    let mut previous: StoredPoint = serde_json::from_slice(existing.value())
                        .map_err(|error| error.to_string())?;
                    if point.kind == CounterKind::Counter {
                        previous.value += point.value;
                    } else {
                        previous.value = point.value;
                    }
                    previous.min = match (previous.min, point.min) {
                        (Some(left), Some(right)) => Some(left.min(right)),
                        (left, right) => left.or(right),
                    };
                    previous.max = match (previous.max, point.max) {
                        (Some(left), Some(right)) => Some(left.max(right)),
                        (left, right) => left.or(right),
                    };
                    serde_json::to_vec(&previous).map_err(|error| error.to_string())?
                }
                None => value,
            };
            table
                .insert(key.as_slice(), merged.as_slice())
                .map_err(|error| error.to_string())?;
        }
        write.commit().map_err(|error| error.to_string())?;
        Ok(())
    }

    /// Reads the last cumulative counter for restart-safe deltas.
    pub fn raw(&self, metric: &str) -> Result<Option<RawCounter>, String> {
        let read = self
            .database
            .begin_read()
            .map_err(|error| error.to_string())?;
        let table = read.open_table(RAW).map_err(|error| error.to_string())?;
        let Some(value) = table
            .get(metric.as_bytes())
            .map_err(|error| error.to_string())?
        else {
            return Ok(None);
        };
        serde_json::from_slice(value.value())
            .map(Some)
            .map_err(|error| error.to_string())
    }

    /// Stores the last cumulative counter and its process identity.
    pub fn set_raw(
        &mut self,
        metric: &str,
        value: u64,
        process_start_ms: Option<i64>,
    ) -> Result<(), String> {
        let write = self
            .database
            .begin_write()
            .map_err(|error| error.to_string())?;
        {
            let mut table = write.open_table(RAW).map_err(|error| error.to_string())?;
            let text = serde_json::to_vec(&RawCounter {
                value,
                process_start_ms,
            })
            .map_err(|error| error.to_string())?;
            table
                .insert(metric.as_bytes(), text.as_slice())
                .map_err(|error| error.to_string())?;
        }
        write.commit().map_err(|error| error.to_string())?;
        Ok(())
    }

    /// Writes one finalized unique estimate once. Returns false if already present.
    pub fn insert_unique(&mut self, estimate: &UniqueEstimate) -> Result<bool, String> {
        let key = unique_key(estimate);
        let value = serde_json::to_vec(estimate).map_err(|error| error.to_string())?;
        let write = self
            .database
            .begin_write()
            .map_err(|error| error.to_string())?;
        {
            let mut table = write
                .open_table(UNIQUE)
                .map_err(|error| error.to_string())?;
            if table
                .get(key.as_slice())
                .map_err(|error| error.to_string())?
                .is_some()
            {
                return Ok(false);
            }
            table
                .insert(key.as_slice(), value.as_slice())
                .map_err(|error| error.to_string())?;
        }
        write.commit().map_err(|error| error.to_string())?;
        Ok(true)
    }

    /// Recomputes the current and previous hour from minute rows, then the
    /// current and previous day from hour rows.
    pub fn rollup(&mut self, now_ms: i64) -> Result<(), String> {
        let hour = floor_to(now_ms, 3_600_000);
        for start in [hour - 3_600_000, hour] {
            let rows = self.aggregate(MINUTE, start, start + 3_600_000)?;
            self.replace_range(HOUR, start, 3_600_000, rows)?;
        }
        let day = floor_to(now_ms, 86_400_000);
        for start in [day - 86_400_000, day] {
            let rows = self.aggregate(HOUR, start, start + 86_400_000)?;
            self.replace_range(DAY, start, 86_400_000, rows)?;
        }
        Ok(())
    }

    fn aggregate(
        &self,
        table: TableDefinition<'static, &'static [u8], &'static [u8]>,
        start: i64,
        end: i64,
    ) -> Result<Vec<(String, StoredPoint)>, String> {
        let read = self
            .database
            .begin_read()
            .map_err(|error| error.to_string())?;
        let table = read.open_table(table).map_err(|error| error.to_string())?;
        let lower = start_key(start);
        let upper = start_key(end);
        let range = table
            .range(lower.as_slice()..upper.as_slice())
            .map_err(|error| error.to_string())?;
        let mut groups: BTreeMap<String, (StoredPoint, f64, u64)> = BTreeMap::new();
        for entry in range {
            let (key, value) = entry.map_err(|error| error.to_string())?;
            let key = key.value();
            let metric = std::str::from_utf8(key.get(8..).unwrap_or_default())
                .map_err(|error| error.to_string())?
                .to_owned();
            let point: StoredPoint =
                serde_json::from_slice(value.value()).map_err(|error| error.to_string())?;
            let group = groups
                .entry(metric)
                .or_insert_with(|| (point.clone(), 0.0, 0));
            group.1 += point.value;
            group.2 = group.2.saturating_add(1);
            group.0.min = match (group.0.min, point.min) {
                (Some(left), Some(right)) => Some(left.min(right)),
                (left, right) => left.or(right),
            };
            group.0.max = match (group.0.max, point.max) {
                (Some(left), Some(right)) => Some(left.max(right)),
                (left, right) => left.or(right),
            };
        }
        Ok(groups
            .into_iter()
            .map(|(metric, (mut point, sum, count))| {
                point.value = if point.kind == CounterKind::Counter {
                    sum
                } else if count == 0 {
                    0.0
                } else {
                    sum / count as f64
                };
                (metric, point)
            })
            .collect())
    }

    fn replace_range(
        &mut self,
        table: TableDefinition<'static, &'static [u8], &'static [u8]>,
        start: i64,
        width: i64,
        rows: Vec<(String, StoredPoint)>,
    ) -> Result<(), String> {
        let write = self
            .database
            .begin_write()
            .map_err(|error| error.to_string())?;
        {
            let mut table = write.open_table(table).map_err(|error| error.to_string())?;
            table
                .retain_in(
                    start_key(start).as_slice()..start_key(start + width).as_slice(),
                    |_, _| false,
                )
                .map_err(|error| error.to_string())?;
            for (metric, point) in rows {
                let key = sample_key(start, &metric);
                let value = serde_json::to_vec(&point).map_err(|error| error.to_string())?;
                table
                    .insert(key.as_slice(), value.as_slice())
                    .map_err(|error| error.to_string())?;
            }
        }
        write.commit().map_err(|error| error.to_string())?;
        Ok(())
    }

    /// Drops minute rows older than 48 hours and hourly rows older than 400 days.
    pub fn prune(&mut self, now_ms: i64) -> Result<(), String> {
        let minute_cutoff = start_key(now_ms - 48 * 3_600_000);
        let hour_cutoff = start_key(now_ms - 400 * 86_400_000);
        let write = self
            .database
            .begin_write()
            .map_err(|error| error.to_string())?;
        {
            let mut minute = write
                .open_table(MINUTE)
                .map_err(|error| error.to_string())?;
            minute
                .retain_in(..minute_cutoff.as_slice(), |_, _| false)
                .map_err(|error| error.to_string())?;
            let mut hour = write.open_table(HOUR).map_err(|error| error.to_string())?;
            hour.retain_in(..hour_cutoff.as_slice(), |_, _| false)
                .map_err(|error| error.to_string())?;
        }
        write.commit().map_err(|error| error.to_string())?;
        Ok(())
    }
}

impl ReadDb {
    /// Opens an existing database read-only.
    pub fn open(path: &Path) -> Result<Self, String> {
        let database = Database::builder()
            .open_read_only(path)
            .map_err(|error| error.to_string())?;
        Ok(Self { database })
    }

    /// Retries a read-only open while a collector scrape holds the writer lock.
    pub fn open_with_retry(path: &Path, timeout: std::time::Duration) -> Result<Self, String> {
        let deadline = std::time::Instant::now() + timeout;
        loop {
            match Self::open(path) {
                Ok(database) => return Ok(database),
                Err(error) => {
                    if std::time::Instant::now() >= deadline {
                        return Err(error);
                    }
                    std::thread::sleep(std::time::Duration::from_millis(100));
                }
            }
        }
    }
}

/// Reads every finalized unique estimate.
pub fn read_unique(db: &ReadDb) -> Result<Vec<UniqueEstimate>, String> {
    let read = db
        .database
        .begin_read()
        .map_err(|error| error.to_string())?;
    let table = read.open_table(UNIQUE).map_err(|error| error.to_string())?;
    let mut values = Vec::new();
    for entry in table.iter().map_err(|error| error.to_string())? {
        let (_, value) = entry.map_err(|error| error.to_string())?;
        values.push(serde_json::from_slice(value.value()).map_err(|error| error.to_string())?);
    }
    values.sort_by(|left: &UniqueEstimate, right| {
        left.start_ms
            .cmp(&right.start_ms)
            .then_with(|| left.name.cmp(&right.name))
    });
    Ok(values)
}

/// Reads a range from one sample table.
pub fn read_range(
    db: &ReadDb,
    table: TableDefinition<'static, &'static [u8], &'static [u8]>,
    start: i64,
    end: i64,
) -> Result<Vec<(i64, String, StoredPoint)>, String> {
    let read = db
        .database
        .begin_read()
        .map_err(|error| error.to_string())?;
    let table = read.open_table(table).map_err(|error| error.to_string())?;
    let range = table
        .range(start_key(start).as_slice()..start_key(end).as_slice())
        .map_err(|error| error.to_string())?;
    let mut values = Vec::new();
    for entry in range {
        let (key, value) = entry.map_err(|error| error.to_string())?;
        let key = key.value();
        let timestamp = i64::from_be_bytes(
            key.get(..8)
                .and_then(|bytes| bytes.try_into().ok())
                .unwrap_or([0; 8]),
        );
        let metric = std::str::from_utf8(key.get(8..).unwrap_or_default())
            .map_err(|error| error.to_string())?
            .to_owned();
        values.push((
            timestamp,
            metric,
            serde_json::from_slice(value.value()).map_err(|error| error.to_string())?,
        ));
    }
    Ok(values)
}

fn sample_key(timestamp_ms: i64, metric: &str) -> Vec<u8> {
    let mut key = Vec::with_capacity(8 + metric.len());
    key.extend_from_slice(&timestamp_ms.to_be_bytes());
    key.extend_from_slice(metric.as_bytes());
    key
}

fn start_key(timestamp_ms: i64) -> Vec<u8> {
    timestamp_ms.to_be_bytes().to_vec()
}

fn floor_to(value: i64, width: i64) -> i64 {
    value.div_euclid(width) * width
}

fn unique_key(estimate: &UniqueEstimate) -> Vec<u8> {
    let mut key = Vec::with_capacity(estimate.name.len() + 1 + 8);
    key.extend_from_slice(estimate.name.as_bytes());
    key.push(match estimate.period {
        Period::Day => 0,
        Period::Week => 1,
        Period::Month => 2,
    });
    key.extend_from_slice(&estimate.start_ms.to_be_bytes());
    key
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;
    use tempfile::TempDir;

    fn db() -> (TempDir, StatsDb) {
        let directory = TempDir::new().unwrap();
        let db = StatsDb::open(&directory.path().join("stats.redb")).unwrap();
        (directory, db)
    }

    #[test]
    fn counters_sum_and_gauges_average_in_hourly_and_daily_rollups() {
        let (_directory, mut db) = db();
        let base = 20_000 * 86_400_000 + 10 * 3_600_000;
        for minute in 0..3 {
            db.add_minute(
                base + minute * 60_000,
                "test.requests",
                &StoredPoint::scalar("test", "items", CounterKind::Counter, 2.0),
            )
            .unwrap();
            db.add_minute(
                base + minute * 60_000,
                "test.queue",
                &StoredPoint::scalar("test", "items", CounterKind::Gauge, minute as f64),
            )
            .unwrap();
        }
        db.rollup(base + 5 * 60_000).unwrap();
        drop(db);
        let read = ReadDb::open(&_directory.path().join("stats.redb")).unwrap();
        let hour = read_range(&read, HOUR, base, base + 3_600_000).unwrap();
        let requests = hour
            .iter()
            .find(|(_, metric, _)| metric == "test.requests")
            .unwrap();
        assert_eq!(requests.2.value, 6.0);
        let queue = hour
            .iter()
            .find(|(_, metric, _)| metric == "test.queue")
            .unwrap();
        assert_eq!(queue.2.value, 1.0);
        assert_eq!(queue.2.min, Some(0.0));
        assert_eq!(queue.2.max, Some(2.0));
    }

    #[test]
    fn prune_keeps_the_retention_windows() {
        let (_directory, mut db) = db();
        let now = 20_000 * 86_400_000;
        db.add_minute(
            now - 49 * 3_600_000,
            "old.minute",
            &StoredPoint::scalar("test", "items", CounterKind::Counter, 1.0),
        )
        .unwrap();
        db.add_minute(
            now - 47 * 3_600_000,
            "kept.minute",
            &StoredPoint::scalar("test", "items", CounterKind::Counter, 1.0),
        )
        .unwrap();
        db.add_minute(
            now,
            "kept.today",
            &StoredPoint::scalar("test", "items", CounterKind::Counter, 1.0),
        )
        .unwrap();
        db.rollup(now).unwrap();
        let old_hour = now - 401 * 86_400_000;
        db.replace_range(
            HOUR,
            old_hour,
            3_600_000,
            vec![(
                "old.hour".into(),
                StoredPoint::scalar("test", "items", CounterKind::Counter, 1.0),
            )],
        )
        .unwrap();
        let old_day = now - 4_000 * 86_400_000;
        db.replace_range(
            DAY,
            old_day,
            86_400_000,
            vec![(
                "old.day".into(),
                StoredPoint::scalar("test", "items", CounterKind::Counter, 1.0),
            )],
        )
        .unwrap();
        db.prune(now).unwrap();
        drop(db);
        let read = ReadDb::open(&_directory.path().join("stats.redb")).unwrap();
        let minutes = read_range(&read, MINUTE, 0, now + 1).unwrap();
        assert!(minutes.iter().all(|(_, metric, _)| metric != "old.minute"));
        assert!(minutes.iter().any(|(_, metric, _)| metric == "kept.minute"));
        let hours = read_range(&read, HOUR, 0, now + 1).unwrap();
        assert!(hours.iter().all(|(_, metric, _)| metric != "old.hour"));
        let days = read_range(&read, DAY, 0, now + 1).unwrap();
        assert!(days.iter().any(|(_, metric, _)| metric == "old.day"));
    }

    #[test]
    fn a_finalized_unique_estimate_is_written_once() {
        let (_directory, mut db) = db();
        let estimate = UniqueEstimate {
            name: "test.unique".into(),
            period: Period::Day,
            start_ms: 0,
            end_ms: 1,
            estimate: 4,
        };
        assert!(db.insert_unique(&estimate).unwrap());
        assert!(!db.insert_unique(&estimate).unwrap());
    }
}
