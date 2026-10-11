//! Each fault's verdict (the report's "Faults" section): the checks it made
//! while it ran, the main verification's findings about the items it wrote
//! (every item on every device exactly once, edits, reactions, files), the
//! main devices' state after it, and the process incidents on its devices.
//! A planned fault that never ran fails too.

use std::{
    collections::{BTreeMap, BTreeSet},
    fmt::Write,
};

use serde::Serialize;
use serde_json::{Value, json};

use super::{Check, FaultRecord, Faults};
use crate::orch::{
    ledger::Ledger,
    verify::{Finding, Verification},
};

/// The main faults: their items are in the main ledger.
const MAIN_KINDS: [&str; 6] = [
    "long_offline",
    "freeze",
    "kill_burst",
    "partition",
    "dup_delay",
    "network_change",
];

/// Device findings a fault can leave behind on its own devices.
const DEVICE_CATEGORIES: [&str; 6] = [
    "account_state",
    "devices_mismatch",
    "friends_mismatch",
    "dump_failed",
    "space_membership_missing",
    "space_members_mismatch",
];

/// What the faults could not reach, said instead of faked.
const NOT_COVERED: [&str; 7] = [
    "Relay outage: the swarm runs no relay server of its own (iroh-relay's server is a dev feature), so the outage is a relay choice that does not answer (http://127.0.0.1:9/), applied as a network restart, with the default relays as the app's fallback; the default relays themselves are never cut.",
    "Network change: a relay-choice change restarts the endpoint on a new UDP port on the same machine; no interface or IP address change.",
    "Disk full: refused writes cover the redb account store only; the vault, settings files and the content blob store write through std::fs and are not refused.",
    "Backup: the holder keeps the newest valid copy (a corrupted newer offer is refused); restoring an account from that copy with the backup words is not driven.",
    "Pairing: the kills land at fixed offsets into the approval (200 and 300 ms); which stage each kill hit is not controlled.",
    "Latency and duplicates: they apply to friend packets and Space gossip and ops frames of one device, not to every stream (mailbox, blobs, pairing).",
    "Long offline: 420 s, past the retry backoff's cap but not past the mailbox's retention (days).",
];

