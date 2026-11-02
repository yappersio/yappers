//! The bloat report's "CPU, every angle" section, from the bots' own
//! readings ([`super::perf`]): the steady window, the idle window after it
//! (the phone-battery number), each process's start (a first start and a
//! restart apart), the send burst, the spike after a device returns or a
//! replacement joins, the product's CPU per message and per receiving
//! device (which a run with more members compares against), and the
//! presence tick's walk over the members.
//!
//! Every number is the product's CPU: the process's less what the harness
//! spent in it ([`PerfSample::harness_ms`]), in percent of one core over
//! the devices measured over the whole interval (the same process at both
//! readings). Paths nest and two are elapsed time across `.await`s
//! ([`WALL_PATHS`]), so a line's top paths leave those two out.

use std::{collections::BTreeMap, fmt::Write as _};

use serde::Serialize;
use serde_json::Value;

use super::perf::{PathRow, PerfSample, SpikeRecord, StartupRecord};

/// Paths that are elapsed time, not CPU, left out of the top paths.
pub const WALL_PATHS: [&str; 2] = ["gossip_forward", "account_sync_pass"];
/// The paths a line lists.
const TOP: usize = 3;
/// The time after a return the first-minute figure covers.
const FIRST_MINUTE_MS: u64 = 60_000;
/// A spike is over once every later interval stays under this multiple of
/// the steady product CPU plus [`SETTLE_FLOOR_PERCENT`].
const SETTLE_FACTOR: f64 = 1.5;
const SETTLE_FLOOR_PERCENT: f64 = 2.0;

/// The devices' CPU between two readings, the same process at both.
#[derive(Clone, Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Interval {
    pub devices: usize,
    /// Summed over the devices.
    pub wall_ms: u64,
    pub process_ms: u64,
    pub product_ms: u64,
    pub paths: BTreeMap<String, PathRow>,
    pub per_device: Vec<DeviceInterval>,
}

#[derive(Clone, Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DeviceInterval {
    pub device: String,
    pub wall_ms: u64,
    pub process_ms: u64,
    pub product_ms: u64,
}

#[allow(clippy::cast_precision_loss)]
fn percent(cpu_ms: u64, wall_ms: u64) -> Option<f64> {
    (wall_ms > 0).then(|| cpu_ms as f64 * 100.0 / wall_ms as f64)
}

impl DeviceInterval {
    #[must_use]
    pub fn product_percent(&self) -> Option<f64> {
        percent(self.product_ms, self.wall_ms)
    }

    #[must_use]
    pub fn process_percent(&self) -> Option<f64> {
        percent(self.process_ms, self.wall_ms)
    }
}

impl Interval {
    /// The product's mean CPU, in percent of one core.
    #[must_use]
    pub fn product_percent(&self) -> Option<f64> {
        percent(self.product_ms, self.wall_ms)
    }

    /// The product's CPU per device and minute.
    #[must_use]
    #[allow(clippy::cast_precision_loss)]
    pub fn product_ms_per_minute(&self) -> Option<f64> {
        (self.wall_ms > 0).then(|| self.product_ms as f64 * 60_000.0 / self.wall_ms as f64)
    }

    /// The median device's product CPU, in percent of one core.
    #[must_use]
    pub fn median_device_percent(&self) -> Option<f64> {
        let mut values: Vec<f64> = self
            .per_device
            .iter()
            .filter_map(DeviceInterval::product_percent)
            .collect();
        values.sort_by(f64::total_cmp);
        values.get(values.len() / 2).copied()
    }
}

/// The CPU from `start` to `end` of every device read at both by the same
/// process with its CPU time.
#[must_use]
pub fn interval(
    start: &BTreeMap<String, PerfSample>,
    end: &BTreeMap<String, PerfSample>,
) -> Interval {
    let mut total = Interval::default();
    for (device, after) in end {
        let Some(before) = start.get(device).filter(|before| before.pid == after.pid) else {
            continue;
        };
        let window = after.since(Some(before));
        let Some(process_ms) = window.cpu_ms else {
            continue;
        };
        let line = DeviceInterval {
            device: device.clone(),
            wall_ms: after.at.saturating_sub(before.at),
            process_ms,
            product_ms: process_ms.saturating_sub(window.harness_ms()),
        };
        total.devices += 1;
        total.wall_ms += line.wall_ms;
        total.process_ms += line.process_ms;
        total.product_ms += line.product_ms;
        add_paths(&mut total.paths, &window.paths);
        total.per_device.push(line);
    }
    total
}

