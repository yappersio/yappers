//! The intensive run's report: the detectors over everything recorded, a
//! verdict per detector, and the "Intensive" section of `report.md` and
//! `report.json`, with `intensive/proc.csv`, `intensive/store.csv` and
//! `intensive-ledger.json` beside them.

use std::{
    collections::{BTreeMap, BTreeSet},
    fmt::Write as _,
};

use serde::Serialize;
use serde_json::{Value, json};

use super::{
    Intensive, Records,
    analysis::{
        self, Delivery, DiskRow, LinkReport, MemoryRow, RecoveryRow, Verdict, WaveSpan, WindowRow,
        at, finding,
    },
};
use crate::orch::{ledger::Ledger, verify::Finding};

#[derive(Clone, Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct IntensiveReport {
    pub profile: String,
    pub pass: bool,
    pub verdicts: Vec<Verdict>,
    pub waves: Vec<RecoveryRow>,
    pub memory: Vec<MemoryRow>,
    pub disk: Vec<DiskRow>,
    pub latency: Vec<WindowRow>,
    pub commands: Vec<WindowRow>,
    pub latency_trend: Option<(u64, u64, bool)>,
    pub command_trend: Option<(u64, u64, bool)>,
    pub link_reports: usize,
    pub timeouts: BTreeMap<String, u64>,
    pub never_seen_pairs: usize,
    /// The step's own findings, which the run's verdict counts.
    pub findings: Vec<Finding>,
    /// The run's other findings each detector reads, by detector.
    pub related: BTreeMap<String, Vec<Finding>>,
}

/// Commands whose time is the harness's or the product's slow paths by
/// design; the command latency windows leave them out.
const SLOW_BY_DESIGN: &[&str] = &[
    "dump",
    "space_digest",
    "store_stats",
    "wait_ready",
    "approve_pairing",
    "start_device_pairing_from_code",
    "fetch_verify",
    "quit",
    "rescan",
    "perf_stats",
];

fn deliveries(intensive: &Intensive, ledger: &Ledger) -> Vec<Delivery> {
    // A device receives what is sent after it joined its account (its pairing
    // ended; the first device from the start), while it is the account's: an
    // unpaired spare and a device the life loop removed receive nothing.
    let ready_at: BTreeMap<&str, u64> = ledger
        .pairings
        .iter()
        .filter_map(|pairing| Some((pairing.device.as_str(), pairing.ready_at?)))
        .collect();
    let mut by_account: BTreeMap<&str, Vec<(&str, u64)>> = BTreeMap::new();
    for (device, record) in &ledger.devices {
        if record.device_id.is_none()
            || ledger.life_unpaired.contains(device)
            || ledger.life_removed_devices.contains(device)
        {
            continue;
        }
        by_account
            .entry(record.account.as_str())
            .or_default()
            .push((
                device.as_str(),
                ready_at.get(device.as_str()).copied().unwrap_or(0),
            ));
    }
    let mut out = Vec::new();
    for item in ledger.items.values() {
        if item.outcome != "ok" || item.uncertain {
            continue;
        }
        let (Some(sent_at), Some(to)) = (item.sent_at, item.to.as_deref()) else {
            continue;
        };
        let mut recipients: Vec<String> = by_account
            .get(to)
            .into_iter()
            .flatten()
            .filter(|(_, joined)| *joined <= sent_at)
            .map(|(device, _)| (*device).to_owned())
            .collect();
        recipients.extend(
            by_account
                .get(item.from.as_str())
                .into_iter()
                .flatten()
                .filter(|(device, joined)| {
                    Some(*device) != item.device.as_deref() && *joined <= sent_at
                })
                .map(|(device, _)| (*device).to_owned()),
        );
        out.push(Delivery {
            nonce: item.nonce.clone(),
            sent_at,
            recipients,
            departed_at: BTreeMap::new(),
        });
    }
    if let Some(life) = intensive.life() {
        let snapshot = life.snapshot();
        for message in snapshot
            .messages
            .iter()
            .filter(|message| message.outcome == "ok")
        {
            let mut recipients = Vec::new();
            let mut departed_at = BTreeMap::new();
            for (account, devices) in &message.readers {
                if *account == message.from {
                    continue;
                }
                let departure = message
                    .space
                    .as_deref()
                    .and_then(|space| snapshot.departure(space, account));
                for device in devices {
                    if ledger.life_unpaired.contains(device)
                        || ledger.life_removed_devices.contains(device)
                    {
                        continue;
                    }
                    recipients.push(device.clone());
                    if let Some(at) = departure {
                        departed_at.insert(device.clone(), at);
                    }
                }
            }
            out.push(Delivery {
                nonce: message.nonce.clone(),
                sent_at: message.sent_at,
                recipients,
                departed_at,
            });
        }
    }
    out
}

