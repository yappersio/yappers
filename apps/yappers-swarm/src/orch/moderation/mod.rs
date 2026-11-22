//! The moderation step: a Space's word filter and its review queue (test
//! round 1, T34) on the real network.
//!
//! - [`plan`]: the Space, its moderators (the owner and the Admin it
//!   appoints), the rule (one mask word, one hold prefix, one block word, the
//!   Turkish built-in list on with mask, the hold days), its two later
//!   changes and the probe messages, plain and evasive, with their approvals
//!   and edits; in `--chaos` the schedule writes the probes (a random action
//!   family beside the catalog).
//! - This module runs it beside the activity window through the executor:
//!   the Admin's appointment, the rule and its changes, every probe from a
//!   device that lists the Space and reads the rule, the approvals from the
//!   review queue (after reading the other members' devices for a leak) and
//!   the edits. After each approval it reads the other members' devices
//!   until each shows the message (the approval latency); around the late
//!   mask entry it reads every member's device before (the old messages
//!   unmasked) and after (masked again, the re-mask latency). What it finds
//!   wrong meanwhile is a finding of its own.
//! - [`verify`]: every member device's final view against the ledger: mask,
//!   hold, block, clean and excluded words, the rule as each device reads
//!   it; [`analysis`]: the report's "Moderation" section.

pub mod analysis;
pub mod plan;
pub mod verify;

use std::{
    collections::BTreeMap,
    sync::{Arc, Mutex, MutexGuard, PoisonError},
    time::Duration,
};

use serde::Serialize;
use serde_json::{Value, json};
use tokio::time::Instant;

use self::plan::{
    HOLD_CLASSES, MASK_CLASSES, PlanEntry, PlanModeration, PlanPreset, PlanProbe, PlanSegment,
};
use super::{
    exec::{Act, Exec, Probe, Retry},
    ledger,
    plan::PlanSpace,
    verify::{Finding, history_entitles},
};
use crate::{config::Config, now_ms};

/// What one Space's step did.
#[derive(Clone, Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SpaceRecord {
    pub space: String,
    pub space_id: Option<String>,
    pub owner: String,
    pub admin: Option<String>,
    /// The appointment's outcome: `ok`, `failed`, `ambiguous` or `skipped`.
    pub admin_outcome: String,
    pub admin_at: Option<u64>,
    pub admin_error: Option<String>,
    /// The rule (`rule`) and its changes, in order.
    pub events: Vec<RuleEvent>,
    pub probes: BTreeMap<String, ProbeRecord>,
    /// Approval latency (`approval`) and re-mask latency (`remask`) samples.
    pub samples: Vec<LatencySample>,
    /// Reads of a plain member's device before an approval, for a leak.
    pub leak_reads: u64,
}

/// One write of the rule.
#[derive(Clone, Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RuleEvent {
    /// `rule`, `late_mask` or `late_hold`.
    pub kind: String,
    pub by: String,
    pub device: Option<String>,
    pub started_at: Option<u64>,
    pub done_at: Option<u64>,
    /// `ok`, `failed`, `ambiguous` or `skipped`.
    pub outcome: String,
    pub error: Option<String>,
    pub operation_ids: Vec<String>,
    pub entries: Vec<PlanEntry>,
    pub presets: Vec<PlanPreset>,
    pub hold_days: u8,
}

/// What one probe did.
#[derive(Clone, Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProbeRecord {
    pub key: String,
    pub nonce: String,
    pub marker: String,
    pub kind: String,
    pub form: String,
    pub author: String,
    pub random: bool,
    pub device: Option<String>,
    /// The transport of the sending device (`public`, `relay_only`, ...).
    pub endpoint_mode: Option<String>,
    pub channel_id: Option<String>,
    pub text: String,
    pub segments: Vec<PlanSegment>,
    pub sent_at: Option<u64>,
    pub created_at_ms: Option<u64>,
    pub position: Value,
    pub done_at: Option<u64>,
    /// `sent`, `blocked` (refused by the filter, a typed outcome),
    /// `failed`, `ambiguous` or `skipped`.
    pub outcome: String,
    pub error: Option<String>,
    /// The revision the send wrote.
    pub revision: Option<String>,
    /// The composer's check before the send.
    pub screen: Value,
    /// The entries the app named for a refused send.
    pub refused_entries: Vec<String>,
    /// Whether the sending device read the rule's entries before the send
    /// (none was written yet, or it had not reached the device).
    pub rule_known: bool,
    pub approval: Option<ApprovalRecord>,
    pub edit: Option<EditRecord>,
}

#[derive(Clone, Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ApprovalRecord {
    pub by: String,
    pub device: Option<String>,
    pub started_at: Option<u64>,
    pub done_at: Option<u64>,
    /// `ok`, `failed` or `ambiguous`.
    pub outcome: String,
    pub error: Option<String>,
    /// The revision the review queue named and the approval approved.
    pub revision: Option<String>,
    pub entries: Vec<String>,
}