fn add_paths(total: &mut BTreeMap<String, PathRow>, paths: &BTreeMap<String, PathRow>) {
    for (name, row) in paths {
        let line = total.entry(name.clone()).or_default();
        line.calls += row.calls;
        line.total_ns += row.total_ns;
        line.max_ns = line.max_ns.max(row.max_ns);
    }
}

/// The `TOP` paths with the most time, wall-time paths left out, with
/// their total milliseconds.
#[must_use]
#[allow(clippy::cast_precision_loss)]
pub fn top_paths(paths: &BTreeMap<String, PathRow>) -> Vec<(String, f64)> {
    let mut ranked: Vec<(String, f64)> = paths
        .iter()
        .filter(|(name, row)| row.calls > 0 && !WALL_PATHS.contains(&name.as_str()))
        .map(|(name, row)| (name.clone(), row.total_ns as f64 / 1e6))
        .collect();
    ranked.sort_by(|a, b| b.1.total_cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    ranked.truncate(TOP);
    ranked
}

/// What the starts of one kind cost on average.
#[derive(Clone, Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct StartupSummary {
    pub first_start: bool,
    pub starts: usize,
    pub wall_ms: f64,
    pub cpu_ms: Option<f64>,
    pub store_open_ms: f64,
    /// The process's CPU over its start's wall time, in percent of a core.
    pub percent: Option<f64>,
    pub top: Vec<(String, f64)>,
}

/// The starts of `records` that were first starts (or restarts), averaged;
/// `None` when there were none.
#[must_use]
#[allow(clippy::cast_precision_loss)]
pub fn startup_summary(
    records: &BTreeMap<String, StartupRecord>,
    first_start: bool,
) -> Option<StartupSummary> {
    let starts: Vec<&StartupRecord> = records
        .values()
        .filter(|record| record.row.first_start == first_start)
        .collect();
    if starts.is_empty() {
        return None;
    }
    let count = starts.len() as f64;
    let wall: u64 = starts.iter().map(|record| record.row.wall_ms).sum();
    let timed: Vec<(u64, u64)> = starts
        .iter()
        .filter_map(|record| Some((record.row.cpu_ms?, record.row.wall_ms)))
        .collect();
    let cpu: u64 = timed.iter().map(|(cpu, _)| cpu).sum();
    let timed_wall: u64 = timed.iter().map(|(_, wall)| wall).sum();
    let mut paths = BTreeMap::new();
    for record in &starts {
        add_paths(&mut paths, &record.row.paths);
    }
    Some(StartupSummary {
        first_start,
        starts: starts.len(),
        wall_ms: wall as f64 / count,
        cpu_ms: (!timed.is_empty()).then(|| cpu as f64 / timed.len() as f64),
        store_open_ms: starts
            .iter()
            .map(|record| record.row.store_open_ms)
            .sum::<u64>() as f64
            / count,
        percent: percent(cpu, timed_wall),
        top: top_paths(&paths),
    })
}

/// One return or join as its readings show it.
#[derive(Clone, Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SpikeSummary {
    pub kind: String,
    pub device: String,
    pub away_ms: u64,
    /// The product's CPU over the first minute of readings.
    pub first_minute_percent: Option<f64>,
    /// The highest product CPU between two readings.
    pub peak_percent: Option<f64>,
    /// From the return to the end of the last interval above the steady
    /// threshold; `None` when the readings ended still above it.
    pub settle_ms: Option<u64>,
    pub top: Vec<(String, f64)>,
}