/// One fault's verdict.
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FaultVerdict {
    pub kind: String,
    /// `PASS`, `FAIL` or `NOT RUN`.
    pub verdict: String,
    pub devices: Vec<String>,
    pub accounts: Vec<String>,
    pub started_at: Option<u64>,
    pub ended_at: Option<u64>,
    pub checks: Vec<Check>,
    /// Item outcomes (`ok`, `ambiguous`, `failed`) of the main items it wrote.
    pub item_outcomes: BTreeMap<String, usize>,
    pub findings: Vec<Finding>,
    pub notes: Vec<String>,
    pub data: BTreeMap<String, Value>,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FaultsReport {
    pub pass: bool,
    pub faults: Vec<FaultVerdict>,
    pub not_covered: Vec<String>,
}

/// The faults planned, in the order they run.
fn planned(faults: &Faults) -> Vec<String> {
    let mut kinds: Vec<(u64, String)> = faults
        .plan
        .main
        .iter()
        .map(|fault| (fault.at_ms, fault.kind.clone()))
        .collect();
    let has = |id: &str| faults.plan.accounts.iter().any(|account| account.id == id);
    if has("fs") {
        if faults.config.faults.backup.enabled {
            kinds.push((0, "backup".to_owned()));
        }
        if let Some(at) = faults.plan.disk_full_at_ms {
            kinds.push((at, "disk_full".to_owned()));
        }
        if let Some(at) = faults.plan.half_written_at_ms {
            kinds.push((at, "half_written".to_owned()));
        }
    }
    if has("fp") && faults.config.faults.pairing.enabled {
        kinds.push((0, "pairing".to_owned()));
    }
    kinds.sort();
    kinds.into_iter().map(|(_, kind)| kind).collect()
}

/// Every fault's verdict, from the records, the ledger and the final
/// verification.
#[must_use]
pub fn analyze(faults: &Faults, ledger: &Ledger, verification: &Verification) -> FaultsReport {
    let records = faults.records();
    let mut verdicts = Vec::new();
    for kind in planned(faults) {
        let Some(record) = records.iter().find(|record| record.kind == kind) else {
            verdicts.push(FaultVerdict {
                kind,
                verdict: "NOT RUN".to_owned(),
                devices: Vec::new(),
                accounts: Vec::new(),
                started_at: None,
                ended_at: None,
                checks: Vec::new(),
                item_outcomes: BTreeMap::new(),
                findings: Vec::new(),
                notes: vec!["planned, never ran (the run ended first)".to_owned()],
                data: BTreeMap::new(),
            });
            continue;
        };
        verdicts.push(judge(record, ledger, verification));
    }
    let pass = verdicts.iter().all(|verdict| verdict.verdict == "PASS");
    FaultsReport {
        pass,
        faults: verdicts,
        not_covered: NOT_COVERED.iter().map(|line| (*line).to_owned()).collect(),
    }
}

fn judge(record: &FaultRecord, ledger: &Ledger, verification: &Verification) -> FaultVerdict {
    let mut checks = record.checks.clone();
    let mut findings = Vec::new();
    let mut item_outcomes = BTreeMap::new();
    let mut notes = record.notes.clone();
    if MAIN_KINDS.contains(&record.kind.as_str()) {
        let nonces: BTreeSet<&str> = record.items.iter().map(String::as_str).collect();
        for nonce in &nonces {
            let outcome = ledger
                .items
                .get(*nonce)
                .map_or("unrecorded", |item| item.outcome.as_str());
            *item_outcomes.entry(outcome.to_owned()).or_insert(0) += 1;
        }
        let about_items: Vec<Finding> = verification
            .findings
            .iter()
            .filter(|finding| finding.hard)
            .filter(|finding| {
                finding
                    .item
                    .as_deref()
                    .and_then(item_nonce)
                    .is_some_and(|nonce| nonces.contains(nonce))
            })
            .cloned()
            .collect();
        checks.push(Check {
            name: "items_converged_exactly_once".to_owned(),
            pass: about_items.is_empty(),
            detail: if about_items.is_empty() {
                format!(
                    "{} items, each shown exactly once wherever it belongs, edits and reactions applied ({})",
                    nonces.len(),
                    outcomes_text(&item_outcomes)
                )
            } else {
                summary(&about_items)
            },
        });
        findings.extend(about_items);
        // A send the app refused is not a lost message, but under these
        // faults the app should take every one (a DM queues while its peer
        // is away); the killed device's sends may end without an answer.
        let refused: Vec<String> = nonces
            .iter()
            .filter_map(|nonce| ledger.items.get(*nonce))
            .filter(|item| {
                let killed = record.kind == "kill_burst";
                match item.outcome.as_str() {
                    "failed" => !(killed && item.error.as_deref() == Some("bot_offline")),
                    "ambiguous" => !killed,
                    _ => false,
                }
            })
            .map(|item| {
                format!(
                    "{} {} ({}, {} ms into the fault)",
                    item.key,
                    item.outcome,
                    item.error.as_deref().unwrap_or("no error"),
                    item.sent_at
                        .unwrap_or(0)
                        .saturating_sub(record.started_at.unwrap_or(0))
                )
            })
            .collect();
        checks.push(Check {
            name: "sends_taken".to_owned(),
            pass: refused.is_empty(),
            detail: if refused.is_empty() {
                "the app took every send".to_owned()
            } else {
                format!("{} sends not taken: {}", refused.len(), refused.join(", "))
            },
        });
        let on_devices: Vec<Finding> = verification
            .findings
            .iter()
            .filter(|finding| finding.hard)
            .filter(|finding| DEVICE_CATEGORIES.contains(&finding.category.as_str()))
            .filter(|finding| {
                finding
                    .device
                    .as_ref()
                    .is_some_and(|device| record.devices.contains(device))
            })
            .cloned()
            .collect();
        checks.push(Check {
            name: "devices_converged".to_owned(),
            pass: on_devices.is_empty(),
            detail: if on_devices.is_empty() {
                "account, devices, friends and Spaces match on its devices".to_owned()
            } else {
                summary(&on_devices)
            },
        });
        findings.extend(on_devices);
        if record.kind == "partition" {
            partition_notes(record, ledger, &mut checks, &mut notes);
        }
        if record.kind == "kill_burst" {
            // What became of the sends the kill cut off: committed (some
            // device shows it) or never left the device.
            let unanswered: Vec<&str> = nonces
                .iter()
                .copied()
                .filter(|nonce| {
                    ledger
                        .items
                        .get(*nonce)
                        .is_some_and(|item| item.outcome == "ambiguous")
                })
                .collect();
            let committed = unanswered
                .iter()
                .filter(|nonce| ledger.seen.keys().any(|(_, seen)| seen == *nonce))
                .count();
            notes.push(format!(
                "of {} sends the kill cut off, {committed} were committed (shown somewhere after the restart), {} never left the device",
                unanswered.len(),
                unanswered.len() - committed
            ));
        }
        if record.kind == "long_offline" {
            let mut paths: BTreeMap<String, usize> = BTreeMap::new();
            for nonce in &nonces {
                if let Some(item) = ledger.items.get(*nonce) {
                    *paths
                        .entry(
                            item.delivery_path
                                .clone()
                                .unwrap_or_else(|| "none".to_owned()),
                        )
                        .or_insert(0) += 1;
                }
            }
            notes.push(format!(
                "delivery paths of the DMs sent to it while away: {}",
                outcomes_text(&paths)
            ));
        }
    }
    // A main device's later trouble may still be the fault's; a fault bot
    // runs several faults one after another, each owning its own span.
    let started = record.started_at.unwrap_or(0);
    let ended = if MAIN_KINDS.contains(&record.kind.as_str()) {
        u64::MAX
    } else {
        record.ended_at.unwrap_or(u64::MAX)
    };
    let incidents: Vec<String> = ledger
        .incidents
        .iter()
        .filter(|incident| {
            (started..=ended).contains(&incident.at) && record.devices.contains(&incident.device)
        })
        .map(|incident| {
            format!(
                "{} on {}: {}",
                incident.kind, incident.device, incident.detail
            )
        })
        .collect();
    checks.push(Check {
        name: "no_crash_or_hang".to_owned(),
        pass: incidents.is_empty(),
        detail: if incidents.is_empty() {
            "no crash, panic, startup failure or hang on its devices".to_owned()
        } else {
            incidents.join("; ")
        },
    });
    let pass = !checks.is_empty() && checks.iter().all(|check| check.pass);
    FaultVerdict {
        kind: record.kind.clone(),
        verdict: if pass { "PASS" } else { "FAIL" }.to_owned(),
        devices: record.devices.clone(),
        accounts: record.accounts.clone(),
        started_at: record.started_at,
        ended_at: record.ended_at,
        checks,
        item_outcomes,
        findings,
        notes,
        data: record.data.clone(),
    }
}

/// The nonce in a finding's item, `key (nonce)`.
fn item_nonce(item: &str) -> Option<&str> {
    item.rsplit_once(" (")?.1.strip_suffix(')')
}

fn outcomes_text(counts: &BTreeMap<String, usize>) -> String {
    if counts.is_empty() {
        return "none".to_owned();
    }
    counts
        .iter()
        .map(|(outcome, count)| format!("{count} {outcome}"))
        .collect::<Vec<_>>()
        .join(", ")
}

fn summary(findings: &[Finding]) -> String {
    let mut categories: BTreeMap<&str, usize> = BTreeMap::new();
    for finding in findings {
        *categories.entry(finding.category.as_str()).or_insert(0) += 1;
    }
    let first: Vec<String> = findings
        .iter()
        .take(3)
        .map(|finding| {
            format!(
                "{} on {}: {} {}",
                finding.category,
                finding.device.as_deref().unwrap_or("-"),
                finding.item.as_deref().unwrap_or_default(),
                finding.detail.chars().take(200).collect::<String>()
            )
        })
        .collect();
    format!(
        "{} findings ({}); first: {}",
        findings.len(),
        categories
            .iter()
            .map(|(category, count)| format!("{count} {category}"))
            .collect::<Vec<_>>()
            .join(", "),
        first.join(" | ")
    )
}

/// What crossed the split while it held (the mailbox carries DMs across a
/// partition between peers; Space frames should wait for the heal), and
/// whether the edit and the reaction made during it went through.
fn partition_notes(
    record: &FaultRecord,
    ledger: &Ledger,
    checks: &mut Vec<Check>,
    notes: &mut Vec<String>,
) {
    let split = record.data.get("splitAt").and_then(Value::as_u64);
    let healed = record.data.get("healedAt").and_then(Value::as_u64);
    let (Some(split), Some(healed)) = (split, healed) else {
        return;
    };
    let side_b: BTreeSet<String> = record
        .data
        .get("sideB")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|device| device.as_str().map(str::to_owned))
        .collect();
    let mut crossed: BTreeMap<&str, (usize, usize)> = BTreeMap::new();
    for nonce in &record.items {
        let Some(item) = ledger.items.get(nonce) else {
            continue;
        };
        let side_a_item = item.key.starts_with("fault/partition/a")
            || (item.key.starts_with("fault/partition/dm/")
                && record.accounts.contains(&item.from));
        if !side_a_item || item.outcome != "ok" {
            continue;
        }
        let early = side_b.iter().any(|device| {
            ledger
                .seen
                .get(&(device.clone(), nonce.clone()))
                .is_some_and(|at| *at >= split && *at < healed)
        });
        let entry = crossed.entry(item.kind.as_str()).or_insert((0, 0));
        entry.1 += 1;
        if early {
            entry.0 += 1;
        }
    }
    for (kind, (early, total)) in crossed {
        if kind == "space" {
            // Space frames have no path around the split (DMs may take the
            // mailbox): one seen early means the partition did not hold.
            checks.push(Check {
                name: "split_held".to_owned(),
                pass: early == 0,
                detail: format!(
                    "{early} of {total} side-A channel messages were seen on side B before the heal"
                ),
            });
        } else {
            notes.push(format!(
                "{early} of {total} side-A {kind} items were seen on side B before the heal"
            ));
        }
    }
    let changes: Vec<String> = record
        .items
        .iter()
        .filter_map(|nonce| ledger.items.get(nonce))
        .flat_map(|item| item.changes.iter())
        .filter(|change| change.at.is_some_and(|at| at >= split && at < healed))
        .map(|change| format!("{} {}", change.kind, change.outcome))
        .collect();
    if !changes.is_empty() {
        checks.push(Check {
            name: "changes_during_split".to_owned(),
            pass: changes.iter().all(|change| change.ends_with(" ok")),
            detail: format!(
                "made during the split: {} (that they converged is the items check)",
                changes.join(", ")
            ),
        });
    }
}

