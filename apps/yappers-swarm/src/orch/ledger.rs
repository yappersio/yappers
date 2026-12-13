//! The ground truth: what the orchestrator actually did and when (ids the
//! app gave, which device acted, send times, delivery paths, join times,
//! failures), what each bot reported seeing first, and what happened to the
//! processes. The verification computes every expectation from this, never
//! from the plan alone.

use std::{
    collections::{BTreeMap, BTreeSet},
    io::Write,
    path::Path,
    sync::{Arc, Mutex, PoisonError},
};

use serde::Serialize;
use serde_json::Value;

use super::procs::FleetEvent;
use crate::now_ms;

#[derive(Clone, Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DeviceRecord {
    pub account: String,
    pub device_id: Option<String>,
    /// Process lifetimes: `(ready, ended)`.
    pub online: Vec<(u64, Option<u64>)>,
    pub starts: u32,
    pub first_ready_ms: Option<u64>,
    /// The transport its app runs, when the scenario chooses per device.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub endpoint_mode: Option<String>,
}

#[derive(Clone, Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AccountRecord {
    pub account_id: Option<String>,
    pub display_name: String,
    pub created_at: Option<u64>,
}

#[derive(Clone, Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FriendRecord {
    pub plan_id: String,
    pub requester: String,
    pub target: String,
    pub method: String,
    /// `befriend`, `decline` or `refriend`.
    pub purpose: String,
    pub code_at: Option<u64>,
    pub requested_at: Option<u64>,
    pub delivery_path: Option<String>,
    pub arrived_at: Option<u64>,
    pub arrived_on: Option<String>,
    pub decided_at: Option<u64>,
    /// `accepted`, `declined` or `failed`.
    pub outcome: String,
    pub error: Option<String>,
}

#[derive(Clone, Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MemberRecord {
    pub account: String,
    pub via: String,
    pub started_at: Option<u64>,
    pub joined_at: Option<u64>,
    pub membership_operation_id: Option<String>,
    pub history: BTreeMap<String, super::history::ChannelHistory>,
    pub approval_requested: bool,
    pub queued: bool,
    pub error: Option<String>,
}

#[derive(Clone, Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SpaceRecord {
    pub plan_id: String,
    pub owner: String,
    pub space_id: Option<String>,
    pub created_at: Option<u64>,
    /// Text channel ids in plan order (`general-chat`, then the extras).
    pub channels: Vec<Option<String>>,
    pub history: String,
    pub join_policy: String,
    pub history_set: bool,
    pub members: BTreeMap<String, MemberRecord>,
    /// `(role id, target account, assigned at)`.
    pub roles: Vec<(String, String, u64)>,
    pub removed: BTreeMap<String, (String, u64)>,
    /// Files of an author that members opened just before the author left
    /// or was kicked, as people who saw them would hold them.
    pub prefetched: Vec<PrefetchRecord>,
    /// Voice channel ids by name.
    pub voice_channels: BTreeMap<String, String>,
    /// Text channels the owner created during the activity window.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub created_channels: Vec<CreatedChannel>,
    pub error: Option<String>,
}

/// A text channel created during the activity window (`--chaos`).
#[derive(Clone, Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CreatedChannel {
    pub name: String,
    pub channel_id: String,
    /// When the owner's device answered.
    pub at: u64,
}

/// One member device's fetch of a removed author's file, made just before
/// the removal.
#[derive(Clone, Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PrefetchRecord {
    pub author: String,
    pub account: String,
    pub device: String,
    pub item: String,
    pub file: String,
    pub at: u64,
    /// Fetched, exported and hashed to what was sent.
    pub ok: bool,
    pub error: Option<String>,
}

#[derive(Clone, Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FileRecord {
    pub name: String,
    pub size: u64,
    pub sha256: String,
}

/// A change to an item: an edit, a delete, a reaction or a pin.
#[derive(Clone, Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ChangeRecord {
    pub kind: String,
    pub by: String,
    pub device: Option<String>,
    pub at: Option<u64>,
    pub done_at: Option<u64>,
    /// `ok`, `failed` or `ambiguous` (no answer: it may or may not have
    /// happened).
    pub outcome: String,
    pub error: Option<String>,
    pub emoji: Option<String>,
    /// Latest explicit reaction state; legacy additions omit it.
    pub present: Option<bool>,
    pub nonce: Option<String>,
    pub text: Option<String>,
}

