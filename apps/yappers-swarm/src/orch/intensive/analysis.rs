//! The intensive run's detectors, pure functions over what the run recorded
//! (`IntensiveRecords`, the main and life ledgers, the bots' logs), so each
//! is unit-tested on fixtures:
//!
//! - **memory**: per process lifetime after warm-up, a least-squares fit of
//!   resident memory (and handles or fds, and threads) over time; a leak is
//!   a fitted growth over the hourly threshold with enough total growth,
//!   span and fit quality; a spike is one sample far above the device's
//!   median;
//! - **disk**: the database's growth per item the device received or sent
//!   between the first sample after warm-up and the last, against a bound
//!   and the fleet median, and the fragmented share at the end;
//! - **slowdown**: send to first seen latency, and command latency, per
//!   window; calm samples only (outside waves and a minute after them), the
//!   last third against the first third after warm-up;
//! - **hangs**: commands outstanding past their bound, command timeouts and
//!   hung processes;
//! - **loss** and **corruption**: the end verification's and the life
//!   oracle's findings by category, beside the intensive step's own
//!   integrity checks;
//! - **recovery**: per wave, how long after it ended the last item sent
//!   during it reached its last online recipient, and the voice link reports
//!   that overlapped it, with the rule that bitrate does not drop on jitter
//!   alone.

use std::collections::{BTreeMap, BTreeSet};

use serde::Serialize;

use crate::{config::intensive::Thresholds, orch::verify::Finding};

const MIB: f64 = 1024.0 * 1024.0;
const HOUR_MS: f64 = 3_600_000.0;
/// `hub_audio::INITIAL_BITRATE_BPS`: where a link's encoder starts.
pub const START_BITRATE_BPS: u64 = 32_000;
/// After a wave ends its trouble may linger this long before a sample
/// counts as calm again.
const CALM_AFTER_WAVE_MS: u64 = 60_000;
/// The first minutes of every process lifetime stay out of its leak fit.
pub const LIFETIME_WARMUP_MS: u64 = 600_000;

pub fn finding(
    category: &str,
    hard: bool,
    device: Option<&str>,
    item: Option<&str>,
    detail: String,
) -> Finding {
    Finding {
        category: category.to_owned(),
        hard,
        device: device.map(str::to_owned),
        account: None,
        item: item.map(str::to_owned),
        detail,
    }
}

/// `t+12m05s` into the activity window.
#[must_use]
pub fn at(start: u64, ms: u64) -> String {
    let offset = ms.saturating_sub(start) / 1_000;
    format!("t+{}m{:02}s", offset / 60, offset % 60)
}

/// One process sample (bot-reported, or the local sampler's).
#[derive(Clone, Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProcSample {
    pub at: u64,
    pub device: String,
    pub pid: u64,
    pub rss: Option<u64>,
    pub private: Option<u64>,
    pub handles: Option<u64>,
    pub threads: Option<u64>,
}

/// One `store_stats` sample.
#[derive(Clone, Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct StoreSample {
    pub at: u64,
    pub device: String,
    pub total: u64,
    pub redb: u64,
    pub blobs: u64,
    pub stored: u64,
    pub fragmented: u64,
    pub table_ms: u64,
    /// The app's own memory components (`perf_stats`) and the store's page
    /// cache, read with the store sizes: what a leak finding names as growing.
    pub components: BTreeMap<String, u64>,
}

/// A least-squares line through `points`: slope (y per x) and R^2.
#[must_use]
pub fn fit(points: &[(f64, f64)]) -> Option<(f64, f64)> {
    if points.len() < 3 {
        return None;
    }
    #[allow(clippy::cast_precision_loss)]
    let n = points.len() as f64;
    let mean_x = points.iter().map(|p| p.0).sum::<f64>() / n;
    let mean_y = points.iter().map(|p| p.1).sum::<f64>() / n;
    let sxx: f64 = points.iter().map(|p| (p.0 - mean_x).powi(2)).sum();
    let sxy: f64 = points.iter().map(|p| (p.0 - mean_x) * (p.1 - mean_y)).sum();
    let syy: f64 = points.iter().map(|p| (p.1 - mean_y).powi(2)).sum();
    if sxx <= 0.0 {
        return None;
    }
    let slope = sxy / sxx;
    let r2 = if syy <= 0.0 {
        0.0
    } else {
        (sxy * sxy) / (sxx * syy)
    };
    Some((slope, r2))
}

/// One device process lifetime's fitted trend.
#[derive(Clone, Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MemoryRow {
    pub device: String,
    pub pid: u64,
    pub from: u64,
    pub to: u64,
    pub samples: usize,
    pub first_rss_mib: f64,
    pub last_rss_mib: f64,
    pub peak_rss_mib: f64,
    pub rss_mib_per_hour: f64,
    pub rss_r2: f64,
    pub handles_per_hour: Option<f64>,
    pub threads_per_hour: Option<f64>,
    pub last_handles: Option<u64>,
    pub last_threads: Option<u64>,
}

#[allow(clippy::cast_precision_loss)]
fn per_hour(points: &[(u64, u64)]) -> Option<(f64, f64)> {
    let start = points.first()?.0;
    let fitted: Vec<(f64, f64)> = points
        .iter()
        .map(|(at, value)| ((at - start) as f64 / HOUR_MS, *value as f64))
        .collect();
    fit(&fitted)
}

fn median(values: &mut [f64]) -> f64 {
    if values.is_empty() {
        return 0.0;
    }
    values.sort_by(f64::total_cmp);
    values[values.len() / 2]
}

