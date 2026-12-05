//! The moderation step's verification: every member device's final view of
//! the moderated Space against the ledger (the step's records and the main
//! ledger's membership and times). All findings are hard.
//!
//! - **Rule in force**: the revision's signed writer-chain anchor must hold the
//!   rule write. The bot records causal IDs, independently of display verdicts.
//!   Without causal evidence the signed-time + allowed-skew fallback applies.
//! - **Mask**: a revision shows with every masking segment whose entry is in
//!   the current rule as `***` and everything else as written, on every
//!   device that shows it; a masked word showing (`mod_mask_missing`) is a
//!   false negative, a word masked that should not be (`mod_false_mask`) a
//!   false positive.
//! - **Hold**: a revision with a holding segment in force, not approved,
//!   shows only on its author's and the moderators' devices, with its review
//!   (`review`: the revision, the entries by label, the expiry the hold days
//!   give); any other member device showing it is `mod_held_leak`, a
//!   reviewer showing it without review `mod_hold_missing`. Approved (the
//!   current revision), it shows on every member device without review
//!   (`mod_approval_not_applied` otherwise); an edit is a new revision,
//!   judged again. A revision causally before its entry is not held
//!   (`mod_signed_time_misjudged` otherwise).
//! - **Block**: the honest sender's app refuses the send or edit, naming
//!   the entries (`mod_block_entries` when it names others); the message
//!   shows on no device (`mod_block_delivered`). A device that read the
//!   rule and sent anyway is `mod_block_not_refused`.
//! - **Clean and excluded words**: never masked, held or blocked anywhere
//!   (`mod_false_mask`, `mod_false_hold`, `mod_false_block`).
//! - **The rule**: every member device reads the current rule (entries,
//!   lists, hold days) and `canModerate` only for the moderators
//!   (`mod_rule_mismatch`).

use std::collections::{BTreeMap, BTreeSet};

use serde::Serialize;
use serde_json::Value;

use super::{
    SpaceRecord,
    plan::{HOLD_CLASSES, MASK_CLASSES, PlanEntry, PlanModeration, PlanSegment, hub_skew_ms},
};
use crate::orch::{
    ledger::{self, Ledger},
    plan::Plan,
    verify::{Finding, history_judges},
};

const DAY_MS: u64 = 86_400_000;

/// Checks and their outcome for one kind of probe (or one form).
#[derive(Clone, Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Counts {
    pub probes: u64,
    pub sent: u64,
    pub blocked: u64,
    pub failed: u64,
    /// Sent, but their outcome cannot be judged (an ambiguous send or edit,
    /// a revision near a rule write).
    pub unjudged: u64,
    pub device_checks: u64,
    pub ok: u64,
    pub false_positives: u64,
    pub false_negatives: u64,
    pub other: u64,
}

#[derive(Clone, Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ModerationVerification {
    pub findings: Vec<Finding>,
    pub checks: BTreeMap<String, u64>,
    /// By probe kind.
    pub kinds: BTreeMap<String, Counts>,
    /// By the form the filtered word was written in.
    pub forms: BTreeMap<String, Counts>,
    /// Device checks on devices that were down at some point of the run
    /// (churn, a chaos episode), and how many of them failed.
    pub away_devices: BTreeSet<String>,
    pub away_checks: u64,
    pub away_failed: u64,
    /// Late hold probes by their signed causal position (time fallback without one):
    /// `in_force`, `not_in_force`, `near_bound`.
    pub signed_time: BTreeMap<String, u64>,
}

impl ModerationVerification {
    #[must_use]
    pub fn hard_count(&self) -> usize {
        self.findings.iter().filter(|finding| finding.hard).count()
    }

    fn check(&mut self, what: &str) {
        *self.checks.entry(what.to_owned()).or_default() += 1;
    }
}

/// How a failed device check counts.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Fault {
    FalsePositive,
    FalseNegative,
    Other,
}

/// The entry a segment class stands for in `moderation`'s rule.
#[must_use]
pub fn entry_of(moderation: &PlanModeration, class: &str) -> Option<PlanEntry> {
    let word = match class {
        "mask" => super::plan::MASK_WORD,
        "hold" => super::plan::HOLD_WORD,
        "block" => super::plan::BLOCK_WORD,
        "late_mask" | "late_hold" => {
            return moderation
                .changes
                .iter()
                .find(|change| change.kind == class)
                .map(|change| change.entry.clone());
        }
        _ => return None,
    };
    moderation
        .rule
        .entries
        .iter()
        .find(|entry| entry.text == word)
        .cloned()
}

/// When a part of the rule was written: the first write that may have
/// carried it started at `lo`; the first known to have answered at `hi`
/// (`None` while only writes with an unknown outcome carried it).
#[derive(Clone, Copy, Debug)]
struct Written {
    lo: u64,
    hi: Option<u64>,
}

fn written(record: &SpaceRecord, carries: impl Fn(&super::RuleEvent) -> bool) -> Option<Written> {
    let mut lo: Option<u64> = None;
    for event in record.events.iter().filter(|event| carries(event)) {
        match event.outcome.as_str() {
            "ok" => {
                let (Some(started), Some(done)) = (event.started_at, event.done_at) else {
                    continue;
                };
                return Some(Written {
                    lo: lo.unwrap_or(started).min(started),
                    hi: Some(done),
                });
            }
            "ambiguous" => {
                lo.get_or_insert(event.started_at.unwrap_or(0));
            }
            _ => {}
        }
    }
    lo.map(|lo| Written { lo, hi: None })
}

/// The first write of `entry` that went through: `(started, answered)`.
#[must_use]
pub fn entry_written(record: &SpaceRecord, entry: &PlanEntry) -> Option<(u64, u64)> {
    written(record, |event| event.entries.contains(entry))
        .and_then(|written| Some((written.lo, written.hi?)))
}

/// When the segment class `class` came into the rule.
fn class_written(
    moderation: &PlanModeration,
    record: &SpaceRecord,
    class: &str,
) -> Option<Written> {
    if class == "preset" {
        return written(record, |event| {
            event
                .presets
                .iter()
                .any(|preset| preset.list == "turkish" && preset.action == "mask")
        });
    }
    let entry = entry_of(moderation, class)?;
    written(record, |event| event.entries.contains(&entry))
}

/// Whether a part written at `written` is in force for a revision signed
/// within `[t_lo, t_hi]`: `None` near the bound.
fn in_force_at(written: Option<Written>, t_lo: u64, t_hi: u64) -> Option<bool> {
    let Some(written) = written else {
        return Some(false);
    };
    if written.hi.is_some_and(|hi| hi <= t_lo + hub_skew_ms()) {
        return Some(true);
    }
    if written.lo > t_hi + hub_skew_ms() {
        return Some(false);
    }
    None
}

