//! `report.json` (everything) and `report.md` (the summary a person reads
//! first): verdict, population, what was checked, every finding with its
//! context, latencies per item type and path, action failures and retries,
//! process incidents, churn, and resource use.

use std::{collections::BTreeMap, fmt::Write as _};

use serde::Serialize;
use serde_json::{Value, json};

use super::{
    ledger::{CoverageOutcome, ItemRecord, Ledger},
    plan::Plan,
    resources::DeviceResources,
    verify::{Finding, Verification},
};
use crate::config::Config;

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LatencyRow {
    pub item: String,
    pub path: String,
    /// The transport of the device the row measures (the one that shows
    /// the item, lists the change, or restarts), when the scenario chooses
    /// one per device (`--chaos`: `public` or `relay_only`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub receiver: Option<String>,
    pub count: usize,
    /// Expected on a device that never reported it before the final dump
    /// (or never showed it).
    pub never_seen: usize,
    pub p50_ms: Option<u64>,
    pub p95_ms: Option<u64>,
    pub p99_ms: Option<u64>,
    pub max_ms: Option<u64>,
}

fn percentile(sorted: &[u64], percent: usize) -> Option<u64> {
    if sorted.is_empty() {
        return None;
    }
    let rank = (percent * sorted.len()).div_ceil(100).max(1);
    sorted.get(rank - 1).copied()
}

/// Latencies by `(item, path, receiving device's transport)`.
type Groups = BTreeMap<(String, String, Option<String>), (Vec<u64>, usize)>;

fn rows(groups: Groups) -> Vec<LatencyRow> {
    groups
        .into_iter()
        .map(|((item, path, receiver), (mut values, never_seen))| {
            values.sort_unstable();
            LatencyRow {
                item,
                path,
                receiver,
                count: values.len(),
                never_seen,
                p50_ms: percentile(&values, 50),
                p95_ms: percentile(&values, 95),
                p99_ms: percentile(&values, 99),
                max_ms: values.last().copied(),
            }
        })
        .collect()
}

/// How `item`, or its change made at `at`, reached `device`, and the time its latency counts
/// from. A Space member that joined after `at` received it as joined history, measured from the
/// join; a device that was down at `at`, or went down before it showed the item (`seen`), took
/// the offline path, so `online`, `direct`, `mailbox` and `own_device` hold only devices that
/// ran throughout.
fn delivery_path(
    ledger: &Ledger,
    item: &ItemRecord,
    device: &str,
    at: u64,
    seen: Option<u64>,
) -> (String, u64) {
    let device_account = ledger
        .devices
        .get(device)
        .map(|record| record.account.as_str())
        .unwrap_or_default();
    let joined_after = (item.kind == "space")
        .then(|| {
            item.space
                .as_ref()
                .and_then(|space| ledger.spaces.get(space))
                .and_then(|space| space.members.get(device_account))
                .and_then(|member| member.joined_at)
        })
        .flatten()
        .filter(|joined| *joined > at);
    let from = joined_after.unwrap_or(at);
    let ran_throughout = ledger.online_throughout(device, from, seen);
    let path = if device_account == item.from {
        if ran_throughout {
            "own_device"
        } else {
            "own_device_offline"
        }
    } else if joined_after.is_some() && ran_throughout {
        "history_backfill"
    } else if !ledger.online_at(device, from) {
        if item.kind == "dm" {
            "offline_recipient"
        } else {
            "offline_member"
        }
    } else if !ran_throughout {
        "offline_after_send"
    } else if item.kind == "dm" {
        match item.delivery_path.as_deref() {
            Some("direct_receipt") => "direct",
            Some("mailbox_submitted") => "mailbox",
            Some(other) => return (other.to_owned(), from),
            None => "unknown",
        }
    } else {
        "online"
    };
    (path.to_owned(), from)
}