/// Runs every detector. `others` are the run's other findings (end
/// verification, life oracle, process incidents); `logs` each device's bot
/// log text with its clock offset.
#[must_use]
#[allow(clippy::too_many_lines)]
pub fn analyze(
    intensive: &Intensive,
    ledger: &Ledger,
    others: &[Finding],
    logs: &BTreeMap<String, (String, i64)>,
) -> IntensiveReport {
    let records = intensive.snapshot();
    let limits = &intensive.config.intensive.thresholds;
    let start = records.activity_start;
    let end = records.activity_end.max(start);
    let warmup_end = start + intensive.plan.warmup_ms;
    let mut findings = records.findings.clone();

    let waves: Vec<WaveSpan> = records
        .waves
        .iter()
        .map(|wave| WaveSpan {
            id: wave.plan.id.clone(),
            kind: wave.plan.kind.clone(),
            start: wave.started_at,
            end: wave.ended_at,
            calm_end: start + wave.plan.calm_end_ms,
            jitter_only: wave.plan.jitter_only(),
            devices: wave.devices.clone(),
        })
        .collect();

    // Memory.
    let (memory, memory_findings) = analysis::memory(&records.procs, warmup_end, start, limits);
    // Disk.
    let deliveries = deliveries(intensive, ledger);
    let seen = &ledger.seen;
    let items = |device: &str, from: u64, to: u64| -> u64 {
        let received = seen
            .iter()
            .filter(|((seen_on, _), at)| seen_on == device && **at >= from && **at <= to)
            .count();
        let sent = ledger
            .items
            .values()
            .filter(|item| {
                item.device.as_deref() == Some(device)
                    && item.sent_at.is_some_and(|at| at >= from && at <= to)
            })
            .count();
        (received + sent) as u64
    };
    let (disk, disk_findings) = analysis::disk(&records.stores, warmup_end, start, limits, items);
    // Slowdown.
    let online = |device: &str, moment: u64| ledger.online_at(device, moment);
    let latencies = analysis::latencies(&deliveries, seen, online);
    let window_ms = intensive.config.intensive.window_s.max(60) * 1_000;
    let latency = analysis::windows(&latencies, &waves, start, window_ms);
    let latency_trend = analysis::degradation(&latencies, &waves, warmup_end, end, limits);
    let calls = intensive.watch.samples();
    let mut timeouts: BTreeMap<String, u64> = BTreeMap::new();
    let command_samples: Vec<(u64, u64)> = calls
        .iter()
        .filter(|call| !SLOW_BY_DESIGN.contains(&call.cmd.as_str()))
        .filter(|call| call.started >= start && call.started <= end)
        .filter(|call| call.error.is_none())
        .map(|call| (call.started, call.finished.saturating_sub(call.started)))
        .collect();
    for call in &calls {
        if call.error.as_deref() == Some("timeout") {
            *timeouts.entry(call.cmd.clone()).or_default() += 1;
        }
    }
    let commands = analysis::windows(&command_samples, &waves, start, window_ms);
    let command_trend = analysis::degradation(&command_samples, &waves, warmup_end, end, limits);
    let mut slowdown_findings = Vec::new();
    if let Some((early, late, true)) = latency_trend {
        slowdown_findings.push(finding(
            "intensive_slowdown",
            true,
            None,
            None,
            format!(
                "send to first seen p95 in calm periods went from {early} ms (first third after \
                 warm-up) to {late} ms (last third); look at the latency windows below and \
                 intensive/store.csv (store growth) for the devices behind it"
            ),
        ));
    }
    if let Some((early, late, true)) = command_trend {
        slowdown_findings.push(finding(
            "intensive_command_slowdown",
            false,
            None,
            None,
            format!(
                "bot command p95 in calm periods went from {early} ms to {late} ms; look at the \
                 command windows below and perf_stats' busy paths"
            ),
        ));
    }
    // Hangs.
    let mut hang_findings = Vec::new();
    for (cmd, count) in &timeouts {
        hang_findings.push(finding(
            "intensive_command_timeouts",
            false,
            None,
            Some(cmd),
            format!(
                "`{cmd}` timed out {count} times; the devices and times are in \
                 intensive/commands.csv"
            ),
        ));
    }
    // Recovery.
    let reports: Vec<LinkReport> = logs
        .iter()
        .flat_map(|(device, (text, offset))| analysis::link_reports(device, text, *offset))
        .collect();
    let (recovery, recovery_findings) = analysis::recovery(
        &waves,
        &deliveries,
        seen,
        online,
        &reports,
        end,
        start,
        limits,
    );
    let never_seen = analysis::never_seen(&deliveries, seen).len();

    findings.extend(memory_findings.into_iter().map(|mut found| {
        if found.category == "intensive_memory_leak"
            && let Some(device) = found.device.clone()
            && let Some(row) = memory
                .iter()
                .filter(|row| row.device == device)
                .max_by(|a, b| a.rss_mib_per_hour.total_cmp(&b.rss_mib_per_hour))
        {
            found.detail.push_str(&component_growth(
                &records.stores,
                &device,
                row.from,
                row.to,
            ));
        }
        found
    }));
    findings.extend(disk_findings);
    findings.extend(slowdown_findings);
    findings.extend(hang_findings);
    findings.extend(recovery_findings);

    let mut related: BTreeMap<String, Vec<Finding>> = BTreeMap::new();
    for other in others {
        if let Some(bucket) = analysis::bucket(&other.category) {
            related
                .entry(bucket.to_owned())
                .or_default()
                .push(other.clone());
        }
    }
    let own = |prefixes: &[&str]| -> Vec<Finding> {
        findings
            .iter()
            .filter(|finding| {
                prefixes
                    .iter()
                    .any(|prefix| finding.category.starts_with(prefix))
            })
            .cloned()
            .collect()
    };
    let with_related = |mut list: Vec<Finding>, bucket: &str| {
        list.extend(related.get(bucket).cloned().unwrap_or_default());
        list
    };
    let restarts = records.restarts.len();
    let verdicts = vec![
        analysis::verdict(
            "memory",
            &own(&["intensive_memory", "intensive_resource"]),
            memory
                .iter()
                .any(|row| row.to - row.from >= limits.leak_min_span_s * 1_000),
            format!(
                "{} process lifetimes fitted ({} long enough to judge, {} min); steepest {:.1} MiB/h",
                memory.len(),
                memory
                    .iter()
                    .filter(|row| row.to - row.from >= limits.leak_min_span_s * 1_000)
                    .count(),
                limits.leak_min_span_s / 60,
                memory
                    .iter()
                    .map(|row| row.rss_mib_per_hour)
                    .fold(0.0_f64, f64::max)
            ),
        ),
        analysis::verdict(
            "disk",
            &own(&["intensive_store_bloat", "intensive_store_fragmented"]),
            !disk.is_empty(),
            format!("{} devices sampled", disk.len()),
        ),
        analysis::verdict(
            "slowdown",
            &own(&["intensive_slowdown", "intensive_command_slowdown"]),
            latency_trend.is_some(),
            format!(
                "latency p95 early/late {}; command p95 early/late {}",
                latency_trend.map_or("n/a".to_owned(), |(a, b, _)| format!("{a}/{b} ms")),
                command_trend.map_or("n/a".to_owned(), |(a, b, _)| format!("{a}/{b} ms"))
            ),
        ),
        analysis::verdict(
            "hangs",
            &with_related(own(&["intensive_command", "intensive_shutdown"]), "hangs"),
            true,
            format!(
                "{} commands stuck past their bound, {} timeouts",
                records.stuck.len(),
                timeouts.values().sum::<u64>()
            ),
        ),
        analysis::verdict(
            "loss",
            &with_related(Vec::new(), "loss"),
            !deliveries.is_empty(),
            format!(
                "{} deliveries accounted; {never_seen} device/item pairs never reported seen (the \
                 end verification is the authority)",
                deliveries.len()
            ),
        ),
        analysis::verdict(
            "corruption",
            &with_related(
                own(&[
                    "intensive_restart",
                    "intensive_sibling",
                    "intensive_member",
                    "intensive_dm_sides",
                    "intensive_governance",
                    "intensive_store_integrity",
                ]),
                "corruption",
            ),
            restarts > 0,
            format!("{restarts} restarts checked"),
        ),
        analysis::verdict(
            "recovery",
            &own(&[
                "intensive_slow_recovery",
                "intensive_bitrate",
                "intensive_wave_not_exercised",
            ]),
            recovery.iter().any(|row| row.drain_ms.is_some()),
            format!(
                "{} waves; slowest drain {} s; {} voice link reports",
                recovery.len(),
                recovery
                    .iter()
                    .filter_map(|row| row.drain_ms)
                    .max()
                    .unwrap_or(0)
                    / 1_000,
                reports.len()
            ),
        ),
        analysis::verdict(
            "coverage",
            &own(&["coverage_rank_", "coverage_"]),
            !records.coverage.is_empty(),
            format!(
                "{} rounds, {} failed",
                records.coverage.len(),
                records.coverage.iter().filter(|round| !round.pass).count()
            ),
        ),
    ];
    let pass = findings.iter().all(|finding| !finding.hard);
    IntensiveReport {
        profile: intensive.config.intensive.profile.clone(),
        pass,
        verdicts,
        waves: recovery,
        memory,
        disk,
        latency,
        commands,
        latency_trend,
        command_trend,
        link_reports: reports.len(),
        timeouts,
        never_seen_pairs: never_seen,
        findings,
        related,
    }
}