#[derive(Clone, Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ItemRecord {
    pub key: String,
    pub nonce: String,
    /// `dm` or `space`.
    pub kind: String,
    pub from: String,
    pub device: Option<String>,
    pub to: Option<String>,
    pub space: Option<String>,
    pub channel: Option<String>,
    pub text: String,
    pub files: Vec<FileRecord>,
    pub sent_at: Option<u64>,
    /// The admitted create's signed time; `sent_at` is the action's wall time.
    pub created_at_ms: Option<u64>,
    pub done_at: Option<u64>,
    /// `ok`, `failed`, `skipped`, `ambiguous` or `expected_refusal`.
    pub outcome: String,
    pub error: Option<String>,
    pub delivery_path: Option<String>,
    pub attempts: u32,
    /// Not checked either way (sent while its pair was blocked).
    pub uncertain: bool,
    /// Must not show on the recipient's devices (the block probe).
    pub forbidden_for_recipient: bool,
    /// How long the sender waited for one of its devices to show the friend
    /// (or the Space) the send needs, and whether its preferred device did.
    pub qualify_wait_ms: Option<u64>,
    pub note: Option<String>,
    pub changes: Vec<ChangeRecord>,
}

#[derive(Clone, Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ActionRecord {
    pub kind: String,
    pub key: String,
    pub device: Option<String>,
    pub started_at: u64,
    pub finished_at: u64,
    pub attempts: u32,
    pub ok: bool,
    pub error: Option<String>,
    pub detail: Option<String>,
    /// Codes of the attempts that failed before the last.
    pub retried: Vec<String>,
    /// A refusal here is an expected outcome, not a failure.
    pub optional: bool,
}

#[derive(Clone, Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ChurnRecord {
    pub device: String,
    pub mode: String,
    pub planned_at_ms: u64,
    pub down_at: Option<u64>,
    pub restart_at: Option<u64>,
    pub ready_at: Option<u64>,
    pub skipped: Option<String>,
}

#[derive(Clone, Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProcessIncident {
    pub device: String,
    /// `crash` (unexpected exit), `panic`, `startup_failed`, `hung`.
    pub kind: String,
    pub at: u64,
    pub detail: String,
}

#[derive(Clone, Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PairingRecord {
    pub account: String,
    pub device: String,
    pub started_at: u64,
    pub ready_at: Option<u64>,
    pub error: Option<String>,
}

/// One device's stay in one voice channel: a join (or a switch into the
/// channel) to a leave (or a switch out of it, or the end).
#[derive(Clone, Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct VoiceSegment {
    pub session: String,
    /// `speaker` or `listener`.
    pub role: String,
    pub account: String,
    pub device: String,
    pub device_id: Option<String>,
    pub space: String,
    pub channel: String,
    pub channel_id: Option<String>,
    pub join_started_at: u64,
    pub joined_at: Option<u64>,
    pub join_error: Option<String>,
    /// Entered by moving from the other channel.
    pub by_switch: bool,
    /// How long the device took to list the Space as joined before the join
    /// (None: it still did not after two minutes; a person could not have
    /// joined from it). Zero for switches.
    pub space_listed_after_ms: Option<u64>,
    pub left_at: Option<u64>,
    pub leave_error: Option<String>,
    /// `leave`, `switch`, or `open` while still in.
    pub ended_by: String,
    /// `(at, muted)` changes that went through.
    pub flags: Vec<(u64, bool)>,
}

/// What one member device listed as a voice channel's participants.
#[derive(Clone, Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct VoiceCensus {
    pub at: u64,
    pub observer: String,
    pub space: String,
    pub channel: String,
    /// Participant device ids.
    pub devices: Vec<String>,
    /// This observer's voice link to each participant device:
    /// `connected:direct`, `connected:relayed`, `dialing`, ...
    pub links: BTreeMap<String, String>,
    pub error: Option<String>,
}

/// How long one device took to show a change made elsewhere: its account's
/// new device (`device_list`), a friendship accepted on another device or by
/// the other account (`friend_accept`), a Space joined on a sibling device
/// (`space_join`).
#[derive(Clone, Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PropagationRecord {
    pub kind: String,
    /// `sibling` (another device of the acting account) or `peer` (a device
    /// of the other account).
    pub path: String,
    pub device: String,
    pub subject: String,
    pub from_at: u64,
    pub shown_at: Option<u64>,
}