/// The probe uses raw causal record IDs, not a product-computed moderation verdict.
fn revision_holds(
    moderation: &PlanModeration,
    record: &SpaceRecord,
    probe: &super::ProbeRecord,
    class: &str,
    written: Option<Written>,
    signed: (u64, u64),
    edited: bool,
) -> Option<bool> {
    let position = if edited {
        &probe.edit.as_ref()?.position
    } else {
        &probe.position
    };
    let Some(records) = position["records"].as_array() else {
        return in_force_at(written, signed.0, signed.1);
    };
    let anchored_at = position["anchoredAtMs"].as_u64()?;
    let bound = DAY_MS + hub_skew_ms();
    if signed.0 > anchored_at.saturating_add(bound)
        || anchored_at > signed.1.saturating_add(hub_skew_ms())
        || written.is_some_and(|w| w.hi.is_some_and(|hi| hi.saturating_add(bound) < signed.0))
    {
        return in_force_now(written);
    }
    let event = record.events.iter().find(|event| {
        event.outcome == "ok"
            && if class == "preset" {
                !event.presets.is_empty()
            } else {
                entry_of(moderation, class).is_some_and(|entry| event.entries.contains(&entry))
            }
    });
    let Some(event) = event else {
        return Some(false);
    };
    // The probe writes one entries page; settings precede it when both change.
    let id = if class == "preset" {
        event.operation_ids.first()
    } else {
        event.operation_ids.last()
    }?;
    Some(records.iter().any(|record| record.as_str() == Some(id)))
}

/// Whether a part is in the current rule.
fn in_force_now(written: Option<Written>) -> Option<bool> {
    match written {
        None => Some(false),
        Some(written) if written.hi.is_some() => Some(true),
        Some(_) => None,
    }
}

/// Why a revision that shows held should not be.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Released {
    /// No holding segment.
    Clean,
    /// Its signed position precedes its holding entries.
    SignedBefore,
    /// A moderator approved it.
    Approved,
}

/// What every member device must show of one probe at the end.
struct Expectation {
    /// The texts it may show (a masking part of unknown standing gives
    /// both).
    texts: Vec<String>,
    /// As written, nothing masked.
    unmasked: String,
    /// Whether it is held; `None` when that cannot be judged.
    held: Option<bool>,
    released: Released,
    /// The labels its review names, when they can be judged.
    labels: Option<BTreeSet<String>>,
    revision: Option<String>,
    /// The current revision's signed time, within its call.
    signed: (u64, u64),
    /// History follows the create's time; an edit never widens its audience.
    created: (u64, u64),
    edited: bool,
}

/// Every text `segments` may show after `marker` when each masking segment
/// is masked by `masks` (`None` either way).
fn texts(
    marker: &str,
    segments: &[PlanSegment],
    masks: &dyn Fn(&str) -> Option<bool>,
) -> Vec<String> {
    let mut texts = vec![marker.to_owned()];
    for segment in segments {
        let options: Vec<&str> = if MASK_CLASSES.contains(&segment.class.as_str()) {
            match masks(&segment.class) {
                Some(true) => vec!["***"],
                Some(false) => vec![segment.text.as_str()],
                None => vec!["***", segment.text.as_str()],
            }
        } else {
            vec![segment.text.as_str()]
        };
        texts = texts
            .iter()
            .flat_map(|text| options.iter().map(move |option| format!("{text} {option}")))
            .collect();
    }
    texts
}

#[allow(clippy::too_many_lines)]
fn expectation(
    moderation: &PlanModeration,
    record: &SpaceRecord,
    probe: &super::ProbeRecord,
) -> Option<Expectation> {
    let created = probe
        .created_at_ms
        .map(|at| (at, at))
        .or_else(|| Some((probe.sent_at?, probe.done_at?)))?;
    let (segments, signed, revision, edited) = match &probe.edit {
        Some(edit) if edit.outcome == "sent" => (
            edit.segments.clone(),
            edit.created_at_ms
                .map_or((edit.started_at?, edit.done_at?), |t| (t, t)),
            edit.revision.clone(),
            true,
        ),
        Some(edit) if edit.outcome == "ambiguous" => return None,
        _ => (
            probe.segments.clone(),
            created,
            probe.revision.clone(),
            false,
        ),
    };
    let masks = |class: &str| in_force_now(class_written(moderation, record, class));
    let texts = texts(&probe.marker, &segments, &masks);
    let unmasked = super::plan::text(&probe.marker, &segments);
    let mut definite = BTreeSet::new();
    let mut unsure = false;
    let mut signed_before = false;
    for segment in segments
        .iter()
        .filter(|segment| HOLD_CLASSES.contains(&segment.class.as_str()))
    {
        let entry = entry_of(moderation, &segment.class)?;
        let when = class_written(moderation, record, &segment.class);
        match revision_holds(
            moderation,
            record,
            probe,
            &segment.class,
            when,
            signed,
            edited,
        ) {
            Some(true) => {
                definite.insert(entry.label());
            }
            Some(false) => signed_before |= when.is_some(),
            None => unsure = true,
        }
    }
    let approval = probe.approval.as_ref();
    let approved = approval.is_some_and(|approval| {
        approval.outcome == "ok" && approval.revision.is_some() && approval.revision == revision
    });
    let approval_unsure =
        !edited && approval.is_some_and(|approval| approval.outcome == "ambiguous");
    let held = if !definite.is_empty() {
        if approved {
            Some(false)
        } else if approval_unsure {
            None
        } else {
            Some(true)
        }
    } else if unsure {
        None
    } else {
        Some(false)
    };
    let released = if approved {
        Released::Approved
    } else if signed_before {
        Released::SignedBefore
    } else {
        Released::Clean
    };
    Some(Expectation {
        texts,
        unmasked,
        held,
        released,
        labels: (!unsure).then_some(definite),
        revision,
        signed,
        created,
        edited,
    })
}

/// Whether `account` is a member of the main ledger's Space at the end.
fn member_at_end(space: &ledger::SpaceRecord, account: &str) -> bool {
    !space.removed.contains_key(account)
        && (space.owner == account
            || space
                .members
                .get(account)
                .is_some_and(|member| member.joined_at.is_some()))
}

/// Where `dump` shows the probe in the Space: by its marker, or (no text to
/// read) by its create operation id.
fn shown<'a>(
    dump: &'a Value,
    space_id: &str,
    marker: &str,
    create: Option<&str>,
) -> Vec<(String, &'a Value)> {
    let mut found = Vec::new();
    for detail in dump["spaceDetails"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|detail| detail["spaceId"] == space_id)
    {
        for channel in detail["channels"].as_array().into_iter().flatten() {
            let channel_id = channel["channelId"].as_str().unwrap_or_default();
            for message in channel["messages"].as_array().into_iter().flatten() {
                let by_marker = message["content"]["text"]
                    .as_str()
                    .is_some_and(|text| text.contains(marker));
                let by_operation =
                    create.is_some_and(|create| message["createOperationId"] == create);
                if by_marker || by_operation {
                    found.push((channel_id.to_owned(), message));
                }
            }
        }
    }
    found
}

