//! The report's "Moderation" section: the rule and its changes as they were
//! written, the probes and device checks per kind and per form, false
//! positives and false negatives, the approval and re-mask latency, how the
//! late hold probes stood at their signed causal position, the devices that were down
//! meanwhile, and every finding.

use std::{collections::BTreeMap, fmt::Write as _};

use serde::Serialize;
use serde_json::{Value, json};

use super::{
    LatencySample, Moderation, SpaceRecord,
    verify::{Counts, ModerationVerification},
};
use crate::orch::{ledger::Ledger, verify::Finding};

/// Latency over the samples of one kind.
#[derive(Clone, Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LatencyStats {
    pub samples: usize,
    /// Never shown within the poll window (left to the final verification).
    pub missing: usize,
    pub p50_ms: Option<u64>,
    pub p95_ms: Option<u64>,
    pub max_ms: Option<u64>,
    /// `p50/p95/max` per receiving transport.
    pub by_transport: BTreeMap<String, (usize, Option<u64>, Option<u64>)>,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ModerationReport {
    pub pass: bool,
    pub activity_start: u64,
    pub spaces: Vec<SpaceRecordSummary>,
    pub kinds: BTreeMap<String, Counts>,
    pub forms: BTreeMap<String, Counts>,
    pub false_positives: u64,
    pub false_negatives: u64,
    pub approval: LatencyStats,
    pub remask: LatencyStats,
    pub signed_time: BTreeMap<String, u64>,
    pub away_devices: Vec<String>,
    pub away_checks: u64,
    pub away_failed: u64,
    pub checks: BTreeMap<String, u64>,
    /// The final verification's findings and those of the reads during the
    /// run; every one is hard.
    pub findings: Vec<Finding>,
}

/// One Space's step, compactly.
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SpaceRecordSummary {
    pub space: String,
    pub space_id: Option<String>,
    pub owner: String,
    pub admin: Option<String>,
    pub admin_outcome: String,
    /// `kind by outcome at`, in order.
    pub events: Vec<Value>,
    pub probes: usize,
    pub random_probes: usize,
    pub senders: BTreeMap<String, usize>,
    pub approvals: usize,
    pub edits: usize,
    pub leak_reads: u64,
}

fn percentile(sorted: &[u64], percent: usize) -> Option<u64> {
    if sorted.is_empty() {
        return None;
    }
    let rank = (percent * sorted.len()).div_ceil(100).max(1);
    sorted.get(rank - 1).copied()
}

fn stats(samples: &[&LatencySample]) -> LatencyStats {
    let mut values: Vec<u64> = samples
        .iter()
        .filter_map(|sample| sample.latency_ms())
        .collect();
    values.sort_unstable();
    let mut by_transport: BTreeMap<String, Vec<u64>> = BTreeMap::new();
    for sample in samples {
        if let Some(latency) = sample.latency_ms() {
            by_transport
                .entry(
                    sample
                        .endpoint_mode
                        .clone()
                        .unwrap_or_else(|| "public".to_owned()),
                )
                .or_default()
                .push(latency);
        }
    }
    LatencyStats {
        samples: samples.len(),
        missing: samples
            .iter()
            .filter(|sample| sample.shown_at.is_none())
            .count(),
        p50_ms: percentile(&values, 50),
        p95_ms: percentile(&values, 95),
        max_ms: values.last().copied(),
        by_transport: by_transport
            .into_iter()
            .map(|(mode, mut values)| {
                values.sort_unstable();
                (
                    mode,
                    (
                        values.len(),
                        percentile(&values, 50),
                        percentile(&values, 95),
                    ),
                )
            })
            .collect(),
    }
}