/// The product's CPU between two readings of one process, in percent of a
/// core.
fn step_percent(before: &PerfSample, after: &PerfSample) -> Option<f64> {
    let window = after.since(Some(before));
    let cpu = window.cpu_ms?;
    percent(
        cpu.saturating_sub(window.harness_ms()),
        after.at.saturating_sub(before.at),
    )
}

/// `record`'s first minute, peak and settling against the steady product
/// CPU of a device, `steady_percent`.
#[must_use]
pub fn spike_summary(record: &SpikeRecord, steady_percent: f64) -> SpikeSummary {
    let mut summary = SpikeSummary {
        kind: record.kind.clone(),
        device: record.device.clone(),
        away_ms: record.away_ms,
        ..SpikeSummary::default()
    };
    // One process's readings only: a restart in between starts over.
    let Some(first) = record.samples.first() else {
        return summary;
    };
    let samples: Vec<&PerfSample> = record
        .samples
        .iter()
        .take_while(|sample| sample.pid == first.pid)
        .collect();
    if let Some(minute) = samples
        .iter()
        .rev()
        .find(|sample| sample.at <= first.at + FIRST_MINUTE_MS && sample.at > first.at)
    {
        summary.first_minute_percent = step_percent(first, minute);
        summary.top = top_paths(&minute.since(Some(first)).paths);
    }
    let steps: Vec<(u64, f64)> = samples
        .windows(2)
        .filter_map(|pair| Some((pair[1].at, step_percent(pair[0], pair[1])?)))
        .collect();
    summary.peak_percent = steps
        .iter()
        .map(|(_, percent)| *percent)
        .max_by(f64::total_cmp);
    let threshold = steady_percent * SETTLE_FACTOR + SETTLE_FLOOR_PERCENT;
    summary.settle_ms = match steps.iter().rposition(|(_, percent)| *percent > threshold) {
        None => Some(0),
        Some(last) if last + 1 == steps.len() => None,
        Some(last) => Some(steps[last].0.saturating_sub(record.from)),
    };
    summary
}

/// The product's CPU per message and per receiving device: flat across
/// runs with more members means the work per event does not grow with
/// them.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Scaling {
    pub members: u64,
    pub devices: u64,
    pub messages: u64,
    /// Every message's receiving devices, summed.
    pub deliveries: u64,
    pub product_ms: u64,
    pub ms_per_message: Option<f64>,
    pub ms_per_delivery: Option<f64>,
}

impl Scaling {
    #[must_use]
    #[allow(clippy::cast_precision_loss)]
    pub fn new(
        members: u64,
        devices: u64,
        messages: u64,
        deliveries: u64,
        product_ms: u64,
    ) -> Self {
        Self {
            members,
            devices,
            messages,
            deliveries,
            product_ms,
            ms_per_message: (messages > 0).then(|| product_ms as f64 / messages as f64),
            ms_per_delivery: (deliveries > 0).then(|| product_ms as f64 / deliveries as f64),
        }
    }

    /// The scaling a report's JSON (`bloat.angles.scaling`) holds.
    #[must_use]
    pub fn from_report(report: &Value) -> Option<Self> {
        let scaling = report.pointer("/bloat/angles/scaling")?;
        let number = |key: &str| scaling[key].as_u64();
        Some(Self::new(
            number("members")?,
            number("devices")?,
            number("messages")?,
            number("deliveries")?,
            number("productMs")?,
        ))
    }
}

/// One line comparing two runs' scaling: the change per added member of
/// the product's CPU per message and per receiving device.
#[must_use]
#[allow(clippy::cast_precision_loss)]
pub fn scaling_slope(before: &Scaling, after: &Scaling) -> String {
    let members = after.members as f64 - before.members as f64;
    let slope = |a: Option<f64>, b: Option<f64>| -> String {
        match (a, b) {
            (Some(a), Some(b)) if members != 0.0 => {
                format!(
                    "{a:.2} -> {b:.2} ms ({:+.3} ms per member)",
                    (b - a) / members
                )
            }
            (Some(a), Some(b)) => format!("{a:.2} -> {b:.2} ms"),
            _ => "-".to_owned(),
        }
    };
    format!(
        "{} -> {} members: product CPU per message {}; per receiving device {}",
        before.members,
        after.members,
        slope(before.ms_per_message, after.ms_per_message),
        slope(before.ms_per_delivery, after.ms_per_delivery),
    )
}