/// Whether the probe's marker shows anywhere in `dump` (any Space, any
/// conversation).
fn shows_anywhere(dump: &Value, marker: &str) -> bool {
    let in_spaces = dump["spaceDetails"]
        .as_array()
        .into_iter()
        .flatten()
        .flat_map(|detail| detail["channels"].as_array().into_iter().flatten())
        .flat_map(|channel| channel["messages"].as_array().into_iter().flatten())
        .any(|message| {
            message["content"]["text"]
                .as_str()
                .is_some_and(|text| text.contains(marker))
        });
    let in_dms = dump["dms"]
        .as_array()
        .into_iter()
        .flatten()
        .flat_map(|conversation| conversation["messages"].as_array().into_iter().flatten())
        .any(|message| {
            message["text"]
                .as_str()
                .is_some_and(|text| text.contains(marker))
        });
    in_spaces || in_dms
}

fn stars(text: &str) -> usize {
    text.matches("***").count()
}

/// One device's judgment of one probe: the findings, each with how it
/// counts.
struct Judged {
    faults: Vec<(Fault, Finding)>,
}

impl Judged {
    fn add(
        &mut self,
        fault: Fault,
        category: &str,
        device: &str,
        account: &str,
        item: &str,
        detail: String,
    ) {
        self.faults.push((
            fault,
            Finding {
                category: category.to_owned(),
                hard: true,
                device: Some(device.to_owned()),
                account: Some(account.to_owned()),
                item: Some(item.to_owned()),
                detail,
            },
        ));
    }
}

/// The category and fault of a revision held (or shown with a review) that
/// should not be.
fn wrongly_held(released: Released) -> (&'static str, Fault) {
    match released {
        Released::Approved => ("mod_approval_not_applied", Fault::Other),
        Released::SignedBefore => ("mod_signed_time_misjudged", Fault::FalsePositive),
        Released::Clean => ("mod_false_hold", Fault::FalsePositive),
    }
}

/// Whether the dumped device holds an account at all.
fn holds_account(dump: &Value) -> bool {
    dump["snapshot"]["account"]["accountId"].is_string()
}

