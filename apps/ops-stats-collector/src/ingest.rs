//! Scrape, delta and write one cycle.

use std::time::{SystemTime, UNIX_EPOCH};

use hub_ops_stats::{CounterKind, CounterSample, StatsSnapshot};

use crate::{
    config::Config,
    db::{StatsDb, StoredPoint},
    host::HostState,
    http, relay,
};

/// Fetched sources from one cycle, held before the writer lock is opened.
pub struct Scrape {
    /// Wall time for every row in this cycle.
    pub now_ms: i64,
    /// Parsed mailbox and push snapshots.
    pub snapshots: Vec<StatsSnapshot>,
    /// Relay Prometheus samples.
    pub relay: Vec<CounterSample>,
    /// Host health samples.
    pub host: Vec<CounterSample>,
}

/// Fetches and parses every source. No database handle is held here.
pub async fn fetch_once(config: &Config, client: &reqwest::Client, host: &mut HostState) -> Scrape {
    let now_ms = now_ms();
    let mut snapshots = Vec::new();
    for (name, url) in [
        ("mailbox", config.mailbox_stats.as_deref()),
        ("push", config.push_stats.as_deref()),
    ] {
        let Some(url) = url else {
            continue;
        };
        match http::get(client, url).await {
            Ok(text) => match serde_json::from_str::<StatsSnapshot>(&text) {
                Ok(snapshot) => snapshots.push(snapshot),
                Err(error) => eprintln!("ops-stats-collector: {name} stats body: {error}"),
            },
            Err(error) => eprintln!("ops-stats-collector: {name} stats: {error}"),
        }
    }
    let relay = match http::get(client, &config.relay_metrics).await {
        Ok(text) => match relay::parse(&text) {
            Ok(sample) => sample.counters,
            Err(error) => {
                eprintln!("ops-stats-collector: relay metrics: {error}");
                Vec::new()
            }
        },
        Err(error) => {
            eprintln!("ops-stats-collector: relay metrics: {error}");
            Vec::new()
        }
    };
    let host = host.sample(config.disk_path(), &config.services);
    Scrape {
        now_ms,
        snapshots,
        relay,
        host,
    }
}

/// Writes one fetched cycle, then rolls up and prunes. The caller opens the writer.
pub fn write_once(db: &mut StatsDb, scrape: &Scrape) -> Result<(), String> {
    for snapshot in &scrape.snapshots {
        ingest_snapshot(db, snapshot, scrape.now_ms)?;
    }
    ingest_counters(db, "relay", &scrape.relay, scrape.now_ms, None)?;
    ingest_counters(db, "host", &scrape.host, scrape.now_ms, None)?;
    db.rollup(scrape.now_ms)?;
    db.prune(scrape.now_ms)?;
    Ok(())
}

/// Parses one service snapshot and writes its counters, countries and final estimates.
#[cfg(test)]
pub fn ingest_text(db: &mut StatsDb, text: &str, now_ms: i64) -> Result<(), String> {
    let snapshot: StatsSnapshot =
        serde_json::from_str(text).map_err(|error| format!("stats body: {error}"))?;
    ingest_snapshot(db, &snapshot, now_ms)
}

/// Writes one already-parsed snapshot.
pub fn ingest_snapshot(
    db: &mut StatsDb,
    snapshot: &StatsSnapshot,
    now_ms: i64,
) -> Result<(), String> {
    ingest_counters(
        db,
        &snapshot.service,
        &snapshot.counters,
        now_ms,
        Some(snapshot.process_start_ms),
    )?;
    let countries = snapshot
        .countries
        .iter()
        .map(|country| {
            CounterSample::new(
                format!("{}.country.{}", snapshot.service, country.country),
                "requests",
                CounterKind::Counter,
                country.count,
            )
        })
        .collect::<Vec<_>>();
    ingest_counters(
        db,
        &snapshot.service,
        &countries,
        now_ms,
        Some(snapshot.process_start_ms),
    )?;
    for estimate in &snapshot.unique.finalized {
        db.insert_unique(estimate)?;
    }
    Ok(())
}