/// What grew in the app's own memory components on `device` between `from`
/// and `to` (the store samples nearest inside), largest first.
fn component_growth(stores: &[analysis::StoreSample], device: &str, from: u64, to: u64) -> String {
    let inside: Vec<&analysis::StoreSample> = stores
        .iter()
        .filter(|sample| sample.device == device && sample.at >= from && sample.at <= to)
        .filter(|sample| !sample.components.is_empty())
        .collect();
    let (Some(first), Some(last)) = (inside.first(), inside.last()) else {
        return "; no memory component samples in that span".to_owned();
    };
    let mut growth: Vec<(String, i64)> = last
        .components
        .iter()
        .map(|(name, bytes)| {
            let before = first.components.get(name).copied().unwrap_or(0);
            (
                name.clone(),
                i64::try_from(*bytes).unwrap_or(i64::MAX) - i64::try_from(before).unwrap_or(0),
            )
        })
        .collect();
    growth.sort_by_key(|(_, bytes)| std::cmp::Reverse(*bytes));
    format!(
        "; app memory components grew: {}",
        growth
            .iter()
            .take(4)
            .map(|(name, bytes)| format!("{name} {:+.1} MiB", *bytes as f64 / 1_048_576.0))
            .collect::<Vec<_>>()
            .join(", ")
    )
}

