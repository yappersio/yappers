//! The bloat report's CPU, write churn, catch-up and memory sections, from
//! the bots' `perf_stats` answers: what each process measured since it
//! started (the app's hot paths, the store's writes per site, the history
//! it received, the harness's own busy time, its big in-memory tables and,
//! in a `mem-profile` build, its heap by allocation site), with the
//! process's CPU time and memory the orchestrator read from the OS at the
//! same moment.
//!
//! The window's cost is the difference between a device's sample at the
//! window's start and the one after its drain; a device whose process
//! started in between (a replacement, a restart) counts from its start.
//! The product's CPU is the process's less what the harness spent in it:
//! the view polling (`watcher`), the measurement commands and the files it
//! generates and hashes.

use std::{collections::BTreeMap, fmt::Write as _};

use serde::Serialize;
use serde_json::Value;

use super::{super::procs::ProcessSample, sample::StoreSample};

/// The commands the orchestrator sends to measure, not to act: their busy
/// time is the harness's, not the product's.
const MEASUREMENT_COMMANDS: [&str; 6] = [
    "store_stats",
    "space_digest",
    "perf_stats",
    "dump",
    "members",
    "fault_endpoint_id",
];
/// The busy names of the harness's own files work (`bot::busy`).
const FILES_WORK: [&str; 2] = ["harness:generate_files", "harness:hash_files"];
/// Rows the write churn table shows, the most bytes first.
const CHURN_ROWS: usize = 25;
/// Allocation sites the memory section lists, merged over the bots.
const MEMORY_SITES: usize = 30;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PathRow {
    pub calls: u64,
    pub total_ns: u64,
    pub max_ns: u64,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ChurnRow {
    pub transactions: u64,
    pub writes: u64,
    pub bytes: u64,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BusyRow {
    pub calls: u64,
    pub busy_ns: u64,
    pub max_ns: u64,
}

/// The history a process received (`swarm_hooks::catch_up`); times are ms
/// since the epoch, 0 for none.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CatchUpRow {
    pub history_pages: u64,
    pub history_page_bytes: u64,
    pub first_history_page_ms: u64,
    pub last_history_page_ms: u64,
    pub pull_answers: u64,
    pub pull_operations: u64,
    pub pull_bytes: u64,
    pub first_pull_answer_ms: u64,
    pub last_pull_answer_ms: u64,
}

/// One allocation site's live bytes in one process (`bot::mem_profile`).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HeapSite {
    pub signature: String,
    pub live_bytes: u64,
    pub samples: u64,
}

/// A process's memory as it measured it: the entries of the app's big
/// in-memory tables, the database's page cache and, in a `mem-profile`
/// build, its live heap and the sites holding the most of it.
#[derive(Clone, Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MemoryRow {
    pub components: BTreeMap<String, u64>,
    pub redb_cache_bytes: u64,
    pub redb_cache_evictions: u64,
    /// `None` without the profiler.
    pub heap_live_bytes: Option<u64>,
    pub heap_live_allocations: u64,
    pub heap_sampled_bytes: u64,
    pub heap_sites: Vec<HeapSite>,
}

/// What one process's start cost, as it read it at its ready event: from
/// its start, the wall and CPU time, the store's open, and the paths.
#[derive(Clone, Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct StartupRow {
    /// It opened a data directory without a database (a fresh account or a
    /// replacement); else a restart.
    pub first_start: bool,
    pub wall_ms: u64,
    pub store_open_ms: u64,
    pub cpu_ms: Option<u64>,
    pub paths: BTreeMap<String, PathRow>,
}

/// One process's start, by its device and pid.
#[derive(Clone, Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct StartupRecord {
    pub device: String,
    pub pid: u32,
    pub row: StartupRow,
}

/// A device read every few seconds after it returned (or joined, a
/// replacement) at `from`, after `away_ms` away.
#[derive(Clone, Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SpikeRecord {
    pub kind: String,
    pub device: String,
    pub from: u64,
    pub away_ms: u64,
    pub samples: Vec<PerfSample>,
}

/// One device's `perf_stats` answer with its process's CPU time and memory.
#[derive(Clone, Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PerfSample {
    pub device: String,
    pub at: u64,
    pub pid: u32,
    /// The process's CPU time and memory from the OS, when they could be
    /// read.
    pub cpu_ms: Option<u64>,
    pub rss_bytes: Option<u64>,
    pub private_bytes: Option<u64>,
    pub paths: BTreeMap<String, PathRow>,
    pub write_churn: BTreeMap<String, ChurnRow>,
    pub catch_up: CatchUpRow,
    pub busy: BTreeMap<String, BusyRow>,
    pub memory: MemoryRow,
    /// What the process's start cost; `None` from a bot that did not say.
    pub startup: Option<StartupRow>,
    /// The most members a presence tick walked.
    pub presence_members: u64,
    /// The Space file counters by `serve.*` and `retry.*` name (see
    /// [`ATTACHMENT_GAUGES`]).
    pub attachments: BTreeMap<String, u64>,
}

/// The attachment counters that are a level now, not a running count: a
/// window keeps their end value.
const ATTACHMENT_GAUGES: [&str; 1] = ["retry.waiting"];

/// The attachment counters of a `perf_stats` answer, flattened to
/// `serve.<name>` and `retry.<name>`.
fn attachment_counters(answer: &Value) -> BTreeMap<String, u64> {
    ["serve", "retry"]
        .into_iter()
        .flat_map(|group| {
            answer["attachments"][group]
                .as_object()
                .into_iter()
                .flatten()
                .map(move |(name, value)| (format!("{group}.{name}"), value.as_u64().unwrap_or(0)))
        })
        .collect()
}