fn summary(record: &SpaceRecord, activity_start: u64) -> SpaceRecordSummary {
    let mut senders: BTreeMap<String, usize> = BTreeMap::new();
    for probe in record
        .probes
        .values()
        .filter(|probe| probe.outcome != "skipped")
    {
        let role = probe.device.as_deref().map_or("none", |device| {
            if device.ends_with("-d1") {
                "first-device"
            } else {
                "sibling-device"
            }
        });
        let transport = probe.endpoint_mode.as_deref().unwrap_or("public");
        *senders.entry(format!("{role} ({transport})")).or_default() += 1;
    }
    SpaceRecordSummary {
        space: record.space.clone(),
        space_id: record.space_id.clone(),
        owner: record.owner.clone(),
        admin: record.admin.clone(),
        admin_outcome: record.admin_outcome.clone(),
        events: record
            .events
            .iter()
            .map(|event| {
                json!({
                    "kind": event.kind,
                    "by": event.by,
                    "device": event.device,
                    "outcome": event.outcome,
                    "atS": event.done_at.map(|at| at.saturating_sub(activity_start) / 1_000),
                    "records": event.operation_ids.len(),
                    "entries": event.entries.iter().map(|entry| format!("{} {}", entry.label(), entry.action)).collect::<Vec<_>>(),
                    "error": event.error,
                })
            })
            .collect(),
        probes: record.probes.len(),
        random_probes: record.probes.values().filter(|probe| probe.random).count(),
        senders,
        approvals: record
            .probes
            .values()
            .filter(|probe| {
                probe
                    .approval
                    .as_ref()
                    .is_some_and(|approval| approval.outcome == "ok")
            })
            .count(),
        edits: record
            .probes
            .values()
            .filter(|probe| probe.edit.is_some())
            .count(),
        leak_reads: record.leak_reads,
    }
}

/// The section's data from the step's records and the last verification.
#[must_use]
pub fn analyze(moderation: &Moderation, ledger: &Ledger) -> ModerationReport {
    let records = moderation.records();
    let verification = moderation.last_verification().unwrap_or_default();
    let ModerationVerification {
        findings: final_findings,
        checks,
        kinds,
        forms,
        away_devices,
        away_checks,
        away_failed,
        signed_time,
    } = verification;
    let mut findings = moderation.run_findings();
    findings.extend(final_findings);
    let samples: Vec<&LatencySample> = records
        .iter()
        .flat_map(|record| record.samples.iter())
        .collect();
    let approval: Vec<&LatencySample> = samples
        .iter()
        .copied()
        .filter(|sample| sample.kind == "approval")
        .collect();
    let remask: Vec<&LatencySample> = samples
        .iter()
        .copied()
        .filter(|sample| sample.kind == "remask")
        .collect();
    let activity_start = ledger.activity_start.unwrap_or(ledger.started_at);
    ModerationReport {
        pass: !findings.iter().any(|finding| finding.hard),
        activity_start,
        spaces: records
            .iter()
            .map(|record| summary(record, activity_start))
            .collect(),
        false_positives: kinds.values().map(|counts| counts.false_positives).sum(),
        false_negatives: kinds.values().map(|counts| counts.false_negatives).sum(),
        kinds,
        forms,
        approval: stats(&approval),
        remask: stats(&remask),
        signed_time,
        away_devices: away_devices.into_iter().collect(),
        away_checks,
        away_failed,
        checks,
        findings,
    }
}

fn fmt_ms(value: Option<u64>) -> String {
    #[allow(clippy::cast_precision_loss)]
    value.map_or_else(
        || "-".to_owned(),
        |ms| format!("{:.1}s", ms as f64 / 1_000.0),
    )
}

fn latency_line(name: &str, what: &str, stats: &LatencyStats) -> String {
    let transports = stats
        .by_transport
        .iter()
        .map(|(mode, (count, p50, p95))| {
            format!("{mode}: {count}, p50 {} p95 {}", fmt_ms(*p50), fmt_ms(*p95))
        })
        .collect::<Vec<_>>()
        .join("; ");
    format!(
        "- {name} ({what}): {} samples, p50 {}, p95 {}, max {}, {} not shown within the poll window{}\n",
        stats.samples,
        fmt_ms(stats.p50_ms),
        fmt_ms(stats.p95_ms),
        fmt_ms(stats.max_ms),
        stats.missing,
        if transports.is_empty() {
            String::new()
        } else {
            format!(" ({transports})")
        }
    )
}

fn counts_row(name: &str, counts: &Counts) -> String {
    format!(
        "| {name} | {} | {} | {} | {} | {} | {} | {} | {} | {} |\n",
        counts.probes,
        counts.sent,
        counts.blocked,
        counts.device_checks,
        counts.ok,
        counts.false_positives,
        counts.false_negatives,
        counts.other,
        counts.unjudged,
    )
}