/// The memory detector over every sample taken after `warmup_end`.
#[must_use]
#[allow(clippy::cast_precision_loss)]
pub fn memory(
    samples: &[ProcSample],
    warmup_end: u64,
    start: u64,
    limits: &Thresholds,
) -> (Vec<MemoryRow>, Vec<Finding>) {
    let mut lifetimes: BTreeMap<(String, u64), Vec<&ProcSample>> = BTreeMap::new();
    for sample in samples.iter().filter(|sample| sample.rss.is_some()) {
        lifetimes
            .entry((sample.device.clone(), sample.pid))
            .or_default()
            .push(sample);
    }
    let mut rows = Vec::new();
    let mut findings = Vec::new();
    for ((device, pid), mut series) in lifetimes {
        series.sort_by_key(|sample| sample.at);
        let rss_all: Vec<f64> = series
            .iter()
            .filter_map(|sample| sample.rss)
            .map(|rss| rss as f64 / MIB)
            .collect();
        // Spikes over the whole lifetime (warm-up included).
        let typical = median(&mut rss_all.clone());
        for sample in &series {
            let rss = sample.rss.unwrap_or(0) as f64 / MIB;
            if typical > 0.0
                && rss > typical * limits.spike_factor
                && rss - typical > limits.spike_min_mib
            {
                findings.push(finding(
                    "intensive_memory_spike",
                    false,
                    Some(&device),
                    None,
                    format!(
                        "RSS {rss:.0} MiB at {} against a median of {typical:.0} MiB (pid {pid}); \
                         look at intensive/proc.csv and the bot log around then",
                        at(start, sample.at)
                    ),
                ));
                break;
            }
        }
        // Each process warms up again after a restart: its caches and views
        // fill for a while, which is not a leak.
        let born = series.first().map_or(0, |sample| sample.at);
        let steady_from = warmup_end.max(born + LIFETIME_WARMUP_MS);
        let steady: Vec<&&ProcSample> = series
            .iter()
            .filter(|sample| sample.at >= steady_from)
            .collect();
        let (Some(first), Some(last)) = (steady.first(), steady.last()) else {
            continue;
        };
        let rss: Vec<(u64, u64)> = steady
            .iter()
            .filter_map(|sample| sample.rss.map(|rss| (sample.at, rss)))
            .collect();
        let handles: Vec<(u64, u64)> = steady
            .iter()
            .filter_map(|sample| sample.handles.map(|value| (sample.at, value)))
            .collect();
        let threads: Vec<(u64, u64)> = steady
            .iter()
            .filter_map(|sample| sample.threads.map(|value| (sample.at, value)))
            .collect();
        let Some((slope, r2)) = per_hour(&rss) else {
            continue;
        };
        let span_ms = last.at - first.at;
        let row = MemoryRow {
            device: device.clone(),
            pid,
            from: first.at,
            to: last.at,
            samples: steady.len(),
            first_rss_mib: first.rss.unwrap_or(0) as f64 / MIB,
            last_rss_mib: last.rss.unwrap_or(0) as f64 / MIB,
            peak_rss_mib: rss_all.iter().copied().fold(0.0, f64::max),
            rss_mib_per_hour: slope / MIB,
            rss_r2: r2,
            handles_per_hour: per_hour(&handles).map(|(slope, _)| slope),
            threads_per_hour: per_hour(&threads).map(|(slope, _)| slope),
            last_handles: last.handles,
            last_threads: last.threads,
        };
        let long_enough = span_ms >= limits.leak_min_span_s * 1_000;
        let growth = row.rss_mib_per_hour * span_ms as f64 / HOUR_MS;
        if long_enough
            && row.rss_mib_per_hour > limits.leak_mib_per_hour
            && growth > limits.leak_min_growth_mib
            && r2 >= limits.leak_min_r2
        {
            findings.push(finding(
                "intensive_memory_leak",
                true,
                Some(&device),
                None,
                format!(
                    "RSS grew {:.0} MiB/h (R^2 {r2:.2}, {growth:.0} MiB) from {} to {} on pid {pid}, \
                     {:.0} -> {:.0} MiB; look at intensive/proc.csv, then run the bot with \
                     --features mem-profile and read perf_stats' heap sites",
                    row.rss_mib_per_hour,
                    at(start, first.at),
                    at(start, last.at),
                    row.first_rss_mib,
                    row.last_rss_mib
                ),
            ));
        }
        // A step up that then stays flat is a pool's high-water mark (a voice
        // session's threads), not a leak: the count must also still grow over
        // the last half of the span.
        let half = first.at + span_ms / 2;
        let late = |series: &[(u64, u64)]| -> Option<f64> {
            let tail: Vec<(u64, u64)> = series
                .iter()
                .copied()
                .filter(|(at, _)| *at >= half)
                .collect();
            per_hour(&tail).map(|(slope, _)| slope)
        };
        // Besides the rate, a leak must have added this many in the span.
        for (name, slope, late_slope, limit, least) in [
            (
                "handles",
                row.handles_per_hour,
                late(&handles),
                limits.handles_per_hour,
                100.0,
            ),
            (
                "threads",
                row.threads_per_hour,
                late(&threads),
                limits.threads_per_hour,
                10.0,
            ),
        ] {
            if long_enough
                && late_slope.is_some_and(|late| late > limit)
                && slope
                    .is_some_and(|slope| slope > limit && slope * span_ms as f64 / HOUR_MS > least)
            {
                findings.push(finding(
                    "intensive_resource_leak",
                    true,
                    Some(&device),
                    None,
                    format!(
                        "{name} grew {:.0}/h from {} to {} on pid {pid} (last {}); look at \
                         intensive/proc.csv",
                        slope.unwrap_or_default(),
                        at(start, first.at),
                        at(start, last.at),
                        if name == "handles" {
                            row.last_handles
                        } else {
                            row.last_threads
                        }
                        .unwrap_or_default()
                    ),
                ));
            }
        }
        rows.push(row);
    }
    (rows, findings)
}