fn number(value: &Value, key: &str) -> u64 {
    value[key].as_u64().unwrap_or(0)
}

/// The paths of the array `key` of `answer`, by name.
fn path_rows(answer: &Value, key: &str) -> BTreeMap<String, PathRow> {
    rows(answer, key, "name")
        .into_iter()
        .map(|(name, row)| {
            let path = PathRow {
                calls: number(row, "calls"),
                total_ns: number(row, "totalNs"),
                max_ns: number(row, "maxNs"),
            };
            (name, path)
        })
        .collect()
}

/// The rows of the array `key` of `answer`, by their string field `name`.
fn rows<'a>(answer: &'a Value, key: &str, name: &str) -> Vec<(String, &'a Value)> {
    answer[key]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|row| Some((row[name].as_str()?.to_owned(), row)))
        .collect()
}

impl PerfSample {
    /// Folds a `perf_stats` answer.
    #[must_use]
    pub fn from_answer(
        answer: &Value,
        device: &str,
        at: u64,
        pid: u32,
        process: Option<ProcessSample>,
    ) -> Self {
        let catch_up = &answer["catchUp"];
        let memory = &answer["memory"];
        let heap = &memory["heap"];
        Self {
            device: device.to_owned(),
            at,
            pid,
            cpu_ms: process.map(|process| process.cpu_ms),
            rss_bytes: process.map(|process| process.rss_bytes),
            private_bytes: process.map(|process| process.private_bytes),
            paths: path_rows(answer, "paths"),
            startup: answer["startup"].as_object().map(|_| {
                let startup = &answer["startup"];
                StartupRow {
                    first_start: startup["firstStart"].as_bool().unwrap_or(false),
                    wall_ms: number(startup, "wallMs"),
                    store_open_ms: number(startup, "storeOpenMs"),
                    cpu_ms: startup["cpuMs"].as_u64(),
                    paths: path_rows(startup, "paths"),
                }
            }),
            presence_members: number(answer, "presenceMembers"),
            attachments: attachment_counters(answer),
            write_churn: rows(answer, "writeChurn", "site")
                .into_iter()
                .map(|(site, row)| {
                    let churn = ChurnRow {
                        transactions: number(row, "transactions"),
                        writes: number(row, "writes"),
                        bytes: number(row, "bytes"),
                    };
                    (site, churn)
                })
                .collect(),
            catch_up: CatchUpRow {
                history_pages: number(catch_up, "historyPages"),
                history_page_bytes: number(catch_up, "historyPageBytes"),
                first_history_page_ms: number(catch_up, "firstHistoryPageMs"),
                last_history_page_ms: number(catch_up, "lastHistoryPageMs"),
                pull_answers: number(catch_up, "pullAnswers"),
                pull_operations: number(catch_up, "pullOperations"),
                pull_bytes: number(catch_up, "pullBytes"),
                first_pull_answer_ms: number(catch_up, "firstPullAnswerMs"),
                last_pull_answer_ms: number(catch_up, "lastPullAnswerMs"),
            },
            busy: rows(answer, "busy", "name")
                .into_iter()
                .map(|(name, row)| {
                    let busy = BusyRow {
                        calls: number(row, "calls"),
                        busy_ns: number(row, "busyNs"),
                        max_ns: number(row, "maxNs"),
                    };
                    (name, busy)
                })
                .collect(),
            memory: MemoryRow {
                components: memory["components"]
                    .as_object()
                    .into_iter()
                    .flatten()
                    .map(|(name, entries)| (name.clone(), entries.as_u64().unwrap_or(0)))
                    .collect(),
                redb_cache_bytes: number(&memory["redbCache"], "usedBytes"),
                redb_cache_evictions: number(&memory["redbCache"], "evictions"),
                heap_live_bytes: heap["liveBytes"].as_u64(),
                heap_live_allocations: number(heap, "liveAllocations"),
                heap_sampled_bytes: number(heap, "sampledLiveBytes"),
                heap_sites: heap["sites"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .map(|site| HeapSite {
                        signature: site["signature"].as_str().unwrap_or_default().to_owned(),
                        live_bytes: number(site, "liveBytes"),
                        samples: number(site, "samples"),
                    })
                    .collect(),
            },
        }
    }

    /// What this sample's process did since `start`, or since it started
    /// when `start` is another process's (or none). The slowest calls stay
    /// this sample's: a maximum has no difference.
    #[must_use]
    pub fn since(&self, start: Option<&Self>) -> Self {
        let Some(start) = start.filter(|start| start.pid == self.pid) else {
            return self.clone();
        };
        let mut window = self.clone();
        window.cpu_ms = self
            .cpu_ms
            .zip(start.cpu_ms)
            .map(|(end, start)| end.saturating_sub(start));
        for (name, row) in &mut window.paths {
            if let Some(before) = start.paths.get(name) {
                row.calls = row.calls.saturating_sub(before.calls);
                row.total_ns = row.total_ns.saturating_sub(before.total_ns);
            }
        }
        for (site, row) in &mut window.write_churn {
            if let Some(before) = start.write_churn.get(site) {
                row.transactions = row.transactions.saturating_sub(before.transactions);
                row.writes = row.writes.saturating_sub(before.writes);
                row.bytes = row.bytes.saturating_sub(before.bytes);
            }
        }
        for (name, count) in &mut window.attachments {
            if let Some(before) = start.attachments.get(name)
                && !ATTACHMENT_GAUGES.contains(&name.as_str())
            {
                *count = count.saturating_sub(*before);
            }
        }
        for (name, row) in &mut window.busy {
            if let Some(before) = start.busy.get(name) {
                row.calls = row.calls.saturating_sub(before.calls);
                row.busy_ns = row.busy_ns.saturating_sub(before.busy_ns);
            }
        }
        window
    }

    fn busy_ms(&self, names: &[&str]) -> u64 {
        let nanos: u64 = self
            .busy
            .iter()
            .filter(|(name, _)| names.contains(&name.as_str()))
            .map(|(_, row)| row.busy_ns)
            .sum();
        nanos / 1_000_000
    }

    fn measurement_ms(&self) -> u64 {
        let names: Vec<String> = MEASUREMENT_COMMANDS
            .iter()
            .map(|command| format!("cmd:{command}"))
            .collect();
        let names: Vec<&str> = names.iter().map(String::as_str).collect();
        self.busy_ms(&names)
    }

    /// What the harness spent in the process: the view polling, the
    /// measurement commands and its files work.
    #[must_use]
    pub fn harness_ms(&self) -> u64 {
        self.busy_ms(&["watcher"]) + self.measurement_ms() + self.busy_ms(&FILES_WORK)
    }
}

/// One device's CPU over the window, split by who spent it.
#[derive(Clone, Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DeviceCpu {
    pub device: String,
    /// The sample at the window's start was of the same process.
    pub whole_window: bool,
    pub process_ms: Option<u64>,
    pub watcher_ms: u64,
    pub measurement_ms: u64,
    pub files_ms: u64,
    pub product_ms: Option<u64>,
}

