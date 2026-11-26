//! Each fault's verdict (the report's "Faults" section): the checks it made
//! while it ran, the main verification's findings about the items it wrote
//! (every item on every device exactly once, edits, reactions, files), the
//! main devices' state after it, the fault bots' end state (dumped and
//! judged like main devices), and the process incidents on its devices.
//!
//! A fault passes only when it exercised what it is for. Every fault kind
//! the configuration turns on must be planned for the seed, run, make every
//! check its kind makes and, on the main population, write items for the
//! verification to judge. One that did not (the plan could not place it,
//! it never ran, a check it never made, nothing written, a switch that
//! never took hold, an evidence read that failed) is the HARD
//! `fault_not_exercised`, with the reason, and its verdict is not `PASS`.

use std::{
    collections::{BTreeMap, BTreeSet},
    fmt::Write,
};

use serde::Serialize;
use serde_json::{Value, json};

use super::{Check, FaultRecord, Faults, plan::FaultPlan};
use crate::{
    config::FaultsConfig,
    orch::{
        ledger::Ledger,
        verify::{Finding, Verification},
    },
};

/// Every fault kind, in the order the report lists those without a start.
pub const KINDS: [&str; 10] = [
    "long_offline",
    "freeze",
    "disk_full",
    "kill_burst",
    "partition",
    "half_written",
    "dup_delay",
    "network_change",
    "backup",
    "pairing",
];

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
    "Relay outage: public relay servers are not stopped. The network-change fault cuts the selected devices' peer, sibling and mailbox paths through their native dial and accept switches.",
    "Network change: the native owner is notified after the selected peer path is healed; queued messages must recover on those exact devices while sibling and mailbox paths stay excluded. No Windows interface or IP address is changed, so OS change detection itself is not exercised.",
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
    /// `PASS`, `FAIL`, `NOT RUN` or `NOT PLANNED`.
    pub verdict: String,
    pub devices: Vec<String>,
    pub accounts: Vec<String>,
    pub started_at: Option<u64>,
    pub ended_at: Option<u64>,
    pub checks: Vec<Check>,
    /// Item outcomes (`ok`, `ambiguous`, `failed`) of the main items it wrote.
    pub item_outcomes: BTreeMap<String, usize>,
    pub findings: Vec<Finding>,
    /// Why it did not exercise what it is for, when it did not.
    pub not_exercised: Vec<String>,
    pub notes: Vec<String>,
    /// The fault cannot work on a remote host and was skipped by design.
    pub skipped: bool,
    pub data: BTreeMap<String, Value>,
}

impl FaultVerdict {
    fn without_record(kind: &str, verdict: &str, reason: String) -> Self {
        Self {
            kind: kind.to_owned(),
            verdict: verdict.to_owned(),
            devices: Vec::new(),
            accounts: Vec::new(),
            started_at: None,
            ended_at: None,
            checks: Vec::new(),
            item_outcomes: BTreeMap::new(),
            findings: Vec::new(),
            not_exercised: vec![reason],
            notes: Vec::new(),
            skipped: false,
            data: BTreeMap::new(),
        }
    }
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FaultsReport {
    pub pass: bool,
    pub faults: Vec<FaultVerdict>,
    pub not_covered: Vec<String>,
    /// The run's findings from the faults: `fault_not_exercised`, and the
    /// fault bots' end state (dumped and judged like main devices).
    pub findings: Vec<Finding>,
}

/// The fault kinds `config` turns on.
#[must_use]
pub fn expected_kinds(config: &FaultsConfig) -> Vec<&'static str> {
    if !config.enabled {
        return Vec::new();
    }
    KINDS
        .into_iter()
        .filter(|kind| match *kind {
            "long_offline" => config.long_offline.enabled,
            "freeze" => config.freeze.enabled,
            "disk_full" => config.disk_full.enabled,
            "kill_burst" => config.kill_burst.enabled,
            "partition" => config.partition.enabled,
            "half_written" => config.half_written.enabled,
            "dup_delay" => config.dup_delay.enabled,
            "network_change" => config.network_change.enabled,
            "backup" => config.backup.enabled,
            "pairing" => config.pairing.enabled,
            _ => false,
        })
        .collect()
}

