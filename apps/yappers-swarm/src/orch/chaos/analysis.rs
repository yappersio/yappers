//! Each chaos episode's verdict and the report's "Chaos episodes" section:
//! per episode, who went away when, what changed meanwhile, how long each
//! returning device took to catch up; per kind and receiving transport, the
//! catch-up latency. An episode passes when every device it took away came
//! back ready and showed everything that changed while it was away within
//! the deadline, with no crash, panic, startup failure or hang on its
//! devices during it. One that did not exercise what it is for -- a device
//! that never went away or never came back, or whose catch-up scope held no
//! changed item -- does not pass: `chaos_episode_not_exercised`. Neither
//! does a `sibling_pair_rejoin` in which C changed none of the account's
//! DMs while A and B were away (P-SIBLING-MAILBOX-CARRIER: only the
//! account's mailbox holds those for A and B, since C leaves before they
//! return); its A and B findings about C's items are listed apart.

use std::{
    collections::{BTreeMap, BTreeSet},
    fmt::Write,
};

use serde::Serialize;
use serde_json::{Value, json};

use super::{
    Chaos, DeviceCatchUp, EpisodeRecord,
    plan::{Episode, KINDS},
};
use crate::orch::{
    ledger::{Ledger, ProcessIncident},
    verify::Finding,
};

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
    /// Why it did not exercise what it is for, when it did not.
    pub not_exercised: Vec<String>,
    /// `sibling_pair_rejoin`: what C changed in the account's DMs while A
    /// and B were away and it was still up ([`carried_items`], `key kind`).
    pub carried: Vec<String>,
    /// A's and B's findings at their deadline about those items, `device:
    /// item`.
    pub carrier_missed: Vec<String>,
}

/// Catch-up latency of one episode kind on one receiving transport.
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct KindLatency {
    pub kind: String,
    /// The returning devices' transport: `public`, `relay_only` or
    /// `local_only`.
    pub endpoint_mode: String,
    /// Episodes with a returning device on that transport.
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
    /// The devices on the relay-only transport.
    pub relay_only: Vec<String>,
    pub episodes: Vec<EpisodeVerdict>,
    pub latency: Vec<KindLatency>,
    /// Hard findings for the run: what each device missed at its deadline,
    /// and episodes that did not exercise what they are for.
    pub findings: Vec<Finding>,
}

fn percentile(sorted: &[u64], percent: usize) -> Option<u64> {
    if sorted.is_empty() {
        return None;
    }
    let rank = (percent * sorted.len()).div_ceil(100).max(1);
    sorted.get(rank - 1).copied()
}

fn not_exercised(planned: &Episode, device: Option<&str>, reason: &str) -> Finding {
    Finding {
        category: "chaos_episode_not_exercised".to_owned(),
        hard: true,
        device: device.map(str::to_owned),
        account: Some(planned.account.clone()),
        item: None,
        detail: format!("{} {}: {reason}", planned.id, planned.kind),
    }
}

/// P-SIBLING-MAILBOX-CARRIER: what C of a `sibling_pair_rejoin` changed in
/// the account's DMs from B's departure to its own, as `key kind` (`dm`,
/// `edit`, `react`, `delete`): A and B are away then, and C leaves before
/// they return, so these reach them only through the account's mailbox.
/// Empty for another kind, or before B and C both went away.
#[must_use]
pub fn carried_items(planned: &Episode, record: &EpisodeRecord, ledger: &Ledger) -> Vec<String> {
    if planned.kind != "sibling_pair_rejoin" {
        return Vec::new();
    }
    let down = |role: &str| {
        record
            .devices
            .iter()
            .find(|device| device.role == role)
            .and_then(|device| device.down_at.map(|at| (device.device.as_str(), at)))
    };
    let (Some((_, from)), Some((c, to))) = (down("B"), down("C")) else {
        return Vec::new();
    };
    let within = |at: Option<u64>| at.is_some_and(|at| at >= from && at <= to);
    let mut carried = Vec::new();
    for item in ledger
        .items
        .values()
        .filter(|item| item.kind == "dm" && item.from == planned.account)
    {
        if item.device.as_deref() == Some(c) && item.outcome == "ok" && within(item.sent_at) {
            carried.push(format!("{} dm", item.key));
        }
        for change in &item.changes {
            if change.by == planned.account
                && change.device.as_deref() == Some(c)
                && change.outcome == "ok"
                && within(change.at)
            {
                carried.push(format!("{} {}", item.key, change.kind));
            }
        }
    }
    carried.sort();
    carried
}