#[derive(Clone, Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BlockRecord {
    pub blocker: String,
    pub blocked: String,
    pub blocked_at: Option<u64>,
    pub unblocked_at: Option<u64>,
    pub refriended_at: Option<u64>,
    pub error: Option<String>,
}

/// One coverage rank's terminal outcome. A skip is explicitly not a pass.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "outcome", rename_all = "camelCase")]
pub enum CoverageOutcome {
    Passed,
    Failed { reason: String },
    Skipped { reason: String },
}

#[derive(Clone, Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Ledger {
    pub coverage: BTreeMap<u8, CoverageOutcome>,
    pub started_at: u64,
    /// A life run keeps its own friend, device, block and membership ledger;
    /// the fixed verifier leaves those to the life oracle.
    #[serde(default)]
    pub life: bool,
    /// Life-mode expected app device ids per plan account (spares omitted
    /// unless paired), and the expected accepted friends as app ids.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub life_devices: BTreeMap<String, BTreeSet<String>>,
    /// A run that lets a person join (`--share-links` or `--friend-code`)
    /// ignores account ids the swarm did not create in its convergence
    /// checks; they are listed as outside members.
    #[serde(default)]
    pub allow_outside_accounts: bool,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub life_friends: BTreeMap<String, BTreeSet<String>>,
    /// Planned spare plan-device ids that never paired.
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub life_unpaired: BTreeSet<String>,
    /// Plan devices removed from their account during the run.
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub life_removed_devices: BTreeSet<String>,
    /// App device ids left half-registered by a failed spare pairing.
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub life_ignored_device_ids: BTreeSet<String>,
    pub phases: Vec<(String, u64, Option<u64>)>,
    pub activity_start: Option<u64>,
    pub devices: BTreeMap<String, DeviceRecord>,
    pub accounts: BTreeMap<String, AccountRecord>,
    pub pairings: Vec<PairingRecord>,
    pub friends: Vec<FriendRecord>,
    pub block: Option<BlockRecord>,
    pub spaces: BTreeMap<String, SpaceRecord>,
    pub items: BTreeMap<String, ItemRecord>,
    pub actions: Vec<ActionRecord>,
    pub churn: Vec<ChurnRecord>,
    pub incidents: Vec<ProcessIncident>,
    pub propagation: Vec<PropagationRecord>,
    pub voice: Vec<VoiceSegment>,
    pub voice_census: Vec<VoiceCensus>,
    /// `(device, nonce)` -> first seen (ms), from the bots' `seen` events
    /// (written to `seen.json`).
    #[serde(skip)]
    pub seen: BTreeMap<(String, String), u64>,
    pub seen_events: u64,
    /// Seen events by how the bot came to reread: `event` or `poll`.
    pub seen_via: BTreeMap<String, u64>,
}

impl Ledger {
    /// The plan device of an app device id.
    #[must_use]
    pub fn device_ids_of(&self, account: &str) -> BTreeSet<String> {
        self.devices
            .values()
            .filter(|device| device.account == account)
            .filter_map(|device| device.device_id.clone())
            .collect()
    }

    #[must_use]
    pub fn account_id(&self, account: &str) -> Option<String> {
        self.accounts
            .get(account)
            .and_then(|record| record.account_id.clone())
    }

    /// Whether `account_id` is one of the accounts the swarm created.
    #[must_use]
    pub fn knows_account(&self, account_id: &str) -> bool {
        self.accounts
            .values()
            .any(|record| record.account_id.as_deref() == Some(account_id))
    }

    /// Every account id the swarm created so far.
    #[must_use]
    pub fn known_account_ids(&self) -> BTreeSet<String> {
        self.accounts
            .values()
            .filter_map(|record| record.account_id.clone())
            .collect()
    }

    /// Whether `device`'s process was ready at `at`.
    #[must_use]
    pub fn online_at(&self, device: &str, at: u64) -> bool {
        self.devices.get(device).is_some_and(|record| {
            record
                .online
                .iter()
                .any(|(start, end)| *start <= at && end.is_none_or(|end| at <= end))
        })
    }

    /// Whether one process lifetime of `device` covers `from` through `until` (through now when
    /// `until` is `None`).
    #[must_use]
    pub fn online_throughout(&self, device: &str, from: u64, until: Option<u64>) -> bool {
        self.devices.get(device).is_some_and(|record| {
            record.online.iter().any(|(start, end)| {
                *start <= from
                    && match (end, until) {
                        (None, _) => true,
                        (Some(end), Some(until)) => until <= *end,
                        (Some(_), None) => false,
                    }
            })
        })
    }