/// The faults `plan` placed, with their start (an offset into the activity
/// window; the backup and the pairing start with it).
#[must_use]
pub fn planned_kinds(config: &FaultsConfig, plan: &FaultPlan) -> BTreeMap<String, u64> {
    let mut kinds: BTreeMap<String, u64> = plan
        .main
        .iter()
        .map(|fault| (fault.kind.clone(), fault.at_ms))
        .collect();
    let has = |id: &str| plan.accounts.iter().any(|account| account.id == id);
    if has("fs") {
        if config.backup.enabled {
            kinds.insert("backup".to_owned(), 0);
        }
        if let Some(at) = plan.disk_full_at_ms {
            kinds.insert("disk_full".to_owned(), at);
        }
        if let Some(at) = plan.half_written_at_ms {
            kinds.insert("half_written".to_owned(), at);
        }
    }
    if has("fp") && config.pairing.enabled {
        kinds.insert("pairing".to_owned(), 0);
    }
    kinds
}

/// What [`report`] judges.
#[derive(Clone, Copy)]
pub struct Inputs<'a> {
    pub config: &'a FaultsConfig,
    pub plan: &'a FaultPlan,
    pub records: &'a [FaultRecord],
    pub ledger: &'a Ledger,
    pub verification: &'a Verification,
    /// The fault bots' end-state findings; `None` when they were never
    /// dumped and judged.
    pub bot_end_state: Option<&'a [Finding]>,
}

/// Every fault's verdict, from the records, the ledger, the final
/// verification and the fault bots' end state.
#[must_use]
pub fn analyze(faults: &Faults, ledger: &Ledger, verification: &Verification) -> FaultsReport {
    let records = faults.records();
    let end_state = faults.bot_findings();
    report(&Inputs {
        config: &faults.config.faults,
        plan: &faults.plan,
        records: &records,
        ledger,
        verification,
        bot_end_state: end_state.as_deref(),
    })
}

/// Every fault's verdict (see the module doc).
#[must_use]
pub fn report(inputs: &Inputs<'_>) -> FaultsReport {
    let expected = expected_kinds(inputs.config);
    let planned = planned_kinds(inputs.config, inputs.plan);
    let rank = |kind: &str| KINDS.iter().position(|known| *known == kind);
    let mut order: Vec<(u64, Option<usize>, &str)> = expected
        .iter()
        .map(|kind| {
            (
                planned.get(*kind).copied().unwrap_or(u64::MAX),
                rank(kind),
                *kind,
            )
        })
        .collect();
    order.sort_unstable();
    let mut verdicts = Vec::new();
    for (_, _, kind) in order {
        if !planned.contains_key(kind) {
            let why = inputs
                .plan
                .unplaced
                .get(kind)
                .cloned()
                .unwrap_or_else(|| "no device or account could take it".to_owned());
            verdicts.push(FaultVerdict::without_record(
                kind,
                "NOT PLANNED",
                format!(
                    "turned on, but the plan could not place it for seed {}: {why}",
                    inputs.plan.seed
                ),
            ));
            continue;
        }
        match inputs.records.iter().find(|record| record.kind == kind) {
            Some(record) => verdicts.push(judge(
                record,
                inputs.ledger,
                inputs.verification,
                inputs.bot_end_state,
            )),
            None => verdicts.push(FaultVerdict::without_record(
                kind,
                "NOT RUN",
                "planned, never ran (the run ended first)".to_owned(),
            )),
        }
    }
    let mut findings: Vec<Finding> = verdicts
        .iter()
        .flat_map(|verdict| {
            verdict.not_exercised.iter().map(|reason| Finding {
                category: "fault_not_exercised".to_owned(),
                hard: true,
                device: verdict.devices.first().cloned(),
                account: verdict.accounts.first().cloned(),
                item: None,
                detail: format!("{}: {reason}", verdict.kind),
            })
        })
        .collect();
    if inputs.config.enabled && expected.is_empty() {
        findings.push(Finding {
            category: "fault_not_exercised".to_owned(),
            hard: true,
            device: None,
            account: None,
            item: None,
            detail: "the fault schedule is on, but every fault kind is off".to_owned(),
        });
    }
    findings.extend(inputs.bot_end_state.into_iter().flatten().cloned());
    let pass = !verdicts.is_empty()
        && verdicts
            .iter()
            .all(|verdict| matches!(verdict.verdict.as_str(), "PASS" | "SKIP"))
        && findings.iter().all(|finding| !finding.hard);
    FaultsReport {
        pass,
        faults: verdicts,
        not_covered: NOT_COVERED.iter().map(|line| (*line).to_owned()).collect(),
        findings,
    }
}