/// One path over every device, for the table.
#[derive(Clone, Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PathLine {
    pub name: String,
    pub calls: u64,
    pub total_ms: f64,
    pub mean_us: f64,
    pub max_ms: f64,
    /// Of the product's CPU over the devices that measured both.
    pub share: Option<f64>,
}

#[derive(Clone, Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ChurnLine {
    pub site: String,
    pub transactions: u64,
    pub writes: u64,
    pub bytes: u64,
}

/// One device's database file against its live data, from its last store
/// sample: what the tables hold, their fragmentation, and the rest of the
/// file (free pages and redb's own bookkeeping).
#[derive(Clone, Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FileLine {
    pub device: String,
    pub file: u64,
    pub live: u64,
    pub fragmented: u64,
    pub free: u64,
}

/// One bot's memory after the window's drain.
#[derive(Clone, Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DeviceMemory {
    pub device: String,
    pub rss_bytes: Option<u64>,
    pub private_bytes: Option<u64>,
    pub heap_live_bytes: Option<u64>,
    pub heap_live_allocations: u64,
    pub redb_cache_bytes: u64,
}

/// One allocation site over every bot that reported it.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MergedSite {
    pub signature: String,
    pub live_bytes: u64,
    pub bots: usize,
    /// Of the live heap of every bot that ran the profiler.
    pub share: Option<f64>,
}

/// One in-memory table over the bots: its entries in all and on the
/// fullest bot.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ComponentLine {
    pub name: String,
    pub total: u64,
    pub max: u64,
    pub max_device: String,
}

#[derive(Clone, Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MemoryReport {
    pub devices: Vec<DeviceMemory>,
    pub sites: Vec<MergedSite>,
    pub components: Vec<ComponentLine>,
    /// One line: where the RAM goes.
    pub summary: String,
}

#[derive(Clone, Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PerfReport {
    pub devices: usize,
    pub process_ms: u64,
    pub watcher_ms: u64,
    pub measurement_ms: u64,
    pub files_ms: u64,
    pub product_ms: u64,
    /// Channel messages and DMs sent in the window.
    pub messages: u64,
    pub process_ms_per_message: Option<f64>,
    pub product_ms_per_message: Option<f64>,
    /// Mean CPU of the devices measured over the whole window, in percent
    /// of one core: the process's and the product's.
    pub process_percent: Option<f64>,
    pub product_percent: Option<f64>,
    pub per_device: Vec<DeviceCpu>,
    pub paths: Vec<PathLine>,
    pub write_churn: Vec<ChurnLine>,
    pub write_sites: usize,
    pub files: Vec<FileLine>,
    pub memory: MemoryReport,
    /// The Space file counters over the window, summed over the devices.
    pub attachments: BTreeMap<String, u64>,
}

/// The file line of one device's store sample.
#[must_use]
pub fn file_line(sample: &StoreSample) -> FileLine {
    let file = sample.part("hubRedb");
    let live: u64 = sample
        .categories
        .values()
        .map(|row| row.stored + row.metadata)
        .sum();
    let fragmented: u64 = sample.categories.values().map(|row| row.fragmented).sum();
    FileLine {
        device: sample.device.clone(),
        file,
        live,
        fragmented,
        free: file.saturating_sub(live + fragmented),
    }
}

#[allow(clippy::cast_precision_loss)]
fn ms(nanos: u64) -> f64 {
    nanos as f64 / 1e6
}