/// Send-to-first-seen latencies per item type and delivery path, plus the
/// friend request, pairing, join and restart durations.
#[must_use]
pub fn latencies(ledger: &Ledger, verification: &Verification) -> Vec<LatencyRow> {
    let mut groups: Groups = BTreeMap::new();
    let mode = |device: &str| {
        ledger
            .devices
            .get(device)
            .and_then(|record| record.endpoint_mode.clone())
    };
    for (item_nonce, device) in &verification.visible {
        let Some(item) = ledger.items.get(item_nonce) else {
            continue;
        };
        let Some(sent) = item.sent_at else { continue };
        let kind = format!(
            "{}_{}",
            item.kind,
            if item.files.is_empty() {
                "text"
            } else {
                "files"
            }
        );
        let seen = ledger
            .seen
            .get(&(device.clone(), item.nonce.clone()))
            .copied();
        let (path, from) = delivery_path(ledger, item, device, sent, seen);
        let entry = groups.entry((kind, path, mode(device))).or_default();
        match seen {
            Some(seen) => entry.0.push(seen.saturating_sub(from)),
            None => entry.1 += 1,
        }
        for edit in item
            .changes
            .iter()
            .filter(|change| change.kind == "edit" && change.outcome == "ok")
        {
            let (Some(edit_nonce), Some(at)) = (&edit.nonce, edit.at) else {
                continue;
            };
            let seen = ledger
                .seen
                .get(&(device.clone(), edit_nonce.clone()))
                .copied();
            let (path, from) = delivery_path(ledger, item, device, at, seen);
            let entry = groups
                .entry((format!("{}_edit", item.kind), path, mode(device)))
                .or_default();
            match seen {
                Some(seen) => entry.0.push(seen.saturating_sub(from)),
                None => entry.1 += 1,
            }
        }
    }
    for friend in &ledger.friends {
        let entry = groups
            .entry((
                "friend_request_arrival".to_owned(),
                friend.method.clone(),
                friend.arrived_on.as_deref().and_then(mode),
            ))
            .or_default();
        match (friend.requested_at, friend.arrived_at) {
            (Some(requested), Some(arrived)) => entry.0.push(arrived.saturating_sub(requested)),
            (Some(_), None) => entry.1 += 1,
            _ => {}
        }
    }
    for pairing in &ledger.pairings {
        let entry = groups
            .entry(("pairing".to_owned(), "-".to_owned(), mode(&pairing.device)))
            .or_default();
        match pairing.ready_at {
            Some(ready) => entry.0.push(ready.saturating_sub(pairing.started_at)),
            None => entry.1 += 1,
        }
    }
    for space in ledger.spaces.values() {
        for member in space.members.values() {
            let entry = groups
                .entry(("space_join".to_owned(), member.via.clone(), None))
                .or_default();
            match (member.started_at, member.joined_at) {
                (Some(started), Some(joined)) => entry.0.push(joined.saturating_sub(started)),
                (Some(_), None) => entry.1 += 1,
                _ => {}
            }
        }
    }
    for record in &ledger.propagation {
        let entry = groups
            .entry((
                format!("{}_sync", record.kind),
                record.path.clone(),
                mode(&record.device),
            ))
            .or_default();
        match record.shown_at {
            Some(shown) => entry.0.push(shown.saturating_sub(record.from_at)),
            None => entry.1 += 1,
        }
    }
    for churn in &ledger.churn {
        let entry = groups
            .entry((
                "restart_to_ready".to_owned(),
                churn.mode.clone(),
                mode(&churn.device),
            ))
            .or_default();
        match (churn.restart_at, churn.ready_at) {
            (Some(restart), Some(ready)) => entry.0.push(ready.saturating_sub(restart)),
            (Some(_), None) => entry.1 += 1,
            _ => {}
        }
    }
    rows(groups)
}

pub struct ReportInput<'a> {
    pub config: &'a Config,
    pub plan: &'a Plan,
    pub ledger: &'a Ledger,
    pub verification: &'a Verification,
    pub resources: &'a BTreeMap<String, DeviceResources>,
    pub converged_after_ms: Option<u64>,
    pub convergence_rounds: u32,
    pub run_id: &'a str,
    pub interrupted: bool,
    pub extra_findings: &'a [Finding],
    pub warnings: &'a [WarningPattern],
    pub voice: &'a super::voice::VoiceReport,
    pub hosts: Option<&'a super::hosts::HostsReport>,
}

/// One kind of warning or error line in the bots' logs, with ids and
/// numbers folded so repeats of the same condition count together.
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WarningPattern {
    pub pattern: String,
    pub count: u64,
    pub devices: Vec<String>,
    pub example: String,
}

/// Folds a log line into its pattern: no timestamp, thread or span, hex ids
/// and numbers replaced, byte arrays collapsed.
#[must_use]
pub fn warning_pattern(line: &str) -> Option<String> {
    let level = if line.contains(" ERROR ") {
        "ERROR"
    } else if line.contains(" WARN ") {
        "WARN"
    } else {
        return None;
    };
    let body = line.split_once(&format!(" {level} "))?.1;
    let body = body.split_once(") ").map_or(body, |(thread, rest)| {
        if thread.starts_with("ThreadId(") {
            rest
        } else {
            body
        }
    });
    let mut out = String::with_capacity(body.len());
    let mut depth = 0_u32;
    let mut chars = body.chars().peekable();
    while let Some(character) = chars.next() {
        match character {
            '[' => {
                if depth == 0 {
                    out.push_str("[..]");
                }
                depth += 1;
            }
            ']' => depth = depth.saturating_sub(1),
            _ if depth > 0 => {}
            character if character.is_ascii_hexdigit() => {
                let mut run = String::from(character);
                while let Some(next) = chars.peek().copied().filter(char::is_ascii_hexdigit) {
                    run.push(next);
                    chars.next();
                }
                if run.len() >= 6 || run.chars().all(|digit| digit.is_ascii_digit()) {
                    out.push('#');
                } else {
                    out.push_str(&run);
                }
            }
            character => out.push(character),
        }
    }
    let out: String = out.chars().take(200).collect();
    Some(format!("{level} {out}"))
}