fn owned<const N: usize>(names: [&str; N]) -> Vec<String> {
    names.into_iter().map(str::to_owned).collect()
}

/// The checks a fault of `kind` must make: one it never made was not
/// exercised. Those `analysis` makes itself (`split_held`,
/// `changes_during_split`, `end_state_converged`) count too.
fn required_checks(kind: &str) -> Vec<String> {
    let mut names = match kind {
        "long_offline" => owned(["restarts"]),
        "freeze" => owned(["frozen", "resumed", "responsive_after_resume"]),
        "kill_burst" => owned(["kill_mid_write", "restarts"]),
        "partition" => owned([
            "split",
            "split_refused_connections",
            "healed",
            "split_held",
            "changes_during_split",
        ]),
        "dup_delay" => owned(["switched_on", "duplicates_sent", "switched_off"]),
        "network_change" => owned([
            "path_outage_exercised",
            "outage_messages_isolated",
            "native_network_change",
            "queued_messages_recovered",
            "runtime_ready",
            "fault_released",
            "same_process",
            "endpoint_id_kept",
        ]),
        "backup" => owned([
            "v1",
            "v2",
            "corrupted_offer_made",
            "newest_valid_kept",
            "clean_copy_replaces_it",
        ]),
        "disk_full" => owned([
            "baseline",
            "disk_full_on",
            "errors_reported",
            "writes_again_without_restart",
            "starts_after_restart",
            "no_data_lost",
            "recovers",
            "exactly_once",
        ]),
        "half_written" => super::bots::half_written_rounds(),
        "pairing" => super::bots::PAIRING_ROUNDS
            .into_iter()
            .flat_map(|round| [round.to_owned(), format!("{round}: restarts")])
            .chain(owned(["device_list_exact", "paired_devices_usable"]))
            .collect(),
        _ => Vec::new(),
    };
    if !MAIN_KINDS.contains(&kind) {
        names.push("end_state_converged".to_owned());
    }
    names
}