/// One device's store growth.
#[derive(Clone, Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DiskRow {
    pub device: String,
    pub from: u64,
    pub to: u64,
    pub redb_start: u64,
    pub redb_end: u64,
    pub blobs_end: u64,
    pub items: u64,
    pub bytes_per_item: Option<f64>,
    pub fragmented_share: f64,
}

/// The disk detector. `items(device, from, to)` counts the items the device
/// received or sent in that span.
#[must_use]
#[allow(clippy::cast_precision_loss)]
pub fn disk(
    samples: &[StoreSample],
    warmup_end: u64,
    start: u64,
    limits: &Thresholds,
    items: impl Fn(&str, u64, u64) -> u64,
) -> (Vec<DiskRow>, Vec<Finding>) {
    let mut by_device: BTreeMap<&str, Vec<&StoreSample>> = BTreeMap::new();
    for sample in samples {
        by_device.entry(&sample.device).or_default().push(sample);
    }
    let mut rows = Vec::new();
    for (device, mut series) in by_device {
        series.sort_by_key(|sample| sample.at);
        let first = series
            .iter()
            .find(|sample| sample.at >= warmup_end)
            .or(series.first());
        let (Some(first), Some(last)) = (first, series.last()) else {
            continue;
        };
        let count = items(device, first.at, last.at);
        let growth = last.redb.saturating_sub(first.redb);
        rows.push(DiskRow {
            device: device.to_owned(),
            from: first.at,
            to: last.at,
            redb_start: first.redb,
            redb_end: last.redb,
            blobs_end: last.blobs,
            items: count,
            bytes_per_item: (count >= 20).then(|| growth as f64 / count as f64),
            fragmented_share: if last.stored + last.fragmented == 0 {
                0.0
            } else {
                last.fragmented as f64 / (last.stored + last.fragmented) as f64
            },
        });
    }
    let mut per_item: Vec<f64> = rows.iter().filter_map(|row| row.bytes_per_item).collect();
    let typical = median(&mut per_item);
    let mut findings = Vec::new();
    for row in &rows {
        if let Some(bytes) = row.bytes_per_item
            && bytes > limits.store_bytes_per_item
        {
            let outlier = typical > 0.0 && bytes > typical * limits.store_outlier_factor;
            findings.push(finding(
                "intensive_store_bloat",
                outlier,
                Some(&row.device),
                None,
                format!(
                    "the database grew {:.0} KiB per item ({} items, {:.1} -> {:.1} MiB) from {} \
                     to {}; fleet median {:.0} KiB per item; look at intensive/store.csv and \
                     store_stats' tables",
                    bytes / 1024.0,
                    row.items,
                    row.redb_start as f64 / MIB,
                    row.redb_end as f64 / MIB,
                    at(start, row.from),
                    at(start, row.to),
                    typical / 1024.0
                ),
            ));
        }
        if row.fragmented_share > 0.5 && row.redb_end as f64 > 32.0 * MIB {
            findings.push(finding(
                "intensive_store_fragmented",
                false,
                Some(&row.device),
                None,
                format!(
                    "{:.0}% of the database is fragmented at {}; look at store_stats' tables",
                    row.fragmented_share * 100.0,
                    at(start, row.to)
                ),
            ));
        }
    }
    (rows, findings)
}

/// A delivery to account for: the item, when it was sent, and the devices
/// that must show it.
#[derive(Clone, Debug, Default)]
pub struct Delivery {
    pub nonce: String,
    pub sent_at: u64,
    pub recipients: Vec<String>,
    /// End of this reader's access, when the Life ledger confirms a leave or removal.
    pub departed_at: BTreeMap<String, u64>,
}

/// A wave as it ran.
#[derive(Clone, Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WaveSpan {
    pub id: String,
    pub kind: String,
    pub start: u64,
    pub end: u64,
    pub calm_end: u64,
    pub jitter_only: bool,
    pub devices: Vec<String>,
}

fn in_wave(waves: &[WaveSpan], at: u64) -> bool {
    waves
        .iter()
        .any(|wave| at >= wave.start && at <= wave.end + CALM_AFTER_WAVE_MS)
}

fn percentile(values: &mut [u64], share: f64) -> u64 {
    if values.is_empty() {
        return 0;
    }
    values.sort_unstable();
    #[allow(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        clippy::cast_precision_loss
    )]
    let index = ((values.len() - 1) as f64 * share).round() as usize;
    values[index.min(values.len() - 1)]
}

/// One window's latency figures.
#[derive(Clone, Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WindowRow {
    pub window: usize,
    pub from: u64,
    pub samples: usize,
    pub calm_samples: usize,
    pub p50_ms: u64,
    pub p95_ms: u64,
    pub max_ms: u64,
    pub calm_p95_ms: u64,
}