/// Verifies every dump against the step's records (see the module doc).
#[must_use]
#[allow(clippy::too_many_lines)]
pub fn verify(
    plan: &Plan,
    ledger: &Ledger,
    records: &[SpaceRecord],
    dumps: &BTreeMap<String, Result<Value, String>>,
) -> ModerationVerification {
    let mut result = ModerationVerification::default();
    for moderation in &plan.moderation {
        let Some(record) = records
            .iter()
            .find(|record| record.space == moderation.space)
        else {
            continue;
        };
        let (Some(space), Some(space_id)) = (
            ledger.spaces.get(&moderation.space),
            record.space_id.as_deref(),
        ) else {
            continue;
        };
        // Moderators at the end; an appointment of unknown outcome leaves
        // the Admin's own devices unjudged on review.
        let admin_unsure = record.admin_outcome == "ambiguous";
        let mut moderators: BTreeSet<String> = BTreeSet::from([moderation.owner.clone()]);
        if record.admin_outcome == "ok"
            && let Some(admin) = &moderation.admin
            && member_at_end(space, admin)
        {
            moderators.insert(admin.clone());
        }
        let unsure_account = admin_unsure.then(|| moderation.admin.clone()).flatten();
        let devices: Vec<(&str, &str, &Value)> = plan
            .devices
            .iter()
            .filter(|device| member_at_end(space, &device.account))
            .filter_map(|device| match dumps.get(&device.id) {
                // A device that never became one of its account's devices (a pairing that
                // failed) is the `account_state` finding; it holds no Space to judge.
                Some(Ok(dump)) if holds_account(dump) => {
                    Some((device.id.as_str(), device.account.as_str(), dump))
                }
                _ => None,
            })
            .collect();
        let away = |device: &str| {
            ledger
                .devices
                .get(device)
                .is_some_and(|record| record.online.len() > 1)
        };

        // The rule as each member device reads it.
        let ambiguous_write = record
            .events
            .iter()
            .any(|event| event.outcome == "ambiguous");
        let current = record
            .events
            .iter()
            .rev()
            .find(|event| event.outcome == "ok");
        if let (false, Some(current)) = (ambiguous_write, current) {
            let wanted: BTreeSet<PlanEntry> = current.entries.iter().cloned().collect();
            for (device, account, dump) in &devices {
                if unsure_account.as_deref() == Some(*account) {
                    continue;
                }
                result.check("mod_rule");
                let Some(detail) = dump["spaceDetails"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .find(|detail| detail["spaceId"] == space_id)
                else {
                    continue;
                };
                let filter = &detail["wordFilter"];
                let read: BTreeSet<PlanEntry> = filter["entries"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|entry| serde_json::from_value(entry.clone()).ok())
                    .collect();
                let presets: BTreeSet<(String, String)> = filter["presets"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .map(|preset| {
                        (
                            preset["list"].as_str().unwrap_or_default().to_owned(),
                            preset["action"].as_str().unwrap_or_default().to_owned(),
                        )
                    })
                    .collect();
                let wanted_presets: BTreeSet<(String, String)> = current
                    .presets
                    .iter()
                    .map(|preset| (preset.list.clone(), preset.action.clone()))
                    .collect();
                let moderates = moderators.contains(*account);
                if read != wanted
                    || presets != wanted_presets
                    || filter["holdDays"] != current.hold_days
                    || filter["canModerate"] != moderates
                {
                    result.findings.push(Finding {
                        category: "mod_rule_mismatch".to_owned(),
                        hard: true,
                        device: Some((*device).to_owned()),
                        account: Some((*account).to_owned()),
                        item: None,
                        detail: format!(
                            "{}: reads {filter} (expected {} entries {:?}, presets {:?}, {} hold days, canModerate {moderates}){}",
                            moderation.space,
                            wanted.len(),
                            wanted.iter().map(PlanEntry::label).collect::<Vec<_>>(),
                            wanted_presets,
                            current.hold_days,
                            detail
                                .get("wordFilterError")
                                .map(|error| format!("; error {error}"))
                                .unwrap_or_default()
                        ),
                    });
                }
            }
        }

        for probe in record.probes.values() {
            let item = format!("{} ({})", probe.key, probe.nonce);
            let form_key = format!("{}/{}", probe.kind, probe.form);
            let counts = |result: &mut ModerationVerification, change: &dyn Fn(&mut Counts)| {
                change(result.kinds.entry(probe.kind.clone()).or_default());
                change(result.forms.entry(form_key.clone()).or_default());
            };
            counts(&mut result, &|counts| counts.probes += 1);
            let block_segments: Vec<&PlanSegment> = probe
                .segments
                .iter()
                .filter(|segment| segment.class == "block")
                .collect();
            let rule = class_written(moderation, record, "block");
            match probe.outcome.as_str() {
                "blocked" => {
                    counts(&mut result, &|counts| counts.blocked += 1);
                    result.check("mod_block");
                    let mut fault = None;
                    if block_segments.is_empty() {
                        fault = Some(Fault::FalsePositive);
                        result.findings.push(finding(
                            "mod_false_block",
                            probe.device.as_deref(),
                            &probe.author,
                            &item,
                            format!(
                                "the app refused the {} probe naming {:?}: {:?}",
                                probe.kind, probe.refused_entries, probe.text
                            ),
                        ));
                    } else {
                        let wanted: BTreeSet<String> = entry_of(moderation, "block")
                            .map(|entry| entry.label())
                            .into_iter()
                            .collect();
                        let named: BTreeSet<String> =
                            probe.refused_entries.iter().cloned().collect();
                        if named != wanted {
                            fault = Some(Fault::Other);
                            result.findings.push(finding(
                                "mod_block_entries",
                                probe.device.as_deref(),
                                &probe.author,
                                &item,
                                format!("refused naming {named:?}, expected {wanted:?}"),
                            ));
                        }
                    }
                    // Nothing delivered anywhere.
                    for device in &plan.devices {
                        let Some(Ok(dump)) = dumps.get(&device.id) else {
                            continue;
                        };
                        result.check("mod_block_absent");
                        if shows_anywhere(dump, &probe.marker) {
                            fault.get_or_insert(Fault::FalseNegative);
                            result.findings.push(finding(
                                "mod_block_delivered",
                                Some(&device.id),
                                &device.account,
                                &item,
                                format!("the refused {} probe shows: {:?}", probe.form, probe.text),
                            ));
                        }
                    }
                    counts(&mut result, &|counts| {
                        counts.device_checks += 1;
                        match fault {
                            None => counts.ok += 1,
                            Some(Fault::FalsePositive) => counts.false_positives += 1,
                            Some(Fault::FalseNegative) => counts.false_negatives += 1,
                            Some(Fault::Other) => counts.other += 1,
                        }
                    });
                    continue;
                }
                "sent" => counts(&mut result, &|counts| counts.sent += 1),
                "failed" | "skipped" => {
                    counts(&mut result, &|counts| counts.failed += 1);
                    continue;
                }
                _ => {
                    counts(&mut result, &|counts| counts.unjudged += 1);
                    continue;
                }
            }
            // Sent: a block word in force at its signed time should have
            // been refused by a sender that read the rule.
            if !block_segments.is_empty()
                && let (Some(lo), Some(hi)) = (probe.sent_at, probe.done_at)
                && in_force_at(rule, lo, hi) == Some(true)
            {
                result.check("mod_block");
                if probe.rule_known {
                    result.findings.push(finding(
                        "mod_block_not_refused",
                        probe.device.as_deref(),
                        &probe.author,
                        &item,
                        format!(
                            "the sender read the rule and sent the {} probe (screen {})",
                            probe.form, probe.screen
                        ),
                    ));
                } else {
                    // The rule had not reached the sender: it could not
                    // refuse; the others hold what it sent.
                    result.findings.push(Finding {
                        hard: false,
                        ..finding(
                            "mod_block_sent_before_rule_arrived",
                            probe.device.as_deref(),
                            &probe.author,
                            &item,
                            format!(
                                "the sender had not read the rule within 60 s and sent the {} probe; judged by its signed causal position",
                                probe.form
                            ),
                        )
                    });
                }
            }
            // An edit with a block word is refused; any other is not.
            if let Some(edit) = &probe.edit {
                let blocks = edit.segments.iter().any(|segment| segment.class == "block");
                match (blocks, edit.outcome.as_str()) {
                    (true, "sent") => result.findings.push(finding(
                        "mod_block_not_refused",
                        edit.device.as_deref(),
                        &probe.author,
                        &item,
                        format!("the edit with {:?} went through", edit.text),
                    )),
                    (false, "blocked") => result.findings.push(finding(
                        "mod_false_block",
                        edit.device.as_deref(),
                        &probe.author,
                        &item,
                        format!("the {} edit was refused: {:?}", edit.kind, edit.text),
                    )),
                    (true, "blocked") => {
                        result.check("mod_block_edit");
                        let named: BTreeSet<&String> = edit.refused_entries.iter().collect();
                        if named.len() != 1 || !named.contains(&super::plan::BLOCK_WORD.to_owned())
                        {
                            result.findings.push(finding(
                                "mod_block_entries",
                                edit.device.as_deref(),
                                &probe.author,
                                &item,
                                format!("the edit was refused naming {named:?}"),
                            ));
                        }
                    }
                    _ => {}
                }
            }
            let Some(expected) = expectation(moderation, record, probe) else {
                counts(&mut result, &|counts| counts.unjudged += 1);
                continue;
            };
            if probe.kind == "pre_rule" && expected.held == Some(true) {
                result.findings.push(finding(
                    "mod_pre_rule_not_established",
                    probe.device.as_deref(),
                    &probe.author,
                    &item,
                    "pre-rule probe was actually bound after its holding rule".to_owned(),
                ));
            }
            if probe.kind == "late_hold" {
                let when = class_written(moderation, record, "late_hold");
                let standing = match revision_holds(
                    moderation,
                    record,
                    probe,
                    "late_hold",
                    when,
                    expected.signed,
                    expected.edited,
                ) {
                    Some(true) => "in_force",
                    Some(false) => "not_in_force",
                    None => "near_bound",
                };
                *result.signed_time.entry(standing.to_owned()).or_default() += 1;
            }
            if expected.held.is_none() {
                counts(&mut result, &|counts| counts.unjudged += 1);
            }
            let create = probe.revision.as_deref();
            // A reviewer device showing it with a review, for telling a
            // wrong hold from a delivery gap.
            let held_somewhere = devices.iter().any(|(_, _, dump)| {
                shown(dump, space_id, &probe.marker, create)
                    .iter()
                    .any(|(_, message)| !message["review"].is_null())
            });
            for (device, account, dump) in &devices {
                let found = shown(dump, space_id, &probe.marker, create);
                let mut judged = Judged { faults: Vec::new() };
                result.check("mod_history");
                // The product's floor is the anchor less the allowed clock skew: a message
                // signed in that window before the anchor may show either way, so only one
                // signed before it is a leak (`ChannelHistory::judges`, as the main oracle).
                let entitled = history_judges(
                    space,
                    account,
                    probe.channel_id.as_deref().unwrap_or_default(),
                    expected.created.0,
                );
                if entitled != Some(true) {
                    // A signed create time proves the history violation independently of RPC timing.
                    if entitled == Some(false)
                        && probe.created_at_ms.is_some()
                        && found
                            .iter()
                            .any(|(_, message)| message["content"]["kind"] == "available")
                    {
                        judged.add(
                            Fault::FalseNegative,
                            "mod_history_leak",
                            device,
                            account,
                            &item,
                            format!(
                                "message created at {:?} is readable before its history floor",
                                expected.created
                            ),
                        );
                        tally(&mut result, &probe.kind, &form_key, &judged, away(device));
                    }
                    continue;
                }
                let reviewer = moderators.contains(*account) || *account == probe.author;
                if unsure_account.as_deref() == Some(*account) && *account != probe.author {
                    continue;
                }
                let visible = match expected.held {
                    Some(false) => Some(false),
                    Some(true) if reviewer => Some(true),
                    Some(true) => None,
                    None => {
                        // Only the text of what shows.
                        if let Some((_, message)) = found.first() {
                            judge_text(
                                &mut judged,
                                &expected,
                                message,
                                device,
                                account,
                                &item,
                                probe,
                            );
                        }
                        if !judged.faults.is_empty() {
                            tally(&mut result, &probe.kind, &form_key, &judged, away(device));
                        }
                        continue;
                    }
                };
                result.check("mod_device");
                if expected.held == Some(true) && moderators.contains(*account) {
                    result.check("mod_review_queue");
                    let queued = dump["spaceDetails"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .filter(|detail| detail["spaceId"] == space_id)
                        .flat_map(|detail| {
                            detail["heldMessages"]["messages"]
                                .as_array()
                                .into_iter()
                                .flatten()
                        })
                        .any(|item| {
                            item["message"]["review"]["revisionOperationId"].as_str()
                                == expected.revision.as_deref()
                        });
                    if !queued {
                        judged.add(
                            Fault::FalseNegative,
                            "mod_review_queue_missing",
                            device,
                            account,
                            &item,
                            "held revision is absent from this moderator's review queue".to_owned(),
                        );
                    }
                }
                match visible {
                    None => {
                        // Held, and this account neither wrote nor reviews it.
                        if found
                            .iter()
                            .any(|(_, message)| message["content"]["kind"] == "available")
                        {
                            judged.add(
                                Fault::FalseNegative,
                                "mod_held_leak",
                                device,
                                account,
                                &item,
                                format!(
                                    "the held {} probe ({} form, entries {:?}) shows to a plain member: {}",
                                    probe.kind,
                                    probe.form,
                                    expected.labels,
                                    found[0].1["content"]["text"]
                                ),
                            );
                        }
                    }
                    Some(review) => {
                        judge_visible(
                            &mut judged,
                            &expected,
                            &found,
                            review,
                            held_somewhere,
                            probe,
                            moderation.rule.hold_days,
                            (device, account, &item),
                        );
                    }
                }
                tally(&mut result, &probe.kind, &form_key, &judged, away(device));
                if away(device) {
                    result.away_devices.insert((*device).to_owned());
                }
            }
        }
    }
    result
}

fn finding(
    category: &str,
    device: Option<&str>,
    account: &str,
    item: &str,
    detail: String,
) -> Finding {
    Finding {
        category: category.to_owned(),
        hard: true,
        device: device.map(str::to_owned),
        account: Some(account.to_owned()),
        item: Some(item.to_owned()),
        detail,
    }
}

/// Counts one device check and keeps its findings.
fn tally(result: &mut ModerationVerification, kind: &str, form: &str, judged: &Judged, away: bool) {
    let fault = judged.faults.first().map(|(fault, _)| *fault);
    bump(result.kinds.entry(kind.to_owned()).or_default(), fault);
    bump(result.forms.entry(form.to_owned()).or_default(), fault);
    if away {
        result.away_checks += 1;
        if fault.is_some() {
            result.away_failed += 1;
        }
    }
    result
        .findings
        .extend(judged.faults.iter().map(|(_, finding)| finding.clone()));
}

fn bump(counts: &mut Counts, fault: Option<Fault>) {
    counts.device_checks += 1;
    match fault {
        None => counts.ok += 1,
        Some(Fault::FalsePositive) => counts.false_positives += 1,
        Some(Fault::FalseNegative) => counts.false_negatives += 1,
        Some(Fault::Other) => counts.other += 1,
    }
}

/// The shown text against the expected ones.
fn judge_text(
    judged: &mut Judged,
    expected: &Expectation,
    message: &Value,
    device: &str,
    account: &str,
    item: &str,
    probe: &super::ProbeRecord,
) {
    let text = message["content"]["text"].as_str().unwrap_or_default();
    if expected.texts.iter().any(|candidate| candidate == text) {
        return;
    }
    let most = expected
        .texts
        .iter()
        .map(|candidate| stars(candidate))
        .max()
        .unwrap_or(0);
    let (category, fault) = if text == expected.unmasked {
        ("mod_mask_missing", Fault::FalseNegative)
    } else if stars(text) > most {
        ("mod_false_mask", Fault::FalsePositive)
    } else {
        ("mod_text_mismatch", Fault::Other)
    };
    judged.add(
        fault,
        category,
        device,
        account,
        item,
        format!(
            "{} probe ({} form{}) shows {text:?}, expected {:?}",
            probe.kind,
            probe.form,
            if expected.edited { ", edited" } else { "" },
            expected.texts
        ),
    );
}

/// A device that must show the probe once, readable, in its channel, with
/// the expected text, and with a review exactly when `review`.
#[allow(clippy::too_many_arguments)]
fn judge_visible(
    judged: &mut Judged,
    expected: &Expectation,
    found: &[(String, &Value)],
    review: bool,
    held_somewhere: bool,
    probe: &super::ProbeRecord,
    hold_days: u8,
    (device, account, item): (&str, &str, &str),
) {
    let Some((channel, message)) = found.first() else {
        if !review && held_somewhere {
            let (category, fault) = wrongly_held(expected.released);
            judged.add(
                fault,
                category,
                device,
                account,
                item,
                format!(
                    "the {} probe ({} form) is held from this device; a reviewer shows it with a review",
                    probe.kind, probe.form
                ),
            );
        } else {
            judged.add(
                Fault::Other,
                if review {
                    "mod_held_missing_for_reviewer"
                } else {
                    "mod_missing"
                },
                device,
                account,
                item,
                format!(
                    "the {} probe ({} form) from {} sent at {:?} does not show",
                    probe.kind,
                    probe.form,
                    probe.device.clone().unwrap_or_default(),
                    probe.sent_at
                ),
            );
        }
        return;
    };
    if found.len() > 1 {
        judged.add(
            Fault::Other,
            "mod_duplicate",
            device,
            account,
            item,
            format!("shows {} times", found.len()),
        );
    }
    if probe.channel_id.as_deref() != Some(channel.as_str()) {
        judged.add(
            Fault::Other,
            "mod_wrong_channel",
            device,
            account,
            item,
            format!("in channel {channel}, expected {:?}", probe.channel_id),
        );
    }
    if message["content"]["kind"] != "available" {
        judged.add(
            Fault::Other,
            "mod_unreadable",
            device,
            account,
            item,
            format!("content is {}", message["content"]["kind"]),
        );
        return;
    }
    judge_text(judged, expected, message, device, account, item, probe);
    let shown_review = &message["review"];
    match (review, shown_review.is_null()) {
        (true, true) => judged.add(
            Fault::FalseNegative,
            "mod_hold_missing",
            device,
            account,
            item,
            format!(
                "the {} probe ({} form) should wait for review ({:?}) but shows as not held",
                probe.kind, probe.form, expected.labels
            ),
        ),
        (false, false) => {
            let (category, fault) = wrongly_held(expected.released);
            judged.add(
                fault,
                category,
                device,
                account,
                item,
                format!(
                    "the {} probe ({} form) shows waiting for review: {shown_review}",
                    probe.kind, probe.form
                ),
            );
        }
        (true, false) => {
            let named: BTreeSet<String> = shown_review["entries"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
                .map(str::to_owned)
                .collect();
            if let Some(labels) = &expected.labels
                && named != *labels
            {
                judged.add(
                    Fault::Other,
                    "mod_review_entries",
                    device,
                    account,
                    item,
                    format!("its review names {named:?}, expected {labels:?}"),
                );
            }
            if let Some(revision) = &expected.revision
                && shown_review["revisionOperationId"] != revision.as_str()
            {
                judged.add(
                    Fault::Other,
                    "mod_review_revision",
                    device,
                    account,
                    item,
                    format!(
                        "its review names revision {}, expected {revision}",
                        shown_review["revisionOperationId"]
                    ),
                );
            }
            let hold_ms = u64::from(hold_days) * DAY_MS;
            let expires = shown_review["expiresAtMs"].as_u64().unwrap_or(0);
            let fits = if expected.edited {
                expires >= expected.signed.0 + hold_ms && expires <= expected.signed.1 + hold_ms
            } else {
                message["createdAtMs"]
                    .as_u64()
                    .is_some_and(|created| expires == created + hold_ms)
            };
            if !fits {
                judged.add(
                    Fault::Other,
                    "mod_hold_days",
                    device,
                    account,
                    item,
                    format!(
                        "its review expires at {expires}, not {hold_days} days after the revision (created {}, signed within {:?})",
                        message["createdAtMs"], expected.signed
                    ),
                );
            }
        }
        (false, true) => {}
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::config::Config;
    use crate::{
        orch::{
            ledger::{MemberRecord, SpaceRecord as LedgerSpace},
            moderation::{
                ApprovalRecord, EditRecord, ProbeRecord, RuleEvent, masked_text,
                plan::{CATALOG, LATE_SPECS, ProbeMaker, Spec, stable_members},
            },
            plan::generate as main_plan,
        },
        prng::Rng,
    };

    const SPACE: &str = "S";
    const CHANNEL: &str = "C";

    struct World {
        plan: Plan,
        ledger: Ledger,
        record: SpaceRecord,
        maker: ProbeMaker,
        rng: Rng,
    }

    impl World {
        fn new() -> Self {
            let config = Config::smoke();
            let plan = main_plan(&config);
            let step = plan.moderation[0].clone();
            let space = plan.spaces.iter().find(|s| s.id == step.space).unwrap();
            let mut ledger = Ledger::default();
            let mut members = BTreeMap::new();
            for member in stable_members(space) {
                members.insert(
                    member.clone(),
                    MemberRecord {
                        account: member,
                        started_at: Some(0),
                        joined_at: Some(1),
                        history: BTreeMap::from([(
                            CHANNEL.to_owned(),
                            super::super::super::history::ChannelHistory::AllRetained,
                        )]),
                        ..MemberRecord::default()
                    },
                );
            }
            ledger.spaces.insert(
                step.space.clone(),
                LedgerSpace {
                    plan_id: step.space.clone(),
                    owner: step.owner.clone(),
                    space_id: Some(SPACE.to_owned()),
                    channels: vec![Some(CHANNEL.to_owned())],
                    history: "all_retained".to_owned(),
                    members,
                    ..LedgerSpace::default()
                },
            );
            let record = SpaceRecord {
                space: step.space.clone(),
                space_id: Some(SPACE.to_owned()),
                owner: step.owner.clone(),
                admin: step.admin.clone(),
                admin_outcome: if step.admin.is_some() { "ok" } else { "none" }.to_owned(),
                events: vec![RuleEvent {
                    kind: "rule".to_owned(),
                    by: step.setter.clone(),
                    started_at: Some(1_000_000),
                    done_at: Some(1_000_500),
                    outcome: "ok".to_owned(),
                    entries: step.rule.entries.clone(),
                    presets: step.rule.presets.clone(),
                    hold_days: step.rule.hold_days,
                    ..RuleEvent::default()
                }],
                ..SpaceRecord::default()
            };
            Self {
                plan,
                ledger,
                record,
                maker: ProbeMaker::new(1, 0),
                rng: Rng::stream(1, "test"),
            }
        }

        fn step(&self) -> &PlanModeration {
            &self.plan.moderation[0]
        }

        /// A member that does not moderate.
        fn plain(&self) -> String {
            let space = self
                .plan
                .spaces
                .iter()
                .find(|space| space.id == self.step().space)
                .unwrap();
            stable_members(space)
                .into_iter()
                .find(|member| !self.step().moderators().contains(member))
                .expect("a plain member")
        }

        /// A probe of `spec` by `author`, sent at `at`.
        fn sent(&mut self, spec: &Spec, author: &str, at: u64) -> String {
            let probe = self.maker.make(spec, author, 0, 0, at, &mut self.rng);
            let key = probe.key.clone();
            self.record.probes.insert(
                key.clone(),
                ProbeRecord {
                    key: key.clone(),
                    nonce: probe.nonce.clone(),
                    marker: probe.marker(),
                    kind: probe.kind.clone(),
                    form: probe.form.clone(),
                    author: author.to_owned(),
                    channel_id: Some(CHANNEL.to_owned()),
                    text: probe.text(),
                    segments: probe.segments.clone(),
                    sent_at: Some(at),
                    done_at: Some(at + 100),
                    outcome: "sent".to_owned(),
                    revision: Some(format!("rev-{key}")),
                    rule_known: true,
                    ..ProbeRecord::default()
                },
            );
            key
        }

        fn filter(&self, account: &str) -> Value {
            let current = self.record.events.last().unwrap();
            json!({
                "entries": current.entries,
                "presets": current.presets,
                "holdDays": current.hold_days,
                "canModerate": self.step().moderators().iter().any(|moderator| moderator == account),
            })
        }

        /// Every member device's view as the rules want it, through
        /// `change` (device, account, probe, the wanted view).
        fn dumps(
            &self,
            change: impl Fn(&str, &str, &ProbeRecord, Option<Value>) -> Option<Value>,
        ) -> BTreeMap<String, Result<Value, String>> {
            let space = self.ledger.spaces.get(&self.step().space).unwrap();
            let mut dumps = BTreeMap::new();
            for device in &self.plan.devices {
                if !member_at_end(space, &device.account) {
                    continue;
                }
                let mut messages = Vec::new();
                for probe in self.record.probes.values() {
                    if probe.outcome == "blocked" {
                        continue;
                    }
                    let expected = expectation(self.step(), &self.record, probe).unwrap();
                    let reviewer = self.step().moderators().contains(&device.account)
                        || device.account == probe.author;
                    let view = match expected.held {
                        Some(true) if !reviewer => None,
                        held => Some(json!({
                            "createOperationId": probe.revision,
                            "createdAtMs": probe.sent_at,
                            "content": { "kind": "available", "text": expected.texts[0] },
                            "review": (held == Some(true)).then(|| json!({
                                "revisionOperationId": expected.revision,
                                "entries": expected.labels.clone().unwrap_or_default(),
                                "expiresAtMs": probe.sent_at.unwrap() + 3 * DAY_MS,
                            })),
                        })),
                    };
                    if let Some(view) = change(&device.id, &device.account, probe, view) {
                        messages.push(view);
                    }
                }
                dumps.insert(
                    device.id.clone(),
                    Ok(json!({
                        "snapshot": {"account": {"accountId": format!("id-{}", device.account)}},
                        "dms": [],
                        "spaceDetails": [{
                            "spaceId": SPACE,
                            "channels": [{ "channelId": CHANNEL, "messages": messages }],
                            "wordFilter": self.filter(&device.account),
                            "heldMessages": {"messages": messages.iter().filter(|message| !message["review"].is_null())
                                .map(|message| json!({"message":message})).collect::<Vec<_>>()},
                        }],
                    })),
                );
            }
            dumps
        }

        fn verify(
            &self,
            dumps: &BTreeMap<String, Result<Value, String>>,
        ) -> ModerationVerification {
            verify(
                &self.plan,
                &self.ledger,
                std::slice::from_ref(&self.record),
                dumps,
            )
        }
    }

    fn catalog(kind: &str, form: &str) -> Spec {
        *CATALOG
            .iter()
            .chain(LATE_SPECS.iter().map(|(spec, _)| spec))
            .find(|spec| spec.kind == kind && spec.form == form)
            .unwrap()
    }

    fn categories(result: &ModerationVerification) -> BTreeSet<String> {
        result
            .findings
            .iter()
            .filter(|finding| finding.hard)
            .map(|finding| finding.category.clone())
            .collect()
    }

    #[test]
    fn views_as_the_rules_want_them_pass() {
        let mut world = World::new();
        let plain = world.plain();
        let owner = world.step().owner.clone();
        let at = 1_100_000;
        world.sent(&catalog("clean", "-"), &owner, at);
        world.sent(&catalog("excluded", "-"), &plain, at);
        world.sent(&catalog("mask", "leet"), &plain, at);
        world.sent(&catalog("preset", "upper"), &owner, at);
        world.sent(&catalog("hold", "zero_width"), &plain, at);
        let approved = world.sent(&catalog("hold", "plain"), &plain, at);
        let probe = world.record.probes.get_mut(&approved).unwrap();
        probe.approval = Some(ApprovalRecord {
            outcome: "ok".to_owned(),
            revision: probe.revision.clone(),
            ..ApprovalRecord::default()
        });
        let blocked = world.sent(&catalog("block", "upper"), &plain, at);
        let probe = world.record.probes.get_mut(&blocked).unwrap();
        probe.outcome = "blocked".to_owned();
        probe.refused_entries = vec!["bahis".to_owned()];
        let dumps = world.dumps(|_, _, _, view| view);
        let result = world.verify(&dumps);
        assert_eq!(
            categories(&result),
            BTreeSet::new(),
            "{:#?}",
            result.findings
        );
        let hold = &result.kinds["hold"];
        assert!(hold.device_checks > 0 && hold.ok == hold.device_checks);
        assert_eq!(result.kinds["block"].blocked, 1);
        // The masked probe shows `***` where the word was.
        let mask = world
            .record
            .probes
            .values()
            .find(|probe| probe.kind == "mask")
            .unwrap();
        let wanted = expectation(world.step(), &world.record, mask).unwrap();
        assert!(wanted.texts[0].contains(" *** "), "{:?}", wanted.texts);
    }

    #[test]
    fn a_held_message_shown_to_a_plain_member_is_a_leak() {
        let mut world = World::new();
        let plain = world.plain();
        let owner = world.step().owner.clone();
        let held = world.sent(&catalog("hold", "leet"), &owner, 1_100_000);
        let dumps = world.dumps(|_, account, probe, view| {
            if probe.key == held && account == plain {
                return Some(json!({
                    "createOperationId": probe.revision,
                    "content": { "kind": "available", "text": probe.text },
                    "review": null,
                }));
            }
            view
        });
        let result = world.verify(&dumps);
        assert!(categories(&result).contains("mod_held_leak"));
        assert!(result.kinds["hold"].false_negatives > 0);
    }

    #[test]
    fn an_approved_message_edited_after_join_keeps_its_create_history_floor() {
        let mut world = World::new();
        let owner = world.step().owner.clone();
        let reader = world.plain();
        let space = world.step().space.clone();
        let created = 1_100_000;
        let key = world.sent(&catalog("hold", "prefix"), &owner, created);
        let probe = world.record.probes.get_mut(&key).unwrap();
        probe.created_at_ms = Some(created);
        probe.approval = Some(ApprovalRecord {
            outcome: "ok".to_owned(),
            revision: probe.revision.clone(),
            ..ApprovalRecord::default()
        });
        probe.edit = Some(EditRecord {
            kind: "clean".to_owned(),
            segments: vec![PlanSegment {
                text: "edited".to_owned(),
                class: "plain".to_owned(),
            }],
            created_at_ms: Some(created + hub_core::limits::ALLOWED_CLOCK_SKEW_MS + 20_000),
            started_at: Some(created + hub_core::limits::ALLOWED_CLOCK_SKEW_MS + 20_000),
            done_at: Some(created + hub_core::limits::ALLOWED_CLOCK_SKEW_MS + 20_100),
            outcome: "sent".to_owned(),
            revision: Some("edited-revision".to_owned()),
            ..EditRecord::default()
        });
        let member = world
            .ledger
            .spaces
            .get_mut(&space)
            .unwrap()
            .members
            .get_mut(&reader)
            .unwrap();
        // Joined past the floor's skew window after the create, before the edit.
        let anchor = created + hub_core::limits::ALLOWED_CLOCK_SKEW_MS + 10_000;
        member.joined_at = Some(anchor);
        member.history.insert(
            CHANNEL.to_owned(),
            crate::orch::history::ChannelHistory::FromAnchor {
                created_at_ms: anchor,
                operation_id: "join".to_owned(),
            },
        );
        let correct = world.dumps(|_, account, _, view| view.filter(|_| account != reader));
        assert!(categories(&world.verify(&correct)).is_empty());
        let leaked = world.dumps(|_, _, _, view| view);
        assert!(categories(&world.verify(&leaked)).contains("mod_history_leak"));
        let missing = world
            .dumps(|_, account, _, view| view.filter(|_| account != reader && account != owner));
        assert!(categories(&world.verify(&missing)).contains("mod_missing"));
    }

    /// The product's history floor is the anchor less the allowed clock skew
    /// (`ScopedHistoryAnchor::floor_ms`): a message signed 74 s before a member's anchor may
    /// show to it (the 2026-12-05 multi-host run's 42 `mod_history_leak`), and its absence is
    /// no miss either.
    #[test]
    fn a_message_inside_the_floors_skew_window_is_neither_a_leak_nor_a_miss() {
        let mut world = World::new();
        let owner = world.step().owner.clone();
        let reader = world.plain();
        let space = world.step().space.clone();
        let created = 1_100_000;
        let key = world.sent(&catalog("mask", "plain"), &owner, created);
        world.record.probes.get_mut(&key).unwrap().created_at_ms = Some(created);
        let anchor = created + 74_000;
        let member = world
            .ledger
            .spaces
            .get_mut(&space)
            .unwrap()
            .members
            .get_mut(&reader)
            .unwrap();
        member.joined_at = Some(anchor);
        member.history.insert(
            CHANNEL.to_owned(),
            crate::orch::history::ChannelHistory::FromAnchor {
                created_at_ms: anchor,
                operation_id: "join".to_owned(),
            },
        );
        let shown = world.dumps(|_, _, _, view| view);
        let found = categories(&world.verify(&shown));
        assert!(!found.contains("mod_history_leak"), "{found:?}");
        let hidden = world.dumps(|_, account, _, view| view.filter(|_| account != reader));
        assert!(categories(&world.verify(&hidden)).is_empty());
    }

    /// A device whose pairing failed holds no account: the `account_state` finding names it,
    /// and its empty dump is not one `mod_missing` per probe (38 on 2026-12-05).
    #[test]
    fn a_device_without_an_account_is_not_judged() {
        let mut world = World::new();
        let owner = world.step().owner.clone();
        let reader = world.plain();
        world.sent(&catalog("mask", "plain"), &owner, 1_100_000);
        let mut dumps = world.dumps(|_, _, _, view| view);
        let device = world
            .plan
            .devices
            .iter()
            .find(|device| device.account == reader)
            .unwrap()
            .id
            .clone();
        dumps.insert(
            device,
            Ok(json!({
                "snapshot": {"account": {"state": "uninitialized", "pairing": {}}},
                "dms": [],
                "spaceDetails": [],
            })),
        );
        let found = categories(&world.verify(&dumps));
        assert!(!found.contains("mod_missing"), "{found:?}");
    }

    #[test]
    fn a_masked_word_shown_or_a_clean_one_masked_is_found() {
        let mut world = World::new();
        let owner = world.step().owner.clone();
        let mask = world.sent(&catalog("mask", "confusable"), &owner, 1_100_000);
        let clean = world.sent(&catalog("excluded", "-"), &owner, 1_100_000);
        let dumps = world.dumps(|_, _, probe, view| {
            let mut view = view?;
            if probe.key == mask {
                view["content"]["text"] = json!(probe.text);
            } else if probe.key == clean {
                view["content"]["text"] =
                    json!(masked_text(&probe.marker, &probe.segments, &["plain"]));
            }
            Some(view)
        });
        let result = world.verify(&dumps);
        let found = categories(&result);
        assert!(found.contains("mod_mask_missing"), "{found:?}");
        assert!(found.contains("mod_false_mask"), "{found:?}");
        assert!(result.kinds["excluded"].false_positives > 0);
        assert!(result.kinds["mask"].false_negatives > 0);
    }

    #[test]
    fn a_revision_is_held_by_the_rule_at_its_signed_time() {
        let mut world = World::new();
        let plain = world.plain();
        let late_hold = world.step().changes[1].entry.clone();
        let written_at = 3_000_000;
        world.record.events.push(RuleEvent {
            kind: "late_hold".to_owned(),
            outcome: "ok".to_owned(),
            started_at: Some(written_at),
            done_at: Some(written_at + 400),
            entries: world.step().entries_through(1),
            presets: world.step().rule.presets.clone(),
            hold_days: world.step().rule.hold_days,
            ..RuleEvent::default()
        });
        let spec = catalog("late_hold", "plain");
        // Signed more than the skew before the write: not held.
        let early = world.sent(&spec, &plain, written_at - hub_skew_ms() - 10_000);
        // Within the skew before it, and after it: held.
        let before = world.sent(&spec, &plain, written_at - 60_000);
        let after = world.sent(&spec, &plain, written_at + 5_000);
        // At the bound: not judged.
        let near = world.sent(&spec, &plain, written_at - hub_skew_ms());
        let step = world.step().clone();
        let expected =
            |key: &str| expectation(&step, &world.record, &world.record.probes[key]).unwrap();
        assert_eq!(expected(&early).held, Some(false));
        assert_eq!(expected(&before).held, Some(true));
        assert_eq!(expected(&after).held, Some(true));
        assert_eq!(expected(&near).held, None);
        assert_eq!(
            expected(&before).labels,
            Some(BTreeSet::from([late_hold.label()]))
        );
        // The early one shown held is the signed time misjudged.
        let dumps = world.dumps(|_, _, probe, view| {
            let mut view = view?;
            if probe.key == early {
                view["review"] = json!({
                    "revisionOperationId": probe.revision,
                    "entries": ["piyango"],
                    "expiresAtMs": 0,
                });
            }
            Some(view)
        });
        let result = world.verify(&dumps);
        assert!(categories(&result).contains("mod_signed_time_misjudged"));
        assert_eq!(result.signed_time["not_in_force"], 1);
        assert_eq!(result.signed_time["near_bound"], 1);
    }

    #[test]
    fn causal_position_overrides_timestamp_and_receipt_order() {
        let mut world = World::new();
        let owner = world.step().owner.clone();
        world.record.events[0].operation_ids = vec!["settings".to_owned(), "page".to_owned()];
        let early = world.sent(&catalog("pre_rule", "plain"), &owner, 1_010_000);
        let after = world.sent(&catalog("hold", "leet"), &owner, 1_010_000);
        world.record.probes.get_mut(&early).unwrap().position =
            json!({"anchoredAtMs":1_000_000,"records":[]});
        world.record.probes.get_mut(&after).unwrap().position =
            json!({"anchoredAtMs":1_000_000,"records":["page"]});
        assert_eq!(
            expectation(world.step(), &world.record, &world.record.probes[&early])
                .unwrap()
                .held,
            Some(false)
        );
        assert_eq!(
            expectation(world.step(), &world.record, &world.record.probes[&after])
                .unwrap()
                .held,
            Some(true)
        );
        world.record.probes.get_mut(&early).unwrap().position["records"] = json!(["page"]);
        let dumps = world.dumps(|_, _, _, view| view);
        assert!(categories(&world.verify(&dumps)).contains("mod_pre_rule_not_established"));
    }

    #[test]
    fn a_visible_held_revision_missing_from_a_moderator_queue_fails() {
        let mut world = World::new();
        let owner = world.step().owner.clone();
        world.sent(&catalog("hold", "leet"), &owner, 1_100_000);
        let mut dumps = world.dumps(|_, _, _, view| view);
        for dump in dumps.values_mut().filter_map(|dump| dump.as_mut().ok()) {
            for detail in dump["spaceDetails"].as_array_mut().unwrap() {
                detail["heldMessages"]["messages"] = json!([]);
            }
        }
        assert!(categories(&world.verify(&dumps)).contains("mod_review_queue_missing"));
    }

    #[test]
    fn a_refused_send_delivered_or_a_clean_one_refused_is_found() {
        let mut world = World::new();
        let owner = world.step().owner.clone();
        let blocked = world.sent(&catalog("block", "leet"), &owner, 1_100_000);
        let clean = world.sent(&catalog("near_miss", "-"), &owner, 1_100_000);
        for key in [&blocked, &clean] {
            let probe = world.record.probes.get_mut(key).unwrap();
            probe.outcome = "blocked".to_owned();
            probe.refused_entries = vec!["bahis".to_owned()];
        }
        let shown = world.record.probes[&blocked].text.clone();
        let mut dumps = world.dumps(|_, _, _, view| view);
        if let Some(Ok(dump)) = dumps.values_mut().next() {
            dump["spaceDetails"][0]["channels"][0]["messages"] = json!([{
                "createOperationId": "x",
                "content": { "kind": "available", "text": shown },
                "review": null,
            }]);
        }
        let result = world.verify(&dumps);
        let found = categories(&result);
        assert!(found.contains("mod_block_delivered"), "{found:?}");
        assert!(found.contains("mod_false_block"), "{found:?}");
    }
}
