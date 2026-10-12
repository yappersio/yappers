//! Each chaos episode's verdict and the report's "Chaos episodes" section:
//! per episode, who went away when, what changed meanwhile, how long each
//! returning device took to catch up; per kind, the catch-up latency. An
//! episode passes when every device it took away came back ready and showed
//! everything that changed while it was away within the deadline, with no
//! crash, panic, startup failure or hang on its devices during it.

use std::{collections::BTreeMap, fmt::Write};

use serde::Serialize;
use serde_json::{Value, json};

use super::{Chaos, DeviceCatchUp, plan::KINDS};
use crate::orch::{ledger::Ledger, verify::Finding};

/// One episode's verdict.
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct EpisodeVerdict {
    pub id: String,
    pub kind: String,
    pub account: String,
    pub space: Option<String>,
    /// `PASS`, `FAIL` or `NOT RUN`.
    pub verdict: String,
    pub devices: Vec<DeviceCatchUp>,
    /// Process incidents on its devices while it ran.
    pub incidents: Vec<String>,
}

/// Catch-up latency of one episode kind.
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct KindLatency {
    pub kind: String,
    pub episodes: usize,
    /// Returning devices checked.
    pub devices: usize,
    pub in_time: usize,
    /// Matched, but after the deadline.
    pub late: usize,
    /// Never matched before the checks stopped, or never came back.
    pub missed: usize,
    pub p50_ms: Option<u64>,
    pub p95_ms: Option<u64>,
    pub max_ms: Option<u64>,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ChaosReport {
    pub pass: bool,
    pub deadline_s: u64,
    pub poll_s: u64,
    /// The activity window's start, for times relative to it.
    pub activity_start: u64,
    pub episodes: Vec<EpisodeVerdict>,
    pub latency: Vec<KindLatency>,
    /// Hard findings for the run: what each device missed at its deadline,
    /// devices that did not come back, episodes that did not run.
    pub findings: Vec<Finding>,
}

fn percentile(sorted: &[u64], percent: usize) -> Option<u64> {
    if sorted.is_empty() {
        return None;
    }
    let rank = (percent * sorted.len()).div_ceil(100).max(1);
    sorted.get(rank - 1).copied()
}

/// Every episode's verdict, from the records and the ledger.
#[must_use]
pub fn analyze(chaos: &Chaos, ledger: &Ledger) -> ChaosReport {
    let records = chaos.records();
    let mut episodes = Vec::new();
    let mut findings = Vec::new();
    for planned in &chaos.plan.episodes {
        let Some(record) = records.iter().find(|record| record.id == planned.id) else {
            findings.push(Finding {
                category: "chaos_episode_not_run".to_owned(),
                hard: true,
                device: None,
                account: Some(planned.account.clone()),
                item: None,
                detail: format!(
                    "{} {} was planned but did not run (the run ended first)",
                    planned.id, planned.kind
                ),
            });
            episodes.push(EpisodeVerdict {
                id: planned.id.clone(),
                kind: planned.kind.clone(),
                account: planned.account.clone(),
                space: planned.space.clone(),
                verdict: "NOT RUN".to_owned(),
                devices: Vec::new(),
                incidents: Vec::new(),
            });
            continue;
        };
        let mut pass = record.devices.len() == planned.steps.len();
        for device in &record.devices {
            let label = format!("{} {}", record.id, record.kind);
            match (device.down_at, device.ready_at) {
                (None, _) => {
                    pass = false;
                    findings.push(Finding {
                        category: "chaos_episode_not_run".to_owned(),
                        hard: true,
                        device: Some(device.device.clone()),
                        account: Some(record.account.clone()),
                        item: None,
                        detail: format!(
                            "{label}: {}",
                            device.error.as_deref().unwrap_or("not taken down")
                        ),
                    });
                }
                (Some(_), None) => {
                    pass = false;
                    findings.push(Finding {
                        category: "chaos_restart_failed".to_owned(),
                        hard: true,
                        device: Some(device.device.clone()),
                        account: Some(record.account.clone()),
                        item: None,
                        detail: format!(
                            "{label}: did not come back ready: {}",
                            device.error.as_deref().unwrap_or("unknown")
                        ),
                    });
                }
                (Some(_), Some(_)) => {
                    if !device.in_time {
                        pass = false;
                        let late = device.latency_ms.map_or_else(
                            || match device.end_match {
                                Some(true) => "; it matched at the end of the run".to_owned(),
                                Some(false) => {
                                    "; it still did not match at the end of the run".to_owned()
                                }
                                None => String::new(),
                            },
                            |ms| format!("; it matched after {:.1} s", ms as f64 / 1_000.0),
                        );
                        findings.extend(device.findings.iter().cloned().map(|mut finding| {
                            finding.detail.push_str(&late);
                            finding
                        }));
                    }
                }
            }
        }
        let started = record.started_at.unwrap_or(0);
        let ended = record.ended_at.unwrap_or(u64::MAX);
        let incidents: Vec<String> = ledger
            .incidents
            .iter()
            .filter(|incident| {
                (started..=ended).contains(&incident.at)
                    && planned
                        .steps
                        .iter()
                        .any(|step| step.device == incident.device)
            })
            .map(|incident| {
                format!(
                    "{} on {}: {}",
                    incident.kind, incident.device, incident.detail
                )
            })
            .collect();
        pass &= incidents.is_empty();
        episodes.push(EpisodeVerdict {
            id: record.id.clone(),
            kind: record.kind.clone(),
            account: record.account.clone(),
            space: record.space.clone(),
            verdict: if pass { "PASS" } else { "FAIL" }.to_owned(),
            devices: record.devices.clone(),
            incidents,
        });
    }
    let latency = KINDS
        .iter()
        .map(|kind| {
            let of_kind: Vec<&EpisodeVerdict> = episodes
                .iter()
                .filter(|episode| episode.kind == *kind)
                .collect();
            let devices: Vec<&DeviceCatchUp> = of_kind
                .iter()
                .flat_map(|episode| episode.devices.iter())
                .collect();
            let mut values: Vec<u64> = devices
                .iter()
                .filter(|device| device.in_time)
                .filter_map(|device| device.latency_ms)
                .collect();
            values.sort_unstable();
            let late = devices
                .iter()
                .filter(|device| !device.in_time && device.latency_ms.is_some())
                .count();
            KindLatency {
                kind: (*kind).to_owned(),
                episodes: of_kind.len(),
                devices: devices.len(),
                in_time: values.len(),
                late,
                missed: devices.len() - values.len() - late,
                p50_ms: percentile(&values, 50),
                p95_ms: percentile(&values, 95),
                max_ms: values.last().copied(),
            }
        })
        .collect();
    ChaosReport {
        pass: findings.is_empty() && episodes.iter().all(|episode| episode.verdict == "PASS"),
        deadline_s: chaos.config.chaos.catch_up_deadline_s,
        poll_s: chaos.config.chaos.catch_up_poll_s,
        activity_start: ledger.activity_start.unwrap_or(ledger.started_at),
        episodes,
        latency,
        findings,
    }
}

fn fmt_ms(value: Option<u64>) -> String {
    value.map_or_else(
        || "-".to_owned(),
        |ms| format!("{:.1}s", ms as f64 / 1_000.0),
    )
}

/// The device's suffix (`d2` of `a03-d2`), for compact cells.
fn short(device: &str) -> &str {
    device.rsplit_once('-').map_or(device, |(_, suffix)| suffix)
}

impl ChaosReport {
    fn rel(&self, at: Option<u64>) -> String {
        at.map_or_else(
            || "-".to_owned(),
            |at| {
                format!(
                    "{:.0}",
                    at.saturating_sub(self.activity_start) as f64 / 1_000.0
                )
            },
        )
    }

    fn catch_up_cell(&self, device: &DeviceCatchUp) -> String {
        let name = short(&device.device);
        if device.down_at.is_none() {
            return format!("{name} not taken down");
        }
        if device.ready_at.is_none() {
            return format!("{name} did not come back");
        }
        match (device.in_time, device.latency_ms) {
            (true, Some(ms)) => format!("{name} {}", fmt_ms(Some(ms))),
            (false, Some(ms)) => format!("{name} {} (late)", fmt_ms(Some(ms))),
            _ => format!(
                "{name} >{}s{}",
                self.deadline_s,
                match device.end_match {
                    Some(true) => " (matched at end)",
                    Some(false) => " (not at end either)",
                    None => "",
                }
            ),
        }
    }

    #[must_use]
    pub fn markdown(&self) -> String {
        let mut md = String::new();
        let passed = self
            .episodes
            .iter()
            .filter(|episode| episode.verdict == "PASS")
            .count();
        let _ = writeln!(
            md,
            "## Chaos episodes\n\nVerdict: **{}**, {passed} of {} episodes pass. Every device back from an episode must show what changed while it was away (items sent, edited, deleted, reacted to or pinned; members joining or removed, roles, new channels, friends; in the order written) within {} s of its ready event; its view is read every {} s and judged against the ledger as of that event. Latency: ready event to the end of the first matching read. `chaos-plan.json` holds the schedule and the random actions, `chaos-ledger.json` each episode's record. Times are seconds into the activity window.",
            if self.pass { "PASS" } else { "FAIL" },
            self.episodes.len(),
            self.deadline_s,
            self.poll_s
        );
        let _ = writeln!(
            md,
            "\n### Catch-up latency by kind\n\n| kind | episodes | returning devices | in time | late | missed | p50 | p95 | max |\n|---|---|---|---|---|---|---|---|---|"
        );
        for row in &self.latency {
            let _ = writeln!(
                md,
                "| {} | {} | {} | {} | {} | {} | {} | {} | {} |",
                row.kind,
                row.episodes,
                row.devices,
                row.in_time,
                row.late,
                row.missed,
                fmt_ms(row.p50_ms),
                fmt_ms(row.p95_ms),
                fmt_ms(row.max_ms)
            );
        }
        let _ = writeln!(
            md,
            "\n### Episodes\n\n| episode | kind | account | devices (mode) | away (down-ready) | changed while away | catch-up | verdict |\n|---|---|---|---|---|---|---|---|"
        );
        for episode in &self.episodes {
            let devices: Vec<String> = episode
                .devices
                .iter()
                .map(|device| {
                    let role = if device.role.is_empty() {
                        String::new()
                    } else {
                        format!(" {}", device.role)
                    };
                    format!("{}{role} ({})", device.device, device.mode)
                })
                .collect();
            let away: Vec<String> = episode
                .devices
                .iter()
                .map(|device| {
                    format!(
                        "{} {}-{}",
                        short(&device.device),
                        self.rel(device.down_at),
                        self.rel(device.ready_at)
                    )
                })
                .collect();
            let items = episode
                .devices
                .iter()
                .map(|device| device.items)
                .max()
                .unwrap_or(0);
            let state = episode
                .devices
                .iter()
                .map(|device| device.state)
                .max()
                .unwrap_or(0);
            let catch_up: Vec<String> = episode
                .devices
                .iter()
                .map(|device| self.catch_up_cell(device))
                .collect();
            let _ = writeln!(
                md,
                "| {} | {} | {}{} | {} | {} | {items} items, {state} state | {} | {} |",
                episode.id,
                episode.kind,
                episode.account,
                episode
                    .space
                    .as_deref()
                    .map_or_else(String::new, |space| format!(" in {space}")),
                devices.join(", "),
                away.join(", "),
                catch_up.join(", "),
                episode.verdict
            );
        }
        for episode in self
            .episodes
            .iter()
            .filter(|episode| episode.verdict != "PASS")
        {
            let _ = writeln!(
                md,
                "\n### {} {}: {}\n",
                episode.id, episode.kind, episode.verdict
            );
            for incident in &episode.incidents {
                let _ = writeln!(md, "- incident: {incident}");
            }
            for device in &episode.devices {
                if let Some(error) = &device.error {
                    let _ = writeln!(md, "- {}: {error}", device.device);
                }
                for finding in device.findings.iter().take(10) {
                    let _ = writeln!(
                        md,
                        "- {} `{}` item {}: {}",
                        device.device,
                        finding.category,
                        finding.item.as_deref().unwrap_or("-"),
                        finding.detail.replace('\n', " ")
                    );
                }
                if device.findings.len() > 10 {
                    let _ = writeln!(
                        md,
                        "- {}: {} more in report.json",
                        device.device,
                        device.findings.len() - 10
                    );
                }
            }
        }
        md
    }
}

/// Adds the chaos section to the report; its findings are already among the
/// run's (they fail it), a failed episode fails it too.
pub fn attach(report: &ChaosReport, pass: &mut bool, json: &mut Value, markdown: &mut String) {
    if !report.pass && *pass {
        *pass = false;
        json["summary"]["verdict"] = json!("FAIL");
        *markdown = markdown.replacen("# Yappers bot swarm: PASS", "# Yappers bot swarm: FAIL", 1);
    }
    json["summary"]["chaosVerdict"] = json!(if report.pass { "PASS" } else { "FAIL" });
    json["chaos"] = serde_json::to_value(report).unwrap_or(Value::Null);
    let by_kind: BTreeMap<&str, usize> =
        report
            .episodes
            .iter()
            .fold(BTreeMap::new(), |mut counts, episode| {
                *counts.entry(episode.kind.as_str()).or_default() += 1;
                counts
            });
    json["summary"]["chaosEpisodes"] = json!(by_kind);
    let section = report.markdown();
    match markdown.find("\n## Phases") {
        Some(at) => markdown.insert_str(at, &format!("\n{section}")),
        None => markdown.push_str(&section),
    }
}

#[cfg(test)]
mod tests {
    use super::{percentile, short};

    #[test]
    fn cells_and_percentiles() {
        assert_eq!(short("a03-d2"), "d2");
        assert_eq!(short("x"), "x");
        assert_eq!(percentile(&[10, 20, 30, 40], 95), Some(40));
        assert_eq!(percentile(&[], 50), None);
    }
}