impl ModerationReport {
    #[must_use]
    pub fn markdown(&self) -> String {
        let mut md = String::new();
        let _ = writeln!(
            md,
            "## Moderation\n\nVerdict: **{}**. The Space word filter and its review queue on the real network: a moderator (the owner, or the Admin it appoints) sets a mask word, a hold prefix, a block word and the Turkish built-in list with mask, then adds a mask word (older messages are masked again) and a hold word (each revision judged by its writer-chain governance anchor; stale claims use current rules, and missing anchors use signed time plus the allowed skew); members write probes with these words plain and evasive (case with every Turkish `i`, leetspeak, zero-width characters, repeated letters, look-alike letters, accents, word prefixes) and clean ones (words the lists exclude, near misses); moderators approve held ones from the review queue, authors edit some. Every member device's final view is judged (`moderation-ledger.json` holds the records). Times are seconds into the activity window.\n",
            if self.pass { "PASS" } else { "FAIL" }
        );
        for space in &self.spaces {
            let _ = writeln!(
                md,
                "- {} (`{}`): owner {}, Admin {} ({}); {} probes ({} from the random family), senders: {}; {} approvals, {} edits, {} leak reads before approvals",
                space.space,
                space.space_id.clone().unwrap_or_default(),
                space.owner,
                space.admin.clone().unwrap_or_else(|| "none".to_owned()),
                space.admin_outcome,
                space.probes,
                space.random_probes,
                space
                    .senders
                    .iter()
                    .map(|(sender, count)| format!("{count} {sender}"))
                    .collect::<Vec<_>>()
                    .join(", "),
                space.approvals,
                space.edits,
                space.leak_reads,
            );
            for event in &space.events {
                let _ = writeln!(
                    md,
                    "  - {} by {} on {}: {} at {} s, {} records ({}){}",
                    event["kind"].as_str().unwrap_or_default(),
                    event["by"].as_str().unwrap_or_default(),
                    event["device"].as_str().unwrap_or("-"),
                    event["outcome"].as_str().unwrap_or_default(),
                    event["atS"],
                    event["records"],
                    event["entries"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .filter_map(Value::as_str)
                        .collect::<Vec<_>>()
                        .join(", "),
                    event["error"]
                        .as_str()
                        .map(|error| format!(", {error}"))
                        .unwrap_or_default()
                );
            }
        }
        let _ = writeln!(
            md,
            "\nFalse positives (a clean or excluded word masked, held or refused): **{}**; false negatives (a filtered word shown, a held message shown to a plain member, a refused one delivered): **{}**.\n",
            self.false_positives, self.false_negatives
        );
        md.push_str(
            "| probe kind | probes | sent | refused | device checks | ok | false positives | false negatives | other | not judged |\n|---|---|---|---|---|---|---|---|---|---|\n",
        );
        for (kind, counts) in &self.kinds {
            md.push_str(&counts_row(kind, counts));
        }
        md.push_str(
            "\n| kind/form | probes | sent | refused | device checks | ok | false positives | false negatives | other | not judged |\n|---|---|---|---|---|---|---|---|---|---|\n",
        );
        for (form, counts) in self.forms.iter().filter(|(form, _)| !form.ends_with("/-")) {
            md.push_str(&counts_row(form, counts));
        }
        md.push('\n');
        md.push_str(&latency_line(
            "Approval latency",
            "a plain member's device shows the approved message, from the approval's answer",
            &self.approval,
        ));
        md.push_str(&latency_line(
            "Re-mask latency",
            "a device shows an older message masked, from the late mask entry's answer",
            &self.remask,
        ));
        let _ = writeln!(
            md,
            "- Late hold probes at their signed causal position: {}",
            if self.signed_time.is_empty() {
                "none".to_owned()
            } else {
                self.signed_time
                    .iter()
                    .map(|(standing, count)| format!("{count} {standing}"))
                    .collect::<Vec<_>>()
                    .join(", ")
            }
        );
        let _ = writeln!(
            md,
            "- Devices down at some point of the run (churn, episodes): {} ({} device checks, {} failed)",
            self.away_devices.len(),
            self.away_checks,
            self.away_failed
        );
        if !self.findings.is_empty() {
            let _ = writeln!(md, "\n{} findings (first 40):\n", self.findings.len());
            for finding in self.findings.iter().take(40) {
                let _ = writeln!(
                    md,
                    "- `{}` {} {} {}: {}",
                    finding.category,
                    finding.device.clone().unwrap_or_default(),
                    finding.account.clone().unwrap_or_default(),
                    finding.item.clone().unwrap_or_default(),
                    finding.detail
                );
            }
        }
        md
    }
}

/// Adds the section to the report: its verdict to the summary, its data to
/// `report.json`, its text before "Phases". The findings are already the
/// run's (they fail it).
pub fn attach(report: &ModerationReport, pass: &mut bool, json: &mut Value, markdown: &mut String) {
    if !report.pass && *pass {
        *pass = false;
        json["summary"]["verdict"] = json!("FAIL");
        *markdown = markdown.replacen("# Yappers bot swarm: PASS", "# Yappers bot swarm: FAIL", 1);
    }
    json["summary"]["moderationVerdict"] = json!(if report.pass { "PASS" } else { "FAIL" });
    json["moderation"] = serde_json::to_value(report).unwrap_or(Value::Null);
    let section = report.markdown();
    match markdown.find("\n## Phases") {
        Some(at) => markdown.insert_str(at, &format!("\n{section}")),
        None => markdown.push_str(&section),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample(kind: &str, from_at: u64, shown_at: Option<u64>, mode: &str) -> LatencySample {
        LatencySample {
            kind: kind.to_owned(),
            probe: "mp000".to_owned(),
            device: "a01-d1".to_owned(),
            endpoint_mode: Some(mode.to_owned()),
            from_at,
            shown_at,
            before: None,
        }
    }

    #[test]
    fn the_section_counts_and_times_what_the_step_did() {
        let samples = [
            sample("approval", 1_000, Some(1_500), "public"),
            sample("approval", 1_000, Some(3_000), "relay_only"),
            sample("approval", 1_000, None, "public"),
        ];
        let refs: Vec<&LatencySample> = samples.iter().collect();
        let approval = stats(&refs);
        assert_eq!((approval.samples, approval.missing), (3, 1));
        assert_eq!(approval.p50_ms, Some(500));
        assert_eq!(approval.max_ms, Some(2_000));
        assert_eq!(approval.by_transport["relay_only"].0, 1);
        let mut kinds = BTreeMap::new();
        kinds.insert(
            "hold".to_owned(),
            Counts {
                probes: 2,
                sent: 2,
                device_checks: 8,
                ok: 7,
                false_negatives: 1,
                ..Counts::default()
            },
        );
        let report = ModerationReport {
            pass: false,
            activity_start: 0,
            spaces: Vec::new(),
            false_positives: 0,
            false_negatives: 1,
            kinds,
            forms: BTreeMap::new(),
            approval,
            remask: LatencyStats::default(),
            signed_time: BTreeMap::from([("in_force".to_owned(), 2)]),
            away_devices: vec!["a00-d2".to_owned()],
            away_checks: 4,
            away_failed: 0,
            checks: BTreeMap::new(),
            findings: vec![Finding {
                category: "mod_held_leak".to_owned(),
                hard: true,
                device: Some("a01-d1".to_owned()),
                account: Some("a01".to_owned()),
                item: Some("mp000".to_owned()),
                detail: "shows".to_owned(),
            }],
        };
        let markdown = report.markdown();
        assert!(markdown.starts_with("## Moderation"));
        assert!(markdown.contains("Verdict: **FAIL**"));
        assert!(markdown.contains("| hold | 2 | 2 | 0 | 8 | 7 | 0 | 1 | 0 | 0 |"));
        assert!(markdown.contains("`mod_held_leak` a01-d1"));
        let mut json = json!({ "summary": { "verdict": "PASS" } });
        let mut text = "# Yappers bot swarm: PASS

## Phases
"
        .to_owned();
        let mut pass = true;
        attach(&report, &mut pass, &mut json, &mut text);
        assert!(!pass);
        assert_eq!(json["summary"]["moderationVerdict"], "FAIL");
        assert!(text.find("## Moderation") < text.find("## Phases"));
    }
}