    pub fn begin_phase(&mut self, name: &str) {
        let now = now_ms();
        if let Some(last) = self.phases.last_mut()
            && last.2.is_none()
        {
            last.2 = Some(now);
        }
        self.phases.push((name.to_owned(), now, None));
    }

    pub fn end_phases(&mut self) {
        if let Some(last) = self.phases.last_mut()
            && last.2.is_none()
        {
            last.2 = Some(now_ms());
        }
    }
}

pub type SharedLedger = Arc<Mutex<Ledger>>;

pub fn lock(ledger: &SharedLedger) -> std::sync::MutexGuard<'_, Ledger> {
    ledger.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Applies the fleet's events to the ledger until the fleet is gone.
pub fn spawn_recorder(
    ledger: SharedLedger,
    mut events: tokio::sync::mpsc::UnboundedReceiver<FleetEvent>,
    log: EventLog,
) {
    tokio::spawn(async move {
        while let Some(event) = events.recv().await {
            let mut ledger = lock(&ledger);
            match event {
                FleetEvent::Seen {
                    device,
                    nonce,
                    at,
                    via,
                } => {
                    ledger.seen_events += 1;
                    *ledger.seen_via.entry(via).or_default() += 1;
                    let slot = ledger.seen.entry((device, nonce)).or_insert(at);
                    if at < *slot {
                        *slot = at;
                    }
                }
                FleetEvent::Ready {
                    device,
                    at,
                    info,
                    generation,
                } => {
                    let mut line = serde_json::json!({
                        "at": at, "event": "ready", "device": device, "generation": generation,
                        "network": info["network"], "accountState": info["accountState"],
                    });
                    if let Some(mode) = info["endpointMode"].as_str() {
                        line["endpointMode"] = serde_json::json!(mode);
                    }
                    log.write(&line);
                    if let Some(record) = ledger.devices.get_mut(&device) {
                        record.online.push((at, None));
                        record.starts += 1;
                        record.first_ready_ms.get_or_insert(at);
                        if let Some(id) = info["deviceId"].as_str() {
                            record.device_id = Some(id.to_owned());
                        }
                    }
                }
                FleetEvent::Fatal { device, at, error } => {
                    log.write(&serde_json::json!({ "at": at, "event": "fatal", "device": device, "error": error }));
                    ledger.incidents.push(ProcessIncident {
                        device,
                        kind: "startup_failed".to_owned(),
                        at,
                        detail: error,
                    });
                }
                FleetEvent::Panic {
                    device,
                    at,
                    cmd,
                    message,
                } => {
                    log.write(&serde_json::json!({ "at": at, "event": "panic", "device": device, "cmd": cmd, "message": message }));
                    ledger.incidents.push(ProcessIncident {
                        device,
                        kind: "panic".to_owned(),
                        at,
                        detail: format!("in `{cmd}`: {message}"),
                    });
                }
                FleetEvent::Exited {
                    device,
                    at,
                    code,
                    expected,
                    generation,
                } => {
                    log.write(&serde_json::json!({
                        "at": at, "event": "exited", "device": device, "generation": generation,
                        "code": code, "expected": expected,
                    }));
                    if let Some(record) = ledger.devices.get_mut(&device)
                        && let Some(last) = record.online.last_mut()
                        && last.1.is_none()
                    {
                        last.1 = Some(at);
                    }
                    if !expected {
                        ledger.incidents.push(ProcessIncident {
                            device,
                            kind: "crash".to_owned(),
                            at,
                            detail: format!("exit code {code:?}"),
                        });
                    }
                }
            }
        }
    });
}

/// `events.jsonl`: every action and process event as it happens.
#[derive(Clone)]
pub struct EventLog {
    file: Arc<Mutex<std::fs::File>>,
}

impl EventLog {
    pub fn create(path: &Path) -> std::io::Result<Self> {
        Ok(Self {
            file: Arc::new(Mutex::new(std::fs::File::create(path)?)),
        })
    }

    pub fn write(&self, value: &Value) {
        let Ok(mut line) = serde_json::to_string(value) else {
            return;
        };
        line.push('\n');
        let mut file = self.file.lock().unwrap_or_else(PoisonError::into_inner);
        let _ = file.write_all(line.as_bytes());
    }
}