#[derive(Clone, Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct EditRecord {
    /// `rehold`, `clean` or `block`.
    pub kind: String,
    pub segments: Vec<PlanSegment>,
    pub text: String,
    pub device: Option<String>,
    pub started_at: Option<u64>,
    pub created_at_ms: Option<u64>,
    pub position: Value,
    pub done_at: Option<u64>,
    /// `sent`, `blocked`, `failed`, `ambiguous` or `skipped`.
    pub outcome: String,
    pub error: Option<String>,
    pub revision: Option<String>,
    pub refused_entries: Vec<String>,
    pub screen: Value,
}

/// How long one member device took to show a moderation change.
#[derive(Clone, Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LatencySample {
    /// `approval` (the approved message shows) or `remask` (an older
    /// message shows the late mask entry masked).
    pub kind: String,
    pub probe: String,
    pub device: String,
    pub endpoint_mode: Option<String>,
    /// The approval's or the change's answer.
    pub from_at: u64,
    pub shown_at: Option<u64>,
    /// `remask`: the text the device showed before the change.
    pub before: Option<String>,
}

impl LatencySample {
    #[must_use]
    pub fn latency_ms(&self) -> Option<u64> {
        self.shown_at.map(|at| at.saturating_sub(self.from_at))
    }
}

/// The moderation step's runner (see the module doc).
pub struct Moderation {
    pub config: Config,
    pub plan: Vec<PlanModeration>,
    records: Mutex<BTreeMap<String, SpaceRecord>>,
    /// What the reads during the run found wrong.
    findings: Mutex<Vec<Finding>>,
    /// The last convergence round's verification, for the report.
    last: Mutex<Option<verify::ModerationVerification>>,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The desktop command's form of `entries`.
fn entries_json(entries: &[PlanEntry]) -> Value {
    Value::Array(
        entries
            .iter()
            .map(|entry| {
                json!({ "text": entry.text, "matchMode": entry.match_mode, "action": entry.action })
            })
            .collect(),
    )
}

fn presets_json(presets: &[PlanPreset]) -> Value {
    Value::Array(
        presets
            .iter()
            .map(|preset| json!({ "list": preset.list, "action": preset.action }))
            .collect(),
    )
}

/// Whether a device's word filter read (`scoped_word_filter`) holds every
/// one of `entries`.
fn reads_entries(filter: &Value, entries: &[PlanEntry]) -> bool {
    let held = filter["entries"].as_array().cloned().unwrap_or_default();
    entries.iter().all(|entry| {
        held.iter().any(|candidate| {
            candidate["text"] == entry.text.as_str()
                && candidate["matchMode"] == entry.match_mode.as_str()
                && candidate["action"] == entry.action.as_str()
        })
    })
}

impl Moderation {
    #[must_use]
    pub fn new(config: Config, plan: Vec<PlanModeration>) -> Arc<Self> {
        let records = plan
            .iter()
            .map(|moderation| {
                (
                    moderation.space.clone(),
                    SpaceRecord {
                        space: moderation.space.clone(),
                        owner: moderation.owner.clone(),
                        admin: moderation.admin.clone(),
                        admin_outcome: if moderation.admin.is_some() {
                            "skipped"
                        } else {
                            "none"
                        }
                        .to_owned(),
                        ..SpaceRecord::default()
                    },
                )
            })
            .collect();
        Arc::new(Self {
            config,
            plan,
            records: Mutex::new(records),
            findings: Mutex::new(Vec::new()),
            last: Mutex::new(None),
        })
    }

    /// Every Space's record so far.
    #[must_use]
    pub fn records(&self) -> Vec<SpaceRecord> {
        lock(&self.records).values().cloned().collect()
    }

    /// What the reads during the run found wrong.
    #[must_use]
    pub fn run_findings(&self) -> Vec<Finding> {
        lock(&self.findings).clone()
    }

    fn record(&self, space: &str, change: impl FnOnce(&mut SpaceRecord)) {
        if let Some(record) = lock(&self.records).get_mut(space) {
            change(record);
        }
    }

    fn find(&self, category: &str, device: &str, account: &str, item: &str, detail: String) {
        lock(&self.findings).push(Finding {
            category: category.to_owned(),
            hard: true,
            device: Some(device.to_owned()),
            account: Some(account.to_owned()),
            item: Some(item.to_owned()),
            detail,
        });
    }

    fn progress(exec: &Exec, message: &str) {
        exec.progress(&format!("moderation: {message}"));
    }

    /// Verifies the final views (see [`verify`]) and keeps the result for
    /// the report; answers its hard findings with the run's own.
    pub fn verify_round(
        &self,
        ledger: &ledger::Ledger,
        plan: &super::plan::Plan,
        dumps: &BTreeMap<String, Result<Value, String>>,
    ) -> usize {
        let result = verify::verify(plan, ledger, &self.records(), dumps);
        let hard = result.hard_count();
        *lock(&self.last) = Some(result);
        hard + lock(&self.findings).len()
    }

    /// The last round's verification.
    #[must_use]
    pub fn last_verification(&self) -> Option<verify::ModerationVerification> {
        lock(&self.last).clone()
    }