/// The section from the samples at the window's start and after its
/// drain, the messages sent in it, and the devices' last store samples.
#[must_use]
#[allow(clippy::cast_precision_loss)]
pub fn analyze(
    start: &BTreeMap<String, PerfSample>,
    end: &BTreeMap<String, PerfSample>,
    messages: u64,
    finals: &BTreeMap<String, StoreSample>,
) -> PerfReport {
    let mut report = PerfReport {
        devices: end.len(),
        messages,
        ..PerfReport::default()
    };
    let mut paths: BTreeMap<String, PathRow> = BTreeMap::new();
    let mut churn: BTreeMap<String, ChurnRow> = BTreeMap::new();
    let mut wall_ms = 0;
    let mut whole_process_ms = 0;
    let mut whole_product_ms = 0;
    for (device, sample) in end {
        let before = start.get(device);
        let window = sample.since(before);
        let whole_window = before.is_some_and(|before| before.pid == sample.pid);
        let watcher_ms = window.busy_ms(&["watcher"]);
        let measurement_ms = window.measurement_ms();
        let files_ms = window.busy_ms(&FILES_WORK);
        let product_ms = window
            .cpu_ms
            .map(|cpu| cpu.saturating_sub(watcher_ms + measurement_ms + files_ms));
        report.process_ms += window.cpu_ms.unwrap_or(0);
        report.watcher_ms += watcher_ms;
        report.measurement_ms += measurement_ms;
        report.files_ms += files_ms;
        report.product_ms += product_ms.unwrap_or(0);
        if whole_window
            && let (Some(cpu), Some(product), Some(before)) = (window.cpu_ms, product_ms, before)
        {
            wall_ms += sample.at.saturating_sub(before.at);
            whole_process_ms += cpu;
            whole_product_ms += product;
        }
        for (name, row) in &window.paths {
            let line = paths.entry(name.clone()).or_default();
            line.calls += row.calls;
            line.total_ns += row.total_ns;
            line.max_ns = line.max_ns.max(row.max_ns);
        }
        for (name, count) in &window.attachments {
            *report.attachments.entry(name.clone()).or_default() += count;
        }
        for (site, row) in &window.write_churn {
            let line = churn.entry(site.clone()).or_default();
            line.transactions += row.transactions;
            line.writes += row.writes;
            line.bytes += row.bytes;
        }
        report.per_device.push(DeviceCpu {
            device: device.clone(),
            whole_window,
            process_ms: window.cpu_ms,
            watcher_ms,
            measurement_ms,
            files_ms,
            product_ms,
        });
    }
    if messages > 0 {
        report.process_ms_per_message = Some(report.process_ms as f64 / messages as f64);
        report.product_ms_per_message = Some(report.product_ms as f64 / messages as f64);
    }
    if wall_ms > 0 {
        report.process_percent = Some(whole_process_ms as f64 * 100.0 / wall_ms as f64);
        report.product_percent = Some(whole_product_ms as f64 * 100.0 / wall_ms as f64);
    }
    let product_ns = report.product_ms.saturating_mul(1_000_000);
    report.paths = paths
        .into_iter()
        .filter(|(_, row)| row.calls > 0)
        .map(|(name, row)| PathLine {
            name,
            calls: row.calls,
            total_ms: ms(row.total_ns),
            mean_us: row.total_ns as f64 / row.calls as f64 / 1e3,
            max_ms: ms(row.max_ns),
            share: (product_ns > 0).then(|| row.total_ns as f64 / product_ns as f64),
        })
        .collect();
    report
        .paths
        .sort_by(|a, b| b.total_ms.total_cmp(&a.total_ms));
    report.write_sites = churn.len();
    let mut churn: Vec<ChurnLine> = churn
        .into_iter()
        .filter(|(_, row)| row.transactions > 0 || row.bytes > 0)
        .map(|(site, row)| ChurnLine {
            site,
            transactions: row.transactions,
            writes: row.writes,
            bytes: row.bytes,
        })
        .collect();
    churn.sort_by(|a, b| b.bytes.cmp(&a.bytes).then_with(|| a.site.cmp(&b.site)));
    report.write_churn = churn;
    report.files = finals.values().map(file_line).collect();
    report.memory = memory(end);
    report
}

/// The allocation sites of `samples` merged by signature, the most live
/// bytes first; a site's share is of the summed live heap of the samples
/// that ran the profiler.
#[must_use]
#[allow(clippy::cast_precision_loss)]
pub fn merge_sites<'a>(samples: impl IntoIterator<Item = &'a PerfSample>) -> Vec<MergedSite> {
    let mut heap = 0;
    let mut sites: BTreeMap<String, (u64, usize)> = BTreeMap::new();
    for sample in samples {
        heap += sample.memory.heap_live_bytes.unwrap_or(0);
        for site in &sample.memory.heap_sites {
            let entry = sites.entry(site.signature.clone()).or_default();
            entry.0 += site.live_bytes;
            entry.1 += 1;
        }
    }
    let mut merged: Vec<MergedSite> = sites
        .into_iter()
        .map(|(signature, (live_bytes, bots))| MergedSite {
            signature,
            live_bytes,
            bots,
            share: (heap > 0).then(|| live_bytes as f64 / heap as f64),
        })
        .collect();
    merged.sort_by(|a, b| {
        b.live_bytes
            .cmp(&a.live_bytes)
            .then_with(|| a.signature.cmp(&b.signature))
    });
    merged
}

/// The in-memory tables of `samples`: entries in all and on the fullest
/// bot, the most entries first.
#[must_use]
pub fn merge_components<'a>(
    samples: impl IntoIterator<Item = &'a PerfSample>,
) -> Vec<ComponentLine> {
    let mut lines: BTreeMap<String, ComponentLine> = BTreeMap::new();
    for sample in samples {
        for (name, entries) in &sample.memory.components {
            let line = lines.entry(name.clone()).or_insert_with(|| ComponentLine {
                name: name.clone(),
                ..ComponentLine::default()
            });
            line.total += entries;
            if *entries > line.max || line.max_device.is_empty() {
                line.max = *entries;
                line.max_device.clone_from(&sample.device);
            }
        }
    }
    let mut lines: Vec<ComponentLine> = lines.into_values().collect();
    lines.sort_by(|a, b| b.total.cmp(&a.total).then_with(|| a.name.cmp(&b.name)));
    lines
}