fn fmt_ms(value: Option<u64>) -> String {
    value.map_or_else(
        || "-".to_owned(),
        |ms| format!("{:.1}s", ms as f64 / 1_000.0),
    )
}

/// The header's finding counts; a scenario section that adds findings after
/// the header was written restates them with it.
#[must_use]
pub fn findings_line(hard: u64, soft: u64) -> String {
    format!("Hard findings: **{hard}**, soft: {soft}.")
}

fn fmt_bytes(bytes: u64) -> String {
    #[allow(clippy::cast_precision_loss)]
    let mib = bytes as f64 / (1024.0 * 1024.0);
    format!("{mib:.0} MiB")
}

fn voice_section(md: &mut String, input: &ReportInput<'_>) {
    let voice = input.voice;
    let start = input
        .ledger
        .activity_start
        .unwrap_or(input.ledger.started_at);
    let rel = |at: Option<u64>| {
        at.map_or_else(
            || "-".to_owned(),
            |at| format!("{:.1}", at.saturating_sub(start) as f64 / 1_000.0),
        )
    };
    let _ = writeln!(md, "\n## Voice\n");
    if voice.segments.is_empty() {
        let _ = writeln!(md, "No voice in this run.");
        return;
    }
    let _ = writeln!(
        md,
        "{} voice segments, {} census reads ({} failed, {} on an observer within {} s of its own restart not judged). Times are seconds into the activity window.",
        voice.segments.len(),
        voice.census_rounds,
        voice.census_errors,
        voice.restarting_censuses,
        input.config.voice.membership_converge_s
    );
    if !voice.census_error_kinds.is_empty() {
        let kinds: Vec<String> = voice
            .census_error_kinds
            .iter()
            .map(|(kind, count)| format!("`{kind}` x{count}"))
            .collect();
        let _ = writeln!(md, "\nFailed census reads: {}.", kinds.join(", "));
    }
    let _ = writeln!(
        md,
        "\n### Participants\n\n| space/channel | device | role | in | out | ended by | join | error |\n|---|---|---|---|---|---|---|---|"
    );
    let mut segments: Vec<&super::ledger::VoiceSegment> = voice.segments.iter().collect();
    segments.sort_by(|left, right| {
        (&left.space, &left.channel, left.join_started_at).cmp(&(
            &right.space,
            &right.channel,
            right.join_started_at,
        ))
    });
    for segment in segments {
        let _ = writeln!(
            md,
            "| {}/{} | {} | {}{} | {} | {} | {} | {} | {} |",
            segment.space,
            segment.channel,
            segment.device,
            segment.role,
            if segment.flags.is_empty() {
                String::new()
            } else {
                format!(" ({} mute changes)", segment.flags.len())
            },
            rel(segment.joined_at.or(Some(segment.join_started_at))),
            rel(segment.left_at),
            segment.ended_by,
            segment.joined_at.map_or_else(
                || "-".to_owned(),
                |joined| format!("{} ms", joined.saturating_sub(segment.join_started_at))
            ),
            segment
                .join_error
                .clone()
                .or_else(|| segment.leave_error.clone())
                .unwrap_or_default()
        );
    }
    let _ = writeln!(
        md,
        "\n### Listener windows\n\nExpected: voiced frames the speaker's media queued while both were in the channel (after a {} ms grace); heard: loud frames the listener's playout gave out; received, lost and late: the listener's receiver reports (sequence-numbered frames; received includes quiet frames sent before DTX). Loss: the larger of lost/(received+lost) and the shortfall of heard against expected. Longest gap: between loud played frames (400 ms of it is the signal's own pause). Latency: burst start to heard onset, one clock.\n\n| listener | channel | speaker | seconds | expected | heard | received | lost | loss % | late | longest gap | mouth-to-ear p50 / p95 | jitter | path | verdict |\n|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|",
        input.config.voice.join_grace_ms
    );
    for window in &voice.windows {
        let _ = writeln!(
            md,
            "| {} | {}/{} | {} | {:.0} | {} | {} | {} | {} | {:.2} | {} | {} ms | {} / {} | {} ms | {} | {}{} |",
            window.listener,
            window.space,
            window.channel,
            window.speaker,
            window.seconds,
            window.expected,
            window.heard,
            window.received,
            window.lost,
            window.loss_pct,
            window.late,
            window.longest_gap_ms,
            fmt_ms(window.latency_p50_ms),
            fmt_ms(window.latency_p95_ms),
            window.max_jitter_ms,
            window.path,
            window.verdict,
            if window.note.is_empty() {
                String::new()
            } else {
                format!(" ({})", window.note)
            }
        );
    }
    let _ = writeln!(md, "\n### Membership\n");
    if voice.mismatches.is_empty() {
        let _ = writeln!(
            md,
            "Every census matched who was in the channel (changes within {} s not judged).",
            input.config.voice.membership_converge_s
        );
    }
    for mismatch in voice.mismatches.iter().take(100) {
        let _ = writeln!(
            md,
            "- {} lists {}/{} {} `{}` on {} reads ({} to {})",
            mismatch.observer,
            mismatch.space,
            mismatch.channel,
            mismatch.kind,
            mismatch.device.chars().take(12).collect::<String>(),
            mismatch.count,
            rel(Some(mismatch.first_at)),
            rel(Some(mismatch.last_at))
        );
    }
    if !voice.missed_change_lags.is_empty() {
        // `observer device at` -> per observer and device: reads, first, last.
        let mut lags: BTreeMap<(String, String), (usize, u64, u64)> = BTreeMap::new();
        for line in &voice.missed_change_lags {
            let mut parts = line.split(' ');
            let (Some(observer), Some(device), Some(at)) =
                (parts.next(), parts.next(), parts.next())
            else {
                continue;
            };
            let at: u64 = at.parse().unwrap_or(0);
            let entry = lags
                .entry((observer.to_owned(), device.chars().take(12).collect()))
                .or_insert((0, at, at));
            entry.0 += 1;
            entry.1 = entry.1.min(at);
            entry.2 = entry.2.max(at);
        }
        let _ = writeln!(
            md,
            "\nNot judged (the observer was down around the change; allowed {} s): {}.",
            input.config.voice.missed_change_s,
            lags.iter()
                .map(|((observer, device), (count, first, last))| format!(
                    "{observer} still showed the old state of `{device}` on {count} reads ({} to {})",
                    rel(Some(*first)),
                    rel(Some(*last))
                ))
                .collect::<Vec<_>>()
                .join("; ")
        );
    }
    let _ = writeln!(md, "\n### Leaving\n");
    if voice.after_leave.is_empty() {
        let _ = writeln!(md, "Every listener's media stopped within 3 s of leaving.");
    }
    for line in &voice.after_leave {
        let _ = writeln!(md, "- {line}");
    }
}