    /// Every Space's step at its times; started beside the activity window,
    /// it returns when every probe ran its approval and edit.
    pub async fn run(self: Arc<Self>, exec: Arc<Exec>) {
        exec.activity_started().await;
        let mut tasks = tokio::task::JoinSet::new();
        for moderation in self.plan.clone() {
            let runner = Arc::clone(&self);
            let exec = Arc::clone(&exec);
            tasks.spawn(async move { runner.run_space(exec, moderation).await });
        }
        while tasks.join_next().await.is_some() {}
        Self::progress(&exec, "every probe ran");
    }

    fn plan_space<'a>(exec: &'a Exec, space: &str) -> Option<&'a PlanSpace> {
        exec.plan
            .spaces
            .iter()
            .find(|candidate| candidate.id == space)
    }

    /// Whether the Admin's appointment went through.
    fn admin_appointed(&self, space: &str) -> bool {
        lock(&self.records)
            .get(space)
            .is_some_and(|record| record.admin_outcome == "ok")
    }

    /// Who acts for a moderator the plan names: the owner instead of an
    /// Admin whose appointment did not go through.
    fn moderator(&self, moderation: &PlanModeration, planned: &str) -> String {
        if moderation.admin.as_deref() == Some(planned) && !self.admin_appointed(&moderation.space)
        {
            moderation.owner.clone()
        } else {
            planned.to_owned()
        }
    }

    async fn run_space(self: Arc<Self>, exec: Arc<Exec>, moderation: PlanModeration) {
        let Some(space) = Self::plan_space(&exec, &moderation.space).cloned() else {
            return;
        };
        let space_id = exec.space_id(&space.id);
        self.record(&space.id, |record| record.space_id.clone_from(&space_id));
        let Some(space_id) = space_id else {
            Self::progress(&exec, &format!("{} was never created; skipped", space.id));
            return;
        };
        let mut probes = tokio::task::JoinSet::new();
        // A pre-rule probe proves a message sent before the rule is not held, so the rule waits
        // for it: on the real network its author's device can take seconds to qualify, which
        // once sent it after the rule (real network round 8, mp000 0.55 s after the rule).
        let mut pre_rule = tokio::task::JoinSet::new();
        for probe in moderation.probes.clone() {
            let tasks = if probe.kind == "pre_rule" {
                &mut pre_rule
            } else {
                &mut probes
            };
            let runner = Arc::clone(&self);
            let exec = Arc::clone(&exec);
            let moderation = moderation.clone();
            let space = space.clone();
            let space_id = space_id.clone();
            tasks.spawn(async move {
                runner
                    .run_probe(&exec, &moderation, &space, &space_id, probe)
                    .await;
            });
        }
        if let Some(admin) = &moderation.admin {
            exec.at(moderation.admin_at_ms).await;
            self.appoint(&exec, &moderation, &space_id, admin).await;
        }
        exec.at(moderation.rule_at_ms).await;
        while pre_rule.join_next().await.is_some() {}
        let setter = self.moderator(&moderation, &moderation.setter);
        self.write_rule(&exec, &moderation, &space_id, "rule", &setter, None)
            .await;
        let mut remasks = tokio::task::JoinSet::new();
        for (index, change) in moderation.changes.iter().enumerate() {
            exec.at(change.at_ms).await;
            let before = if change.kind == "late_mask" {
                self.read_before_remask(&exec, &moderation, &space, &space_id)
                    .await
            } else {
                Vec::new()
            };
            let by = self.moderator(&moderation, &change.by);
            let done = self
                .write_rule(
                    &exec,
                    &moderation,
                    &space_id,
                    &change.kind,
                    &by,
                    Some(index),
                )
                .await;
            if let Some(from_at) = done
                && !before.is_empty()
            {
                let runner = Arc::clone(&self);
                let exec = Arc::clone(&exec);
                let moderation = moderation.clone();
                let space_id = space_id.clone();
                remasks.spawn(async move {
                    runner
                        .poll_remask(&exec, &moderation, &space_id, before, from_at)
                        .await;
                });
            }
        }
        while probes.join_next().await.is_some() {}
        while remasks.join_next().await.is_some() {}
    }

    async fn appoint(&self, exec: &Exec, moderation: &PlanModeration, space_id: &str, admin: &str) {
        let space = Self::plan_space(exec, &moderation.space);
        let member = exec
            .wait_until(Duration::from_secs(90), || {
                space.is_some_and(|space| exec.is_member_now(space, admin))
            })
            .await;
        let target = exec.real_account(admin);
        let (Some(target), true) = (target, member) else {
            self.record(&moderation.space, |record| {
                record.admin_error = Some("admin_not_member".to_owned());
            });
            return;
        };
        let result = exec
            .act(Act {
                kind: "mod_appoint_admin",
                key: &moderation.space,
                account: &moderation.owner,
                pref: 0,
                device: None,
                cmd: "appoint_admin",
                args: json!({ "spaceId": space_id, "accountId": target }),
                timeout: exec.command_timeout(),
                retry: Retry::Always,
            })
            .await;
        self.record(&moderation.space, |record| match result {
            Ok(done) => {
                record.admin_outcome = "ok".to_owned();
                record.admin_at = Some(done.answer.finished_ms);
            }
            Err(failed) => {
                record.admin_outcome = if failed.ambiguous {
                    "ambiguous"
                } else {
                    "failed"
                }
                .to_owned();
                record.admin_error = Some(failed.error.code());
            }
        });
    }

    /// Writes the rule (`change` none) or the rule with change `change`'s
    /// entries; answers when the write answered, when it did.
    async fn write_rule(
        &self,
        exec: &Exec,
        moderation: &PlanModeration,
        space_id: &str,
        kind: &str,
        by: &str,
        change: Option<usize>,
    ) -> Option<u64> {
        let entries = match change {
            Some(index) => moderation.entries_through(index),
            None => moderation.rule.entries.clone(),
        };
        let mut event = RuleEvent {
            kind: kind.to_owned(),
            by: by.to_owned(),
            entries: entries.clone(),
            presets: moderation.rule.presets.clone(),
            hold_days: moderation.rule.hold_days,
            outcome: "skipped".to_owned(),
            ..RuleEvent::default()
        };
        let started = now_ms();
        let result = exec
            .act(Act {
                kind: "mod_word_filter_set",
                key: &format!("{} {kind}", moderation.space),
                account: by,
                pref: 0,
                device: None,
                cmd: "word_filter_set",
                args: json!({
                    "spaceId": space_id,
                    "entries": entries_json(&entries),
                    "presets": presets_json(&moderation.rule.presets),
                    "holdDays": moderation.rule.hold_days,
                }),
                timeout: exec.command_timeout(),
                retry: Retry::Always,
            })
            .await;
        let done = match result {
            Ok(done) => {
                event.outcome = "ok".to_owned();
                event.device = Some(done.device.clone());
                event.started_at = Some(done.answer.started_ms);
                event.done_at = Some(done.answer.finished_ms);
                event.operation_ids = done.answer.result["operationIds"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(Value::as_str)
                    .map(str::to_owned)
                    .collect();
                Some(done.answer.finished_ms)
            }
            Err(failed) => {
                event.outcome = if failed.ambiguous {
                    "ambiguous"
                } else {
                    "failed"
                }
                .to_owned();
                event.device = failed.device;
                event.started_at = Some(started);
                event.error = Some(failed.error.code());
                None
            }
        };
        Self::progress(
            exec,
            &format!(
                "{} {kind} by {by}: {} ({} records)",
                moderation.space,
                event.outcome,
                event.operation_ids.len()
            ),
        );
        self.record(&moderation.space, |record| record.events.push(event));
        done
    }

    /// The devices of the Space's members now that are online, with their
    /// accounts; `except` left out.
    fn member_devices(exec: &Exec, space: &PlanSpace, except: &[String]) -> Vec<(String, String)> {
        std::iter::once(&space.owner)
            .chain(space.members.iter().map(|member| &member.account))
            .filter(|account| !except.contains(account))
            .filter(|account| exec.is_member_now(space, account))
            .flat_map(|account| {
                exec.plan
                    .accounts
                    .iter()
                    .find(|candidate| candidate.id == **account)
                    .map(|candidate| {
                        candidate
                            .devices
                            .iter()
                            .map(|device| (account.clone(), device.clone()))
                            .collect::<Vec<_>>()
                    })
                    .unwrap_or_default()
            })
            .filter(|(_, device)| exec.fleet.slot(device).is_some_and(|slot| slot.is_online()))
            .collect()
    }

    /// `mod_find` on `device`: the word filter it reads, and where it shows
    /// each of `markers`.
    async fn find_on(
        exec: &Exec,
        device: &str,
        space_id: &str,
        markers: &[String],
    ) -> Option<(Value, u64)> {
        let slot = exec.fleet.slot(device)?;
        if !slot.is_online() {
            return None;
        }
        exec.fleet
            .call(
                &slot,
                "mod_find",
                json!({ "spaceId": space_id, "markers": markers }),
                exec.command_timeout(),
            )
            .await
            .ok()
            .map(|answer| (answer.result, answer.finished_ms))
    }

    fn endpoint_mode(exec: &Exec, device: &str) -> Option<String> {
        ledger::lock(&exec.ledger)
            .devices
            .get(device)
            .and_then(|record| record.endpoint_mode.clone())
    }

    #[allow(clippy::too_many_lines)]
    async fn run_probe(
        &self,
        exec: &Exec,
        moderation: &PlanModeration,
        space: &PlanSpace,
        space_id: &str,
        probe: PlanProbe,
    ) {
        exec.at(probe.at_ms).await;
        let marker = probe.marker();
        let mut record = ProbeRecord {
            key: probe.key.clone(),
            nonce: probe.nonce.clone(),
            marker: marker.clone(),
            kind: probe.kind.clone(),
            form: probe.form.clone(),
            author: probe.author.clone(),
            random: probe.random,
            text: probe.text(),
            segments: probe.segments.clone(),
            outcome: "skipped".to_owned(),
            screen: Value::Null,
            ..ProbeRecord::default()
        };
        let channel_id = ledger::lock(&exec.ledger)
            .spaces
            .get(&space.id)
            .and_then(|record| record.channels.get(probe.channel as usize).cloned())
            .flatten();
        record.channel_id.clone_from(&channel_id);
        let member = exec
            .wait_until(Duration::from_secs(90), || {
                exec.is_member_now(space, &probe.author)
            })
            .await;
        let Some(channel_id) = channel_id.filter(|_| member) else {
            record.error = Some("author_not_member_or_no_channel".to_owned());
            self.record(&space.id, |space| {
                space.probes.insert(probe.key.clone(), record);
            });
            return;
        };
        let (device, _, _) = exec
            .qualified_device(
                &probe.author,
                probe.device_pref,
                Duration::from_secs(60),
                Probe::Space(space_id),
            )
            .await;
        // Positive cases must establish the intended causal rule, even when its write is late.
        if let Some(device) = &device
            && probe.at_ms >= moderation.rule_at_ms
        {
            let phase = moderation
                .changes
                .iter()
                .rposition(|change| change.at_ms <= probe.at_ms);
            let entries = phase.map_or_else(
                || moderation.rule.entries.clone(),
                |index| moderation.entries_through(index),
            );
            record.rule_known = self.wait_rule_on(exec, device, space_id, &entries).await;
        }
        if probe.approve.is_some() && !record.rule_known {
            record.outcome = "failed".to_owned();
            record.error = Some("holding_rule_not_reached".to_owned());
            record.device.clone_from(&device);
            self.record(&space.id, |space| {
                space.probes.insert(probe.key.clone(), record);
            });
            return;
        }
        let sent = exec
            .act(Act {
                kind: "mod_send",
                key: &probe.key,
                account: &probe.author,
                pref: probe.device_pref,
                device: device.as_deref(),
                cmd: "mod_send",
                args: json!({ "spaceId": space_id, "channelId": channel_id, "text": record.text }),
                timeout: exec.command_timeout(),
                retry: Retry::Safe,
            })
            .await;
        match sent {
            Ok(done) => {
                let result = &done.answer.result;
                record.outcome = result["outcome"].as_str().unwrap_or("sent").to_owned();
                record.endpoint_mode = Self::endpoint_mode(exec, &done.device);
                record.device = Some(done.device);
                record.sent_at = Some(done.answer.started_ms);
                record.created_at_ms = result["createdAtMs"].as_u64();
                record.position = result["position"].clone();
                record.done_at = Some(done.answer.finished_ms);
                record.revision = result["operationId"].as_str().map(str::to_owned);
                record.screen = result["screen"].clone();
                record.refused_entries = strings(&result["entries"]);
            }
            Err(failed) => {
                record.outcome = if failed.ambiguous {
                    "ambiguous"
                } else {
                    "failed"
                }
                .to_owned();
                record.device = failed.device;
                record.sent_at = Some(now_ms());
                record.error = Some(failed.error.code());
            }
        }
        let sent_ok = record.outcome == "sent";
        let sent_at = record.sent_at.unwrap_or_default();
        let signed_at = record.created_at_ms;
        let revision = record.revision.clone();
        self.record(&space.id, |space| {
            space.probes.insert(probe.key.clone(), record);
        });
        if !sent_ok {
            return;
        }
        let edit_at = probe.edit.as_ref().map(|edit| edit.at_ms);
        if let Some(approve) = &probe.approve {
            exec.at(approve.at_ms).await;
            self.leak_check(exec, moderation, space, space_id, &probe, sent_at)
                .await;
            self.moderator_queues(exec, moderation, space, space_id, &probe)
                .await;
            let by = self.moderator(moderation, &approve.by);
            let started = now_ms();
            let result = exec
                .act(Act {
                    kind: "mod_approve",
                    key: &probe.key,
                    account: &by,
                    pref: approve.device_pref,
                    device: None,
                    cmd: "approve_held",
                    args: json!({
                        "spaceId": space_id,
                        "marker": marker,
                        "revisionOperationId": revision,
                    }),
                    timeout: exec.command_timeout(),
                    retry: Retry::Always,
                })
                .await;
            let mut approval = ApprovalRecord {
                by: by.clone(),
                started_at: Some(started),
                ..ApprovalRecord::default()
            };
            let approved_at = match result {
                Ok(done) => {
                    approval.outcome = "ok".to_owned();
                    approval.device = Some(done.device);
                    approval.started_at = Some(done.answer.started_ms);
                    approval.done_at = Some(done.answer.finished_ms);
                    approval.revision = done.answer.result["revisionOperationId"]
                        .as_str()
                        .map(str::to_owned);
                    approval.entries = strings(&done.answer.result["entries"]);
                    Some(done.answer.finished_ms)
                }
                Err(failed) => {
                    approval.outcome = if failed.ambiguous {
                        "ambiguous"
                    } else {
                        "failed"
                    }
                    .to_owned();
                    approval.device = failed.device;
                    approval.error = Some(failed.error.code());
                    None
                }
            };
            self.record(&space.id, |space| {
                if let Some(record) = space.probes.get_mut(&probe.key) {
                    record.approval = Some(approval);
                }
            });
            if let Some(approved_at) = approved_at {
                let until = match edit_at {
                    Some(at) => exec.activity_started().await + Duration::from_millis(at),
                    None => Instant::now() + Duration::from_secs(self.config.moderation.poll_s),
                };
                self.poll_approval(
                    exec,
                    moderation,
                    space,
                    space_id,
                    &probe,
                    (signed_at, approved_at),
                    until,
                )
                .await;
            }
        }
        if let Some(edit) = &probe.edit {
            exec.at(edit.at_ms).await;
            let text = plan::text(&marker, &edit.segments);
            let started = now_ms();
            let result = exec
                .act(Act {
                    kind: "mod_edit",
                    key: &probe.key,
                    account: &probe.author,
                    pref: edit.device_pref,
                    device: None,
                    cmd: "mod_edit",
                    args: json!({
                        "spaceId": space_id,
                        "channelId": channel_id,
                        "marker": marker,
                        "text": text,
                    }),
                    timeout: exec.command_timeout(),
                    retry: Retry::Always,
                })
                .await;
            let mut record = EditRecord {
                kind: edit.kind.clone(),
                segments: edit.segments.clone(),
                text,
                started_at: Some(started),
                screen: Value::Null,
                ..EditRecord::default()
            };
            match result {
                Ok(done) => {
                    let result = &done.answer.result;
                    record.outcome = result["outcome"].as_str().unwrap_or("sent").to_owned();
                    record.device = Some(done.device);
                    record.started_at = Some(done.answer.started_ms);
                    record.done_at = Some(done.answer.finished_ms);
                    record.revision = result["operationId"].as_str().map(str::to_owned);
                    record.refused_entries = strings(&result["entries"]);
                    record.screen = result["screen"].clone();
                    record.created_at_ms = result["createdAtMs"].as_u64();
                    record.position = result["position"].clone();
                }
                Err(failed) => {
                    record.outcome = if failed.ambiguous {
                        "ambiguous"
                    } else {
                        "failed"
                    }
                    .to_owned();
                    record.device = failed.device;
                    record.error = Some(failed.error.code());
                }
            }
            self.record(&space.id, |space| {
                if let Some(probe_record) = space.probes.get_mut(&probe.key) {
                    probe_record.edit = Some(record);
                }
            });
        }
    }

    /// Waits up to 60 s until `device` reads `entries` in the Space's rule;
    /// answers whether it did.
    async fn wait_rule_on(
        &self,
        exec: &Exec,
        device: &str,
        space_id: &str,
        entries: &[PlanEntry],
    ) -> bool {
        let Some(slot) = exec.fleet.slot(device) else {
            return false;
        };
        let deadline = Instant::now() + Duration::from_secs(60);
        loop {
            if let Ok(answer) = exec
                .fleet
                .call(
                    &slot,
                    "word_filter",
                    json!({ "spaceId": space_id }),
                    exec.command_timeout(),
                )
                .await
                && reads_entries(&answer.result, entries)
            {
                return true;
            }
            if Instant::now() >= deadline {
                return false;
            }
            tokio::time::sleep(Duration::from_secs(1)).await;
        }
    }

    /// The entries of `probe`'s holding segments, by the rule and changes
    /// the plan writes.
    fn hold_entries(moderation: &PlanModeration, segments: &[PlanSegment]) -> Vec<PlanEntry> {
        let all = moderation.entries_through(moderation.changes.len().saturating_sub(1));
        segments
            .iter()
            .filter(|segment| HOLD_CLASSES.contains(&segment.class.as_str()))
            .filter_map(|segment| verify::entry_of(moderation, &segment.class))
            .filter(|entry| all.contains(entry))
            .collect()
    }

    /// Before an approval: every online device of a plain member (not a
    /// moderator, not the author) that reads the probe's hold entries must
    /// not show it.
    async fn leak_check(
        &self,
        exec: &Exec,
        moderation: &PlanModeration,
        space: &PlanSpace,
        space_id: &str,
        probe: &PlanProbe,
        sent_at: u64,
    ) {
        if !probe.holds() {
            return;
        }
        let entries = Self::hold_entries(moderation, &probe.segments);
        if entries.is_empty() {
            return;
        }
        // Only an entry whose write came before the probe was written (its
        // write in force at the probe's signed time either way).
        let records = self.records();
        let Some(record) = records.iter().find(|record| record.space == space.id) else {
            return;
        };
        let in_force = entries.iter().all(|entry| {
            verify::entry_written(record, entry).is_some_and(|(_, answered)| answered <= sent_at)
        });
        if !in_force {
            return;
        }
        let mut except = moderation.moderators();
        except.push(probe.author.clone());
        let marker = probe.marker();
        for (account, device) in Self::member_devices(exec, space, &except) {
            let Some((read, _)) =
                Self::find_on(exec, &device, space_id, std::slice::from_ref(&marker)).await
            else {
                continue;
            };
            self.record(&space.id, |record| record.leak_reads += 1);
            let shown = read["found"][&marker]
                .as_array()
                .is_some_and(|list| !list.is_empty());
            if shown && reads_entries(&read["filter"], &entries) {
                self.find(
                    "mod_held_leak",
                    &device,
                    &account,
                    &format!("{} ({})", probe.key, probe.nonce),
                    format!(
                        "before its approval a plain member's device that reads the rule shows the held {} probe: {}",
                        probe.kind, read["found"][&marker]
                    ),
                );
            }
        }
    }

    /// Before approving, prove that every online moderator can find the held revision.
    async fn moderator_queues(
        &self,
        exec: &Exec,
        moderation: &PlanModeration,
        space: &PlanSpace,
        space_id: &str,
        probe: &PlanProbe,
    ) {
        let moderators = moderation.moderators();
        let marker = probe.marker();
        for (account, device) in Self::member_devices(exec, space, &[])
            .into_iter()
            .filter(|(account, _)| moderators.contains(account))
        {
            let deadline = Instant::now() + Duration::from_secs(45);
            loop {
                let read =
                    Self::find_on(exec, &device, space_id, std::slice::from_ref(&marker)).await;
                let queued = read.as_ref().is_some_and(|(read, _)| {
                    read["heldMessages"]["messages"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .any(|item| {
                            item["message"]["content"]["text"]
                                .as_str()
                                .is_some_and(|text| text.contains(&marker))
                        })
                });
                if queued {
                    break;
                }
                if Instant::now() >= deadline {
                    self.find(
                        "mod_review_queue_missing",
                        &device,
                        &account,
                        &probe.key,
                        "held revision absent from moderator queue before approval".to_owned(),
                    );
                    break;
                }
                tokio::time::sleep(Duration::from_secs(2)).await;
            }
        }
    }

    /// After an approval: every online device of a plain member whose
    /// history holds the signed message is read every 2 s until
    /// it shows it with no review, up to `until`.
    #[allow(clippy::too_many_arguments)]
    async fn poll_approval(
        &self,
        exec: &Exec,
        moderation: &PlanModeration,
        space: &PlanSpace,
        space_id: &str,
        probe: &PlanProbe,
        (created_at_ms, approved_at): (Option<u64>, u64),
        until: Instant,
    ) {
        let mut except = moderation.moderators();
        except.push(probe.author.clone());
        let marker = probe.marker();
        // `member_devices` reads the ledger itself, so it runs before the ledger is held: the
        // ledger's lock is not reentrant, and holding it there froze the whole run.
        let members = Self::member_devices(exec, space, &except);
        for (account, device) in &members {
            let _ = exec.refresh_history(&space.id, account, device).await;
        }
        let devices: Vec<(String, String)> = {
            let ledger = ledger::lock(&exec.ledger);
            let record = ledger.spaces.get(&space.id);
            members
                .into_iter()
                .filter(|(account, _)| {
                    record.is_some_and(|record| {
                        created_at_ms.is_some_and(|created| {
                            history_entitles(
                                record,
                                account,
                                record
                                    .channels
                                    .first()
                                    .and_then(Option::as_deref)
                                    .unwrap_or_default(),
                                created,
                            )
                        })
                    })
                })
                .collect()
        };
        let mut tasks = tokio::task::JoinSet::new();
        for (_, device) in devices {
            let marker = marker.clone();
            let space_id = space_id.to_owned();
            let fleet = Arc::clone(&exec.fleet);
            let timeout = exec.command_timeout();
            tasks.spawn(async move {
                let mut shown_at = None;
                while Instant::now() < until {
                    if let Some(slot) = fleet.slot(&device)
                        && slot.is_online()
                        && let Ok(answer) = fleet
                            .call(
                                &slot,
                                "mod_find",
                                json!({ "spaceId": space_id, "markers": [marker] }),
                                timeout,
                            )
                            .await
                        && answer.result["found"][&marker]
                            .as_array()
                            .is_some_and(|list| list.iter().any(|shown| shown["review"].is_null()))
                    {
                        shown_at = Some(answer.finished_ms);
                        break;
                    }
                    tokio::time::sleep(Duration::from_secs(2)).await;
                }
                (device, shown_at)
            });
        }
        while let Some(joined) = tasks.join_next().await {
            let Ok((device, shown_at)) = joined else {
                continue;
            };
            let sample = LatencySample {
                kind: "approval".to_owned(),
                probe: probe.key.clone(),
                endpoint_mode: Self::endpoint_mode(exec, &device),
                device,
                from_at: approved_at,
                shown_at,
                before: None,
            };
            self.record(&space.id, |record| record.samples.push(sample));
        }
    }

    /// The late mask probes this Space sent and never edited, as every
    /// online member device shows them before the change; a text that
    /// already masks the late word is a finding. Answers `(device, probe,
    /// expected text after)` for the re-mask reads.
    async fn read_before_remask(
        &self,
        exec: &Exec,
        moderation: &PlanModeration,
        space: &PlanSpace,
        space_id: &str,
    ) -> Vec<(String, String, String, String)> {
        let probes: Vec<ProbeRecord> = lock(&self.records)
            .get(&space.id)
            .map(|record| {
                record
                    .probes
                    .values()
                    .filter(|probe| {
                        probe.kind == "late_mask" && probe.outcome == "sent" && probe.edit.is_none()
                    })
                    .cloned()
                    .collect()
            })
            .unwrap_or_default();
        if probes.is_empty() {
            return Vec::new();
        }
        let markers: Vec<String> = probes.iter().map(|probe| probe.marker.clone()).collect();
        let mut pending = Vec::new();
        for (account, device) in Self::member_devices(exec, space, &[]) {
            let Some((read, _)) = Self::find_on(exec, &device, space_id, &markers).await else {
                continue;
            };
            for probe in &probes {
                let Some(shown) = read["found"][&probe.marker]
                    .as_array()
                    .and_then(|list| list.first())
                else {
                    continue;
                };
                let text = shown["text"].as_str().unwrap_or_default().to_owned();
                let before = masked_text(&probe.marker, &probe.segments, &["mask", "preset"]);
                let after = masked_text(&probe.marker, &probe.segments, &MASK_CLASSES);
                if text != before && text == after {
                    self.find(
                        "mod_false_mask",
                        &device,
                        &account,
                        &format!("{} ({})", probe.key, probe.nonce),
                        format!(
                            "shows {} masked before the entry was added ({}): {text:?}",
                            plan::LATE_MASK_WORD,
                            moderation.space
                        ),
                    );
                }
                pending.push((device.clone(), probe.key.clone(), text, after));
            }
        }
        pending
    }

    /// After the late mask entry: each device read every 2 s until every
    /// late mask probe it showed shows masked again.
    async fn poll_remask(
        &self,
        exec: &Exec,
        moderation: &PlanModeration,
        space_id: &str,
        pending: Vec<(String, String, String, String)>,
        from_at: u64,
    ) {
        let until = Instant::now() + Duration::from_secs(self.config.moderation.poll_s);
        let markers: BTreeMap<String, String> = lock(&self.records)
            .get(&moderation.space)
            .map(|record| {
                record
                    .probes
                    .values()
                    .map(|probe| (probe.key.clone(), probe.marker.clone()))
                    .collect()
            })
            .unwrap_or_default();
        let mut by_device: BTreeMap<String, Vec<(String, String, String)>> = BTreeMap::new();
        for (device, probe, before, after) in pending {
            by_device
                .entry(device)
                .or_default()
                .push((probe, before, after));
        }
        let mut tasks = tokio::task::JoinSet::new();
        for (device, wanted) in by_device {
            let fleet = Arc::clone(&exec.fleet);
            let timeout = exec.command_timeout();
            let space_id = space_id.to_owned();
            let markers = markers.clone();
            tasks.spawn(async move {
                let mut shown: BTreeMap<String, u64> = BTreeMap::new();
                let wanted_markers: Vec<String> = wanted
                    .iter()
                    .filter_map(|(probe, _, _)| markers.get(probe).cloned())
                    .collect();
                while Instant::now() < until && shown.len() < wanted.len() {
                    if let Some(slot) = fleet.slot(&device)
                        && slot.is_online()
                        && let Ok(answer) = fleet
                            .call(
                                &slot,
                                "mod_find",
                                json!({ "spaceId": space_id, "markers": wanted_markers }),
                                timeout,
                            )
                            .await
                    {
                        for (probe, _, after) in &wanted {
                            let Some(marker) = markers.get(probe) else {
                                continue;
                            };
                            let masked = answer.result["found"][marker]
                                .as_array()
                                .and_then(|list| list.first())
                                .is_some_and(|message| message["text"] == after.as_str());
                            if masked {
                                shown.entry(probe.clone()).or_insert(answer.finished_ms);
                            }
                        }
                    }
                    tokio::time::sleep(Duration::from_secs(2)).await;
                }
                (device, wanted, shown)
            });
        }
        while let Some(joined) = tasks.join_next().await {
            let Ok((device, wanted, shown)) = joined else {
                continue;
            };
            let endpoint_mode = Self::endpoint_mode(exec, &device);
            for (probe, before, _) in wanted {
                let sample = LatencySample {
                    kind: "remask".to_owned(),
                    shown_at: shown.get(&probe).copied(),
                    probe,
                    device: device.clone(),
                    endpoint_mode: endpoint_mode.clone(),
                    from_at,
                    before: Some(before),
                };
                self.record(&moderation.space, |record| record.samples.push(sample));
            }
        }
    }
}

/// The strings of a JSON array.
fn strings(value: &Value) -> Vec<String> {
    value
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .map(str::to_owned)
        .collect()
}

/// The text `segments` show after `marker` with the segments of `classes`
/// masked (`***`).
#[must_use]
pub fn masked_text(marker: &str, segments: &[PlanSegment], classes: &[&str]) -> String {
    let mut out = marker.to_owned();
    for segment in segments {
        out.push(' ');
        if classes.contains(&segment.class.as_str()) {
            out.push_str("***");
        } else {
            out.push_str(&segment.text);
        }
    }
    out
}