#[allow(clippy::too_many_lines)]
fn judge(
    record: &FaultRecord,
    ledger: &Ledger,
    verification: &Verification,
    bot_end_state: Option<&[Finding]>,
) -> FaultVerdict {
    if record.skipped {
        return FaultVerdict {
            kind: record.kind.clone(),
            verdict: "SKIP".to_owned(),
            devices: record.devices.clone(),
            accounts: record.accounts.clone(),
            started_at: record.started_at,
            ended_at: record.ended_at,
            checks: record.checks.clone(),
            item_outcomes: BTreeMap::new(),
            findings: Vec::new(),
            not_exercised: Vec::new(),
            notes: record.notes.clone(),
            skipped: true,
            data: record.data.clone(),
        };
    }
    let mut checks = record.checks.clone();
    let mut findings = Vec::new();
    let mut item_outcomes = BTreeMap::new();
    let mut notes = record.notes.clone();
    let mut not_exercised = record.not_exercised.clone();
    if MAIN_KINDS.contains(&record.kind.as_str()) {
        let nonces: BTreeSet<&str> = record.items.iter().map(String::as_str).collect();
        for nonce in &nonces {
            let outcome = ledger
                .items
                .get(*nonce)
                .map_or("unrecorded", |item| item.outcome.as_str());
            *item_outcomes.entry(outcome.to_owned()).or_insert(0) += 1;
        }
        if nonces.is_empty() && record.not_exercised.is_empty() {
            not_exercised.push("it wrote no item for the main verification to judge".to_owned());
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
            partition_notes(record, ledger, &mut checks, &mut notes, &mut not_exercised);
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
    } else {
        // A fault bot's end state: dumped once the run settled and judged
        // like a main device (account, devices, friends, every DM between
        // the fault bots exactly once).
        match bot_end_state {
            Some(end_state) => {
                let on_devices: Vec<Finding> = end_state
                    .iter()
                    .filter(|finding| finding.hard)
                    .filter(|finding| {
                        finding
                            .device
                            .as_ref()
                            .is_some_and(|device| record.devices.contains(device))
                    })
                    .cloned()
                    .collect();
                checks.push(Check {
                    name: "end_state_converged".to_owned(),
                    pass: on_devices.is_empty(),
                    detail: if on_devices.is_empty() {
                        "at the end its devices show their account, devices, friends and every DM between the fault bots exactly once".to_owned()
                    } else {
                        summary(&on_devices)
                    },
                });
                findings.extend(on_devices);
            }
            None => {
                not_exercised.push("its bots' end state was never dumped and judged".to_owned());
            }
        }
    }
    let made: BTreeSet<&str> = checks.iter().map(|check| check.name.as_str()).collect();
    let missing: Vec<String> = required_checks(&record.kind)
        .into_iter()
        .filter(|name| !made.contains(name.as_str()))
        .collect();
    if !missing.is_empty() {
        not_exercised.push(format!(
            "it never made its {} check{}",
            missing
                .iter()
                .map(|name| format!("`{name}`"))
                .collect::<Vec<_>>()
                .join(", "),
            if missing.len() == 1 { "" } else { "s" }
        ));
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
    let pass = not_exercised.is_empty() && checks.iter().all(|check| check.pass);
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
        not_exercised,
        notes,
        skipped: false,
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

/// Which side of the split wrote a partition item: `A` (the cut-off
/// accounts) or `B`; `None` for one written before it (the edit's target).
fn partition_side(record: &FaultRecord, key: &str, from: &str) -> Option<char> {
    if key.starts_with("fault/partition/a") {
        Some('A')
    } else if key.starts_with("fault/partition/b") {
        Some('B')
    } else if key.starts_with("fault/partition/dm/") {
        Some(if record.accounts.iter().any(|account| account == from) {
            'A'
        } else {
            'B'
        })
    } else {
        None
    }
}

/// What crossed the split while it held, in both directions (the mailbox
/// carries DMs across a partition between peers; Space frames must wait for
/// the heal), and whether the edit and the reaction made during it went
/// through. A direction no channel message tested was not exercised.
fn partition_notes(
    record: &FaultRecord,
    ledger: &Ledger,
    checks: &mut Vec<Check>,
    notes: &mut Vec<String>,
    not_exercised: &mut Vec<String>,
) {
    let split = record.data.get("splitAt").and_then(Value::as_u64);
    let healed = record.data.get("healedAt").and_then(Value::as_u64);
    let (Some(split), Some(healed)) = (split, healed) else {
        return;
    };
    let side = |name: &str| -> BTreeSet<String> {
        record
            .data
            .get(name)
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(|device| device.as_str().map(str::to_owned))
            .collect()
    };
    let (side_a, side_b) = (side("sideA"), side("sideB"));
    // (side, kind) -> (seen on the other side before the heal, written).
    let mut crossed: BTreeMap<(char, &str), (usize, usize)> = BTreeMap::new();
    for nonce in &record.items {
        let Some(item) = ledger.items.get(nonce) else {
            continue;
        };
        let Some(from_side) = partition_side(record, &item.key, &item.from) else {
            continue;
        };
        if item.outcome != "ok" {
            continue;
        }
        let other = if from_side == 'A' { &side_b } else { &side_a };
        let early = other.iter().any(|device| {
            ledger
                .seen
                .get(&(device.clone(), nonce.clone()))
                .is_some_and(|at| *at >= split && *at < healed)
        });
        let entry = crossed
            .entry((from_side, item.kind.as_str()))
            .or_insert((0, 0));
        entry.1 += 1;
        if early {
            entry.0 += 1;
        }
    }
    // Space frames have no path around the split (DMs may take the
    // mailbox): one seen early on the other side means it did not hold.
    let a = crossed.get(&('A', "space")).copied().unwrap_or((0, 0));
    let b = crossed.get(&('B', "space")).copied().unwrap_or((0, 0));
    for (from, to, (_, total)) in [('A', 'B', a), ('B', 'A', b)] {
        if total == 0 {
            not_exercised.push(format!(
                "no side-{from} channel message went through during the split, so the split from {from} to {to} was never tested"
            ));
        }
    }
    if a.1 + b.1 > 0 {
        checks.push(Check {
            name: "split_held".to_owned(),
            pass: a.0 == 0 && b.0 == 0,
            detail: format!(
                "{} of {} side-A channel messages were seen on side B before the heal, {} of {} side-B ones on side A",
                a.0, a.1, b.0, b.1
            ),
        });
    }
    for ((from, kind), (early, total)) in &crossed {
        if *kind != "space" {
            let to = if *from == 'A' { 'B' } else { 'A' };
            notes.push(format!(
                "{early} of {total} side-{from} {kind} items were seen on side {to} before the heal"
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
            .filter(|fault| matches!(fault.verdict.as_str(), "PASS" | "SKIP"))
            .count();
        let _ = writeln!(
            md,
            "## Faults\n\nVerdict: **{}**, {passed} of {} faults pass or are skipped. Every fault kind turned on must be planned, run and exercise what it is for (`fault_not_exercised` otherwise); a fault that cannot work on a remote host is SKIP with its note. The schedule comes from the seed (`faults-plan.json`); each fault's raw record is in `faults-ledger.json`; the fault bots' end views are in `dumps/`.\n\n| fault | verdict | devices | checks | items | detail |\n|---|---|---|---|---|---|",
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
            let mut detail = Vec::new();
            if !failed.is_empty() {
                detail.push(format!("failed: {}", failed.join(", ")));
            }
            if !fault.not_exercised.is_empty() {
                detail.push(format!("not exercised ({})", fault.not_exercised.len()));
            }
            let _ = writeln!(
                md,
                "| {} | {} | {} | {}/{} | {} | {} |",
                fault.kind,
                fault.verdict,
                fault.devices.join(", "),
                fault.checks.iter().filter(|check| check.pass).count(),
                fault.checks.len(),
                outcomes_text(&fault.item_outcomes),
                detail.join("; ")
            );
        }
        for fault in &self.faults {
            let _ = writeln!(md, "\n### {}: {}\n", fault.kind, fault.verdict);
            if !fault.accounts.is_empty() {
                let _ = writeln!(md, "Accounts: {}\n", fault.accounts.join(", "));
            }
            for reason in &fault.not_exercised {
                let _ = writeln!(md, "- **not exercised**: {}", reason.replace('\n', " "));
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

/// Adds the faults' section to the report; its findings are already among
/// the run's (the hard ones fail it), and a fault that did not pass fails it
/// too.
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
    use super::*;
    use crate::{
        config::Config,
        orch::{
            faults::plan::{self, FaultAccount, MainFault},
            ledger::{ChangeRecord, ItemRecord, ProcessIncident},
        },
    };

    const NO_FINDINGS: &[Finding] = &[];

    /// The checks `analysis` makes itself, from the ledger and the end state.
    const ANALYSIS_CHECKS: [&str; 3] =
        ["split_held", "changes_during_split", "end_state_converged"];

    /// A record of `kind` that made every check its runner makes, all
    /// passing.
    fn record(kind: &str, devices: &[&str]) -> FaultRecord {
        let checks = required_checks(kind)
            .into_iter()
            .filter(|name| !ANALYSIS_CHECKS.contains(&name.as_str()))
            .map(|name| Check {
                name,
                pass: true,
                detail: String::new(),
            })
            .collect();
        FaultRecord {
            kind: kind.to_owned(),
            devices: devices.iter().map(|device| (*device).to_owned()).collect(),
            accounts: vec!["a01".to_owned()],
            started_at: Some(1_000),
            ended_at: Some(9_000),
            checks,
            ..FaultRecord::default()
        }
    }

    fn item(ledger: &mut Ledger, key: &str, kind: &str, from: &str) -> String {
        let nonce = format!("n{}", ledger.items.len());
        ledger.items.insert(
            nonce.clone(),
            ItemRecord {
                key: key.to_owned(),
                nonce: nonce.clone(),
                kind: kind.to_owned(),
                from: from.to_owned(),
                outcome: "ok".to_owned(),
                sent_at: Some(2_000),
                ..ItemRecord::default()
            },
        );
        nonce
    }

    fn reasons(verdict: &FaultVerdict) -> String {
        verdict.not_exercised.join(" | ")
    }

    fn judged(record: &FaultRecord, ledger: &Ledger) -> FaultVerdict {
        judge(record, ledger, &Verification::default(), Some(NO_FINDINGS))
    }

    #[test]
    fn a_main_fault_passes_only_with_its_checks_and_items() {
        let mut ledger = Ledger::default();
        let mut fault = record("long_offline", &["a01-d1"]);
        fault
            .items
            .push(item(&mut ledger, "fault/long_offline/0", "dm", "a02"));
        let verdict = judged(&fault, &ledger);
        assert_eq!(verdict.verdict, "PASS", "{}", reasons(&verdict));

        // Nothing written for the verification: it tested nothing.
        let verdict = judged(&record("long_offline", &["a01-d1"]), &ledger);
        assert_eq!(verdict.verdict, "FAIL");
        assert!(reasons(&verdict).contains("wrote no item"));

        // The runner's own reason stands in for the generic one.
        let mut friendless = record("long_offline", &["a01-d1"]);
        friendless
            .not_exercised
            .push("the account has no friend to write to it".to_owned());
        let verdict = judged(&friendless, &ledger);
        assert_eq!(verdict.verdict, "FAIL");
        assert_eq!(verdict.not_exercised.len(), 1, "{}", reasons(&verdict));

        // A check the kind must make, never made.
        let mut unfinished = record("network_change", &["a01-d1"]);
        unfinished.items.push(item(
            &mut ledger,
            "fault/network_change/outage/0",
            "dm",
            "a01",
        ));
        for missing in required_checks("network_change") {
            let mut incomplete = unfinished.clone();
            incomplete.checks.retain(|check| check.name != missing);
            let verdict = judged(&incomplete, &ledger);
            assert_eq!(verdict.verdict, "FAIL", "{missing}");
            assert!(reasons(&verdict).contains(&format!("`{missing}`")));
        }

        // A failed check fails it, and so does an incident on its device,
        // both without calling it not exercised.
        let mut failed = fault.clone();
        failed.checks[0].pass = false;
        let verdict = judged(&failed, &ledger);
        assert_eq!(verdict.verdict, "FAIL");
        assert!(verdict.not_exercised.is_empty());
        ledger.incidents.push(ProcessIncident {
            device: "a01-d1".to_owned(),
            kind: "crash".to_owned(),
            at: 5_000,
            detail: String::new(),
        });
        let verdict = judged(&fault, &ledger);
        assert_eq!(verdict.verdict, "FAIL");
        assert!(verdict.not_exercised.is_empty());
    }

    #[test]
    fn a_hard_finding_about_its_items_fails_a_main_fault() {
        let mut ledger = Ledger::default();
        let mut fault = record("dup_delay", &["a01-d1"]);
        let nonce = item(&mut ledger, "fault/dup_delay/dm0", "dm", "a01");
        fault.items.push(nonce.clone());
        let verification = Verification {
            findings: vec![Finding {
                category: "dm_duplicate".to_owned(),
                hard: true,
                device: Some("a02-d1".to_owned()),
                account: Some("a02".to_owned()),
                item: Some(format!("fault/dup_delay/dm0 ({nonce})")),
                detail: "shows 2 times".to_owned(),
            }],
            ..Verification::default()
        };
        let verdict = judge(&fault, &ledger, &verification, Some(NO_FINDINGS));
        assert_eq!(verdict.verdict, "FAIL");
        assert!(
            verdict
                .checks
                .iter()
                .any(|check| check.name == "items_converged_exactly_once" && !check.pass)
        );
    }

    #[test]
    fn the_partition_must_hold_and_be_tested_both_ways() {
        let mut ledger = Ledger::default();
        let mut fault = record("partition", &["a01-d1"]);
        fault.data.insert("splitAt".to_owned(), json!(1_000));
        fault.data.insert("healedAt".to_owned(), json!(9_000));
        fault.data.insert("sideA".to_owned(), json!(["a01-d1"]));
        fault.data.insert("sideB".to_owned(), json!(["a02-d1"]));
        let a = item(&mut ledger, "fault/partition/a0", "space", "a01");
        let b = item(&mut ledger, "fault/partition/b0", "space", "a02");
        let target = item(&mut ledger, "fault/partition/target", "space", "a01");
        if let Some(target) = ledger.items.get_mut(&target) {
            target.changes.push(ChangeRecord {
                kind: "edit".to_owned(),
                at: Some(3_000),
                outcome: "ok".to_owned(),
                ..ChangeRecord::default()
            });
        }
        fault.items = vec![a.clone(), b.clone(), target];
        let verdict = judged(&fault, &ledger);
        assert_eq!(verdict.verdict, "PASS", "{}", reasons(&verdict));

        // Side B's message reached side A before the heal: it did not hold.
        ledger.seen.insert(("a01-d1".to_owned(), b.clone()), 4_000);
        let verdict = judged(&fault, &ledger);
        assert_eq!(verdict.verdict, "FAIL");
        let held = verdict
            .checks
            .iter()
            .find(|check| check.name == "split_held")
            .expect("split_held");
        assert!(!held.pass);
        assert!(held.detail.contains("1 of 1 side-B"), "{}", held.detail);

        // No side-B channel message at all: B to A was never tested.
        ledger.seen.clear();
        fault.items.retain(|nonce| *nonce != b);
        let verdict = judged(&fault, &ledger);
        assert_eq!(verdict.verdict, "FAIL");
        assert!(reasons(&verdict).contains("split from B to A was never tested"));

        // No edit or reaction during the split: that check was never made.
        let mut plain = fault.clone();
        plain.items = vec![a, item(&mut ledger, "fault/partition/b1", "space", "a02")];
        let verdict = judged(&plain, &ledger);
        assert_eq!(verdict.verdict, "FAIL");
        assert!(reasons(&verdict).contains("`changes_during_split`"));
    }

    #[test]
    fn a_bot_fault_needs_its_end_state_judged() {
        let ledger = Ledger::default();
        let fault = record("disk_full", &["fs-d1"]);
        let verdict = judged(&fault, &ledger);
        assert_eq!(verdict.verdict, "PASS", "{}", reasons(&verdict));

        // Never dumped: not exercised.
        let verdict = judge(&fault, &ledger, &Verification::default(), None);
        assert_eq!(verdict.verdict, "FAIL");
        assert!(reasons(&verdict).contains("never dumped"));

        // A hard end-state finding on its device fails it, one on another
        // fault bot's does not.
        let mut missing = Finding {
            category: "dm_missing".to_owned(),
            hard: true,
            device: Some("fs-d1".to_owned()),
            account: Some("fs".to_owned()),
            item: Some("disk/full/in0 (n1)".to_owned()),
            detail: String::new(),
        };
        let verdict = judge(
            &fault,
            &ledger,
            &Verification::default(),
            Some(std::slice::from_ref(&missing)),
        );
        assert_eq!(verdict.verdict, "FAIL");
        missing.device = Some("fp-d2".to_owned());
        let verdict = judge(
            &fault,
            &ledger,
            &Verification::default(),
            Some(std::slice::from_ref(&missing)),
        );
        assert_eq!(verdict.verdict, "PASS");

        // A bot fault that made no check passes nothing.
        let empty = FaultRecord {
            kind: "pairing".to_owned(),
            devices: vec!["fp-d1".to_owned()],
            ..FaultRecord::default()
        };
        let verdict = judged(&empty, &ledger);
        assert_eq!(verdict.verdict, "FAIL");
        assert!(reasons(&verdict).contains("`device_list_exact`"));
        assert!(reasons(&verdict).contains("`paired_devices_usable`"));
    }

    fn fault_plan(config: &Config) -> FaultPlan {
        plan::generate(config, &crate::orch::plan::generate(config))
    }

    #[test]
    fn every_fault_turned_on_must_be_planned_and_run() {
        let config = Config::faults();
        let fault_plan = fault_plan(&config);
        let ledger = Ledger::default();
        let verification = Verification::default();
        let inputs = Inputs {
            config: &config.faults,
            plan: &fault_plan,
            records: &[],
            ledger: &ledger,
            verification: &verification,
            bot_end_state: Some(NO_FINDINGS),
        };
        // Nothing ran: every kind is NOT RUN, each a hard finding.
        let nothing = report(&inputs);
        assert!(!nothing.pass);
        assert_eq!(nothing.faults.len(), KINDS.len());
        assert!(
            nothing
                .faults
                .iter()
                .all(|fault| fault.verdict == "NOT RUN")
        );
        assert_eq!(
            nothing
                .findings
                .iter()
                .filter(|finding| finding.category == "fault_not_exercised" && finding.hard)
                .count(),
            KINDS.len()
        );

        // One the plan could not place for the seed.
        let mut without_freeze = fault_plan.clone();
        without_freeze.main.retain(|fault| fault.kind != "freeze");
        without_freeze
            .unplaced
            .insert("freeze".to_owned(), "no device to freeze".to_owned());
        let unplaced = report(&Inputs {
            plan: &without_freeze,
            ..inputs
        });
        let freeze = unplaced
            .faults
            .iter()
            .find(|fault| fault.kind == "freeze")
            .expect("freeze listed");
        assert_eq!(freeze.verdict, "NOT PLANNED");
        assert!(freeze.not_exercised[0].contains("no device to freeze"));
        assert!(!unplaced.pass);
    }

    #[test]
    fn an_empty_schedule_does_not_pass() {
        let mut config = Config::faults();
        let faults = &mut config.faults;
        faults.long_offline.enabled = false;
        faults.freeze.enabled = false;
        faults.kill_burst.enabled = false;
        faults.partition.enabled = false;
        faults.dup_delay.enabled = false;
        faults.network_change.enabled = false;
        faults.disk_full.enabled = false;
        faults.half_written.enabled = false;
        faults.pairing.enabled = false;
        faults.backup.enabled = false;
        let fault_plan = fault_plan(&config);
        let empty = report(&Inputs {
            config: &config.faults,
            plan: &fault_plan,
            records: &[],
            ledger: &Ledger::default(),
            verification: &Verification::default(),
            bot_end_state: Some(NO_FINDINGS),
        });
        assert!(empty.faults.is_empty());
        assert!(!empty.pass);
        assert!(empty.findings.iter().any(|finding| finding.hard));
    }

    #[test]
    fn a_whole_passing_schedule_passes_and_a_bot_finding_fails_it() {
        let mut config = Config::faults();
        let faults = &mut config.faults;
        faults.freeze.enabled = false;
        faults.kill_burst.enabled = false;
        faults.partition.enabled = false;
        faults.dup_delay.enabled = false;
        faults.network_change.enabled = false;
        faults.half_written.enabled = false;
        faults.pairing.enabled = false;
        faults.backup.enabled = false;
        let fault_plan = FaultPlan {
            seed: config.seed,
            main: vec![MainFault {
                kind: "long_offline".to_owned(),
                at_ms: 10_000,
                duration_ms: 1_000,
                devices: vec!["a01-d1".to_owned()],
                accounts: vec!["a01".to_owned()],
            }],
            accounts: vec![FaultAccount {
                id: "fs".to_owned(),
                devices: vec!["fs-d1".to_owned()],
                display_name: "Storage-fs".to_owned(),
            }],
            disk_full_at_ms: Some(20_000),
            half_written_at_ms: None,
            unplaced: BTreeMap::new(),
        };
        let mut ledger = Ledger::default();
        let mut offline = record("long_offline", &["a01-d1"]);
        offline
            .items
            .push(item(&mut ledger, "fault/long_offline/0", "dm", "a02"));
        let records = [offline, record("disk_full", &["fs-d1"])];
        let verification = Verification::default();
        let inputs = Inputs {
            config: &config.faults,
            plan: &fault_plan,
            records: &records,
            ledger: &ledger,
            verification: &verification,
            bot_end_state: Some(NO_FINDINGS),
        };
        let passing = report(&inputs);
        assert!(passing.pass, "{:?}", passing.findings);
        assert_eq!(passing.faults.len(), 2);
        assert!(passing.findings.is_empty());

        let end_state = [Finding {
            category: "friends_mismatch".to_owned(),
            hard: true,
            device: Some("fs-d1".to_owned()),
            account: Some("fs".to_owned()),
            item: None,
            detail: String::new(),
        }];
        let failing = report(&Inputs {
            bot_end_state: Some(&end_state),
            ..inputs
        });
        assert!(!failing.pass);
        assert!(
            failing
                .findings
                .iter()
                .any(|finding| finding.category == "friends_mismatch")
        );
    }

    #[test]
    fn the_faults_preset_plans_every_kind_for_every_seed() {
        for seed in 1..=40 {
            let mut config = Config::faults();
            config.seed = seed;
            let fault_plan = fault_plan(&config);
            let planned = planned_kinds(&config.faults, &fault_plan);
            for kind in expected_kinds(&config.faults) {
                assert!(
                    planned.contains_key(kind),
                    "seed {seed}: {kind} not planned ({:?})",
                    fault_plan.unplaced
                );
            }
            assert!(fault_plan.unplaced.is_empty(), "seed {seed}");
        }
    }

    #[test]
    fn a_finding_names_its_item_nonce_last() {
        assert_eq!(item_nonce("fault/freeze/dm0 (n0123)"), Some("n0123"));
        assert_eq!(item_nonce("dm/a (b) (n9)"), Some("n9"));
        assert_eq!(item_nonce("no nonce"), None);
    }
}