/// `(at, value)` samples into windows of `window_ms` from `start`.
#[must_use]
pub fn windows(
    samples: &[(u64, u64)],
    waves: &[WaveSpan],
    start: u64,
    window_ms: u64,
) -> Vec<WindowRow> {
    let mut grouped: BTreeMap<usize, (Vec<u64>, Vec<u64>)> = BTreeMap::new();
    for (at, value) in samples {
        let index = usize::try_from(at.saturating_sub(start) / window_ms.max(1)).unwrap_or(0);
        let entry = grouped.entry(index).or_default();
        entry.0.push(*value);
        if !in_wave(waves, *at) {
            entry.1.push(*value);
        }
    }
    grouped
        .into_iter()
        .map(|(window, (mut all, mut calm))| WindowRow {
            window,
            from: start + window as u64 * window_ms,
            samples: all.len(),
            calm_samples: calm.len(),
            p50_ms: percentile(&mut all, 0.5),
            p95_ms: percentile(&mut all, 0.95),
            max_ms: all.iter().copied().max().unwrap_or(0),
            calm_p95_ms: percentile(&mut calm, 0.95),
        })
        .collect()
}

/// The calm samples' p95 in the first and last third after warm-up, and
/// whether the last is worse beyond the margin (`None` with too few
/// samples to judge).
#[must_use]
pub fn degradation(
    samples: &[(u64, u64)],
    waves: &[WaveSpan],
    warmup_end: u64,
    end: u64,
    limits: &Thresholds,
) -> Option<(u64, u64, bool)> {
    let span = end.saturating_sub(warmup_end);
    if span == 0 {
        return None;
    }
    let calm = |from: u64, to: u64| -> Vec<u64> {
        samples
            .iter()
            .filter(|(at, _)| *at >= from && *at < to && !in_wave(waves, *at))
            .map(|(_, value)| *value)
            .collect()
    };
    let mut early = calm(warmup_end, warmup_end + span / 3);
    let mut late = calm(end - span / 3, end + 1);
    if early.len() < 20 || late.len() < 20 {
        return None;
    }
    let early_p95 = percentile(&mut early, 0.95);
    let late_p95 = percentile(&mut late, 0.95);
    #[allow(
        clippy::cast_precision_loss,
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss
    )]
    let worse = late_p95 as f64 > early_p95 as f64 * limits.slowdown_factor
        && late_p95.saturating_sub(early_p95) >= limits.slowdown_min_ms;
    Some((early_p95, late_p95, worse))
}

/// Send to first seen latency samples `(sent_at, latency)`, for recipients
/// online when it was sent and when it was seen.
#[must_use]
pub fn latencies(
    deliveries: &[Delivery],
    seen: &BTreeMap<(String, String), u64>,
    online_at: impl Fn(&str, u64) -> bool,
) -> Vec<(u64, u64)> {
    let mut out = Vec::new();
    for delivery in deliveries {
        for device in &delivery.recipients {
            if let Some(at) = seen.get(&(device.clone(), delivery.nonce.clone()))
                && *at >= delivery.sent_at
                && online_at(device, delivery.sent_at)
                && online_at(device, *at)
            {
                out.push((delivery.sent_at, at - delivery.sent_at));
            }
        }
    }
    out
}

/// One wave's recovery.
#[derive(Clone, Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RecoveryRow {
    pub wave: String,
    pub kind: String,
    pub items: usize,
    pub pairs: usize,
    pub delivered_in_wave: usize,
    pub drain_ms: Option<u64>,
    pub undelivered: usize,
    pub voice: VoiceWave,
}

/// The voice link reports that overlapped a wave.
#[derive(Clone, Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct VoiceWave {
    pub reports: usize,
    pub received: u64,
    pub lost: u64,
    pub late: u64,
    pub loss_pct: f64,
    pub max_jitter_ms: u64,
    pub min_bitrate_bps: Option<u64>,
    pub plc_frames: u64,
    pub fec_frames: u64,
    pub red: usize,
}

/// One `media: link report` line from a bot log.
#[derive(Clone, Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LinkReport {
    pub device: String,
    /// When the link ended (the log line's time, on this machine's clock).
    pub at: u64,
    pub duration_ms: u64,
    pub end: String,
    pub path: String,
    pub received: u64,
    pub lost: u64,
    pub late: u64,
    pub max_jitter_ms: u64,
    pub min_bitrate_bps: u64,
    pub bitrate_bps: u64,
    pub send_pressure_drops: u64,
    pub plc_frames: u64,
    pub fec_frames: u64,
    pub red: bool,
}

impl LinkReport {
    fn from(&self) -> u64 {
        self.at.saturating_sub(self.duration_ms)
    }

    fn overlaps(&self, from: u64, to: u64) -> bool {
        self.from() <= to && self.at >= from
    }
}