/// One episode's verdict and the hard findings it adds to the run, from
/// what it did (`record`, none when it never ran), what C carried in a
/// `sibling_pair_rejoin` ([`carried_items`]) and the process incidents of
/// the run.
#[must_use]
pub fn judge_episode(
    planned: &Episode,
    record: Option<&EpisodeRecord>,
    carried: &[String],
    incidents: &[ProcessIncident],
) -> (EpisodeVerdict, Vec<Finding>) {
    let mut findings = Vec::new();
    let mut reasons: Vec<(String, String)> = Vec::new();
    let Some(record) = record else {
        let reason = "planned but did not run (the run ended first)";
        findings.push(not_exercised(planned, None, reason));
        return (
            EpisodeVerdict {
                id: planned.id.clone(),
                kind: planned.kind.clone(),
                account: planned.account.clone(),
                space: planned.space.clone(),
                verdict: "NOT RUN".to_owned(),
                devices: Vec::new(),
                incidents: Vec::new(),
                not_exercised: vec![reason.to_owned()],
                carried: Vec::new(),
                carrier_missed: Vec::new(),
            },
            findings,
        );
    };
    for step in &planned.steps {
        if !record
            .devices
            .iter()
            .any(|device| device.device == step.device)
        {
            reasons.push((
                step.device.clone(),
                "has no record of its absence (the episode ended first)".to_owned(),
            ));
        }
    }
    for device in &record.devices {
        let error = device.error.as_deref().unwrap_or("unknown");
        if device.down_at.is_none() {
            reasons.push((device.device.clone(), format!("never went away: {error}")));
            continue;
        }
        if device.ready_at.is_none() {
            reasons.push((
                device.device.clone(),
                format!("never came back ready: {error}"),
            ));
            continue;
        }
        if device.items == 0 {
            reasons.push((
                device.device.clone(),
                format!(
                    "nothing changed while it was away: its catch-up scope held 0 items ({} state changes)",
                    device.state
                ),
            ));
        }
        if !device.in_time {
            let late = device.latency_ms.map_or_else(
                || match device.end_match {
                    Some(true) => "; it matched at the end of the run".to_owned(),
                    Some(false) => "; it still did not match at the end of the run".to_owned(),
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
    let mut carrier_missed = Vec::new();
    if planned.kind == "sibling_pair_rejoin" {
        if let Some(c) = planned.steps.iter().find(|step| step.role == "C")
            && carried.is_empty()
        {
            reasons.push((
                c.device.clone(),
                "changed none of the account's DMs while A and B were away: their catch-up from \
                 the account's mailbox was not exercised"
                    .to_owned(),
            ));
        }
        for device in record
            .devices
            .iter()
            .filter(|device| matches!(device.role.as_str(), "A" | "B") && !device.in_time)
        {
            for finding in &device.findings {
                let Some(item) = &finding.item else { continue };
                let carried_item = carried.iter().any(|entry| {
                    entry
                        .split_once(' ')
                        .is_some_and(|(key, _)| item.starts_with(&format!("{key} (")))
                });
                if carried_item {
                    carrier_missed.push(format!("{}: {item}", device.device));
                }
            }
        }
    }
    for (device, reason) in &reasons {
        findings.push(not_exercised(planned, Some(device), reason));
    }
    let started = record.started_at.unwrap_or(0);
    let ended = record.ended_at.unwrap_or(u64::MAX);
    let incidents: Vec<String> = incidents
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
    let pass = findings.is_empty() && incidents.is_empty();
    let mut devices = record.devices.clone();
    devices.sort_by(|left, right| {
        (left.planned_down_ms, &left.device).cmp(&(right.planned_down_ms, &right.device))
    });
    (
        EpisodeVerdict {
            id: record.id.clone(),
            kind: record.kind.clone(),
            account: record.account.clone(),
            space: record.space.clone(),
            verdict: if pass { "PASS" } else { "FAIL" }.to_owned(),
            devices,
            incidents,
            not_exercised: reasons
                .into_iter()
                .map(|(device, reason)| format!("{device}: {reason}"))
                .collect(),
            carried: carried.to_vec(),
            carrier_missed,
        },
        findings,
    )
}

/// Every episode's verdict, from the records and the ledger.
#[must_use]
pub fn analyze(chaos: &Chaos, ledger: &Ledger) -> ChaosReport {
    let records = chaos.records();
    let mut episodes = Vec::new();
    let mut findings = Vec::new();
    for planned in &chaos.plan.episodes {
        let record = records.iter().find(|record| record.id == planned.id);
        let carried = record
            .map(|record| carried_items(planned, record, ledger))
            .unwrap_or_default();
        let (verdict, found) = judge_episode(planned, record, &carried, &ledger.incidents);
        episodes.push(verdict);
        findings.extend(found);
    }
    let mut modes: BTreeSet<String> = episodes
        .iter()
        .flat_map(|episode| episode.devices.iter())
        .map(|device| device.endpoint_mode.clone())
        .collect();
    modes.insert(chaos.plan.default_mode.clone());
    if !chaos.plan.relay_only.is_empty() {
        modes.insert("relay_only".to_owned());
    }
    let mut latency = Vec::new();
    for kind in KINDS {
        for mode in &modes {
            let of_kind: Vec<&EpisodeVerdict> = episodes
                .iter()
                .filter(|episode| episode.kind == kind)
                .filter(|episode| {
                    episode
                        .devices
                        .iter()
                        .any(|device| device.endpoint_mode == *mode)
                })
                .collect();
            let devices: Vec<&DeviceCatchUp> = of_kind
                .iter()
                .flat_map(|episode| episode.devices.iter())
                .filter(|device| device.endpoint_mode == *mode)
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
            latency.push(KindLatency {
                kind: kind.to_owned(),
                endpoint_mode: mode.clone(),
                episodes: of_kind.len(),
                devices: devices.len(),
                in_time: values.len(),
                late,
                missed: devices.len() - values.len() - late,
                p50_ms: percentile(&values, 50),
                p95_ms: percentile(&values, 95),
                max_ms: values.last().copied(),
            });
        }
    }
    ChaosReport {
        pass: findings.is_empty() && episodes.iter().all(|episode| episode.verdict == "PASS"),
        deadline_s: chaos.config.chaos.catch_up_deadline_s,
        poll_s: chaos.config.chaos.catch_up_poll_s,
        activity_start: ledger.activity_start.unwrap_or(ledger.started_at),
        relay_only: chaos.plan.relay_only.clone(),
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
        let name = if device.endpoint_mode == "relay_only" {
            format!("{} (relay)", short(&device.device))
        } else {
            short(&device.device).to_owned()
        };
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
            "\nRelay-only devices (the app's relay-only transport: every connection through a relay; the others reach each other directly on this one machine): {}.",
            if self.relay_only.is_empty() {
                "none".to_owned()
            } else {
                self.relay_only.join(", ")
            }
        );
        let _ = writeln!(
            md,
            "\n### Catch-up latency by kind and receiving transport\n\n| kind | receiver | episodes | returning devices | in time | late | missed | p50 | p95 | max |\n|---|---|---|---|---|---|---|---|---|---|"
        );
        for row in &self.latency {
            let _ = writeln!(
                md,
                "| {} | {} | {} | {} | {} | {} | {} | {} | {} | {} |",
                row.kind,
                row.endpoint_mode,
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
                    let relay = if device.endpoint_mode == "relay_only" {
                        ", relay-only"
                    } else {
                        ""
                    };
                    format!("{}{role} ({}{relay})", device.device, device.mode)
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
            let carried = if episode.carried.is_empty() {
                String::new()
            } else {
                format!(" ({} by C alone)", episode.carried.len())
            };
            let _ = writeln!(
                md,
                "| {} | {} | {}{} | {} | {} | {items} items{carried}, {state} state | {} | {} |",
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
            for reason in &episode.not_exercised {
                let _ = writeln!(md, "- not exercised: {reason}");
            }
            if !episode.carried.is_empty() {
                let _ = writeln!(
                    md,
                    "- C's changes while A and B were away (the mailbox carries them): {}",
                    episode.carried.join(", ")
                );
            }
            for missed in &episode.carrier_missed {
                let _ = writeln!(md, "- missed one of C's changes: {missed}");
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
    use super::*;
    use crate::orch::chaos::plan::EpisodeStep;

    fn episode() -> Episode {
        let step = |device: &str| EpisodeStep {
            device: device.to_owned(),
            role: String::new(),
            down_ms: 100_000,
            up_ms: 200_000,
            mode: "kill".to_owned(),
            after_checks: false,
        };
        Episode {
            id: "e01".to_owned(),
            kind: "sibling_offline".to_owned(),
            account: "a00".to_owned(),
            space: None,
            steps: vec![step("a00-d2"), step("a00-d3")],
            busy_from_ms: 90_000,
            busy_to_ms: 320_000,
        }
    }

    fn caught_up(device: &str, items: usize) -> DeviceCatchUp {
        DeviceCatchUp {
            device: device.to_owned(),
            endpoint_mode: "public".to_owned(),
            down_at: Some(1_000),
            restart_at: Some(2_000),
            ready_at: Some(3_000),
            matched_at: Some(5_000),
            latency_ms: Some(2_000),
            in_time: true,
            polls: 1,
            items,
            ..DeviceCatchUp::default()
        }
    }

    fn record(devices: Vec<DeviceCatchUp>) -> EpisodeRecord {
        EpisodeRecord {
            id: "e01".to_owned(),
            kind: "sibling_offline".to_owned(),
            account: "a00".to_owned(),
            space: None,
            started_at: Some(500),
            ended_at: Some(10_000),
            devices,
        }
    }

    fn not_exercised_of(findings: &[Finding]) -> Vec<&Finding> {
        findings
            .iter()
            .filter(|finding| finding.category == "chaos_episode_not_exercised")
            .collect()
    }

    #[test]
    fn an_episode_passes_only_when_it_exercised_something() {
        let planned = episode();
        let good = record(vec![caught_up("a00-d2", 4), caught_up("a00-d3", 2)]);
        let (verdict, findings) = judge_episode(&planned, Some(&good), &[], &[]);
        assert_eq!(verdict.verdict, "PASS");
        assert!(findings.is_empty());

        // Caught up in time, but nothing changed while it was away.
        let empty = record(vec![caught_up("a00-d2", 0), caught_up("a00-d3", 2)]);
        let (verdict, findings) = judge_episode(&planned, Some(&empty), &[], &[]);
        assert_eq!(verdict.verdict, "FAIL");
        let found = not_exercised_of(&findings);
        assert_eq!(found.len(), 1);
        assert!(found[0].hard);
        assert_eq!(found[0].device.as_deref(), Some("a00-d2"));
        assert!(found[0].detail.contains("0 items"));

        // Never went away, never came back.
        let mut stayed = caught_up("a00-d2", 3);
        stayed.down_at = None;
        stayed.error = Some("not taken down: not_online".to_owned());
        let mut lost = caught_up("a00-d3", 3);
        lost.ready_at = None;
        let (verdict, findings) =
            judge_episode(&planned, Some(&record(vec![stayed, lost])), &[], &[]);
        assert_eq!(verdict.verdict, "FAIL");
        let found = not_exercised_of(&findings);
        assert_eq!(found.len(), 2);
        assert!(found[0].detail.contains("never went away"));
        assert!(found[1].detail.contains("never came back"));

        // A planned device with no record of its absence.
        let (verdict, findings) = judge_episode(
            &planned,
            Some(&record(vec![caught_up("a00-d2", 3)])),
            &[],
            &[],
        );
        assert_eq!(verdict.verdict, "FAIL");
        assert_eq!(not_exercised_of(&findings).len(), 1);

        // Never ran at all.
        let (verdict, findings) = judge_episode(&planned, None, &[], &[]);
        assert_eq!(verdict.verdict, "NOT RUN");
        assert_eq!(not_exercised_of(&findings).len(), 1);
    }

    #[test]
    fn a_missed_deadline_or_an_incident_fails_the_episode() {
        let planned = episode();
        let mut late = caught_up("a00-d2", 3);
        late.in_time = false;
        late.latency_ms = Some(95_000);
        late.findings.push(Finding {
            category: "catch_up_missing".to_owned(),
            hard: true,
            device: Some("a00-d2".to_owned()),
            account: Some("a00".to_owned()),
            item: None,
            detail: "e01 sibling_offline: dm_missing: x".to_owned(),
        });
        let (verdict, findings) = judge_episode(
            &planned,
            Some(&record(vec![late, caught_up("a00-d3", 1)])),
            &[],
            &[],
        );
        assert_eq!(verdict.verdict, "FAIL");
        assert_eq!(findings.len(), 1);
        assert!(findings[0].detail.ends_with("it matched after 95.0 s"));
        let crash = ProcessIncident {
            device: "a00-d3".to_owned(),
            kind: "crash".to_owned(),
            at: 4_000,
            detail: String::new(),
        };
        let good = record(vec![caught_up("a00-d2", 4), caught_up("a00-d3", 2)]);
        let (verdict, findings) = judge_episode(&planned, Some(&good), &[], &[crash]);
        assert_eq!(verdict.verdict, "FAIL");
        assert!(
            findings.is_empty(),
            "the incident is already the run's finding"
        );
    }

    /// P-SIBLING-MAILBOX-CARRIER: C's DM changes between B's departure and
    /// its own are what A and B must get from the mailbox; an episode without
    /// any is not exercised, and A's or B's findings about them are listed.
    #[test]
    fn a_sibling_pair_rejoin_needs_c_changes_and_lists_its_misses() {
        use crate::orch::ledger::{ChangeRecord, ItemRecord};

        let step = |device: &str, role: &str, down_ms: u64| EpisodeStep {
            device: device.to_owned(),
            role: role.to_owned(),
            down_ms,
            up_ms: 300_000,
            mode: "quit".to_owned(),
            after_checks: role == "C",
        };
        let planned = Episode {
            id: "e02".to_owned(),
            kind: "sibling_pair_rejoin".to_owned(),
            account: "a01".to_owned(),
            space: None,
            steps: vec![
                step("a01-d1", "A", 100_000),
                step("a01-d2", "B", 130_000),
                step("a01-d3", "C", 180_000),
            ],
            busy_from_ms: 90_000,
            busy_to_ms: 500_000,
        };
        let away = |device: &str, role: &str, down_at: u64| DeviceCatchUp {
            role: role.to_owned(),
            down_at: Some(down_at),
            ..caught_up(device, 3)
        };
        let mut record = EpisodeRecord {
            id: "e02".to_owned(),
            kind: "sibling_pair_rejoin".to_owned(),
            account: "a01".to_owned(),
            space: None,
            started_at: Some(1_000),
            ended_at: Some(900_000),
            devices: vec![
                away("a01-d1", "A", 10_000),
                away("a01-d2", "B", 40_000),
                away("a01-d3", "C", 90_000),
            ],
        };
        let item = |key: &str, device: &str, sent_at: u64| ItemRecord {
            key: key.to_owned(),
            nonce: format!("n-{key}"),
            kind: "dm".to_owned(),
            from: "a01".to_owned(),
            device: Some(device.to_owned()),
            to: Some("a05".to_owned()),
            sent_at: Some(sent_at),
            outcome: "ok".to_owned(),
            ..ItemRecord::default()
        };
        let change = |kind: &str, device: &str, at: u64| ChangeRecord {
            kind: kind.to_owned(),
            by: "a01".to_owned(),
            device: Some(device.to_owned()),
            at: Some(at),
            outcome: "ok".to_owned(),
            ..ChangeRecord::default()
        };
        let mut ledger = Ledger::default();
        // C's DM with its edit and reaction, and its delete of an older DM.
        let mut written = item("cd0007", "a01-d3", 45_000);
        written.changes = vec![
            change("edit", "a01-d3", 61_000),
            change("react", "a01-d3", 62_000),
        ];
        let mut older = item("cd0002", "a01-d1", 5_000);
        older.changes = vec![change("delete", "a01-d3", 47_000)];
        // B's DM before it left, and C's DM after it left: not C's alone.
        let before = item("cd0004", "a01-d2", 30_000);
        let after = item("cd0009", "a01-d3", 95_000);
        for item in [written, older, before, after] {
            ledger.items.insert(item.nonce.clone(), item);
        }
        let carried = carried_items(&planned, &record, &ledger);
        assert_eq!(
            carried,
            vec!["cd0002 delete", "cd0007 dm", "cd0007 edit", "cd0007 react"]
        );
        let (verdict, findings) = judge_episode(&planned, Some(&record), &carried, &[]);
        assert_eq!(verdict.verdict, "PASS", "{findings:?}");
        assert_eq!(verdict.carried.len(), 4);
        assert!(verdict.carrier_missed.is_empty());

        // C changed nothing: not exercised, on C.
        let (verdict, findings) = judge_episode(&planned, Some(&record), &[], &[]);
        assert_eq!(verdict.verdict, "FAIL");
        let found = not_exercised_of(&findings);
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].device.as_deref(), Some("a01-d3"));

        // A missed C's edit at its deadline: listed apart from its other findings.
        let missing = |item: &str| Finding {
            category: "catch_up_mismatch".to_owned(),
            hard: true,
            device: Some("a01-d1".to_owned()),
            account: Some("a01".to_owned()),
            item: Some(item.to_owned()),
            detail: "e02 sibling_pair_rejoin: edit_not_applied".to_owned(),
        };
        record.devices[0].in_time = false;
        record.devices[0].latency_ms = None;
        record.devices[0].findings =
            vec![missing("cd0007 (n-cd0007)"), missing("cs0001 (n-cs0001)")];
        let (verdict, findings) = judge_episode(&planned, Some(&record), &carried, &[]);
        assert_eq!(verdict.verdict, "FAIL");
        assert_eq!(findings.len(), 2);
        assert_eq!(verdict.carrier_missed, vec!["a01-d1: cd0007 (n-cd0007)"]);
        let report = ChaosReport {
            pass: false,
            deadline_s: 90,
            poll_s: 3,
            activity_start: 0,
            relay_only: Vec::new(),
            episodes: vec![verdict],
            latency: Vec::new(),
            findings,
        };
        let markdown = report.markdown();
        assert!(markdown.contains("3 items (4 by C alone)"), "{markdown}");
        assert!(markdown.contains("- missed one of C's changes: a01-d1: cd0007 (n-cd0007)"));
    }

    #[test]
    fn cells_and_percentiles() {
        assert_eq!(short("a03-d2"), "d2");
        assert_eq!(short("x"), "x");
        assert_eq!(percentile(&[10, 20, 30, 40], 95), Some(40));
        assert_eq!(percentile(&[], 50), None);
    }
}