/// The presence tick's walk over the members, over every device since its
/// process started.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PresenceWalk {
    pub calls: u64,
    pub mean_us: f64,
    pub members: u64,
    pub ns_per_member: Option<f64>,
}

/// The walk from `samples`; `None` when no tick walked.
#[must_use]
#[allow(clippy::cast_precision_loss)]
pub fn presence_walk(samples: &BTreeMap<String, PerfSample>) -> Option<PresenceWalk> {
    let mut row = PathRow::default();
    let mut members = 0;
    for sample in samples.values() {
        if let Some(walk) = sample.paths.get("presence_member_walk") {
            row.calls += walk.calls;
            row.total_ns += walk.total_ns;
        }
        members = members.max(sample.presence_members);
    }
    if row.calls == 0 {
        return None;
    }
    let mean_ns = row.total_ns as f64 / row.calls as f64;
    Some(PresenceWalk {
        calls: row.calls,
        mean_us: mean_ns / 1e3,
        members,
        ns_per_member: (members > 0).then(|| mean_ns / members as f64),
    })
}

/// The send burst: its receivers' CPU and its delivery latency.
#[derive(Clone, Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Burst {
    pub messages: u32,
    pub seconds: u64,
    pub interval: Interval,
    pub latency_p50_ms: Option<u64>,
    pub latency_p95_ms: Option<u64>,
    pub latency_never: usize,
}

/// What the section is built from.
pub struct Inputs<'a> {
    pub steady_start: &'a BTreeMap<String, PerfSample>,
    pub steady_end: &'a BTreeMap<String, PerfSample>,
    pub idle_start: &'a BTreeMap<String, PerfSample>,
    pub idle_end: &'a BTreeMap<String, PerfSample>,
    pub burst_start: &'a BTreeMap<String, PerfSample>,
    pub burst_end: &'a BTreeMap<String, PerfSample>,
    pub startups: &'a BTreeMap<String, StartupRecord>,
    pub spikes: &'a [SpikeRecord],
    /// The burst's size and delivery latency (`None` without a burst).
    #[expect(
        clippy::type_complexity,
        reason = "Burst input retains count, elapsed time, optional latency endpoints and observed deliveries."
    )]
    pub burst: Option<(u32, u64, Option<u64>, Option<u64>, usize)>,
    pub members: u64,
    pub messages: u64,
    pub deliveries: u64,
}

#[derive(Clone, Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AnglesReport {
    pub steady: Interval,
    pub idle: Interval,
    pub first_start: Option<StartupSummary>,
    pub restart: Option<StartupSummary>,
    pub burst: Option<Burst>,
    pub spikes: Vec<SpikeSummary>,
    pub scaling: Scaling,
    pub presence_walk: Option<PresenceWalk>,
}

/// The section from its inputs.
#[must_use]
pub fn analyze(inputs: &Inputs<'_>) -> AnglesReport {
    let steady = interval(inputs.steady_start, inputs.steady_end);
    let steady_percent = steady.median_device_percent().unwrap_or(0.0);
    let steady_of = |device: &str| {
        steady
            .per_device
            .iter()
            .find(|line| line.device == device)
            .and_then(DeviceInterval::product_percent)
            .unwrap_or(steady_percent)
    };
    let spikes = inputs
        .spikes
        .iter()
        .map(|record| spike_summary(record, steady_of(&record.device)))
        .collect();
    let scaling = Scaling::new(
        inputs.members,
        steady.devices as u64,
        inputs.messages,
        inputs.deliveries,
        steady.product_ms,
    );
    let mut every = inputs.steady_end.clone();
    for (device, sample) in inputs.idle_end {
        every.insert(device.clone(), sample.clone());
    }
    AnglesReport {
        idle: interval(inputs.idle_start, inputs.idle_end),
        first_start: startup_summary(inputs.startups, true),
        restart: startup_summary(inputs.startups, false),
        burst: inputs
            .burst
            .map(|(messages, seconds, p50, p95, never)| Burst {
                messages,
                seconds,
                interval: interval(inputs.burst_start, inputs.burst_end),
                latency_p50_ms: p50,
                latency_p95_ms: p95,
                latency_never: never,
            }),
        spikes,
        scaling,
        presence_walk: presence_walk(&every),
        steady,
    }
}