/// Days since 1970-01-01 of a civil date (Howard Hinnant's algorithm).
fn days_from_civil(year: i64, month: i64, day: i64) -> i64 {
    let year = if month <= 2 { year - 1 } else { year };
    let era = year.div_euclid(400);
    let yoe = year - era * 400;
    let doy = (153 * (month + if month > 2 { -3 } else { 9 }) + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

/// The epoch ms of a tracing line's leading `2026-12-04T10:11:12.123456Z`.
#[must_use]
pub fn line_time_ms(line: &str) -> Option<u64> {
    let stamp = line.split_whitespace().next()?;
    let stamp = stamp.strip_suffix('Z')?;
    let (date, time) = stamp.split_once('T')?;
    let mut date = date.split('-').map(str::parse::<i64>);
    let (year, month, day) = (date.next()?.ok()?, date.next()?.ok()?, date.next()?.ok()?);
    let (clock, fraction) = time.split_once('.').unwrap_or((time, "0"));
    let mut clock = clock.split(':').map(str::parse::<i64>);
    let (hour, minute, second) = (
        clock.next()?.ok()?,
        clock.next()?.ok()?,
        clock.next()?.ok()?,
    );
    let millis: i64 = format!("{fraction:0<3}").get(..3)?.parse().ok()?;
    let seconds = days_from_civil(year, month, day) * 86_400 + hour * 3_600 + minute * 60 + second;
    u64::try_from(seconds * 1_000 + millis).ok()
}

/// The link reports in one bot log's text; `offset` is the bot clock minus
/// this machine's.
#[must_use]
pub fn link_reports(device: &str, text: &str, offset: i64) -> Vec<LinkReport> {
    text.lines()
        .filter(|line| line.contains("media: link report"))
        .filter_map(|line| {
            let at = line_time_ms(line)?;
            let mut fields: BTreeMap<&str, &str> = BTreeMap::new();
            for token in line.split_whitespace() {
                if let Some((key, value)) = token.split_once('=') {
                    fields.insert(key, value.trim_matches('"'));
                }
            }
            let number = |key: &str| {
                fields
                    .get(key)
                    .and_then(|value| value.parse::<u64>().ok())
                    .unwrap_or(0)
            };
            Some(LinkReport {
                device: device.to_owned(),
                at: u64::try_from(i64::try_from(at).ok()? - offset).ok()?,
                duration_ms: number("duration_ms"),
                end: fields.get("end").copied().unwrap_or_default().to_owned(),
                path: fields.get("path").copied().unwrap_or_default().to_owned(),
                received: number("received_frames"),
                lost: number("lost_frames"),
                late: number("late_frames"),
                max_jitter_ms: number("max_jitter_ms"),
                min_bitrate_bps: number("min_bitrate_bps"),
                bitrate_bps: number("bitrate_bps"),
                send_pressure_drops: number("send_pressure_drops"),
                plc_frames: number("plc_frames"),
                fec_frames: number("fec_frames"),
                red: fields.get("red") == Some(&"true"),
            })
        })
        .collect()
}

fn voice_wave(reports: &[LinkReport], from: u64, to: u64) -> VoiceWave {
    let mut wave = VoiceWave::default();
    for report in reports.iter().filter(|report| report.overlaps(from, to)) {
        wave.reports += 1;
        wave.received += report.received;
        wave.lost += report.lost;
        wave.late += report.late;
        wave.max_jitter_ms = wave.max_jitter_ms.max(report.max_jitter_ms);
        wave.min_bitrate_bps = Some(wave.min_bitrate_bps.map_or(report.min_bitrate_bps, |min| {
            min.min(report.min_bitrate_bps)
        }));
        wave.plc_frames += report.plc_frames;
        wave.fec_frames += report.fec_frames;
        wave.red += usize::from(report.red);
    }
    #[allow(clippy::cast_precision_loss)]
    if wave.received + wave.lost > 0 {
        wave.loss_pct = wave.lost as f64 * 100.0 / (wave.received + wave.lost) as f64;
    }
    wave
}

/// The recovery detector over every wave.
#[must_use]
#[allow(clippy::too_many_arguments)]
pub fn recovery(
    waves: &[WaveSpan],
    deliveries: &[Delivery],
    seen: &BTreeMap<(String, String), u64>,
    online_at: impl Fn(&str, u64) -> bool,
    reports: &[LinkReport],
    run_end: u64,
    start: u64,
    limits: &Thresholds,
) -> (Vec<RecoveryRow>, Vec<Finding>) {
    let mut rows = Vec::new();
    let mut findings = Vec::new();
    for wave in waves {
        let mut row = RecoveryRow {
            wave: wave.id.clone(),
            kind: wave.kind.clone(),
            voice: voice_wave(reports, wave.start, wave.end),
            ..RecoveryRow::default()
        };
        let bound = wave.end + limits.recovery_s * 1_000;
        let mut drain = 0_u64;
        let mut late_pairs = Vec::new();
        for delivery in deliveries
            .iter()
            .filter(|delivery| delivery.sent_at >= wave.start && delivery.sent_at <= wave.end)
        {
            row.items += 1;
            for device in &delivery.recipients {
                // Only recipients up from the wave's end through the bound:
                // an offline device's catch-up is the churn's business.
                if !online_at(device, wave.end) || !online_at(device, bound.min(run_end)) {
                    continue;
                }
                let arrival = seen.get(&(device.clone(), delivery.nonce.clone()));
                // A departed member cannot catch up after leaving. Keep observed
                // deliveries and failures already overdue before the departure.
                if arrival.is_none()
                    && delivery.departed_at.get(device).is_some_and(|left| {
                        delivery.sent_at <= *left && *left <= bound.min(run_end)
                    })
                {
                    continue;
                }
                row.pairs += 1;
                match arrival {
                    Some(at) if *at <= wave.end => row.delivered_in_wave += 1,
                    Some(at) => {
                        drain = drain.max(at - wave.end);
                        if *at > bound {
                            late_pairs.push((device.clone(), delivery.nonce.clone(), *at));
                        }
                    }
                    None => {
                        row.undelivered += 1;
                        late_pairs.push((device.clone(), delivery.nonce.clone(), 0));
                    }
                }
            }
        }
        row.drain_ms = (row.pairs > 0).then_some(drain);
        if let Some((device, nonce, seen_at)) = late_pairs.first() {
            findings.push(finding(
                "intensive_slow_recovery",
                true,
                Some(device),
                Some(nonce),
                format!(
                    "wave {} ({}, {}..{}): {} of {} deliveries sent during it reached an online \
                     device later than {} s after it ended or never (first: {nonce} on {device}{}); \
                     look at intensive/waves.json, seen.json and the device's bot log",
                    wave.id,
                    wave.kind,
                    at(start, wave.start),
                    at(start, wave.end),
                    late_pairs.len(),
                    row.pairs,
                    limits.recovery_s,
                    if *seen_at == 0 {
                        ", never seen".to_owned()
                    } else {
                        format!(", seen at {}", at(start, *seen_at))
                    }
                ),
            ));
        }
        rows.push(row);
    }
    findings.extend(jitter_bitrate(reports, waves, start));
    (rows, findings)
}

/// "Bitrate must not drop on jitter alone": a link report whose call
/// overlapped no wave with loss, a cap or flaps, with no loss and no send
/// pressure on it or any report overlapping it, must keep its encoder at or
/// above the start bitrate.
#[must_use]
pub fn jitter_bitrate(reports: &[LinkReport], waves: &[WaveSpan], start: u64) -> Vec<Finding> {
    let lossy = |from: u64, to: u64| {
        waves.iter().any(|wave| {
            !wave.jitter_only
                && !matches!(wave.kind.as_str(), "clock_skew" | "latency")
                && wave.start <= to
                && wave.end + CALM_AFTER_WAVE_MS >= from
        })
    };
    let mut findings = Vec::new();
    for report in reports {
        if report.received == 0 || report.min_bitrate_bps == 0 {
            continue;
        }
        let (from, to) = (report.from(), report.at);
        if lossy(from, to) {
            continue;
        }
        let clean = reports
            .iter()
            .filter(|other| other.overlaps(from, to))
            .all(|other| other.lost == 0 && other.send_pressure_drops == 0);
        if clean && report.min_bitrate_bps < START_BITRATE_BPS {
            findings.push(finding(
                "intensive_bitrate_dropped_on_jitter",
                true,
                Some(&report.device),
                None,
                format!(
                    "a voice link {}..{} went down to {} bps with no loss and no send pressure \
                     anywhere in the call (jitter {} ms, late {}); look at the device's bot log \
                     `media: link report` and hub-audio's bitrate controller",
                    at(start, from),
                    at(start, to),
                    report.min_bitrate_bps,
                    report.max_jitter_ms,
                    report.late
                ),
            ));
        }
    }
    findings
}

/// One detector's verdict.
#[derive(Clone, Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Verdict {
    pub detector: String,
    /// `PASS`, `WARN` (soft findings only) or `FAIL` (a hard one), or
    /// `NOT MEASURED` when it had nothing to read.
    pub verdict: String,
    pub summary: String,
    pub hard: usize,
    pub soft: usize,
}

#[must_use]
pub fn verdict(detector: &str, findings: &[Finding], measured: bool, summary: String) -> Verdict {
    let hard = findings.iter().filter(|finding| finding.hard).count();
    let soft = findings.len() - hard;
    Verdict {
        detector: detector.to_owned(),
        verdict: if hard > 0 {
            "FAIL"
        } else if !measured {
            "NOT MEASURED"
        } else if soft > 0 {
            "WARN"
        } else {
            "PASS"
        }
        .to_owned(),
        summary,
        hard,
        soft,
    }
}

/// Which detector one of the run's other findings belongs to, by category.
#[must_use]
pub fn bucket(category: &str) -> Option<&'static str> {
    if category.contains("duplicate")
        || category.ends_with("_missing")
        || category.contains("absent")
        || category == "order_mismatch"
        || category == "life_message_missing"
        || category == "life_link_not_delivered"
        || category == "edit_not_applied"
        || category == "propagation_unfinished"
        || category.starts_with("catch_up_")
    {
        Some("loss")
    } else if category.contains("hash_mismatch")
        || category == "file_content"
        || category == "text_mismatch"
        || category == "unknown_item"
        || category == "startup_failed"
        || category.ends_with("_mismatch")
    {
        Some("corruption")
    } else if matches!(category, "hung" | "life_voice_stuck" | "crash" | "panic") {
        Some("hangs")
    } else {
        None
    }
}