fn median(mut values: Vec<u64>) -> Option<u64> {
    values.sort_unstable();
    values.get(values.len() / 2).copied()
}

#[allow(clippy::cast_precision_loss)]
fn memory(end: &BTreeMap<String, PerfSample>) -> MemoryReport {
    let devices: Vec<DeviceMemory> = end
        .values()
        .map(|sample| DeviceMemory {
            device: sample.device.clone(),
            rss_bytes: sample.rss_bytes,
            private_bytes: sample.private_bytes,
            heap_live_bytes: sample.memory.heap_live_bytes,
            heap_live_allocations: sample.memory.heap_live_allocations,
            redb_cache_bytes: sample.memory.redb_cache_bytes,
        })
        .collect();
    let sites = merge_sites(end.values());
    let components = merge_components(end.values());
    let profiled: Vec<&DeviceMemory> = devices
        .iter()
        .filter(|device| device.heap_live_bytes.is_some())
        .collect();
    let private: u64 = profiled
        .iter()
        .filter_map(|device| device.private_bytes)
        .sum();
    let heap: u64 = profiled
        .iter()
        .filter_map(|device| device.heap_live_bytes)
        .sum();
    let cache: u64 = devices.iter().map(|device| device.redb_cache_bytes).sum();
    let bytes = |value: Option<u64>| value.map_or_else(|| "-".to_owned(), mb);
    let mut summary = format!(
        "median RSS {}, median private {}",
        bytes(median(
            devices
                .iter()
                .filter_map(|device| device.rss_bytes)
                .collect()
        )),
        bytes(median(
            devices
                .iter()
                .filter_map(|device| device.private_bytes)
                .collect()
        )),
    );
    if profiled.is_empty() {
        summary.push_str("; heap not profiled (bots built without `mem-profile`)");
    } else {
        let percent = if private > 0 {
            heap as f64 * 100.0 / private as f64
        } else {
            0.0
        };
        let _ = write!(
            summary,
            "; median live heap {} ({percent:.0}% of the profiled bots' private memory)",
            bytes(median(
                profiled
                    .iter()
                    .filter_map(|device| device.heap_live_bytes)
                    .collect()
            )),
        );
    }
    let _ = write!(summary, "; redb page caches {} in all", mb(cache));
    let top: Vec<String> = sites
        .iter()
        .take(3)
        .filter_map(|site| {
            Some(format!(
                "`{}` {:.0}%",
                site.signature.split(" <- ").next()?,
                site.share? * 100.0
            ))
        })
        .collect();
    if !top.is_empty() {
        let _ = write!(summary, "; top sites {}", top.join(", "));
    }
    MemoryReport {
        devices,
        sites,
        components,
        summary,
    }
}

/// A newcomer's catch-up as its process received it: how long after its
/// join the first history arrived, how many pages (ranged history pages and
/// pull answers), the time between them, and their bytes.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CatchUpBreakdown {
    pub first_page_ms: Option<u64>,
    pub history_pages: u64,
    pub pull_answers: u64,
    pub pages: u64,
    pub ms_per_page: Option<f64>,
    pub bytes: u64,
}

/// The breakdown of `received` for a device that joined at `joined_at`.
#[must_use]
#[allow(clippy::cast_precision_loss)]
pub fn catch_up_breakdown(joined_at: u64, received: &CatchUpRow) -> CatchUpBreakdown {
    let firsts = [
        received.first_history_page_ms,
        received.first_pull_answer_ms,
    ];
    let first = firsts.into_iter().filter(|at| *at > 0).min();
    let last = received
        .last_history_page_ms
        .max(received.last_pull_answer_ms);
    let pages = received.history_pages + received.pull_answers;
    CatchUpBreakdown {
        first_page_ms: first.map(|first| first.saturating_sub(joined_at)),
        history_pages: received.history_pages,
        pull_answers: received.pull_answers,
        pages,
        ms_per_page: first
            .filter(|_| pages > 1)
            .map(|first| last.saturating_sub(first) as f64 / (pages - 1) as f64),
        bytes: received.history_page_bytes + received.pull_bytes,
    }
}

fn mb(bytes: u64) -> String {
    #[allow(clippy::cast_precision_loss)]
    let mb = bytes as f64 / 1e6;
    format!("{mb:.1} MB")
}

fn seconds(ms: u64) -> String {
    #[allow(clippy::cast_precision_loss)]
    let seconds = ms as f64 / 1_000.0;
    format!("{seconds:.1}s")
}

fn optional(value: Option<f64>, unit: &str) -> String {
    value.map_or_else(|| "-".to_owned(), |value| format!("{value:.1}{unit}"))
}