/// Missing, skipped and failed coverage ranks. A skip is a hard finding: it
/// names the rank and its reason, so a run that could not exercise a probe
/// never reports a pass.
fn coverage_findings(ranks: &[u8], ledger: &Ledger) -> Vec<Finding> {
    let mut findings = Vec::new();
    for rank in ranks.iter().filter(|rank| **rank != 14) {
        match ledger.coverage.get(rank) {
            None => findings.push(Finding {
                category: "coverage_not_exercised".into(),
                hard: true,
                device: None,
                account: None,
                item: Some(rank.to_string()),
                detail: "planned rank never completed".into(),
            }),
            Some(CoverageOutcome::Skipped { reason }) => findings.push(Finding {
                category: "coverage_skipped".into(),
                hard: true,
                device: None,
                account: None,
                item: Some(rank.to_string()),
                detail: reason.clone(),
            }),
            Some(CoverageOutcome::Passed | CoverageOutcome::Failed { .. }) => {}
        }
    }
    findings
}

/// Whether the run passed, and the report as JSON and Markdown.
#[must_use]
#[allow(clippy::too_many_lines)]
pub fn build(input: &ReportInput<'_>) -> (bool, Value, String) {
    let ledger = input.ledger;
    let mut findings: Vec<Finding> = input.verification.findings.clone();
    findings.extend(input.extra_findings.iter().cloned());
    for incident in &ledger.incidents {
        findings.push(Finding {
            category: incident.kind.clone(),
            hard: true,
            device: Some(incident.device.clone()),
            account: None,
            item: None,
            detail: incident.detail.clone(),
        });
    }
    let failed_actions: Vec<_> = ledger
        .actions
        .iter()
        .filter(|action| !action.ok && !action.optional)
        .collect();
    let failed_items: Vec<_> = ledger
        .items
        .values()
        .filter(|item| matches!(item.outcome.as_str(), "failed" | "skipped" | "ambiguous"))
        .collect();
    if input.config.verify.fail_on_action_errors {
        for action in &failed_actions {
            findings.push(Finding {
                category: "action_failed".to_owned(),
                hard: true,
                device: action.device.clone(),
                account: None,
                item: Some(action.key.clone()),
                detail: format!(
                    "{} failed after {} attempts: {} {}",
                    action.kind,
                    action.attempts,
                    action.error.clone().unwrap_or_default(),
                    action.detail.clone().unwrap_or_default()
                ),
            });
        }
    }
    findings.extend(coverage_findings(&input.plan.coverage, ledger));
    let hard = findings.iter().filter(|finding| finding.hard).count();
    let pass = hard == 0 && !input.interrupted;
    let mut latency = latencies(ledger, input.verification);
    let mut voice_groups: Groups = BTreeMap::new();
    for (kind, path, ms) in &input.voice.latencies {
        voice_groups
            .entry((kind.clone(), path.clone(), None))
            .or_default()
            .0
            .push(*ms);
    }
    latency.extend(rows(voice_groups));
    let mut categories: BTreeMap<String, (usize, bool)> = BTreeMap::new();
    for finding in &findings {
        let entry = categories
            .entry(finding.category.clone())
            .or_insert((0, finding.hard));
        entry.0 += 1;
        entry.1 |= finding.hard;
    }
    let mut action_kinds: BTreeMap<String, (u64, u64, u64)> = BTreeMap::new();
    for action in &ledger.actions {
        let entry = action_kinds.entry(action.kind.clone()).or_default();
        entry.0 += 1;
        if !action.ok {
            entry.1 += 1;
        }
        if !action.retried.is_empty() {
            entry.2 += 1;
        }
    }
    let duration_ms = ledger
        .phases
        .last()
        .and_then(|phase| phase.2)
        .unwrap_or_else(crate::now_ms)
        .saturating_sub(ledger.started_at);
    let summary = json!({
        "runId": input.run_id,
        "verdict": if pass { "PASS" } else { "FAIL" },
        "interrupted": input.interrupted,
        "seed": input.config.seed,
        "durationMs": duration_ms,
        "people": input.plan.persons.len(),
        "accounts": input.plan.accounts.len(),
        "devices": input.plan.devices.len(),
        "itemsSent": ledger.items.values().filter(|item| item.outcome == "ok").count(),
        "itemsPlanned": input.plan.dms.len() + input.plan.space_msgs.len(),
        "hardFindings": hard,
        "softFindings": findings.len() - hard,
        "convergedAfterMs": input.converged_after_ms,
        "convergenceRounds": input.convergence_rounds,
        "seenEvents": ledger.seen_events,
        "actions": ledger.actions.len(),
        "failedActions": failed_actions.len(),
    });
    let coverage_skipped: BTreeMap<u8, String> = ledger
        .coverage
        .iter()
        .filter_map(|(rank, outcome)| match outcome {
            CoverageOutcome::Skipped { reason } => Some((*rank, reason.clone())),
            CoverageOutcome::Passed | CoverageOutcome::Failed { .. } => None,
        })
        .collect();
    let json_report = json!({
        "summary": summary,
        "coverage": ledger.coverage,
        "coverageSkipped": coverage_skipped,
        "config": input.config,
        "checks": input.verification.checks,
        "findingCategories": categories,
        "findings": findings,
        "latency": latency,
        "actionsByKind": action_kinds,
        "failedActions": failed_actions,
        "failedItems": failed_items,
        "incidents": ledger.incidents,
        "churn": ledger.churn,
        "pairings": ledger.pairings,
        "propagation": ledger.propagation,
        "friends": ledger.friends,
        "block": ledger.block,
        "spaces": ledger.spaces,
        "phases": ledger.phases,
        "resources": input.resources,
        "devices": ledger.devices,
        "warnings": input.warnings,
        "voice": input.voice,
        "hosts": input.hosts,
    });

    let mut md = String::new();
    let _ = writeln!(
        md,
        "# Yappers bot swarm: {}\n",
        if pass { "PASS" } else { "FAIL" }
    );
    let _ = writeln!(
        md,
        "Run `{}`, seed {}, {} people / {} accounts / {} devices, {:.1} min{}.\n",
        input.run_id,
        input.config.seed,
        input.plan.persons.len(),
        input.plan.accounts.len(),
        input.plan.devices.len(),
        duration_ms as f64 / 60_000.0,
        if input.interrupted {
            ", **interrupted**"
        } else {
            ""
        }
    );
    let _ = writeln!(
        md,
        "Network: `{}`, mailbox: `{}`, pkarr: `{}`. Items sent: {} of {} planned. \
         Convergence: {} after {} rounds. {}\n",
        input.config.network.mode,
        input.config.network.mailbox,
        input.config.network.pkarr,
        ledger
            .items
            .values()
            .filter(|item| item.outcome == "ok")
            .count(),
        input.plan.dms.len() + input.plan.space_msgs.len(),
        input
            .converged_after_ms
            .map_or_else(|| "not reached".to_owned(), |ms| fmt_ms(Some(ms))),
        input.convergence_rounds,
        findings_line(hard as u64, (findings.len() - hard) as u64),
    );
    if let Some(hosts) = input.hosts.filter(|hosts| !hosts.hosts.is_empty()) {
        let _ = writeln!(
            md,
            "\n## Hosts\n\n{}; expected bot build commit {}.\n\n| host | kind | weight | devices | clock offset | round trip | build commit | hard findings | soft findings |\n|---|---|---|---|---|---|---|---|---|",
            if hosts.multi_host {
                "One swarm over several machines"
            } else {
                "Devices placed through a hosts file"
            },
            hosts.expected_commit.as_deref().unwrap_or("-")
        );
        for host in &hosts.hosts {
            let on_host = |finding: &&Finding| {
                finding
                    .device
                    .as_ref()
                    .is_some_and(|device| host.devices.contains(device))
            };
            let hard = findings
                .iter()
                .filter(|finding| finding.hard && on_host(finding))
                .count();
            let soft = findings
                .iter()
                .filter(|finding| !finding.hard && on_host(finding))
                .count();
            let _ = writeln!(
                md,
                "| {} | {} | {} | {} | {} | {} | {} | {} | {} |",
                host.name,
                host.kind,
                host.weight,
                host.device_list(),
                host.offset_text(),
                host.round_trip_ms
                    .map_or_else(|| "-".to_owned(), |ms| format!("{ms} ms")),
                host.build_commit.as_deref().unwrap_or("-"),
                hard,
                soft
            );
            if let Some(error) = &host.collection_error {
                let _ = writeln!(
                    md,
                    "\nLog collection for `{}` was incomplete: {error}\n",
                    host.name
                );
            }
        }
        let _ = writeln!(
            md,
            "\nRemote logs and evidence are under `hosts/<host>/<device>/`."
        );
    }
    let _ = writeln!(md, "\n## Phases\n\n| phase | duration |\n|---|---|");
    for (name, start, end) in &ledger.phases {
        let _ = writeln!(
            md,
            "| {name} | {} |",
            fmt_ms(end.map(|end| end.saturating_sub(*start)))
        );
    }
    let _ = writeln!(md, "\n## Findings by category\n");
    if categories.is_empty() {
        let _ = writeln!(md, "None.");
    } else {
        let _ = writeln!(md, "| category | count | fails the run |\n|---|---|---|");
        for (category, (count, hard)) in &categories {
            let _ = writeln!(
                md,
                "| {category} | {count} | {} |",
                if *hard { "yes" } else { "no" }
            );
        }
    }
    let _ = writeln!(md, "\n## Checks made\n\n| check | count |\n|---|---|");
    for (check, count) in &input.verification.checks {
        let _ = writeln!(md, "| {check} | {count} |");
    }
    let _ = writeln!(
        md,
        "\n## Latency (send to first seen)\n\nPaths: `direct`/`mailbox` are the DM sender's delivery path and `online` a Space member, each for a device that ran from the send until it showed the item; `offline_*` a device that was down at send time, `offline_after_send` one that went down before it showed the item, `history_backfill` a member that joined after the send and ran until it showed the item (measured from the join; a device down at the join counts as `offline_member`), `own_device` / `own_device_offline` the sender's other devices (ran throughout / did not). Edits are measured from the edit.\n\n| item | path | n | never seen | p50 | p95 | p99 | max |\n|---|---|---|---|---|---|---|---|"
    );
    // A run that chose transports per device splits every row by the
    // receiving device's transport.
    let by_receiver = latency.iter().any(|row| row.receiver.is_some());
    if by_receiver {
        md = md.replacen(
            "| item | path | n | never seen | p50 | p95 | p99 | max |
|---|---|---|---|---|---|---|---|",
            "| item | path | receiver | n | never seen | p50 | p95 | p99 | max |
|---|---|---|---|---|---|---|---|---|",
            1,
        );
    }
    for row in &latency {
        let receiver = if by_receiver {
            format!(" {} |", row.receiver.as_deref().unwrap_or("-"))
        } else {
            String::new()
        };
        let _ = writeln!(
            md,
            "| {} | {} |{receiver} {} | {} | {} | {} | {} | {} |",
            row.item,
            row.path,
            row.count,
            row.never_seen,
            fmt_ms(row.p50_ms),
            fmt_ms(row.p95_ms),
            fmt_ms(row.p99_ms),
            fmt_ms(row.max_ms)
        );
    }
    let qualified: Vec<&super::ledger::ItemRecord> = ledger
        .items
        .values()
        .filter(|item| item.qualify_wait_ms.is_some())
        .collect();
    let mut waits: Vec<u64> = qualified
        .iter()
        .filter_map(|item| item.qualify_wait_ms)
        .collect();
    waits.sort_unstable();
    let other_device = qualified
        .iter()
        .filter(|item| {
            item.note
                .as_deref()
                .is_some_and(|note| note.starts_with("the preferred"))
        })
        .count();
    let none = qualified
        .iter()
        .filter(|item| {
            item.note
                .as_deref()
                .is_some_and(|note| note.starts_with("no device"))
        })
        .count();
    let _ = writeln!(
        md,
        "\n## Multi-device propagation\n\nA send goes from a device that already lists the friend (DM) or the joined Space (channel message), the preferred device first. Of {} sends: {other_device} went from another device because the preferred one did not list it yet, {none} found no device listing it within 60 s. Wait for a listing device: p50 {}, p95 {}, max {}.",
        qualified.len(),
        fmt_ms(percentile(&waits, 50)),
        fmt_ms(percentile(&waits, 95)),
        fmt_ms(waits.last().copied()),
    );
    let _ = writeln!(
        md,
        "\n## Actions\n\n| action | count | failed | needed retries |\n|---|---|---|---|"
    );
    for (kind, (count, failed, retried)) in &action_kinds {
        let _ = writeln!(md, "| {kind} | {count} | {failed} | {retried} |");
    }
    if !failed_actions.is_empty() {
        let _ = writeln!(md, "\n### Failed actions\n");
        for action in failed_actions.iter().take(200) {
            let _ = writeln!(
                md,
                "- `{}` {} on {}: `{}` after {} attempts (retried on {:?}) {}",
                action.kind,
                action.key,
                action.device.clone().unwrap_or_default(),
                action.error.clone().unwrap_or_default(),
                action.attempts,
                action.retried,
                action
                    .detail
                    .clone()
                    .unwrap_or_default()
                    .chars()
                    .take(300)
                    .collect::<String>()
            );
        }
    }
    let _ = writeln!(
        md,
        "\n## Top warnings in the bot logs\n\nIds and numbers folded; the full lines are in `bots/<device>/bot.log`.\n\n| count | devices | pattern |\n|---|---|---|"
    );
    for warning in input.warnings.iter().take(25) {
        let _ = writeln!(
            md,
            "| {} | {} | `{}` |",
            warning.count,
            warning.devices.len(),
            warning.pattern.replace('|', "/").replace('`', "'")
        );
    }
    voice_section(&mut md, input);
    let _ = writeln!(md, "\n## Process incidents\n");
    if ledger.incidents.is_empty() {
        let _ = writeln!(md, "None.");
    }
    for incident in &ledger.incidents {
        let _ = writeln!(
            md,
            "- **{}** on {}: {}",
            incident.kind, incident.device, incident.detail
        );
    }
    let _ = writeln!(
        md,
        "\n## Churn\n\n| device | mode | down | restart to ready | note |\n|---|---|---|---|---|"
    );
    for churn in &ledger.churn {
        let _ = writeln!(
            md,
            "| {} | {} | {} | {} | {} |",
            churn.device,
            churn.mode,
            fmt_ms(
                churn
                    .down_at
                    .zip(churn.restart_at)
                    .map(|(down, up)| up.saturating_sub(down))
            ),
            fmt_ms(
                churn
                    .restart_at
                    .zip(churn.ready_at)
                    .map(|(up, ready)| ready.saturating_sub(up))
            ),
            churn.skipped.clone().unwrap_or_default()
        );
    }
    let _ = writeln!(
        md,
        "\n## Resources\n\n| device | peak RSS | peak private | CPU (mean, % of a core) | CPU time | data dir |\n|---|---|---|---|---|---|"
    );
    let mut total_dir = 0;
    for (device, resources) in input.resources {
        total_dir += resources.data_dir_bytes;
        let relay_only = ledger
            .devices
            .get(device)
            .is_some_and(|record| record.endpoint_mode.as_deref() == Some("relay_only"));
        let _ = writeln!(
            md,
            "| {device}{} | {} | {} | {:.1} | {:.0}s | {} |",
            if relay_only { " (relay-only)" } else { "" },
            fmt_bytes(resources.peak_rss_bytes),
            fmt_bytes(resources.peak_private_bytes),
            resources.cpu_percent(),
            resources.cpu_ms as f64 / 1_000.0,
            fmt_bytes(resources.data_dir_bytes)
        );
    }
    let _ = writeln!(md, "\nAll data directories: {}.", fmt_bytes(total_dir));
    let _ = writeln!(md, "\n## Findings\n");
    if findings.is_empty() {
        let _ = writeln!(md, "None.");
    }
    for finding in findings.iter().take(1_000) {
        let _ = writeln!(
            md,
            "- {} `{}` device {} account {} item {}: {}",
            if finding.hard { "**HARD**" } else { "soft" },
            finding.category,
            finding.device.clone().unwrap_or_default(),
            finding.account.clone().unwrap_or_default(),
            finding.item.clone().unwrap_or_default(),
            finding.detail
        );
    }
    if findings.len() > 1_000 {
        let _ = writeln!(md, "\n({} more in report.json)", findings.len() - 1_000);
    }
    (pass, json_report, md)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_skipped_coverage_rank_is_not_a_pass_and_is_named() {
        let mut ledger = Ledger::default();
        ledger.coverage.insert(
            74,
            crate::orch::ledger::CoverageOutcome::Skipped {
                reason: "the onboarding surface is absent".to_owned(),
            },
        );
        let findings = coverage_findings(&[74], &ledger);
        assert!(findings.iter().any(|finding| {
            finding.hard
                && finding.category == "coverage_skipped"
                && finding.item.as_deref() == Some("74")
                && finding.detail.contains("the onboarding surface is absent")
        }));
    }

    #[test]
    fn warning_lines_fold_ids_and_numbers() {
        let line = "2026-10-10T19:53:49.216050Z  WARN ThreadId(42) router.accept{me=fa23cc0e0f alpn=\"/hub/manifest-refresh/1\" remote=7bfb73887b}: iroh::protocol: failed requester=AccountId([211, 189, 59]) after 12 tries";
        let other = "2026-10-10T19:54:14.666544Z  WARN ThreadId(03) router.accept{me=5c7f7b1c7c alpn=\"/hub/manifest-refresh/1\" remote=1234abcd99}: iroh::protocol: failed requester=AccountId([1, 2]) after 3 tries";
        assert_eq!(warning_pattern(line), warning_pattern(other));
        assert!(warning_pattern("2026 INFO ThreadId(1) x: y").is_none());
        assert!(
            warning_pattern(line)
                .unwrap()
                .starts_with("WARN router.accept")
        );
        assert_eq!(percentile(&[1, 2, 3, 4], 50), Some(2));
        assert_eq!(percentile(&[], 50), None);
    }

    #[test]
    fn cross_host_latency_subtracts_the_clock_offset() {
        use super::super::ledger::{DeviceRecord, ItemRecord};
        let mut ledger = Ledger::default();
        ledger.devices.insert(
            "linux-d1".to_owned(),
            DeviceRecord {
                account: "b".to_owned(),
                online: vec![(0, None)],
                ..DeviceRecord::default()
            },
        );
        let sent = crate::orch::hosts::to_local_ms(190_000, 90_000);
        let seen = crate::orch::hosts::to_local_ms(103_000, 0);
        ledger.items.insert(
            "n1".to_owned(),
            ItemRecord {
                kind: "dm".to_owned(),
                nonce: "n1".to_owned(),
                from: "a".to_owned(),
                to: Some("b".to_owned()),
                sent_at: Some(sent),
                outcome: "ok".to_owned(),
                ..ItemRecord::default()
            },
        );
        ledger
            .seen
            .insert(("linux-d1".to_owned(), "n1".to_owned()), seen);
        let verification = Verification {
            visible: vec![("n1".to_owned(), "linux-d1".to_owned())],
            ..Verification::default()
        };
        let rows = latencies(&ledger, &verification);
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].count, 1);
        assert_eq!(rows[0].p50_ms, Some(3_000));
    }

    #[test]
    fn a_late_joiner_and_a_device_that_went_down_leave_the_online_path() {
        use super::super::ledger::{DeviceRecord, MemberRecord, SpaceRecord};

        let mut ledger = Ledger::default();
        for (device, account, online) in [
            ("a00-d1", "a00", vec![(0, None)]),
            ("a01-d1", "a01", vec![(0, None)]),
            ("a02-d1", "a02", vec![(0, None)]),
            ("a03-d1", "a03", vec![(0, Some(150)), (400, None)]),
            ("a00-d2", "a00", vec![(0, Some(150)), (400, None)]),
        ] {
            ledger.devices.insert(
                device.to_owned(),
                DeviceRecord {
                    account: account.to_owned(),
                    online,
                    ..DeviceRecord::default()
                },
            );
        }
        let mut space = SpaceRecord::default();
        for (account, joined_at) in [("a00", 0), ("a01", 0), ("a02", 300), ("a03", 0)] {
            space.members.insert(
                account.to_owned(),
                MemberRecord {
                    account: account.to_owned(),
                    joined_at: Some(joined_at),
                    ..MemberRecord::default()
                },
            );
        }
        ledger.spaces.insert("s1".to_owned(), space);
        let item = ItemRecord {
            kind: "space".to_owned(),
            from: "a00".to_owned(),
            space: Some("s1".to_owned()),
            sent_at: Some(100),
            ..ItemRecord::default()
        };
        let path = |device: &str, seen| delivery_path(&ledger, &item, device, 100, seen);
        assert_eq!(path("a01-d1", Some(101)), ("online".to_owned(), 100));
        assert_eq!(
            path("a02-d1", Some(301)),
            ("history_backfill".to_owned(), 300)
        );
        assert_eq!(
            path("a03-d1", Some(401)),
            ("offline_after_send".to_owned(), 100)
        );
        assert_eq!(path("a03-d1", Some(120)), ("online".to_owned(), 100));
        assert_eq!(
            path("a00-d2", Some(401)),
            ("own_device_offline".to_owned(), 100)
        );
        assert_eq!(path("a00-d2", Some(120)), ("own_device".to_owned(), 100));
        assert_eq!(path("a03-d1", None), ("offline_after_send".to_owned(), 100));
        // A member whose device was down when another device of its account joined.
        ledger.devices.get_mut("a02-d1").unwrap().online = vec![(0, Some(250)), (400, None)];
        let path = |device: &str, seen| delivery_path(&ledger, &item, device, 100, seen);
        assert_eq!(
            path("a02-d1", Some(401)),
            ("offline_member".to_owned(), 300)
        );
    }
}