fn csvs(intensive: &Intensive, records: &Records) {
    let directory = intensive.run_dir().join("intensive");
    let _ = std::fs::create_dir_all(&directory);
    let mut proc = String::from("at_ms,device,pid,rss_bytes,private_bytes,handles,threads\n");
    for sample in &records.procs {
        let _ = writeln!(
            proc,
            "{},{},{},{},{},{},{}",
            sample.at,
            sample.device,
            sample.pid,
            sample.rss.map_or(String::new(), |v| v.to_string()),
            sample.private.map_or(String::new(), |v| v.to_string()),
            sample.handles.map_or(String::new(), |v| v.to_string()),
            sample.threads.map_or(String::new(), |v| v.to_string()),
        );
    }
    let _ = std::fs::write(directory.join("proc.csv"), proc);
    let mut store = String::from("at_ms,device,total,redb,blobs,stored,fragmented,table_ms\n");
    for sample in &records.stores {
        let _ = writeln!(
            store,
            "{},{},{},{},{},{},{},{}",
            sample.at,
            sample.device,
            sample.total,
            sample.redb,
            sample.blobs,
            sample.stored,
            sample.fragmented,
            sample.table_ms
        );
    }
    let _ = std::fs::write(directory.join("store.csv"), store);
    let mut components = String::from(
        "at_ms,device,component,bytes
",
    );
    for sample in &records.stores {
        for (name, bytes) in &sample.components {
            let _ = writeln!(components, "{},{},{name},{bytes}", sample.at, sample.device);
        }
    }
    let _ = std::fs::write(directory.join("memory-components.csv"), components);
    let mut commands = String::from("started_ms,finished_ms,device,cmd,error\n");
    for call in intensive.watch.samples() {
        let _ = writeln!(
            commands,
            "{},{},{},{},{}",
            call.started,
            call.finished,
            call.device,
            call.cmd,
            call.error.unwrap_or_default().replace(',', ";")
        );
    }
    let _ = std::fs::write(directory.join("commands.csv"), commands);
}