impl PerfReport {
    #[must_use]
    pub fn markdown(&self) -> String {
        let mut md = String::new();
        let _ = writeln!(
            md,
            "\n### CPU\n\nOver the window and its drain, {} devices (a device started meanwhile counts from its start): process {} = product {} + view polling {} + measurement commands {} + harness files {}. {} messages sent: {} process, {} product per message. Devices measured over the whole window: {} process, {} product (mean, % of a core).\n",
            self.devices,
            seconds(self.process_ms),
            seconds(self.product_ms),
            seconds(self.watcher_ms),
            seconds(self.measurement_ms),
            seconds(self.files_ms),
            self.messages,
            optional(self.process_ms_per_message, " ms"),
            optional(self.product_ms_per_message, " ms"),
            optional(self.process_percent, "%"),
            optional(self.product_percent, "%"),
        );
        let _ = writeln!(
            md,
            "CPU by path: elapsed time inside each path over every device; paths nest (`admit_batch` holds the admission phases, `history_receive` its page's admission), so the shares overlap. `gossip_forward` and `account_sync_pass` are elapsed time across `.await`s, not CPU.\n\n| path | calls | total | mean | max | of product CPU |\n|---|---|---|---|---|---|"
        );
        for path in &self.paths {
            let _ = writeln!(
                md,
                "| {} | {} | {:.0} ms | {:.0} us | {:.1} ms | {} |",
                path.name,
                path.calls,
                path.total_ms,
                path.mean_us,
                path.max_ms,
                path.share
                    .map_or_else(|| "-".to_owned(), |share| format!("{:.1}%", share * 100.0))
            );
        }
        let _ = writeln!(
            md,
            "\n| device | whole window | process | product | view polling | measurement | harness files |\n|---|---|---|---|---|---|---|"
        );
        for device in &self.per_device {
            let _ = writeln!(
                md,
                "| {} | {} | {} | {} | {} | {} | {} |",
                device.device,
                if device.whole_window { "yes" } else { "no" },
                device.process_ms.map_or_else(|| "-".to_owned(), seconds),
                device.product_ms.map_or_else(|| "-".to_owned(), seconds),
                seconds(device.watcher_ms),
                seconds(device.measurement_ms),
                seconds(device.files_ms)
            );
        }
        let _ = writeln!(md, "\n### Write churn\n");
        if self.write_sites == 0 {
            let _ = writeln!(md, "No write site reported its writes.");
        } else {
            let _ = writeln!(
                md,
                "Over the window and its drain, every device; the {} sites that wrote the most bytes of {}.\n\n| site | transactions | page writes | bytes |\n|---|---|---|---|",
                self.write_churn.len().min(CHURN_ROWS),
                self.write_sites
            );
            for line in self.write_churn.iter().take(CHURN_ROWS) {
                let _ = writeln!(
                    md,
                    "| {} | {} | {} | {} |",
                    line.site,
                    line.transactions,
                    line.writes,
                    mb(line.bytes)
                );
            }
        }
        let _ = writeln!(
            md,
            "\nThe database file against its live data at the end (live: the tables' stored and metadata bytes; free: the rest of the file, free pages and redb's own bookkeeping):\n\n| device | hub.redb | live | fragmented | free |\n|---|---|---|---|---|"
        );
        for line in &self.files {
            let _ = writeln!(
                md,
                "| {} | {} | {} | {} | {} |",
                line.device,
                mb(line.file),
                mb(line.live),
                mb(line.fragmented),
                mb(line.free)
            );
        }
        self.attachments_markdown(&mut md);
        self.memory_markdown(&mut md);
        md
    }

    fn attachments_markdown(&self, md: &mut String) {
        let count = |name: &str| self.attachments.get(name).copied().unwrap_or(0);
        let _ = writeln!(md, "\n### Space files: serving and waiting downloads\n");
        if self.attachments.is_empty() {
            let _ = writeln!(md, "No device reported its Space file counters.");
            return;
        }
        let _ = writeln!(
            md,
            "Over the window and its drain, every device. Permits served: {} granted, {} refused because no copy was held, {} refused for a full permit book (endpoint {}, account {}, Space {}, whole book {}), {} other refusals.\n",
            count("serve.granted"),
            count("serve.notHeld"),
            count("serve.endpointFull")
                + count("serve.accountFull")
                + count("serve.roomFull")
                + count("serve.globalFull"),
            count("serve.endpointFull"),
            count("serve.accountFull"),
            count("serve.roomFull"),
            count("serve.globalFull"),
            count("serve.otherRefusals"),
        );
        let _ = writeln!(
            md,
            "Downloads waiting for a holder: {} began to wait, {} recovered by a retry, {} still waiting at the end, {} gave up after 24 h, {} failed for good, {} cancelled, {} refused because 64 were waiting, {} automatic ones given up for one a person asked for; {} retries, {} woken early by an announce or a holder coming online.",
            count("retry.queued"),
            count("retry.recovered"),
            count("retry.waiting"),
            count("retry.gaveUp"),
            count("retry.failed"),
            count("retry.cancelled"),
            count("retry.refusedFull"),
            count("retry.displaced"),
            count("retry.attempts"),
            count("retry.wokenEarly"),
        );
    }