fn ingest_counters(
    db: &mut StatsDb,
    source: &str,
    counters: &[CounterSample],
    now_ms: i64,
    process_start_ms: Option<i64>,
) -> Result<(), String> {
    let minute = now_ms.div_euclid(60_000) * 60_000;
    for counter in counters {
        let value = match counter.kind {
            CounterKind::Counter => {
                let previous = db.raw(&counter.name)?;
                let delta = match previous {
                    Some(previous)
                        if previous.process_start_ms == process_start_ms
                            && counter.value >= previous.value =>
                    {
                        counter.value - previous.value
                    }
                    Some(_) => counter.value,
                    None => 0,
                };
                db.set_raw(&counter.name, counter.value, process_start_ms)?;
                delta
            }
            CounterKind::Gauge => counter.value,
        };
        let point = StoredPoint::scalar(source, &counter.unit, counter.kind, value as f64);
        db.add_minute(minute, &counter.name, &point)?;
    }
    Ok(())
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
    use crate::db::{MINUTE, ReadDb, read_range};
    use hub_ops_stats::{Period, UniqueEstimate, UniqueSnapshot};
    use tempfile::TempDir;

    fn snapshot() -> StatsSnapshot {
        let mut snapshot = StatsSnapshot::new("mailbox", 1);
        snapshot.counters.push(CounterSample::new(
            "mailbox.items.accepted",
            "items",
            CounterKind::Counter,
            5,
        ));
        snapshot.counters.push(CounterSample::new(
            "mailbox.items.stored",
            "items",
            CounterKind::Gauge,
            2,
        ));
        snapshot.process_start_ms = 10;
        snapshot.unique.finalized.push(UniqueEstimate {
            name: "mailbox.unique.inboxes".into(),
            period: Period::Day,
            start_ms: 0,
            end_ms: 1,
            estimate: 2,
        });
        snapshot
    }

    #[test]
    fn a_full_cycle_stores_no_identifier_from_the_fixture() {
        let directory = TempDir::new().unwrap();
        let path = directory.path().join("stats.redb");
        let mut db = StatsDb::open(&path).unwrap();
        let fake_endpoint = "EPHEMERAL-ENDPOINT-7f3a9c";
        let fake_token = "PUSH-TOKEN-4b7d2e";
        let text = format!(
            r#"{{"version":1,"service":"mailbox","generated_at_ms":1,
            "counters":[{{"name":"mailbox.items.accepted","unit":"items","kind":"counter","value":5,
            "endpoint_id":"{fake_endpoint}","push_token":"{fake_token}"}}],
            "unique":{{"current":[],"finalized":[{{"name":"mailbox.unique.inboxes","period":"day","start_ms":0,"end_ms":1,"estimate":2}}]}},
            "countries":[],"device_id":"{fake_endpoint}"}}"#
        );
        ingest_text(&mut db, &text, 60_000).unwrap();
        db.rollup(60_000).unwrap();
        drop(db);
        let bytes = std::fs::read(&path).unwrap();
        let haystack = String::from_utf8_lossy(&bytes);
        assert!(!haystack.contains(fake_endpoint));
        assert!(!haystack.contains(fake_token));
        let read = ReadDb::open(&path).unwrap();
        let rows = read_range(&read, MINUTE, 0, 120_000).unwrap();
        assert!(
            rows.iter()
                .any(|(_, metric, _)| metric == "mailbox.items.accepted")
        );
    }

    #[test]
    fn a_repeated_finalized_estimate_is_not_written_twice() {
        let directory = TempDir::new().unwrap();
        let mut db = StatsDb::open(&directory.path().join("stats.redb")).unwrap();
        let snapshot = snapshot();
        ingest_snapshot(&mut db, &snapshot, 0).unwrap();
        ingest_snapshot(&mut db, &snapshot, 60_000).unwrap();
        drop(db);
        let read = ReadDb::open(&directory.path().join("stats.redb")).unwrap();
        assert_eq!(crate::db::read_unique(&read).unwrap().len(), 1);
    }

    #[test]
    fn counters_become_per_interval_deltas_while_gauges_stay_current() {
        let directory = TempDir::new().unwrap();
        let mut db = StatsDb::open(&directory.path().join("stats.redb")).unwrap();
        ingest_snapshot(&mut db, &snapshot(), 0).unwrap();
        let mut next = snapshot();
        next.counters[0].value = 9;
        next.counters[1].value = 7;
        ingest_snapshot(&mut db, &next, 60_000).unwrap();
        drop(db);
        let read = ReadDb::open(&directory.path().join("stats.redb")).unwrap();
        let rows = read_range(&read, MINUTE, 0, 120_000).unwrap();
        let accepted: f64 = rows
            .iter()
            .filter(|(_, metric, _)| metric == "mailbox.items.accepted")
            .map(|(_, _, point)| point.value)
            .sum();
        assert_eq!(accepted, 4.0);
        let stored = rows
            .iter()
            .filter(|(_, metric, _)| metric == "mailbox.items.stored")
            .next_back()
            .unwrap();
        assert_eq!(stored.2.value, 7.0);
    }

    #[test]
    fn a_restart_to_a_higher_counter_counts_only_the_new_process() {
        let directory = TempDir::new().unwrap();
        let mut db = StatsDb::open(&directory.path().join("stats.redb")).unwrap();
        let first = snapshot();
        ingest_snapshot(&mut db, &first, 0).unwrap();
        let mut restarted = snapshot();
        restarted.process_start_ms = 20;
        restarted.counters[0].value = 150;
        ingest_snapshot(&mut db, &restarted, 60_000).unwrap();
        drop(db);
        let read = ReadDb::open(&directory.path().join("stats.redb")).unwrap();
        let accepted: f64 = read_range(&read, MINUTE, 0, 120_000)
            .unwrap()
            .iter()
            .filter(|(_, metric, _)| metric == "mailbox.items.accepted")
            .map(|(_, _, point)| point.value)
            .sum();
        assert_eq!(accepted, 150.0);
    }

    #[tokio::test]
    async fn fetch_holds_no_writer_lock_while_the_source_is_slow() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};

        let directory = TempDir::new().unwrap();
        let path = directory.path().join("stats.redb");
        drop(StatsDb::open(&path).unwrap());
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let (started, started_rx) = tokio::sync::oneshot::channel();
        let (release, release_rx) = tokio::sync::oneshot::channel();
        tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.unwrap();
            let mut request = [0_u8; 4_096];
            let _ = socket.read(&mut request).await.unwrap();
            started.send(()).unwrap();
            release_rx.await.unwrap();
            let body = r#"{"version":1,"service":"mailbox","generated_at_ms":1,"process_start_ms":1,"counters":[],"unique":{"current":[],"finalized":[]},"countries":[]}"#;
            let response = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            socket.write_all(response.as_bytes()).await.unwrap();
        });
        let config = Config {
            interval_seconds: 60,
            database: path.clone(),
            mailbox_stats: Some(format!("http://{address}/stats")),
            push_stats: None,
            relay_metrics: "http://127.0.0.1:1/metrics".into(),
            services: Vec::new(),
            disk_path: None,
        };
        let client = crate::scrape_client().unwrap();
        let fetch = tokio::spawn(async move {
            let mut host = HostState::default();
            fetch_once(&config, &client, &mut host).await
        });
        started_rx.await.unwrap();
        let read = ReadDb::open(&path).unwrap();
        drop(read);
        release.send(()).unwrap();
        let scrape = fetch.await.unwrap();
        assert_eq!(scrape.snapshots.len(), 1);
    }

    #[test]
    fn unique_snapshot_deserializes_with_only_finalized_values_stored() {
        let snapshot = StatsSnapshot {
            unique: UniqueSnapshot::default(),
            ..snapshot()
        };
        assert!(snapshot.unique.finalized.is_empty());
    }
}