fn shown(value: Option<f64>, unit: &str) -> String {
    value.map_or_else(|| "-".to_owned(), |value| format!("{value:.1}{unit}"))
}

fn tops(top: &[(String, f64)]) -> String {
    if top.is_empty() {
        return "-".to_owned();
    }
    top.iter()
        .map(|(name, ms)| format!("{name} {ms:.0} ms"))
        .collect::<Vec<_>>()
        .join(", ")
}

/// The mean of `values`.
#[allow(clippy::cast_precision_loss)]
fn mean(values: &[f64]) -> Option<f64> {
    (!values.is_empty()).then(|| values.iter().sum::<f64>() / values.len() as f64)
}

impl AnglesReport {
    #[must_use]
    #[allow(clippy::too_many_lines)]
    pub fn markdown(&self) -> String {
        let mut md = String::new();
        let _ = writeln!(
            md,
            "\n### CPU, every angle\n\nThe product's CPU (the process's less the harness's) in percent of one core, mean over the devices measured over the whole interval, with its top paths (paths nest; `gossip_forward` and `account_sync_pass`, elapsed time, are left out).\n\n| angle | devices | product CPU | per device-minute | top paths |\n|---|---|---|---|---|"
        );
        let mut row = |name: &str,
                       devices: usize,
                       percent: Option<f64>,
                       per_minute: Option<f64>,
                       top: &[(String, f64)]| {
            let _ = writeln!(
                md,
                "| {name} | {devices} | {} | {} | {} |",
                shown(percent, "%"),
                shown(per_minute, " ms"),
                tops(top)
            );
        };
        row(
            "steady (traffic window and drain)",
            self.steady.devices,
            self.steady.product_percent(),
            self.steady.product_ms_per_minute(),
            &top_paths(&self.steady.paths),
        );
        row(
            "idle (no traffic)",
            self.idle.devices,
            self.idle.product_percent(),
            self.idle.product_ms_per_minute(),
            &top_paths(&self.idle.paths),
        );
        if let Some(burst) = &self.burst {
            row(
                &format!(
                    "send burst ({} messages in {} s), receivers",
                    burst.messages, burst.seconds
                ),
                burst.interval.devices,
                burst.interval.product_percent(),
                burst.interval.product_ms_per_minute(),
                &top_paths(&burst.interval.paths),
            );
        }
        for (name, summary) in [
            ("first start (to ready)", &self.first_start),
            ("restart (to ready)", &self.restart),
        ] {
            if let Some(summary) = summary {
                row(name, summary.starts, summary.percent, None, &summary.top);
            }
        }
        let mut kinds: BTreeMap<&str, Vec<&SpikeSummary>> = BTreeMap::new();
        for spike in &self.spikes {
            kinds.entry(spike.kind.as_str()).or_default().push(spike);
        }
        for (kind, spikes) in &kinds {
            let firsts: Vec<f64> = spikes
                .iter()
                .filter_map(|spike| spike.first_minute_percent)
                .collect();
            let mut paths: BTreeMap<String, PathRow> = BTreeMap::new();
            for spike in spikes {
                for (name, ms) in &spike.top {
                    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
                    let nanos = (ms * 1e6) as u64;
                    let line = paths.entry(name.clone()).or_default();
                    line.calls += 1;
                    line.total_ns += nanos;
                }
            }
            row(
                &format!("{kind}, first minute"),
                spikes.len(),
                mean(&firsts),
                None,
                &top_paths(&paths),
            );
        }
        let _ = writeln!(
            md,
            "\nPer member: {} members, {} devices measured, {} messages reaching {} receiving devices in all; the product's CPU {} per message, {} per receiving device. A flat per-device figure across runs with more members means the work per event does not grow with them; `yappers-swarm --compare-scaling <report.json> <report.json>` prints the slope.",
            self.scaling.members,
            self.scaling.devices,
            self.scaling.messages,
            self.scaling.deliveries,
            shown(self.scaling.ms_per_message, " ms"),
            shown(self.scaling.ms_per_delivery, " ms"),
        );
        match &self.presence_walk {
            Some(walk) => {
                let _ = writeln!(
                    md,
                    "\nPresence tick's member walk: {} ticks, {:.1} us each at up to {} members ({} per member).",
                    walk.calls,
                    walk.mean_us,
                    walk.members,
                    shown(walk.ns_per_member, " ns")
                );
            }
            None => {
                let _ = writeln!(md, "\nPresence tick's member walk: no tick measured.");
            }
        }
        if let Some(burst) = &self.burst {
            let _ = writeln!(
                md,
                "\nSend burst delivery (send to first read, other members' devices): p50 {} p95 {}, {} never read.",
                shown(burst.latency_p50_ms.map(|ms| ms as f64 / 1_000.0), " s"),
                shown(burst.latency_p95_ms.map(|ms| ms as f64 / 1_000.0), " s"),
                burst.latency_never
            );
        }
        for (name, summary) in [
            ("First start", &self.first_start),
            ("Restart", &self.restart),
        ] {
            if let Some(summary) = summary {
                let _ = writeln!(
                    md,
                    "\n{name}: {} processes, to ready {:.0} ms wall, {} CPU, store open {:.0} ms.",
                    summary.starts,
                    summary.wall_ms,
                    shown(summary.cpu_ms, " ms"),
                    summary.store_open_ms
                );
            }
        }
        if !self.idle.per_device.is_empty() {
            let _ = writeln!(
                md,
                "\nIdle per bot:\n\n| device | product CPU | product per minute | process CPU |\n|---|---|---|---|"
            );
            for device in &self.idle.per_device {
                #[allow(clippy::cast_precision_loss)]
                let per_minute = (device.wall_ms > 0)
                    .then(|| device.product_ms as f64 * 60_000.0 / device.wall_ms as f64);
                let _ = writeln!(
                    md,
                    "| {} | {} | {} | {} |",
                    device.device,
                    shown(device.product_percent(), "%"),
                    shown(per_minute, " ms"),
                    shown(device.process_percent(), "%")
                );
            }
        }
        if !self.spikes.is_empty() {
            let _ = writeln!(
                md,
                "\nReturns and joins (readings every 5 s from the return; back to steady: every later interval under {SETTLE_FACTOR} x the device's steady CPU + {SETTLE_FLOOR_PERCENT}% of a core):\n\n| kind | device | away | first minute | peak | back to steady after | top paths |\n|---|---|---|---|---|---|---|"
            );
            for spike in &self.spikes {
                #[allow(clippy::cast_precision_loss)]
                let away = spike.away_ms as f64 / 60_000.0;
                let _ = writeln!(
                    md,
                    "| {} | {} | {away:.1} min | {} | {} | {} | {} |",
                    spike.kind,
                    spike.device,
                    shown(spike.first_minute_percent, "%"),
                    shown(spike.peak_percent, "%"),
                    spike.settle_ms.map_or_else(
                        || "not within the readings".to_owned(),
                        |ms| format!("{:.0} s", ms as f64 / 1_000.0)
                    ),
                    tops(&spike.top)
                );
            }
        }
        md
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::orch::{bloat::perf::StartupRow, procs::ProcessSample};

    fn sample(
        device: &str,
        at: u64,
        pid: u32,
        cpu_ms: u64,
        watcher_ms: u64,
        paths: &[(&str, u64, u64)],
    ) -> PerfSample {
        let answer = json!({
            "paths": paths
                .iter()
                .map(|(name, calls, ms)| json!({ "name": name, "calls": calls, "totalNs": ms * 1_000_000, "maxNs": 1 }))
                .collect::<Vec<_>>(),
            "busy": [{ "name": "watcher", "calls": 1, "busyNs": watcher_ms * 1_000_000, "maxNs": 1 }],
            "presenceMembers": 8,
        });
        let process = ProcessSample {
            cpu_ms,
            ..ProcessSample::default()
        };
        PerfSample::from_answer(&answer, device, at, pid, Some(process))
    }

    #[test]
    fn an_interval_counts_one_process_from_reading_to_reading() {
        let start = BTreeMap::from([
            (
                "d1".to_owned(),
                sample("d1", 0, 7, 1_000, 100, &[("presence", 1, 10)]),
            ),
            ("d2".to_owned(), sample("d2", 0, 8, 0, 0, &[])),
        ]);
        let end = BTreeMap::from([
            (
                "d1".to_owned(),
                sample(
                    "d1",
                    60_000,
                    7,
                    7_000,
                    1_100,
                    &[("presence", 5, 50), ("gossip_forward", 3, 900)],
                ),
            ),
            // A restart in between does not count.
            ("d2".to_owned(), sample("d2", 60_000, 9, 500, 0, &[])),
        ]);
        let window = interval(&start, &end);
        assert_eq!(window.devices, 1);
        assert_eq!((window.process_ms, window.product_ms), (6_000, 5_000));
        assert_eq!(window.product_percent(), Some(5_000.0 * 100.0 / 60_000.0));
        assert_eq!(window.product_ms_per_minute(), Some(5_000.0));
        assert_eq!(window.paths["presence"].calls, 4);
        // A wall-time path is never a top path.
        assert_eq!(
            top_paths(&window.paths),
            vec![("presence".to_owned(), 40.0)]
        );
    }

    #[test]
    fn startups_average_by_kind() {
        let row = |first_start, wall_ms, cpu_ms| StartupRow {
            first_start,
            wall_ms,
            store_open_ms: 100,
            cpu_ms: Some(cpu_ms),
            paths: BTreeMap::from([(
                "space_load".to_owned(),
                PathRow {
                    calls: 1,
                    total_ns: 5_000_000,
                    max_ns: 5_000_000,
                },
            )]),
        };
        let records = BTreeMap::from([
            (
                "a#1".to_owned(),
                StartupRecord {
                    device: "a".to_owned(),
                    pid: 1,
                    row: row(true, 2_000, 1_000),
                },
            ),
            (
                "b#2".to_owned(),
                StartupRecord {
                    device: "b".to_owned(),
                    pid: 2,
                    row: row(true, 4_000, 1_000),
                },
            ),
            (
                "a#3".to_owned(),
                StartupRecord {
                    device: "a".to_owned(),
                    pid: 3,
                    row: row(false, 1_000, 900),
                },
            ),
        ]);
        let first = startup_summary(&records, true).unwrap();
        assert_eq!(first.starts, 2);
        assert!((first.wall_ms - 3_000.0).abs() < 1e-9);
        assert_eq!(first.cpu_ms, Some(1_000.0));
        assert_eq!(first.percent, Some(2_000.0 * 100.0 / 6_000.0));
        assert_eq!(first.top, vec![("space_load".to_owned(), 10.0)]);
        assert_eq!(startup_summary(&records, false).unwrap().starts, 1);
        assert!(startup_summary(&BTreeMap::new(), true).is_none());
    }

    #[test]
    fn a_spike_reports_its_first_minute_peak_and_settling() {
        // Readings every 10 s: 80% of a core for 20 s, then 5%.
        let mut samples = Vec::new();
        let mut cpu = 0;
        for step in 0..8_u64 {
            samples.push(sample(
                "d1",
                1_000 + step * 10_000,
                7,
                cpu,
                0,
                &[("history_receive", step, step * 100)],
            ));
            cpu += if step < 2 { 8_000 } else { 500 };
        }
        let record = SpikeRecord {
            kind: "return after long".to_owned(),
            device: "d1".to_owned(),
            from: 0,
            away_ms: 900_000,
            samples,
        };
        let summary = spike_summary(&record, 4.0);
        assert_eq!(summary.peak_percent, Some(80.0));
        // First minute: 16 s + 4 x 0.5 s of CPU over 60 s.
        assert_eq!(
            summary.first_minute_percent,
            Some(18_000.0 * 100.0 / 60_000.0)
        );
        // Under 4 x 1.5 + 2 = 8% from the third interval on.
        assert_eq!(summary.settle_ms, Some(21_000));
        assert_eq!(summary.top[0].0, "history_receive");
        let busy = SpikeRecord {
            samples: record.samples[..2].to_vec(),
            ..record.clone()
        };
        assert_eq!(spike_summary(&busy, 4.0).settle_ms, None);
        let quiet = spike_summary(&record, 100.0);
        assert_eq!(quiet.settle_ms, Some(0));
    }

    #[test]
    fn scaling_compares_two_runs_per_member() {
        let quiet = Scaling::new(8, 12, 240, 2_400, 4_800);
        assert_eq!(quiet.ms_per_message, Some(20.0));
        assert_eq!(quiet.ms_per_delivery, Some(2.0));
        let light = Scaling::new(20, 30, 1_000, 25_000, 75_000);
        let line = scaling_slope(&quiet, &light);
        assert!(
            line.contains("20.00 -> 75.00 ms (+4.583 ms per member)"),
            "{line}"
        );
        assert!(
            line.contains("2.00 -> 3.00 ms (+0.083 ms per member)"),
            "{line}"
        );
        let report = json!({ "bloat": { "angles": { "scaling": {
            "members": 8, "devices": 12, "messages": 240, "deliveries": 2_400, "productMs": 4_800,
        } } } });
        assert_eq!(Scaling::from_report(&report), Some(quiet));
        assert_eq!(Scaling::from_report(&json!({})), None);
    }

    #[test]
    fn the_presence_walk_is_measured_against_the_members() {
        let samples = BTreeMap::from([
            (
                "d1".to_owned(),
                sample("d1", 0, 7, 0, 0, &[("presence_member_walk", 10, 2)]),
            ),
            (
                "d2".to_owned(),
                sample("d2", 0, 8, 0, 0, &[("presence_member_walk", 10, 2)]),
            ),
        ]);
        let walk = presence_walk(&samples).unwrap();
        assert_eq!(walk.calls, 20);
        assert!((walk.mean_us - 200.0).abs() < 1e-9);
        assert_eq!(walk.members, 8);
        assert_eq!(walk.ns_per_member, Some(25_000.0));
        assert!(presence_walk(&BTreeMap::new()).is_none());
    }

    #[test]
    fn the_section_lists_every_angle() {
        let start = BTreeMap::from([("d1".to_owned(), sample("d1", 0, 7, 0, 0, &[]))]);
        let end = BTreeMap::from([(
            "d1".to_owned(),
            sample("d1", 60_000, 7, 6_000, 0, &[("admit_batch", 10, 3_000)]),
        )]);
        let report = analyze(&Inputs {
            steady_start: &start,
            steady_end: &end,
            idle_start: &start,
            idle_end: &end,
            burst_start: &start,
            burst_end: &end,
            startups: &BTreeMap::new(),
            spikes: &[],
            burst: Some((100, 10, Some(800), Some(2_000), 0)),
            members: 8,
            messages: 100,
            deliveries: 700,
        });
        assert_eq!(report.scaling.ms_per_message, Some(60.0));
        let md = report.markdown();
        assert!(
            md.contains("| steady (traffic window and drain) | 1 | 10.0% |"),
            "{md}"
        );
        assert!(
            md.contains("send burst (100 messages in 10 s), receivers"),
            "{md}"
        );
        assert!(md.contains("admit_batch 3000 ms"), "{md}");
        assert!(md.contains("p50 0.8 s p95 2.0 s"), "{md}");
    }
}