    fn memory_markdown(&self, md: &mut String) {
        let memory = &self.memory;
        let _ = writeln!(
            md,
            "\n### Memory\n\nWhere RAM goes: {}.\n\nPer bot after the window's drain (RSS and private from the OS; live heap from the profiler, `-` without it):\n\n| device | RSS | private | live heap | live allocations | redb cache |\n|---|---|---|---|---|---|",
            memory.summary
        );
        let bytes = |value: Option<u64>| value.map_or_else(|| "-".to_owned(), mb);
        for device in &memory.devices {
            let _ = writeln!(
                md,
                "| {} | {} | {} | {} | {} | {} |",
                device.device,
                bytes(device.rss_bytes),
                bytes(device.private_bytes),
                bytes(device.heap_live_bytes),
                device.heap_live_allocations,
                mb(device.redb_cache_bytes)
            );
        }
        if !memory.sites.is_empty() {
            let _ = writeln!(
                md,
                "\nTop allocation sites over every profiled bot, merged by stack signature (each bot reports its own top 30; a sample stands for its sampling interval):\n\n| site | live | of heap | bots |\n|---|---|---|---|"
            );
            for site in memory.sites.iter().take(MEMORY_SITES) {
                let _ = writeln!(
                    md,
                    "| `{}` | {} | {} | {} |",
                    site.signature,
                    mb(site.live_bytes),
                    optional(site.share.map(|share| share * 100.0), "%"),
                    site.bots
                );
            }
        }
        let _ = writeln!(
            md,
            "\nIn-memory tables (entries over every bot, and on the fullest):\n\n| table | entries | max | on |\n|---|---|---|---|"
        );
        for line in &memory.components {
            let _ = writeln!(
                md,
                "| {} | {} | {} | {} |",
                line.name, line.total, line.max, line.max_device
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::orch::bloat::sample::TableRow;

    fn process(cpu_ms: u64) -> Option<ProcessSample> {
        Some(ProcessSample {
            cpu_ms,
            rss_bytes: 300_000_000,
            private_bytes: 200_000_000,
        })
    }

    fn answer(calls: u64, total_ns: u64, watcher_ns: u64, digest_ns: u64, bytes: u64) -> Value {
        json!({
            "paths": [
                { "name": "admit_batch", "calls": calls, "totalNs": total_ns, "maxNs": 9 },
                { "name": "presence", "calls": 0, "totalNs": 0, "maxNs": 0 },
            ],
            "writeChurn": [
                { "site": "commit_admission", "transactions": calls, "writes": calls * 3, "bytes": bytes },
            ],
            "catchUp": { "historyPages": 2, "historyPageBytes": 10, "firstHistoryPageMs": 5 },
            "busy": [
                { "name": "watcher", "calls": 4, "busyNs": watcher_ns, "maxNs": 1 },
                { "name": "cmd:space_digest", "calls": 1, "busyNs": digest_ns, "maxNs": 1 },
                { "name": "cmd:bloat_send", "calls": 1, "busyNs": 7_000_000, "maxNs": 1 },
            ],
            "memory": {
                "components": { "authorities": calls, "gossip_seen_operations": 2 * calls },
                "redbCache": { "usedBytes": 1_000, "evictions": 0 },
                "heap": {
                    "liveBytes": 100_000_000,
                    "liveAllocations": 5,
                    "sampledLiveBytes": 80_000_000,
                    "sites": [
                        { "signature": "redb::cache <- hub_store::read", "liveBytes": 60_000_000, "samples": 100 },
                        { "signature": "hub_app::gossip::seen", "liveBytes": 20_000_000, "samples": 40 },
                    ],
                },
            },
        })
    }

    #[test]
    fn a_sample_folds_its_answer() {
        let sample = PerfSample::from_answer(&answer(3, 30, 4, 5, 6), "a01-d1", 1, 7, process(8));
        assert_eq!(
            sample.paths["admit_batch"],
            PathRow {
                calls: 3,
                total_ns: 30,
                max_ns: 9
            }
        );
        assert_eq!(sample.write_churn["commit_admission"].writes, 9);
        assert_eq!(sample.catch_up.history_pages, 2);
        assert_eq!(sample.catch_up.first_history_page_ms, 5);
        assert_eq!(sample.busy["watcher"].busy_ns, 4);
        assert_eq!((sample.pid, sample.cpu_ms), (7, Some(8)));
    }

    #[test]
    fn space_file_counters_count_the_window_and_keep_the_waiting_level() {
        let at = |granted: u64, waiting: u64| {
            let answer = json!({ "attachments": {
                "serve": { "granted": granted, "notHeld": 2, "roomFull": 1 },
                "retry": { "waiting": waiting, "recovered": granted },
            }});
            PerfSample::from_answer(&answer, "a", 0, 7, process(1_000))
        };
        let (start, end) = (at(4, 5), at(10, 3));
        let window = end.since(Some(&start));
        assert_eq!(window.attachments["serve.granted"], 6);
        assert_eq!(window.attachments["serve.notHeld"], 0);
        assert_eq!(window.attachments["retry.recovered"], 6);
        assert_eq!(window.attachments["retry.waiting"], 3);
        let report = analyze(
            &BTreeMap::from([("a".to_owned(), start)]),
            &BTreeMap::from([("a".to_owned(), end)]),
            0,
            &BTreeMap::new(),
        );
        let md = report.markdown();
        assert!(md.contains("6 granted, 0 refused because no copy was held, 0 refused for a full"));
        assert!(md.contains("6 recovered by a retry, 3 still waiting at the end"));
    }

    #[test]
    fn the_window_is_the_difference_of_one_process_only() {
        let start = PerfSample::from_answer(&answer(2, 20, 1, 1, 100), "d", 1_000, 7, process(500));
        let end =
            PerfSample::from_answer(&answer(5, 70, 4, 6, 400), "d", 61_000, 7, process(2_500));
        let window = end.since(Some(&start));
        assert_eq!(window.cpu_ms, Some(2_000));
        assert_eq!(window.paths["admit_batch"].calls, 3);
        assert_eq!(window.paths["admit_batch"].total_ns, 50);
        assert_eq!(window.paths["admit_batch"].max_ns, 9);
        assert_eq!(window.write_churn["commit_admission"].bytes, 300);
        assert_eq!(window.busy["watcher"].busy_ns, 3);
        let restarted = PerfSample {
            pid: 8,
            ..end.clone()
        };
        assert_eq!(restarted.since(Some(&start)).cpu_ms, Some(2_500));
        assert_eq!(end.since(None).paths["admit_batch"].calls, 5);
    }

    #[test]
    fn product_cpu_leaves_out_the_harness_and_paths_rank_by_time() {
        let ms = 1_000_000;
        let start = BTreeMap::from([(
            "d1".to_owned(),
            PerfSample::from_answer(&answer(0, 0, 0, 0, 0), "d1", 0, 7, process(0)),
        )]);
        let end = BTreeMap::from([
            (
                "d1".to_owned(),
                PerfSample::from_answer(
                    &answer(10, 400 * ms, 100 * ms, 50 * ms, 1_000),
                    "d1",
                    10_000,
                    7,
                    process(1_000),
                ),
            ),
            (
                "r01-d1".to_owned(),
                PerfSample::from_answer(
                    &answer(4, 100 * ms, 0, 0, 10),
                    "r01-d1",
                    10_000,
                    9,
                    process(200),
                ),
            ),
        ]);
        let report = analyze(&start, &end, 20, &BTreeMap::new());
        assert_eq!(report.devices, 2);
        assert_eq!(report.process_ms, 1_200);
        assert_eq!(report.watcher_ms, 100);
        // An action's busy time is the product's own.
        assert_eq!(report.measurement_ms, 50);
        assert_eq!(report.product_ms, 850 + 200);
        assert_eq!(report.process_ms_per_message, Some(60.0));
        // Only the device measured over the whole window has a wall time.
        assert_eq!(report.process_percent, Some(10.0));
        assert_eq!(report.product_percent, Some(8.5));
        assert_eq!(report.paths.len(), 1, "a path without calls is left out");
        assert_eq!(report.paths[0].name, "admit_batch");
        assert_eq!(report.paths[0].calls, 14);
        assert!((report.paths[0].total_ms - 500.0).abs() < 1e-9);
        assert_eq!(report.write_churn[0].bytes, 1_010);
        assert!(!report.per_device[1].whole_window);
        assert!(report.markdown().contains("| admit_batch | 14 |"));
    }

    #[test]
    fn memory_merges_sites_by_signature_and_tables_by_name() {
        let one = PerfSample::from_answer(&answer(3, 0, 0, 0, 0), "d1", 0, 7, process(0));
        let two = PerfSample::from_answer(&answer(5, 0, 0, 0, 0), "d2", 0, 8, process(0));
        assert_eq!(one.memory.heap_live_bytes, Some(100_000_000));
        assert_eq!(one.memory.heap_sites.len(), 2);
        assert_eq!(one.memory.components["authorities"], 3);
        let sites = merge_sites([&one, &two]);
        assert_eq!(sites[0].signature, "redb::cache <- hub_store::read");
        assert_eq!(sites[0].live_bytes, 120_000_000);
        assert_eq!(sites[0].bots, 2);
        assert_eq!(sites[0].share, Some(0.6));
        assert_eq!(sites[1].live_bytes, 40_000_000);
        let tables = merge_components([&one, &two]);
        assert_eq!(tables[0].name, "gossip_seen_operations");
        assert_eq!((tables[0].total, tables[0].max), (16, 10));
        assert_eq!(tables[0].max_device, "d2");
        let unprofiled = PerfSample::from_answer(&json!({}), "d3", 0, 9, None);
        assert_eq!(unprofiled.memory.heap_live_bytes, None);
        assert_eq!(merge_sites([&unprofiled]), Vec::new());
        let report = memory(&BTreeMap::from([
            ("d1".to_owned(), one),
            ("d3".to_owned(), unprofiled),
        ]));
        assert!(
            report.summary.contains("median live heap 100.0 MB"),
            "{}",
            report.summary
        );
        assert!(
            report.summary.contains("`redb::cache` 60%"),
            "{}",
            report.summary
        );
    }

    #[test]
    fn the_file_line_takes_the_tables_from_the_file() {
        let mut sample = StoreSample {
            device: "d1".to_owned(),
            ..StoreSample::default()
        };
        sample.parts.insert("hubRedb".to_owned(), 1_000);
        sample.categories.insert(
            "messages".to_owned(),
            TableRow {
                entries: 1,
                stored: 300,
                fragmented: 50,
                metadata: 100,
            },
        );
        let line = file_line(&sample);
        assert_eq!(
            (line.file, line.live, line.fragmented, line.free),
            (1_000, 400, 50, 550)
        );
    }

    #[test]
    fn catch_up_counts_pages_from_the_first_after_the_join() {
        let received = CatchUpRow {
            history_pages: 3,
            history_page_bytes: 3_000,
            first_history_page_ms: 12_000,
            last_history_page_ms: 20_000,
            pull_answers: 2,
            pull_operations: 40,
            pull_bytes: 500,
            first_pull_answer_ms: 11_000,
            last_pull_answer_ms: 15_000,
        };
        let breakdown = catch_up_breakdown(10_000, &received);
        assert_eq!(breakdown.first_page_ms, Some(1_000));
        assert_eq!(breakdown.pages, 5);
        assert_eq!(breakdown.ms_per_page, Some(2_250.0));
        assert_eq!(breakdown.bytes, 3_500);
        let nothing = catch_up_breakdown(10_000, &CatchUpRow::default());
        assert_eq!(nothing.first_page_ms, None);
        assert_eq!(nothing.ms_per_page, None);
    }
}