/// Adds the section to the run's report and writes the step's files.
#[allow(clippy::too_many_lines)]
pub fn attach(
    report: &IntensiveReport,
    intensive: &Intensive,
    pass: &mut bool,
    json_report: &mut Value,
    markdown: &mut String,
) {
    let records = intensive.snapshot();
    csvs(intensive, &records);
    if let Ok(bytes) = serde_json::to_vec_pretty(&records) {
        let _ = std::fs::write(intensive.run_dir().join("intensive-ledger.json"), bytes);
    }
    *pass &= report.pass;
    json_report["intensive"] = json!(report);
    let start = records.activity_start;
    let mut md = String::new();
    let _ = writeln!(md, "\n## Intensive ({})\n", report.profile);
    let _ = writeln!(
        md,
        "Network shaping is in process (bot hooks under `swarm-hooks`), not a packet shaper: \
         see `docs/operations/bot-swarm.md`, \"Intensive run\".\n"
    );
    let _ = writeln!(md, "| detector | verdict | hard | soft | summary |");
    let _ = writeln!(md, "|---|---|---|---|---|");
    for verdict in &report.verdicts {
        let _ = writeln!(
            md,
            "| {} | **{}** | {} | {} | {} |",
            verdict.detector, verdict.verdict, verdict.hard, verdict.soft, verdict.summary
        );
    }
    let _ = writeln!(md, "\n### Waves and recovery\n");
    let _ = writeln!(
        md,
        "| wave | kind | window | devices | exercised | items | pairs | drain s | undelivered | voice reports | voice loss % | max jitter ms | min bitrate | PLC | RED |"
    );
    let _ = writeln!(
        md,
        "|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|"
    );
    for (row, wave) in report.waves.iter().zip(&records.waves) {
        let _ = writeln!(
            md,
            "| {} | {} | {}..{} | {} | {} | {} | {} | {} | {} | {} | {:.1} | {} | {} | {} | {} |",
            row.wave,
            row.kind,
            at(start, wave.started_at),
            at(start, wave.ended_at),
            wave.devices.len(),
            if wave.exercised { "yes" } else { "NO" },
            row.items,
            row.pairs,
            row.drain_ms
                .map_or("-".to_owned(), |ms| (ms / 1_000).to_string()),
            row.undelivered,
            row.voice.reports,
            row.voice.loss_pct,
            row.voice.max_jitter_ms,
            row.voice
                .min_bitrate_bps
                .map_or("-".to_owned(), |bps| bps.to_string()),
            row.voice.plc_frames,
            row.voice.red
        );
    }
    let _ = writeln!(md, "\n### Memory (steepest ten process lifetimes)\n");
    let _ = writeln!(
        md,
        "| device | pid | from | to | samples | RSS MiB first/last/peak | MiB/h | R^2 | handles/h | threads/h |"
    );
    let _ = writeln!(md, "|---|---|---|---|---|---|---|---|---|---|");
    let mut memory: Vec<&MemoryRow> = report.memory.iter().collect();
    memory.sort_by(|a, b| b.rss_mib_per_hour.total_cmp(&a.rss_mib_per_hour));
    for row in memory.iter().take(10) {
        let _ = writeln!(
            md,
            "| {} | {} | {} | {} | {} | {:.0}/{:.0}/{:.0} | {:.1} | {:.2} | {} | {} |",
            row.device,
            row.pid,
            at(start, row.from),
            at(start, row.to),
            row.samples,
            row.first_rss_mib,
            row.last_rss_mib,
            row.peak_rss_mib,
            row.rss_mib_per_hour,
            row.rss_r2,
            row.handles_per_hour
                .map_or("-".to_owned(), |v| format!("{v:.0}")),
            row.threads_per_hour
                .map_or("-".to_owned(), |v| format!("{v:.0}"))
        );
    }
    let _ = writeln!(md, "\n### Disk (largest ten databases)\n");
    let _ = writeln!(
        md,
        "| device | redb MiB start/end | blobs MiB | items | KiB/item | fragmented |"
    );
    let _ = writeln!(md, "|---|---|---|---|---|---|");
    let mut disk: Vec<&DiskRow> = report.disk.iter().collect();
    disk.sort_by_key(|row| std::cmp::Reverse(row.redb_end));
    #[allow(clippy::cast_precision_loss)]
    for row in disk.iter().take(10) {
        let _ = writeln!(
            md,
            "| {} | {:.1}/{:.1} | {:.1} | {} | {} | {:.0}% |",
            row.device,
            row.redb_start as f64 / 1_048_576.0,
            row.redb_end as f64 / 1_048_576.0,
            row.blobs_end as f64 / 1_048_576.0,
            row.items,
            row.bytes_per_item
                .map_or("-".to_owned(), |bytes| format!("{:.1}", bytes / 1024.0)),
            row.fragmented_share * 100.0
        );
    }
    let _ = writeln!(
        md,
        "\n### Latency per window (send to first seen; commands)\n"
    );
    let _ = writeln!(
        md,
        "| window from | items | calm | p50 ms | p95 ms | max ms | calm p95 | commands | cmd p95 ms | cmd calm p95 |"
    );
    let _ = writeln!(md, "|---|---|---|---|---|---|---|---|---|---|");
    let commands: BTreeMap<usize, &WindowRow> = report
        .commands
        .iter()
        .map(|row| (row.window, row))
        .collect();
    for row in &report.latency {
        let command = commands.get(&row.window);
        let _ = writeln!(
            md,
            "| {} | {} | {} | {} | {} | {} | {} | {} | {} | {} |",
            at(start, row.from),
            row.samples,
            row.calm_samples,
            row.p50_ms,
            row.p95_ms,
            row.max_ms,
            row.calm_p95_ms,
            command.map_or(0, |command| command.samples),
            command.map_or(0, |command| command.p95_ms),
            command.map_or(0, |command| command.calm_p95_ms)
        );
    }
    if !records.restarts.is_empty() {
        let _ = writeln!(md, "\n### Restarts\n");
        let _ = writeln!(
            md,
            "| device | phase | mode | at | quit ms | ready ms | items before/after | missing | error |"
        );
        let _ = writeln!(md, "|---|---|---|---|---|---|---|---|---|");
        for restart in &records.restarts {
            let _ = writeln!(
                md,
                "| {} | {} | {} | {} | {} | {} | {}/{} | {} | {} |",
                restart.device,
                restart.phase,
                restart.mode,
                at(start, restart.at),
                restart.quit_ms.unwrap_or(0),
                restart.ready_ms.map_or("-".to_owned(), |ms| ms.to_string()),
                restart.items_before,
                restart.items_after,
                restart.missing.len(),
                restart.error.clone().unwrap_or_default()
            );
        }
    }
    if !records.coverage.is_empty() {
        let mut by_rank: BTreeMap<u8, (u32, u32)> = BTreeMap::new();
        for round in &records.coverage {
            let entry = by_rank.entry(round.rank).or_default();
            if round.pass {
                entry.0 += 1;
            } else {
                entry.1 += 1;
            }
        }
        let _ = writeln!(md, "\n### Coverage rotation\n");
        let _ = writeln!(md, "| rank | passed rounds | failed rounds |");
        let _ = writeln!(md, "|---|---|---|");
        for (rank, (passed, failed)) in by_rank {
            let _ = writeln!(md, "| {rank} | {passed} | {failed} |");
        }
    }
    if let Some(governance) = &records.governance {
        let _ = writeln!(md, "\n### Governance checkpoint Space\n");
        let _ = writeln!(
            md,
            "records written {} ({} refused), checkpoint {} at {}, offline member caught up at {}, \
             late joiner synced at {}{}",
            governance.records_written,
            governance.record_errors,
            governance
                .checkpoint_id
                .clone()
                .unwrap_or_else(|| "NONE".to_owned()),
            governance
                .checkpoint_at
                .map_or("-".to_owned(), |ms| at(start, ms)),
            governance
                .offline_caught_up_at
                .map_or("-".to_owned(), |ms| at(start, ms)),
            governance
                .joiner_synced_at
                .map_or("-".to_owned(), |ms| at(start, ms)),
            governance
                .error
                .as_ref()
                .map(|error| format!("; error: {error}"))
                .unwrap_or_default()
        );
    }
    if !report.timeouts.is_empty() {
        let _ = writeln!(
            md,
            "\nCommand timeouts: {}",
            report
                .timeouts
                .iter()
                .map(|(cmd, count)| format!("{cmd} x{count}"))
                .collect::<Vec<_>>()
                .join(", ")
        );
    }
    let mut listed: BTreeSet<String> = BTreeSet::new();
    if !report.findings.is_empty() {
        let _ = writeln!(md, "\n### Findings\n");
        for found in &report.findings {
            let line = format!(
                "- {} `{}`{}: {}",
                if found.hard { "HARD" } else { "soft" },
                found.category,
                found
                    .device
                    .as_deref()
                    .map(|device| format!(" on {device}"))
                    .unwrap_or_default(),
                found.detail
            );
            if listed.insert(line.clone()) {
                let _ = writeln!(md, "{line}");
            }
        }
    }
    markdown.push_str(&md);
}