impl FaultsReport {
    #[must_use]
    pub fn markdown(&self) -> String {
        let mut md = String::new();
        let passed = self
            .faults
            .iter()
            .filter(|fault| fault.verdict == "PASS")
            .count();
        let _ = writeln!(
            md,
            "## Faults\n\nVerdict: **{}**, {passed} of {} faults pass. The schedule comes from the seed (`faults-plan.json`); each fault's raw record is in `faults-ledger.json`.\n\n| fault | verdict | devices | checks | items | detail |\n|---|---|---|---|---|---|",
            if self.pass { "PASS" } else { "FAIL" },
            self.faults.len()
        );
        for fault in &self.faults {
            let failed: Vec<&str> = fault
                .checks
                .iter()
                .filter(|check| !check.pass)
                .map(|check| check.name.as_str())
                .collect();
            let _ = writeln!(
                md,
                "| {} | {} | {} | {}/{} | {} | {} |",
                fault.kind,
                fault.verdict,
                fault.devices.join(", "),
                fault.checks.iter().filter(|check| check.pass).count(),
                fault.checks.len(),
                outcomes_text(&fault.item_outcomes),
                if failed.is_empty() {
                    String::new()
                } else {
                    format!("failed: {}", failed.join(", "))
                }
            );
        }
        for fault in &self.faults {
            let _ = writeln!(md, "\n### {}: {}\n", fault.kind, fault.verdict);
            if !fault.accounts.is_empty() {
                let _ = writeln!(md, "Accounts: {}\n", fault.accounts.join(", "));
            }
            for check in &fault.checks {
                let _ = writeln!(
                    md,
                    "- [{}] `{}`: {}",
                    if check.pass { "x" } else { " " },
                    check.name,
                    check.detail.replace('\n', " ")
                );
            }
            for note in &fault.notes {
                let _ = writeln!(md, "- note: {note}");
            }
        }
        let _ = writeln!(md, "\n### Not covered\n");
        for line in &self.not_covered {
            let _ = writeln!(md, "- {line}");
        }
        md
    }
}

/// Adds the faults' verdict to the run's: a failed fault fails the run.
pub fn attach(report: &FaultsReport, pass: &mut bool, json: &mut Value, markdown: &mut String) {
    if !report.pass && *pass {
        *pass = false;
        json["summary"]["verdict"] = json!("FAIL");
        *markdown = markdown.replacen("# Yappers bot swarm: PASS", "# Yappers bot swarm: FAIL", 1);
    }
    json["summary"]["faultsVerdict"] = json!(if report.pass { "PASS" } else { "FAIL" });
    json["faults"] = serde_json::to_value(report).unwrap_or(Value::Null);
    let section = report.markdown();
    match markdown.find("\n## Phases") {
        Some(at) => markdown.insert_str(at, &format!("\n{section}")),
        None => markdown.push_str(&section),
    }
}

#[cfg(test)]
mod tests {
    use super::item_nonce;

    #[test]
    fn a_finding_names_its_item_nonce_last() {
        assert_eq!(item_nonce("fault/freeze/dm0 (n0123)"), Some("n0123"));
        assert_eq!(item_nonce("dm/a (b) (n9)"), Some("n9"));
        assert_eq!(item_nonce("no nonce"), None);
    }
}