/// The deliveries' items never seen anywhere they were due by the end.
#[must_use]
pub fn never_seen(
    deliveries: &[Delivery],
    seen: &BTreeMap<(String, String), u64>,
) -> BTreeSet<(String, String)> {
    let mut missing = BTreeSet::new();
    for delivery in deliveries {
        for device in &delivery.recipients {
            if !seen.contains_key(&(device.clone(), delivery.nonce.clone()))
                && delivery
                    .departed_at
                    .get(device)
                    .is_none_or(|left| *left < delivery.sent_at)
            {
                missing.insert((device.clone(), delivery.nonce.clone()));
            }
        }
    }
    missing
}

#[cfg(test)]
mod tests {
    use super::*;

    fn limits() -> Thresholds {
        Thresholds::default()
    }

    #[test]
    fn a_straight_line_fits_with_its_slope_and_full_r2() {
        let points: Vec<(f64, f64)> = (0..10)
            .map(|x| (f64::from(x), 3.0 * f64::from(x) + 1.0))
            .collect();
        let (slope, r2) = fit(&points).unwrap();
        assert!((slope - 3.0).abs() < 1e-9);
        assert!((r2 - 1.0).abs() < 1e-9);
        assert!(fit(&points[..2]).is_none());
    }

    fn series(device: &str, pid: u64, mib_per_min: f64, minutes: u64) -> Vec<ProcSample> {
        (0..=minutes)
            .map(|minute| ProcSample {
                at: minute * 60_000,
                device: device.to_owned(),
                pid,
                #[allow(
                    clippy::cast_possible_truncation,
                    clippy::cast_sign_loss,
                    clippy::cast_precision_loss
                )]
                rss: Some(((200.0 + mib_per_min * minute as f64) * MIB) as u64),
                handles: Some(400 + minute * 10),
                threads: Some(40),
                ..ProcSample::default()
            })
            .collect()
    }

    #[test]
    fn steady_growth_is_a_leak_and_flat_memory_is_not() {
        let mut samples = series("leaky", 1, 2.0, 90); // 120 MiB/h, 600 handles/h
        samples.extend(series("flat", 2, 0.0, 90).into_iter().map(|mut sample| {
            sample.handles = Some(400);
            sample
        }));
        let (rows, findings) = memory(&samples, 10 * 60_000, 0, &limits());
        assert_eq!(rows.len(), 2);
        let leak: Vec<_> = findings
            .iter()
            .filter(|f| f.category == "intensive_memory_leak")
            .collect();
        assert_eq!(leak.len(), 1);
        assert_eq!(leak[0].device.as_deref(), Some("leaky"));
        assert!(leak[0].hard && leak[0].detail.contains("t+10m00s"));
        assert!(
            findings
                .iter()
                .any(|f| f.category == "intensive_resource_leak" && f.detail.starts_with("handles"))
        );
        assert!(!findings.iter().any(|f| f.device.as_deref() == Some("flat")));
    }

    #[test]
    fn a_restart_starts_a_new_lifetime_and_a_short_one_is_not_judged() {
        let mut samples = series("dev", 1, 2.0, 15);
        samples.extend(series("dev", 2, 0.0, 60).into_iter().map(|mut s| {
            s.at += 16 * 60_000;
            s
        }));
        let (_, findings) = memory(&samples, 0, 0, &limits());
        assert!(
            !findings
                .iter()
                .any(|f| f.category == "intensive_memory_leak")
        );
    }

    #[test]
    fn a_fresh_process_warming_up_is_not_a_leak() {
        // 2026-12-05 two-hour run: restarted processes grew while their caches
        // filled, then levelled off.
        let samples: Vec<ProcSample> = (0..=60)
            .map(|minute: u64| ProcSample {
                at: 30 * 60_000 + minute * 60_000,
                device: "dev".to_owned(),
                pid: 7,
                rss: Some((100 + 6 * minute.min(9)) * 1024 * 1024),
                ..ProcSample::default()
            })
            .collect();
        let (_, findings) = memory(&samples, 0, 0, &limits());
        assert!(findings.is_empty(), "{findings:?}");
    }

    #[test]
    fn a_single_jump_is_a_spike() {
        let mut samples = series("dev", 1, 0.0, 30);
        samples[20].rss = Some(900 * 1024 * 1024);
        let (_, findings) = memory(&samples, 0, 0, &limits());
        assert!(
            findings
                .iter()
                .any(|f| f.category == "intensive_memory_spike" && !f.hard)
        );
    }

    #[test]
    fn store_growth_per_item_flags_the_outlier_hard() {
        let sample = |device: &str, at: u64, redb: u64| StoreSample {
            at,
            device: device.to_owned(),
            redb,
            stored: redb,
            ..StoreSample::default()
        };
        let samples = vec![
            sample("a", 0, 10 << 20),
            sample("a", 100, 11 << 20),
            sample("b", 0, 10 << 20),
            sample("b", 100, 11 << 20),
            sample("c", 0, 10 << 20),
            sample("c", 100, 110 << 20),
        ];
        let (rows, findings) = disk(&samples, 0, 0, &limits(), |_, _, _| 100);
        assert_eq!(rows.len(), 3);
        assert_eq!(findings.len(), 1);
        assert!(findings[0].hard && findings[0].device.as_deref() == Some("c"));
    }

    #[test]
    fn later_calm_windows_slower_than_early_ones_is_a_slowdown_and_waves_do_not_count() {
        let wave = WaveSpan {
            id: "w01".into(),
            kind: "latency".into(),
            start: 3_000_000,
            end: 3_300_000,
            calm_end: 3_600_000,
            ..WaveSpan::default()
        };
        let mut samples: Vec<(u64, u64)> = (0..100).map(|i| (1_000_000 + i * 1_000, 300)).collect();
        // Slow inside the wave only: not a slowdown.
        samples.extend((0..100).map(|i| (3_000_000 + i * 1_000, 9_000)));
        samples.extend((0..100).map(|i| (6_000_000 + i * 1_000, 400)));
        let waves = vec![wave];
        let (early, late, worse) =
            degradation(&samples, &waves, 600_000, 7_200_000, &limits()).unwrap();
        assert_eq!((early, late, worse), (300, 400, false));
        samples.extend((0..100).map(|i| (6_500_000 + i * 1_000, 5_000)));
        let (_, late, worse) =
            degradation(&samples, &waves, 600_000, 7_200_000, &limits()).unwrap();
        assert!(worse && late == 5_000);
        let rows = windows(&samples, &waves, 0, 600_000);
        assert!(rows.iter().any(|row| row.calm_samples < row.samples));
    }

    #[test]
    fn recovery_requires_access_until_the_deadline_and_keeps_actual_arrivals() {
        let wave = WaveSpan {
            start: 1_000,
            end: 10_000,
            ..WaveSpan::default()
        };
        let mut delivery = Delivery {
            nonce: "63592c81a0e8".into(),
            sent_at: 2_000,
            recipients: vec!["a09-d1".into()],
            ..Delivery::default()
        };
        let judge = |item: &Delivery, seen: &BTreeMap<(String, String), u64>| {
            recovery(
                std::slice::from_ref(&wave),
                std::slice::from_ref(item),
                seen,
                |_, _| true,
                &[],
                1_000_000,
                0,
                &limits(),
            )
        };
        let mut seen = BTreeMap::new();
        assert_eq!(judge(&delivery, &seen).1.len(), 1);
        delivery.departed_at.insert("a09-d1".into(), 2_147);
        let (rows, findings) = judge(&delivery, &seen);
        assert_eq!(rows[0].pairs, 0);
        assert!(findings.is_empty());
        assert!(never_seen(std::slice::from_ref(&delivery), &seen).is_empty());
        seen.insert(("a09-d1".into(), delivery.nonce.clone()), 2_050);
        assert_eq!(judge(&delivery, &seen).0[0].delivered_in_wave, 1);
        delivery
            .departed_at
            .insert("a09-d1".into(), wave.end + limits().recovery_s * 1_000 + 1);
        assert_eq!(judge(&delivery, &BTreeMap::new()).1.len(), 1);
    }

    #[test]
    fn recovery_is_the_drain_after_the_wave_and_an_undelivered_item_fails() {
        let wave = WaveSpan {
            id: "w01".into(),
            kind: "link_flap".into(),
            start: 1_000,
            end: 10_000,
            calm_end: 400_000,
            ..WaveSpan::default()
        };
        let deliveries = vec![
            Delivery {
                nonce: "a".into(),
                sent_at: 2_000,
                recipients: vec!["d1".into(), "d2".into()],
                ..Delivery::default()
            },
            Delivery {
                nonce: "b".into(),
                sent_at: 5_000,
                recipients: vec!["d1".into()],
                ..Delivery::default()
            },
        ];
        let mut seen = BTreeMap::new();
        seen.insert(("d1".to_owned(), "a".to_owned()), 3_000);
        seen.insert(("d2".to_owned(), "a".to_owned()), 40_000);
        seen.insert(("d1".to_owned(), "b".to_owned()), 25_000);
        let (rows, findings) = recovery(
            std::slice::from_ref(&wave),
            &deliveries,
            &seen,
            |_, _| true,
            &[],
            1_000_000,
            0,
            &limits(),
        );
        assert_eq!(rows[0].pairs, 3);
        assert_eq!(rows[0].drain_ms, Some(30_000));
        assert!(findings.is_empty());
        seen.remove(&("d1".to_owned(), "b".to_owned()));
        let (rows, findings) = recovery(
            &[wave],
            &deliveries,
            &seen,
            |_, _| true,
            &[],
            1_000_000,
            0,
            &limits(),
        );
        assert_eq!(rows[0].undelivered, 1);
        assert_eq!(findings[0].category, "intensive_slow_recovery");
        assert_eq!(findings[0].device.as_deref(), Some("d1"));
    }

    #[test]
    fn link_report_lines_parse_with_their_time() {
        let line = "2026-12-04T10:00:05.250000Z  INFO ThreadId(07) hub_app::audio_runtime::voice_session: media: link report link=VoiceLinkId(3) end=Completed path=Direct duration_ms=5000 final_rtt_ms=40 sent_frames=250 send_pressure_drops=0 playout_frames=240 packet_frames=230 fec_frames=2 plc_frames=8 stretched_frames=1 accelerated_frames=0 concealed_ms=160 mean_delay_ms=60 max_delay_ms=90 min_bitrate_bps=24000 received_frames=240 lost_frames=0 late_frames=3 max_jitter_ms=180 max_queue_frames=6 max_target_ms=120 bitrate_bps=48000 fec=false red=true loss_hint_percent=0 media: link report";
        let at = line_time_ms(line).unwrap();
        assert_eq!(at % 86_400_000, 36_005_250);
        assert_eq!(at / 86_400_000, 20_791); // 2026-12-04
        let reports = link_reports("d1", line, 250);
        assert_eq!(reports.len(), 1);
        let report = &reports[0];
        assert_eq!(report.at, at - 250);
        assert_eq!(report.min_bitrate_bps, 24_000);
        assert!(report.red && report.late == 3 && report.max_jitter_ms == 180);
        // No loss anywhere and no lossy wave: dropping under the start fails.
        let findings = jitter_bitrate(&reports, &[], at - 10_000);
        assert_eq!(findings.len(), 1);
        assert_eq!(findings[0].category, "intensive_bitrate_dropped_on_jitter");
        // Inside a loss wave it is not judged.
        let loss = WaveSpan {
            kind: "loss".into(),
            start: at - 6_000,
            end: at,
            ..WaveSpan::default()
        };
        assert!(jitter_bitrate(&reports, &[loss], 0).is_empty());
    }

    #[test]
    fn verdicts_and_buckets() {
        assert_eq!(verdict("x", &[], true, String::new()).verdict, "PASS");
        assert_eq!(
            verdict("x", &[], false, String::new()).verdict,
            "NOT MEASURED"
        );
        let soft = finding("a", false, None, None, String::new());
        assert_eq!(
            verdict("x", std::slice::from_ref(&soft), true, String::new()).verdict,
            "WARN"
        );
        let hard = finding("a", true, None, None, String::new());
        assert_eq!(
            verdict("x", &[soft, hard], true, String::new()).verdict,
            "FAIL"
        );
        assert_eq!(bucket("dm_duplicate"), Some("loss"));
        assert_eq!(bucket("file_hash_mismatch"), Some("corruption"));
        assert_eq!(bucket("hung"), Some("hangs"));
        assert_eq!(bucket("life_action_failed"), None);
    }
}
