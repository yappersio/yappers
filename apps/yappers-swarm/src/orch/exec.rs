//! Drives the plan against the bots: accounts and pairing, the friend graph,
//! Spaces and their joins, then the timed activity window (DMs, channel
//! traffic, edits, deletes, reactions, pins, late friendships and joins, a
//! role change, a kick, a leave, the block and unblock, churn). Every action
//! goes to an online device of the acting account, is retried the way a
//! person would retry (never a send whose outcome is unknown), and lands in
//! the ledger with what the app answered.

use std::{
    collections::{BTreeSet, HashMap},
    sync::{Arc, Mutex, OnceLock, PoisonError, Weak},
    time::Duration,
};

use serde_json::{Value, json};
use tokio::{sync::Semaphore, time::Instant};

use super::{
    ledger::{
        self, AccountRecord, ActionRecord, BlockRecord, ChangeRecord, ChurnRecord, CreatedChannel,
        EventLog, FileRecord, FriendRecord, ItemRecord, MemberRecord, PairingRecord,
        PrefetchRecord, ProcessIncident, PropagationRecord, SharedLedger, SpaceRecord, VoiceCensus,
        VoiceSegment,
    },
    plan::{
        Plan, PlanAccount, PlanBlock, PlanChurn, PlanDm, PlanEdit, PlanFile, PlanFriendship,
        PlanMember, PlanReaction, PlanSpace, PlanSpaceMsg, PlanVoice, PlanVoiceSession,
        PlanVoiceSpeaker,
    },
    procs::{Answer, BotSlot, CallError, Fleet},
};
use crate::{config::Config, now_ms, prng::Rng, share_links::ShareLinks};

/// Files of a departing author that members open before it leaves or is
/// kicked ([`Exec::prefetch_before_removal`]), and how many members do.
const PREFETCH_FILES: usize = 3;
const PREFETCH_MEMBERS: usize = 2;

/// One file a member opens before its author leaves or is kicked.
struct PrefetchFile {
    nonce: String,
    channel: String,
    file: String,
    sha256: String,
}

/// How an action may be retried.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Retry {
    /// One attempt; only a bot that was offline before anything was sent is
    /// waited for.
    Never,
    /// One attempt whose refusal is an expected outcome (a member without
    /// `invite` asked first, the blocked account's probe): a failure is
    /// recorded but does not count as a failed action.
    Optional,
    /// A send: retried only when the app refused it before sending, or the
    /// bot was offline; never after a timeout or a crash mid-call, whose
    /// outcome is unknown.
    Safe,
    /// Idempotent or harmless to repeat: retried on everything but a
    /// permanent refusal, within the retry budget.
    Always,
    /// One same-code retry, only for an unavailable pairing approval.
    Pairing,
}

fn pairing_retry(attempts: u32, code: &str, remaining: Duration) -> bool {
    attempts == 1 && code == "pairing_unavailable" && remaining > Duration::from_secs(1)
}

/// The two session ids of a live T49 comparison, once both devices show the same words.
fn comparison_sessions(joiner: &Value, approver: &Value) -> Option<(String, String)> {
    let pairing = &joiner["account"]["pairing"];
    let approval = &approver["account"]["pairingApproval"];
    if pairing["state"] != "comparing" || approval.is_null() || !words_agree(pairing, approval) {
        return None;
    }
    let joiner_session = pairing["session_id"]
        .as_str()
        .or_else(|| pairing["sessionId"].as_str())?;
    let approver_session = approval["sessionId"]
        .as_str()
        .or_else(|| approval["session_id"].as_str())?;
    Some((joiner_session.to_owned(), approver_session.to_owned()))
}

/// Whether the approver shows the joiner's words: the same four to read, or, in a picker
/// (HUNT-pairing-1), seven candidates that hold each of them.
pub(super) fn words_agree(pairing: &Value, approval: &Value) -> bool {
    if !approval["words"].is_null() {
        return pairing["words"] == approval["words"];
    }
    let (Some(words), Some(candidates)) = (
        pairing["words"].as_array(),
        approval["candidates"].as_array(),
    ) else {
        return false;
    };
    let mut left = candidates.clone();
    words.iter().all(|word| {
        left.iter()
            .position(|candidate| candidate == word)
            .map(|index| left.remove(index))
            .is_some()
    })
}

#[cfg(test)]
#[test]
fn pairing_retry_is_one_narrow_retry_inside_the_remaining_bound() {
    let remaining = Duration::from_secs(10);
    assert!(pairing_retry(1, "pairing_unavailable", remaining));
    assert!(!pairing_retry(2, "pairing_unavailable", remaining));
    for code in [
        "pairing_device_limit",
        "pairing_approval_failed",
        "timeout",
        "offline",
    ] {
        assert!(!pairing_retry(1, code, remaining));
    }
    for remaining in [Duration::ZERO, Duration::from_secs(1)] {
        assert!(!pairing_retry(1, "pairing_unavailable", remaining));
    }
    let disabled = Config::load(true, Some(json!({ "pairing_approval_retry": false }))).unwrap();
    assert!(!disabled.pairing_approval_retry);
    assert!(Config::default().pairing_approval_retry);
}

/// One target during initial setup. Publishing a short or permanent code
/// uses the same account's public record lane. Serialize those publications
/// before starting their command clocks and share a successful result.
#[derive(Default)]
struct SetupCodes(tokio::sync::Mutex<HashMap<String, (String, u64)>>);

impl SetupCodes {
    async fn get(
        &self,
        kind: &str,
        publish: impl std::future::Future<Output = Result<(String, u64), String>>,
    ) -> Result<(String, u64), String> {
        if !matches!(kind, "short" | "permanent") {
            return publish.await;
        }
        let mut codes = self.0.lock().await;
        if let Some(published) = codes.get(kind) {
            return Ok(published.clone());
        }
        let published = publish.await?;
        codes.insert(kind.to_owned(), published.clone());
        Ok(published)
    }
}

#[cfg(test)]
#[tokio::test]
async fn setup_friends_share_one_successful_publication_per_target_and_method() {
    let codes = SetupCodes::default();
    let (first, second) = tokio::join!(
        codes.get("short", async { Ok(("one".into(), 10)) }),
        codes.get("short", async { Ok(("two".into(), 11)) }),
    );
    assert_eq!(first.unwrap(), second.unwrap());
    assert!(
        codes
            .get("permanent", async { Err("timeout".into()) })
            .await
            .is_err()
    );
    let other = codes
        .get("permanent", async { Ok(("long".into(), 12)) })
        .await
        .unwrap();
    assert_eq!(other.0, "long");
    let later = SetupCodes::default()
        .get("short", async { Ok(("fresh".into(), 13)) })
        .await
        .unwrap();
    assert_eq!(later.0, "fresh");
}

#[cfg(test)]
#[test]
fn friend_codes_are_recognized_by_their_prefix() {
    assert_eq!(friend_code_kind("YAPPERS:ABC"), "permanent");
    assert_eq!(friend_code_kind("hubfriend1:ABC"), "invite");
    assert_eq!(friend_code_kind("7KQ2M9"), "short");
}

#[cfg(test)]
#[test]
fn pairing_words_sessions_read_both_snapshot_shapes_and_need_equal_words() {
    let joiner = json!({
        "account": {
            "state": "uninitialized",
            "pairing": {
                "state": "comparing",
                "session_id": "joiner-session",
                "words": ["one", "two", "three", "four"],
            },
        },
    });
    let approver = json!({
        "account": {
            "state": "ready",
            "pairingApproval": {
                "sessionId": "approver-session",
                "words": ["one", "two", "three", "four"],
            },
        },
    });
    assert_eq!(
        comparison_sessions(&joiner, &approver),
        Some(("joiner-session".to_owned(), "approver-session".to_owned()))
    );
    let other_words = json!({
        "account": {
            "state": "ready",
            "pairingApproval": {
                "sessionId": "approver-session",
                "words": ["one", "two", "three", "five"],
            },
        },
    });
    assert_eq!(comparison_sessions(&joiner, &other_words), None);
    let not_comparing = json!({
        "account": {"state": "uninitialized", "pairing": {"state": "waiting"}},
    });
    assert_eq!(comparison_sessions(&not_comparing, &approver), None);
}

pub struct Act<'a> {
    pub kind: &'a str,
    pub key: &'a str,
    pub account: &'a str,
    pub pref: u32,
    /// A specific device instead of any device of `account`.
    pub device: Option<&'a str>,
    pub cmd: &'a str,
    pub args: Value,
    pub timeout: Duration,
    pub retry: Retry,
}

/// What an action ended with.
pub struct Done {
    pub device: String,
    pub answer: Answer,
    pub attempts: u32,
}

pub struct Failed {
    pub error: CallError,
    pub attempts: u32,
    /// The outcome is unknown (timeout or crash mid-call).
    pub ambiguous: bool,
    pub device: Option<String>,
}

#[cfg(test)]
#[test]
fn a_swarm_join_never_retries_a_permanent_refusal() {
    for cmd in ["redeem_invite", "redeem_join_link"] {
        assert!(retry_action(cmd, "scoped_network_unavailable"));
        assert!(retry_action(cmd, "scoped_join_requests_full"));
        for code in [
            "scoped_rejected",
            "join_link_unavailable",
            "scoped_space_full",
            "timeout",
        ] {
            assert!(!retry_action(cmd, code));
        }
    }
}

fn retry_action(cmd: &str, code: &str) -> bool {
    if matches!(cmd, "redeem_invite" | "redeem_join_link") {
        // A lost answer may already have committed a membership. Only
        // repeat when the host identified a temporary failure.
        return matches!(
            code,
            "bot_offline"
                | "scoped_network_unavailable"
                | "scoped_join_requests_full"
                | "scoped_action_changed"
        );
    }
    !permanent(code)
}

fn permanent(code: &str) -> bool {
    matches!(
        code,
        "bad_args"
            | "unknown_command"
            | "code_wrong_kind"
            | "code_resolved_to_other_account"
            | "not_own_message"
            | "account_exists"
            | "panic"
            | "contact_not_blocked"
            | "contact_not_friend"
            | "friend_limit_reached"
            | "packet_payload_too_large"
            | "scoped_invalid_input"
            | "pairing_device_limit"
            | "held_revision_changed"
    ) || code.starts_with("invalid_")
        || code.ends_with("_too_long")
}

fn transient_before_send(code: &str) -> bool {
    code.contains("network_unavailable")
        || code.contains("unreachable")
        || code.contains("device_unlock")
        // A joiner's pairing endpoint had no home relay in time; a new start
        // binds a new one (chaos run 2026-10-14).
        || code == "pairing_network_not_ready"
        || code == "state_unavailable"
        || code == "bot_offline"
        || code == "scoped_not_member"
        || code == "scoped_action_changed"
        || code == "scoped_send_paced"
        || code == "scoped_storage_unavailable"
}

/// The hash and size a typed payload has once sent, made again from its seed.
fn typed_file_hash(kind: &str, seed: u64, size: u64) -> Option<(String, u64)> {
    let path = std::env::temp_dir().join(format!(
        "yappers-swarm-typed-{}-{seed}-{size}.{}",
        std::process::id(),
        crate::files::kinds::extension(kind)
    ));
    let written = crate::files::kinds::write_kind(&path, kind, seed, size).ok();
    let _ = std::fs::remove_file(&path);
    written.map(|written| (written.sha256, written.size))
}

/// Which friend-code kind `--friend-code` names: the permanent `YAPPERS:`
/// code, the long `hubfriend1:` invite, else a short code.
fn friend_code_kind(code: &str) -> &'static str {
    if code.starts_with(hub_core::friend_code::PERMANENT_CODE_PREFIX) {
        "permanent"
    } else if code.starts_with(hub_core::friend_invite::FRIEND_INVITE_PREFIX) {
        "invite"
    } else {
        "short"
    }
}

pub struct Exec {
    pub config: Config,
    pub plan: Plan,
    pub fleet: Arc<Fleet>,
    pub ledger: SharedLedger,
    pub log: EventLog,
    slots: Semaphore,
    t0: OnceLock<Instant>,
    join_links: tokio::sync::Mutex<HashMap<(String, bool), (String, String)>>,
    /// The `--share-links` file, when the operator wants to join the run.
    share_links: OnceLock<ShareLinks>,
    /// The `--friend-code` the setup bots request.
    friend_code: OnceLock<String>,
    /// The plan accounts that requested the `--friend-code` (the busy Space's
    /// owner hooks DM and call the operator from them).
    friend_code_accounts: Mutex<Vec<String>>,
    /// The accounts that may make the operator's friends (the busy Space's
    /// owner hooks); every account when empty.
    friend_code_candidates: Mutex<Vec<String>>,
    me: Weak<Exec>,
    probes: Mutex<Vec<tokio::task::JoinHandle<()>>>,
}

/// What a propagation probe waits for a device to show.
#[derive(Clone, Debug)]
enum Shows {
    Devices(BTreeSet<String>),
    Friend(String),
    Space(String),
}

impl Exec {
    pub fn new(
        config: Config,
        plan: Plan,
        fleet: Arc<Fleet>,
        ledger: SharedLedger,
        log: EventLog,
    ) -> Arc<Self> {
        {
            let mut ledger = ledger::lock(&ledger);
            ledger.life = config.life.enabled;
            for device in &plan.devices {
                let record = ledger.devices.entry(device.id.clone()).or_default();
                record.account.clone_from(&device.account);
                record.endpoint_mode.clone_from(&device.endpoint_mode);
            }
            for account in &plan.accounts {
                ledger.accounts.insert(
                    account.id.clone(),
                    AccountRecord {
                        display_name: account.display_name.clone(),
                        ..AccountRecord::default()
                    },
                );
            }
            for space in &plan.spaces {
                ledger.spaces.insert(
                    space.id.clone(),
                    SpaceRecord {
                        plan_id: space.id.clone(),
                        owner: space.owner.clone(),
                        history: space.history.clone(),
                        join_policy: space.join_policy.clone(),
                        channels: vec![None; space.text_channel_count()],
                        ..SpaceRecord::default()
                    },
                );
            }
        }
        let permits = usize::try_from(config.activity.max_concurrent_actions.max(1)).unwrap_or(8);
        Arc::new_cyclic(|me| Self {
            config,
            plan,
            fleet,
            ledger,
            log,
            slots: Semaphore::new(permits),
            t0: OnceLock::new(),
            join_links: tokio::sync::Mutex::new(HashMap::new()),
            share_links: OnceLock::new(),
            friend_code: OnceLock::new(),
            friend_code_accounts: Mutex::new(Vec::new()),
            friend_code_candidates: Mutex::new(Vec::new()),
            me: me.clone(),
            probes: Mutex::new(Vec::new()),
        })
    }

    /// Turns on `--share-links` for this run.
    pub fn install_share_links(&self, links: ShareLinks) {
        let _ = self.share_links.set(links);
    }

    /// Turns on `--friend-code` for this run.
    pub fn install_friend_code(&self, code: String) {
        let _ = self.friend_code.set(code);
    }

    /// Limits the `--friend-code` requesters to `accounts`.
    pub fn set_friend_code_candidates(&self, accounts: Vec<String>) {
        *self
            .friend_code_candidates
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = accounts;
    }

    /// Accounts that befriended a person outside the plan (the observer), so
    /// the busy Space's owner hooks DM and call that person too.
    pub(super) fn add_friend_code_accounts(&self, accounts: &[String]) {
        let mut known = self
            .friend_code_accounts
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        for account in accounts {
            if !known.contains(account) {
                known.push(account.clone());
            }
        }
    }

    /// The accounts that requested the `--friend-code`.
    #[must_use]
    pub fn friend_code_accounts(&self) -> Vec<String> {
        self.friend_code_accounts
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    #[must_use]
    pub fn share_links_enabled(&self) -> bool {
        self.share_links.get().is_some()
    }

    /// Watches `devices` until each shows `shows` (every 2 s, up to 10
    /// minutes) and records when, measured from `from_at`.
    fn probe(
        &self,
        kind: &str,
        path: &str,
        devices: Vec<String>,
        subject: &str,
        from_at: u64,
        shows: Shows,
    ) {
        let Some(exec) = self.me.upgrade() else {
            return;
        };
        for device in devices {
            let exec = Arc::clone(&exec);
            let kind = kind.to_owned();
            let path = path.to_owned();
            let subject = subject.to_owned();
            let shows = shows.clone();
            let handle = tokio::spawn(async move {
                let deadline = Instant::now() + Duration::from_secs(600);
                let mut shown_at = None;
                while Instant::now() < deadline {
                    if let Some(slot) = exec.fleet.slot(&device)
                        && slot.is_online()
                    {
                        let (cmd, args) = match &shows {
                            Shows::Devices(_) => ("info", json!({})),
                            Shows::Friend(_) => ("contacts", json!({})),
                            Shows::Space(_) => ("spaces", json!({})),
                        };
                        if let Ok(answer) = exec
                            .fleet
                            .call(&slot, cmd, args, Duration::from_secs(30))
                            .await
                        {
                            let shown = match &shows {
                                Shows::Devices(expected) => {
                                    let listed: BTreeSet<String> = answer.result["devices"]
                                        .as_array()
                                        .into_iter()
                                        .flatten()
                                        .filter(|item| item["status"] == "active")
                                        .filter_map(|item| {
                                            item["deviceId"].as_str().map(str::to_owned)
                                        })
                                        .collect();
                                    listed == *expected
                                }
                                Shows::Friend(peer) => answer.result["contacts"]
                                    .as_array()
                                    .into_iter()
                                    .flatten()
                                    .any(|contact| {
                                        contact["accountId"] == peer.as_str()
                                            && contact["state"] == "accepted"
                                    }),
                                Shows::Space(space) => answer.result["spaces"]
                                    .as_array()
                                    .into_iter()
                                    .flatten()
                                    .any(|listed| {
                                        listed["spaceId"] == space.as_str()
                                            && listed["isMember"] == true
                                    }),
                            };
                            if shown {
                                shown_at = Some(answer.finished_ms);
                                break;
                            }
                        }
                    }
                    tokio::time::sleep(Duration::from_secs(2)).await;
                }
                ledger::lock(&exec.ledger)
                    .propagation
                    .push(PropagationRecord {
                        kind,
                        path,
                        device,
                        subject,
                        from_at,
                        shown_at,
                    });
            });
            self.probes
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .push(handle);
        }
    }

    /// Ends the probes still waiting (they record nothing); answers how many.
    pub fn stop_probes(&self) -> usize {
        let probes =
            std::mem::take(&mut *self.probes.lock().unwrap_or_else(PoisonError::into_inner));
        let mut running = 0;
        for probe in probes {
            if !probe.is_finished() {
                running += 1;
                probe.abort();
            }
        }
        running
    }

    fn secs(seconds: u64) -> Duration {
        Duration::from_secs(seconds)
    }

    pub(super) fn command_timeout(&self) -> Duration {
        Self::secs(self.config.timeouts.command_s)
    }

    fn account(&self, id: &str) -> &PlanAccount {
        self.plan
            .accounts
            .iter()
            .find(|account| account.id == id)
            .expect("plan account")
    }

    pub(super) fn real_account(&self, id: &str) -> Option<String> {
        ledger::lock(&self.ledger).account_id(id)
    }

    pub(super) fn progress(&self, message: &str) {
        let line = format!("[{}] {message}", crate::orch::clock());
        println!("{line}");
        self.log
            .write(&json!({ "at": now_ms(), "event": "progress", "message": message }));
    }

    /// Whether the life loop removed this device from its account: no sender any more.
    fn life_removed(&self, device: &str) -> bool {
        ledger::lock(&self.ledger)
            .life_removed_devices
            .contains(device)
    }

    /// An online device of `account`, `pref` first, waiting up to `wait`.
    async fn pick_device(&self, account: &str, pref: u32, wait: Duration) -> Option<Arc<BotSlot>> {
        let devices = &self.account(account).devices;
        let count = devices.len();
        let deadline = Instant::now() + wait;
        loop {
            for offset in 0..count {
                let id = &devices[(pref as usize + offset) % count];
                if self.life_removed(id) {
                    continue;
                }
                if let Some(slot) = self.fleet.slot(id)
                    && slot.is_online()
                {
                    return Some(slot);
                }
            }
            if Instant::now() >= deadline {
                return None;
            }
            tokio::time::sleep(Duration::from_millis(500)).await;
        }
    }

    /// The device of `account` (`pref` first) whose app already shows what a
    /// send needs -- the friend as accepted, or the Space as joined -- as a
    /// person sends from a device that lists the conversation. Answers the
    /// device (none when none did within `wait`), the wait, and whether the
    /// preferred device was the one.
    pub(super) async fn qualified_device(
        &self,
        account: &str,
        pref: u32,
        wait: Duration,
        probe: Probe<'_>,
    ) -> (Option<String>, u64, bool) {
        let started = Instant::now();
        let devices = &self.account(account).devices;
        let count = devices.len();
        let preferred = &devices[pref as usize % count];
        loop {
            for offset in 0..count {
                let id = &devices[(pref as usize + offset) % count];
                if self.life_removed(id) {
                    continue;
                }
                let Some(slot) = self.fleet.slot(id) else {
                    continue;
                };
                if !slot.is_online() {
                    continue;
                }
                let (cmd, args) = match probe {
                    Probe::Friend(_) => ("contacts", json!({})),
                    Probe::Space(_) => ("spaces", json!({})),
                };
                let Ok(answer) = self
                    .fleet
                    .call(&slot, cmd, args, self.command_timeout())
                    .await
                else {
                    continue;
                };
                let shows = match probe {
                    Probe::Friend(peer) => answer.result["contacts"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .any(|contact| {
                            contact["accountId"] == peer && contact["state"] == "accepted"
                        }),
                    Probe::Space(space) => answer.result["spaces"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .any(|listed| listed["spaceId"] == space && listed["isMember"] == true),
                };
                if shows {
                    let waited = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);
                    return (Some(id.clone()), waited, id == preferred);
                }
            }
            if started.elapsed() >= wait {
                return (
                    None,
                    u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX),
                    false,
                );
            }
            tokio::time::sleep(Duration::from_millis(1_000)).await;
        }
    }

    /// T49: watches both bots while an approval waits, compares the two word lists and answers
    /// each device with its own session id.
    pub(super) fn spawn_pairing_words_answerer(
        &self,
        joiner: &str,
        approver: &str,
    ) -> tokio::task::JoinHandle<()> {
        Self::answer_pairing_words(&self.fleet, joiner, approver)
    }

    pub(super) fn answer_pairing_words(
        fleet: &Arc<Fleet>,
        joiner: &str,
        approver: &str,
    ) -> tokio::task::JoinHandle<()> {
        let fleet = Arc::clone(fleet);
        let joiner = joiner.to_owned();
        let approver = approver.to_owned();
        tokio::spawn(async move {
            for _ in 0..1_200 {
                tokio::time::sleep(Duration::from_millis(100)).await;
                let (Some(joiner_slot), Some(approver_slot)) =
                    (fleet.slot(&joiner), fleet.slot(&approver))
                else {
                    continue;
                };
                let Ok(joiner_snapshot) = fleet
                    .call(&joiner_slot, "snapshot", json!({}), Duration::from_secs(5))
                    .await
                else {
                    continue;
                };
                let Ok(approver_snapshot) = fleet
                    .call(
                        &approver_slot,
                        "snapshot",
                        json!({}),
                        Duration::from_secs(5),
                    )
                    .await
                else {
                    continue;
                };
                let Some((joiner_session, approver_session)) =
                    comparison_sessions(&joiner_snapshot.result, &approver_snapshot.result)
                else {
                    continue;
                };
                let _ = fleet
                    .call(
                        &joiner_slot,
                        "answer_pairing_words",
                        json!({ "sessionId": joiner_session, "matches": true }),
                        Duration::from_secs(5),
                    )
                    .await;
                // A picker gets the words the joiner shows, as its person would tap them.
                let picked = joiner_snapshot.result["account"]["pairing"]["words"].clone();
                let _ = fleet
                    .call(
                        &approver_slot,
                        "answer_pairing_words",
                        json!({ "sessionId": approver_session, "matches": true, "pickedWords": picked }),
                        Duration::from_secs(5),
                    )
                    .await;
                return;
            }
        })
    }

    /// Runs one action with its retries and records it.
    pub async fn act(&self, act: Act<'_>) -> Result<Done, Failed> {
        let started_at = now_ms();
        let mut budget = Self::secs(self.config.timeouts.action_retry_s);
        if act.retry == Retry::Pairing {
            budget = budget.min(act.timeout);
        }
        let deadline = Instant::now() + budget;
        let mut attempts = 0_u32;
        let mut retried = Vec::new();
        let outcome = loop {
            let wait = deadline.saturating_duration_since(Instant::now());
            let slot = match act.device {
                Some(device) => {
                    let slot = self.fleet.slot(device).expect("plan device");
                    self.fleet.wait_online(&slot, wait).await.then_some(slot)
                }
                // A person who keeps failing on one device tries another
                // one after two attempts.
                None => {
                    self.pick_device(act.account, act.pref + attempts / 2, wait)
                        .await
                }
            };
            let Some(slot) = slot else {
                break Err(Failed {
                    error: CallError::Offline,
                    attempts,
                    ambiguous: false,
                    device: None,
                });
            };
            let result = {
                let _permit = self.slots.acquire().await;
                let remaining = deadline.saturating_duration_since(Instant::now());
                let timeout = if act.retry == Retry::Pairing {
                    act.timeout.min(remaining)
                } else {
                    act.timeout
                };
                if act.retry == Retry::Pairing && timeout.is_zero() {
                    Err(CallError::Timeout)
                } else {
                    attempts += 1;
                    self.fleet
                        .call(&slot, act.cmd, act.args.clone(), timeout)
                        .await
                }
            };
            match result {
                Ok(answer) => {
                    break Ok(Done {
                        device: slot.id.clone(),
                        answer,
                        attempts,
                    });
                }
                Err(error) => {
                    let code = error.code();
                    let ambiguous = matches!(error, CallError::Timeout | CallError::Exited);
                    if matches!(error, CallError::Timeout) {
                        self.check_hung(&slot, act.cmd).await;
                    }
                    let retry = match act.retry {
                        Retry::Never | Retry::Optional => matches!(error, CallError::Offline),
                        Retry::Safe => {
                            !ambiguous
                                && (matches!(error, CallError::Offline)
                                    || transient_before_send(&code))
                        }
                        Retry::Always => retry_action(act.cmd, &code),
                        Retry::Pairing => pairing_retry(
                            attempts,
                            &code,
                            deadline.saturating_duration_since(Instant::now()),
                        ),
                    };
                    if !retry || Instant::now() >= deadline {
                        break Err(Failed {
                            error,
                            attempts,
                            ambiguous: ambiguous && act.retry != Retry::Always,
                            device: Some(slot.id.clone()),
                        });
                    }
                    retried.push(code);
                    let pause = Duration::from_millis(1_000 * u64::from(attempts.min(10)));
                    tokio::time::sleep(
                        pause.min(deadline.saturating_duration_since(Instant::now())),
                    )
                    .await;
                }
            }
        };
        let record = ActionRecord {
            kind: act.kind.to_owned(),
            key: act.key.to_owned(),
            device: match &outcome {
                Ok(done) => Some(done.device.clone()),
                Err(failed) => failed.device.clone(),
            },
            started_at,
            finished_at: now_ms(),
            attempts,
            ok: outcome.is_ok(),
            error: outcome.as_ref().err().map(|failed| failed.error.code()),
            detail: outcome
                .as_ref()
                .err()
                .and_then(|failed| failed.error.detail()),
            retried,
            optional: act.retry == Retry::Optional,
        };
        self.log
            .write(&json!({ "at": record.finished_at, "event": "action", "action": record }));
        ledger::lock(&self.ledger).actions.push(record);
        outcome
    }

    /// A bot that missed a command's timeout and then a ping is hung: it is
    /// killed and started again, and recorded.
    async fn check_hung(&self, slot: &Arc<BotSlot>, cmd: &str) {
        let ping = self
            .fleet
            .call(
                slot,
                "ping",
                json!({}),
                Self::secs(self.config.timeouts.ping_s),
            )
            .await;
        if ping.is_ok() {
            return;
        }
        self.progress(&format!("{} is hung after `{cmd}`; restarting it", slot.id));
        ledger::lock(&self.ledger).incidents.push(ProcessIncident {
            device: slot.id.clone(),
            kind: "hung".to_owned(),
            at: now_ms(),
            detail: format!("no answer to `{cmd}` nor to a ping"),
        });
        self.fleet.kill(slot).await;
        let _ = self.fleet.start(slot).await;
        self.fleet
            .wait_online(slot, Self::secs(self.config.timeouts.startup_s))
            .await;
    }

    // -- Startup ------------------------------------------------------------

    /// Whether `account` is one the scenario starts later itself
    /// ([`Plan::deferred_accounts`]).
    fn deferred(&self, account: &str) -> bool {
        self.plan
            .deferred_accounts
            .iter()
            .any(|deferred| deferred == account)
    }

    pub async fn start_all(self: &Arc<Self>) {
        let devices: Vec<_> = self
            .plan
            .devices
            .iter()
            .filter(|device| !self.deferred(&device.account))
            .cloned()
            .collect();
        self.progress(&format!("starting {} bots", devices.len()));
        let parallel = usize::try_from(self.config.activity.spawn_parallelism.max(1)).unwrap_or(4);
        let startup = Self::secs(self.config.timeouts.startup_s);
        // Bot starts this far apart (the operator's pkarr relay takes about
        // one write a second); 0 starts a chunk at once.
        let interval = Duration::from_millis(self.config.activity.spawn_interval_ms);
        for chunk in devices.chunks(parallel) {
            let mut tasks = tokio::task::JoinSet::new();
            for (index, device) in chunk.iter().enumerate() {
                let exec = Arc::clone(self);
                let id = device.id.clone();
                let delay = interval * u32::try_from(index).unwrap_or(0);
                tasks.spawn(async move {
                    tokio::time::sleep(delay).await;
                    let slot = exec.fleet.slot(&id).expect("plan device");
                    if let Err(error) = exec.fleet.start(&slot).await {
                        exec.progress(&format!("{id} did not spawn: {error}"));
                        return;
                    }
                    if !exec.fleet.wait_online(&slot, startup).await {
                        exec.progress(&format!("{id} was not ready within {}s", startup.as_secs()));
                    }
                });
            }
            while tasks.join_next().await.is_some() {}
        }
        let online = self.fleet.slots().filter(|slot| slot.is_online()).count();
        self.progress(&format!("{online}/{} bots online", devices.len()));
    }

    // -- Accounts and pairing ----------------------------------------------

    /// Creates every account at once, then pairs the second devices in a
    /// wave of their own. An account create and a pairing's identity staging
    /// both write the OS keystore, which on one swarm host is one Secret
    /// Service for every bot: pairing while the other accounts are still
    /// being created queued a joiner's staging behind them past the
    /// approver's 15 s read, failing the pairing (busy-Space swarm,
    /// 2026-12-05), which no single person's device ever meets.
    pub async fn accounts(self: &Arc<Self>) {
        self.progress("creating accounts and pairing devices");
        let mut tasks = tokio::task::JoinSet::new();
        for account in self.plan.accounts.clone() {
            if self.deferred(&account.id) {
                continue;
            }
            let exec = Arc::clone(self);
            tasks.spawn(async move {
                let created = exec.create_account_of(&account).await;
                (account, created)
            });
        }
        let mut created = Vec::new();
        while let Some(joined) = tasks.join_next().await {
            if let Ok((account, Some(account_id))) = joined {
                created.push((account, account_id));
            }
        }
        let mut tasks = tokio::task::JoinSet::new();
        for (account, account_id) in created {
            let exec = Arc::clone(self);
            tasks.spawn(async move { exec.pair_devices(&account, account_id.as_deref()).await });
        }
        while tasks.join_next().await.is_some() {}
        let ready = ledger::lock(&self.ledger)
            .accounts
            .values()
            .filter(|account| account.account_id.is_some())
            .count();
        self.progress(&format!(
            "{ready}/{} accounts ready",
            self.plan.accounts.len() - self.plan.deferred_accounts.len()
        ));
    }

    pub(super) async fn account_setup(&self, account: &PlanAccount) {
        if let Some(account_id) = self.create_account_of(account).await {
            self.pair_devices(account, account_id.as_deref()).await;
        }
    }

    /// Creates `account` on its first device and records it; answers its
    /// account id (`Some(None)` when the answer named none), `None` when the
    /// create failed.
    async fn create_account_of(&self, account: &PlanAccount) -> Option<Option<String>> {
        let primary = &account.devices[0];
        let created = self
            .act(Act {
                kind: "create_account",
                key: &account.id,
                account: &account.id,
                pref: 0,
                device: Some(primary),
                cmd: "create_account",
                args: json!({ "displayName": account.display_name }),
                timeout: Self::secs(self.config.timeouts.pairing_s),
                retry: Retry::Never,
            })
            .await;
        let created = created.ok()?;
        let account_id = created.answer.result["accountId"]
            .as_str()
            .map(str::to_owned);
        let mut ledger = ledger::lock(&self.ledger);
        if let Some(record) = ledger.accounts.get_mut(&account.id) {
            record.account_id.clone_from(&account_id);
            record.created_at = Some(created.answer.finished_ms);
        }
        if let Some(record) = ledger.devices.get_mut(primary) {
            record.device_id = created.answer.result["deviceId"]
                .as_str()
                .map(str::to_owned);
        }
        Some(account_id)
    }

    /// Pairs `account`'s other devices to its first one, one at a time.
    async fn pair_devices(&self, account: &PlanAccount, account_id: Option<&str>) {
        let primary = &account.devices[0];
        for joiner in &account.devices[1..] {
            self.pair(account, primary, joiner, account_id).await;
        }
        if account.devices.len() > 1 {
            let expected = ledger::lock(&self.ledger).device_ids_of(&account.id);
            if expected.len() == account.devices.len() {
                self.probe(
                    "device_list",
                    "sibling",
                    account.devices.clone(),
                    &account.id,
                    now_ms(),
                    Shows::Devices(expected),
                );
            }
        }
    }

    pub(super) async fn pair(
        &self,
        account: &PlanAccount,
        primary: &str,
        joiner: &str,
        account_id: Option<&str>,
    ) {
        let pairing_timeout = Self::secs(self.config.timeouts.pairing_s);
        let started_at = now_ms();
        let mut error = None;
        let mut approval_retried = false;
        for attempt in 0..3 {
            if attempt > 0 {
                tokio::time::sleep(Duration::from_secs(5)).await;
                // A failed attempt can leave the joiner's staged identity to
                // resume or discard; a fresh start is refused until then
                // (`pairing_recovery_required`). Settle it as a person would.
                if let Some(ready) = self.settle_failed_pairing(joiner, pairing_timeout).await {
                    self.paired(account, joiner, started_at, account_id, &ready);
                    return;
                }
            }
            let code = self
                .act(Act {
                    kind: "start_pairing",
                    key: joiner,
                    account: &account.id,
                    pref: 0,
                    device: Some(joiner),
                    cmd: "start_pairing",
                    args: json!({}),
                    timeout: self.command_timeout(),
                    // A failed start leaves the joiner idle; one refused as
                    // transient (its network not ready yet) is made again.
                    retry: Retry::Safe,
                })
                .await;
            let code = match code {
                Ok(done) => done.answer.result["pairingCode"]
                    .as_str()
                    .unwrap_or_default()
                    .to_owned(),
                Err(failed) => {
                    error.get_or_insert_with(|| failed.error.code());
                    continue;
                }
            };
            let words_task = self.spawn_pairing_words_answerer(joiner, primary);
            let approved = self
                .act(Act {
                    kind: "approve_pairing",
                    key: joiner,
                    account: &account.id,
                    pref: 0,
                    device: Some(primary),
                    cmd: "approve_pairing",
                    args: json!({ "code": code }),
                    timeout: pairing_timeout,
                    retry: if self.config.pairing_approval_retry && !approval_retried {
                        Retry::Pairing
                    } else {
                        Retry::Never
                    },
                })
                .await;
            words_task.abort();
            approval_retried |= approved
                .as_ref()
                .map_or_else(|failed| failed.attempts, |done| done.attempts)
                > 1;
            if let Err(failed) = approved {
                error.get_or_insert_with(|| failed.error.code());
                continue;
            }
            let ready = self
                .act(Act {
                    kind: "pairing_ready",
                    key: joiner,
                    account: &account.id,
                    pref: 0,
                    device: Some(joiner),
                    cmd: "wait_ready",
                    args: json!({ "timeoutMs": pairing_timeout.as_millis() as u64 }),
                    timeout: pairing_timeout + Duration::from_secs(10),
                    retry: Retry::Never,
                })
                .await;
            match ready {
                Ok(done) => {
                    self.paired(
                        account,
                        joiner,
                        started_at,
                        account_id,
                        &(done.answer.result, done.answer.finished_ms),
                    );
                    return;
                }
                Err(failed) => error = Some(failed.error.code()),
            }
        }
        ledger::lock(&self.ledger).pairings.push(PairingRecord {
            account: account.id.clone(),
            device: joiner.to_owned(),
            started_at,
            ready_at: None,
            error,
        });
    }

    /// Records `joiner` ready in `account` (`ready`: its `info` and when it
    /// answered), or the account it paired into instead.
    fn paired(
        &self,
        account: &PlanAccount,
        joiner: &str,
        started_at: u64,
        account_id: Option<&str>,
        (info, finished_ms): &(Value, u64),
    ) {
        let joined = info["accountId"].as_str();
        let error = (joined != account_id)
            .then(|| format!("paired into another account: {joined:?} != {account_id:?}"));
        let mut ledger = ledger::lock(&self.ledger);
        if let Some(record) = ledger.devices.get_mut(joiner) {
            record.device_id = info["deviceId"].as_str().map(str::to_owned);
        }
        ledger.pairings.push(PairingRecord {
            account: account.id.clone(),
            device: joiner.to_owned(),
            started_at,
            ready_at: Some(*finished_ms),
            error,
        });
    }

    /// After a failed pairing attempt: resumes a pairing the joiner left to
    /// resume (its approval may have authorized it before failing) and
    /// answers its ready `info` and when, or cancels what is left -- one that
    /// would not resume, or one left to discard -- so a fresh start is taken.
    /// The product's own resume and return-to-setup actions, as the fault
    /// runner's `finish_pairing` uses them.
    async fn settle_failed_pairing(&self, joiner: &str, wait: Duration) -> Option<(Value, u64)> {
        let slot = self.fleet.slot(joiner)?;
        let call = |cmd: &'static str, args: Value, timeout: Duration| {
            let slot = slot.clone();
            async move { self.fleet.call(&slot, cmd, args, timeout).await }
        };
        let info = call("info", json!({}), self.command_timeout()).await.ok()?;
        if info.result["accountReady"] == true {
            return Some((info.result, info.finished_ms));
        }
        let pairing = &info.result["pairing"];
        let state = pairing["state"].as_str().unwrap_or_default().to_owned();
        let session = pairing["session_id"]
            .as_str()
            .or_else(|| pairing["sessionId"].as_str())
            .unwrap_or_default()
            .to_owned();
        if session.is_empty() {
            return None;
        }
        if state == "recovery" {
            let resumed = call(
                "pairing_resume",
                json!({ "sessionId": session }),
                self.command_timeout(),
            )
            .await;
            if resumed.is_ok() {
                let ready = call(
                    "wait_ready",
                    json!({ "timeoutMs": wait.as_millis() as u64 }),
                    wait + Duration::from_secs(10),
                )
                .await;
                if let Ok(ready) = ready {
                    return Some((ready.result, ready.finished_ms));
                }
            }
        } else if !matches!(state.as_str(), "discard_required" | "failed" | "cancelling") {
            return None;
        }
        let _ = call(
            "pairing_cancel",
            json!({ "sessionId": session }),
            self.command_timeout(),
        )
        .await;
        tokio::time::sleep(Duration::from_secs(3)).await;
        None
    }

    // -- Friends -------------------------------------------------------------

    pub async fn friends_setup(self: &Arc<Self>) {
        self.progress("forming the friend graph");
        let mut tasks = tokio::task::JoinSet::new();
        let mut publications: HashMap<String, Arc<SetupCodes>> = HashMap::new();
        let setup = self
            .plan
            .friendships
            .iter()
            .filter(|friendship| friendship.at_ms.is_none())
            .map(|f| (f, "befriend"))
            .chain(self.plan.declines.iter().map(|f| (f, "decline")));
        for (friendship, purpose) in setup {
            let friendship = friendship.clone();
            let codes = Arc::clone(publications.entry(friendship.target.clone()).or_default());
            let exec = Arc::clone(self);
            tasks
                .spawn(async move { exec.befriend_with_codes(&friendship, purpose, &codes).await });
        }
        drop(publications);
        while tasks.join_next().await.is_some() {}
        let (accepted, declined, failed) = {
            let ledger = ledger::lock(&self.ledger);
            let accepted = ledger
                .friends
                .iter()
                .filter(|f| f.outcome == "accepted")
                .count();
            let declined = ledger
                .friends
                .iter()
                .filter(|f| f.outcome == "declined")
                .count();
            let failed = ledger
                .friends
                .iter()
                .filter(|f| f.outcome == "failed")
                .count();
            (accepted, declined, failed)
        };
        self.progress(&format!(
            "friends: {accepted} accepted, {declined} declined, {failed} failed"
        ));
        self.friend_code_setup().await;
    }

    /// `--friend-code`: three random bots request the operator's code, so the
    /// operator can accept them in the app and DM the swarm.
    pub async fn friend_code_setup(self: &Arc<Self>) {
        let Some(code) = self.friend_code.get().cloned() else {
            return;
        };
        let kind = friend_code_kind(&code);
        let deferred: BTreeSet<&String> = self.plan.deferred_accounts.iter().collect();
        let mut accounts: Vec<&PlanAccount> = self
            .plan
            .accounts
            .iter()
            .filter(|account| !deferred.contains(&account.id))
            .collect();
        // A busy Space's own people make the friends, so its owner hooks can
        // DM and call the operator.
        let candidates = self
            .friend_code_candidates
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone();
        if !candidates.is_empty() {
            accounts.retain(|account| candidates.contains(&account.id));
        }
        Rng::stream(self.config.seed, "friend-code").shuffle(&mut accounts);
        let chosen: Vec<PlanAccount> = accounts.into_iter().take(3).cloned().collect();
        self.friend_code_accounts
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .extend(chosen.iter().map(|account| account.id.clone()));
        if chosen.is_empty() {
            return;
        }
        self.progress(&format!(
            "friend code: {} bot(s) request it ({kind})",
            chosen.len()
        ));
        let mut tasks = tokio::task::JoinSet::new();
        for account in chosen {
            let exec = Arc::clone(self);
            let code = code.clone();
            tasks.spawn(async move {
                let key = account.id.clone();
                let display_name = account.display_name;
                let result = exec
                    .act(Act {
                        kind: "friend_code_request",
                        key: &key,
                        account: &key,
                        pref: 0,
                        device: None,
                        cmd: "request_friend",
                        args: json!({
                            "kind": kind,
                            "code": code,
                            "displayName": display_name,
                        }),
                        timeout: exec.command_timeout(),
                        retry: Retry::Safe,
                    })
                    .await;
                match result {
                    Ok(done) => exec.progress(&format!(
                        "friend code: {key} requested it (delivery {})",
                        done.answer.result["deliveryPath"].as_str().unwrap_or("?")
                    )),
                    Err(failed) => eprintln!("friend-code {key}: {}", failed.error.code()),
                }
            });
        }
        while tasks.join_next().await.is_some() {}
    }

    /// A friend request carried out of band the way a person would: the
    /// target shows a code (short, permanent or long invite), the requester
    /// resolves and requests, the target's device lists the request, and the
    /// target accepts (or declines).
    pub async fn befriend(&self, friendship: &PlanFriendship, purpose: &str) {
        self.befriend_with_codes(friendship, purpose, &SetupCodes::default())
            .await;
    }

    async fn befriend_with_codes(
        &self,
        friendship: &PlanFriendship,
        purpose: &str,
        codes: &SetupCodes,
    ) {
        let mut record = FriendRecord {
            plan_id: friendship.id.clone(),
            requester: friendship.requester.clone(),
            target: friendship.target.clone(),
            method: friendship.method.clone(),
            purpose: purpose.to_owned(),
            outcome: "failed".to_owned(),
            ..FriendRecord::default()
        };
        let result = self
            .befriend_inner(friendship, purpose, &mut record, codes)
            .await;
        if let Err(error) = result {
            record.error = Some(error);
        }
        self.log
            .write(&json!({ "at": now_ms(), "event": "friend", "record": record }));
        ledger::lock(&self.ledger).friends.push(record);
    }

    async fn befriend_inner(
        &self,
        friendship: &PlanFriendship,
        purpose: &str,
        record: &mut FriendRecord,
        codes: &SetupCodes,
    ) -> Result<(), String> {
        let (Some(requester_id), Some(target_id)) = (
            self.real_account(&friendship.requester),
            self.real_account(&friendship.target),
        ) else {
            return Err("account_missing".to_owned());
        };
        let (code, published_at) = codes
            .get(&friendship.method, async {
                let code = self
                    .act(Act {
                        kind: "friend_code",
                        key: &friendship.id,
                        account: &friendship.target,
                        pref: 0,
                        device: None,
                        cmd: "friend_code",
                        args: json!({ "kind": friendship.method }),
                        timeout: if friendship.method == "invite" {
                            self.command_timeout()
                        } else {
                            self.command_timeout()
                                .max(Self::secs(self.config.timeouts.request_arrival_s))
                        },
                        retry: Retry::Always,
                    })
                    .await
                    .map_err(|failed| format!("friend_code: {}", failed.error.code()))?;
                let text = code.answer.result["code"]
                    .as_str()
                    .ok_or("friend_code_missing")?;
                Ok((text.to_owned(), code.answer.finished_ms))
            })
            .await?;
        record.code_at = Some(published_at);
        let display_name = self.account(&friendship.requester).display_name.clone();
        let requested = self
            .act(Act {
                kind: "request_friend",
                key: &friendship.id,
                account: &friendship.requester,
                pref: 0,
                device: None,
                cmd: "request_friend",
                args: json!({
                    "kind": friendship.method,
                    "code": code,
                    "displayName": display_name,
                    "expectedAccountId": target_id,
                }),
                timeout: self.command_timeout(),
                retry: Retry::Always,
            })
            .await
            .map_err(|failed| format!("request_friend: {}", failed.error.code()))?;
        record.requested_at = Some(requested.answer.finished_ms);
        record.delivery_path = requested.answer.result["deliveryPath"]
            .as_str()
            .map(str::to_owned);
        // The target lists the request.
        let deadline = Instant::now() + Self::secs(self.config.timeouts.request_arrival_s);
        let target_devices = self.account(&friendship.target).devices.clone();
        let arrived = loop {
            let mut found = None;
            for device in &target_devices {
                let Some(slot) = self.fleet.slot(device) else {
                    continue;
                };
                if !slot.is_online() {
                    continue;
                }
                if let Ok(answer) = self
                    .fleet
                    .call(&slot, "contacts", json!({}), self.command_timeout())
                    .await
                    && answer.result["contacts"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .any(|contact| {
                            contact["accountId"] == requester_id.as_str()
                                && contact["state"] == "pending"
                                && contact["canAccept"] == true
                        })
                {
                    found = Some((device.clone(), answer.finished_ms));
                    break;
                }
            }
            if found.is_some() || Instant::now() >= deadline {
                break found;
            }
            tokio::time::sleep(Duration::from_millis(1_000)).await;
        };
        let Some((device, at)) = arrived else {
            return Err("request_never_arrived".to_owned());
        };
        record.arrived_at = Some(at);
        record.arrived_on = Some(device.clone());
        let decision = if purpose == "decline" {
            "decline_friend"
        } else {
            "accept_friend"
        };
        let decided = self
            .act(Act {
                kind: decision,
                key: &friendship.id,
                account: &friendship.target,
                pref: 0,
                device: Some(&device),
                cmd: decision,
                args: json!({ "peer": requester_id }),
                timeout: self.command_timeout(),
                retry: Retry::Always,
            })
            .await;
        let decided = match decided {
            Ok(done) => done,
            Err(_) => self
                .act(Act {
                    kind: decision,
                    key: &friendship.id,
                    account: &friendship.target,
                    pref: 0,
                    device: None,
                    cmd: decision,
                    args: json!({ "peer": requester_id }),
                    timeout: self.command_timeout(),
                    retry: Retry::Always,
                })
                .await
                .map_err(|failed| format!("{decision}: {}", failed.error.code()))?,
        };
        record.decided_at = Some(decided.answer.finished_ms);
        record.outcome = if purpose == "decline" {
            "declined".to_owned()
        } else {
            "accepted".to_owned()
        };
        if purpose != "decline" {
            let siblings: Vec<String> = self
                .account(&friendship.target)
                .devices
                .iter()
                .filter(|device| **device != decided.device)
                .cloned()
                .collect();
            let subject = format!("{} accepts {}", friendship.target, friendship.requester);
            self.probe(
                "friend_accept",
                "sibling",
                siblings,
                &subject,
                decided.answer.finished_ms,
                Shows::Friend(requester_id),
            );
            self.probe(
                "friend_accept",
                "peer",
                self.account(&friendship.requester).devices.clone(),
                &subject,
                decided.answer.finished_ms,
                Shows::Friend(target_id),
            );
        }
        Ok(())
    }

    /// Whether `a` and `b` are friends now as far as the ledger knows.
    fn friends_now(&self, a: &str, b: &str) -> bool {
        let ledger = ledger::lock(&self.ledger);
        let accepted = ledger.friends.iter().rev().find(|record| {
            record.outcome == "accepted"
                && ((record.requester == a && record.target == b)
                    || (record.requester == b && record.target == a))
        });
        let Some(accepted) = accepted else {
            return false;
        };
        match &ledger.block {
            Some(block)
                if (block.blocker == a && block.blocked == b)
                    || (block.blocker == b && block.blocked == a) =>
            {
                match block.blocked_at {
                    Some(blocked_at) => accepted.decided_at.is_some_and(|at| at > blocked_at),
                    None => true,
                }
            }
            _ => true,
        }
    }

    // -- Spaces --------------------------------------------------------------

    pub async fn spaces_setup(self: &Arc<Self>) {
        self.progress("creating Spaces and their first members");
        let mut tasks = tokio::task::JoinSet::new();
        for space in self.plan.spaces.clone() {
            let exec = Arc::clone(self);
            tasks.spawn(async move {
                if !exec.create_space(&space).await {
                    return;
                }
                if exec.config.busy.enabled {
                    // A crowd joins a few at a time, as a link shared in a
                    // chat brings people in.
                    let slots = Arc::new(Semaphore::new(exec.config.busy.join_parallelism.max(1)));
                    let mut joins = tokio::task::JoinSet::new();
                    for member in space.members.iter().filter(|member| member.at_ms.is_none()) {
                        let exec = Arc::clone(&exec);
                        let space = space.clone();
                        let member = member.clone();
                        let slots = Arc::clone(&slots);
                        joins.spawn(async move {
                            let _slot = slots.acquire_owned().await;
                            exec.join(&space, &member).await;
                        });
                    }
                    while joins.join_next().await.is_some() {}
                    return;
                }
                for member in space.members.iter().filter(|member| member.at_ms.is_none()) {
                    exec.join(&space, member).await;
                }
            });
        }
        while tasks.join_next().await.is_some() {}
        let ledger = ledger::lock(&self.ledger);
        let joined: usize = ledger
            .spaces
            .values()
            .map(|space| {
                space
                    .members
                    .values()
                    .filter(|member| member.joined_at.is_some())
                    .count()
            })
            .sum();
        drop(ledger);
        self.progress(&format!("Spaces ready; {joined} members joined"));
    }

    async fn create_space(&self, space: &PlanSpace) -> bool {
        let created = self
            .act(Act {
                kind: "create_space",
                key: &space.id,
                account: &space.owner,
                pref: 0,
                device: None,
                cmd: "create_space",
                args: json!({
                    "name": space.name,
                    "historyPolicy": space.history,
                    "joinPolicy": space.join_policy,
                    "extraChannels": space.extra_channels,
                    "extraVoiceChannels": space.extra_voice_channels,
                }),
                timeout: self.command_timeout(),
                retry: Retry::Never,
            })
            .await;
        let mut ledger = ledger::lock(&self.ledger);
        let record = ledger.spaces.get_mut(&space.id).expect("space record");
        match created {
            Ok(done) => {
                record.space_id = done.answer.result["spaceId"].as_str().map(str::to_owned);
                record.created_at = Some(done.answer.finished_ms);
                record.history_set = true;
                let channels = done.answer.result["channels"]
                    .as_array()
                    .cloned()
                    .unwrap_or_default();
                let names: Vec<String> = std::iter::once("general-chat".to_owned())
                    .chain(space.extra_channels.iter().cloned())
                    .collect();
                record.channels = names
                    .iter()
                    .map(|name| {
                        channels
                            .iter()
                            .find(|channel| channel["name"] == name.as_str())
                            .and_then(|channel| channel["channelId"].as_str().map(str::to_owned))
                    })
                    .collect();
                record.voice_channels = done.answer.result["voiceChannels"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|channel| {
                        Some((
                            channel["name"].as_str()?.to_owned(),
                            channel["channelId"].as_str()?.to_owned(),
                        ))
                    })
                    .collect();
                record.space_id.is_some()
            }
            Err(failed) => {
                record.error = Some(failed.error.code());
                false
            }
        }
    }

    pub(super) fn space_id(&self, space: &str) -> Option<String> {
        ledger::lock(&self.ledger)
            .spaces
            .get(space)
            .and_then(|record| record.space_id.clone())
    }

    pub(super) fn is_member_now(&self, space: &PlanSpace, account: &str) -> bool {
        let ledger = ledger::lock(&self.ledger);
        let Some(record) = ledger.spaces.get(&space.id) else {
            return false;
        };
        if record.removed.contains_key(account) {
            return false;
        }
        if space.owner == account {
            return record.space_id.is_some();
        }
        record
            .members
            .get(account)
            .is_some_and(|member| member.joined_at.is_some())
    }

    /// The join link of `space` (one per kind), made once by an owner device,
    /// which then hosts the joins through it.
    async fn join_link(
        &self,
        space: &PlanSpace,
        approval: bool,
    ) -> Result<(String, String), String> {
        let key = (space.id.clone(), approval);
        let mut links = self.join_links.lock().await;
        if let Some(link) = links.get(&key) {
            return Ok(link.clone());
        }
        let space_id = self.space_id(&space.id).ok_or("space_missing")?;
        let link = self
            .make_join_link(&space.id, &space.owner, 0, None, &space_id, approval)
            .await?;
        links.insert(key, link.clone());
        Ok(link)
    }

    async fn make_join_link(
        &self,
        key: &str,
        account: &str,
        pref: u32,
        device: Option<&str>,
        space_id: &str,
        approval: bool,
    ) -> Result<(String, String), String> {
        let made = self
            .act(Act {
                kind: "join_link",
                key,
                account,
                pref,
                device,
                cmd: "join_link",
                args: json!({ "spaceId": space_id, "requiresApproval": approval }),
                timeout: self.command_timeout(),
                retry: Retry::Always,
            })
            .await
            .map_err(|failed| format!("join_link: {}", failed.error.code()))?;
        let link = made.answer.result["linkText"]
            .as_str()
            .unwrap_or_default()
            .to_owned();
        if link.is_empty() {
            return Err("join_link: no linkText".to_owned());
        }
        Ok((link, made.device))
    }

    /// A reusable join link of `space` that needs no approval (made once by an
    /// owner device, which hosts the joins through it), for a person outside
    /// the plan joining the run (`--observer-dir`).
    pub(super) async fn open_join_link(&self, space: &PlanSpace) -> Result<String, String> {
        self.join_link(space, false).await.map(|(link, _)| link)
    }

    /// Writes the reusable join link of every plan Space to the
    /// `--share-links` file and prints it as `SHARE-LINK <space> <link>`.
    pub async fn share_plan_spaces(&self) {
        if !self.share_links_enabled() {
            return;
        }
        for space in self.plan.spaces.clone() {
            if self.space_id(&space.id).is_none() {
                continue;
            }
            match self.join_link(&space, false).await {
                Ok((link, device)) => self.publish_share_link(&space.name, &link, &device),
                Err(error) => eprintln!("share-link {}: {error}", space.name),
            }
        }
    }

    /// Writes one Space's link, as the life loop makes a Space during the
    /// run. `key` and `device` are the creating action's and owner's.
    pub async fn share_link_for(
        &self,
        key: &str,
        owner: &str,
        device: Option<&str>,
        space_id: &str,
        name: &str,
    ) {
        if !self.share_links_enabled() {
            return;
        }
        match self
            .make_join_link(key, owner, 0, device, space_id, false)
            .await
        {
            Ok((link, owner_device)) => self.publish_share_link(name, &link, &owner_device),
            Err(error) => eprintln!("share-link {name}: {error}"),
        }
    }

    fn publish_share_link(&self, name: &str, link: &str, owner_device: &str) {
        let Some(links) = self.share_links.get() else {
            return;
        };
        match links.write(name, link, owner_device) {
            Ok(at) => {
                println!("SHARE-LINK {name} {link}");
                self.log.write(&json!({
                    "at": now_ms(),
                    "event": "share_link",
                    "space": name,
                    "owner": owner_device,
                    "atS": at,
                }));
            }
            Err(error) => eprintln!("share-link {name}: {error}"),
        }
    }

    pub async fn join(&self, space: &PlanSpace, member: &PlanMember) {
        let started_at = now_ms();
        {
            let mut ledger = ledger::lock(&self.ledger);
            let record = ledger.spaces.get_mut(&space.id).expect("space record");
            record.members.insert(
                member.account.clone(),
                MemberRecord {
                    account: member.account.clone(),
                    via: member.via.clone(),
                    started_at: Some(started_at),
                    ..MemberRecord::default()
                },
            );
        }
        let result = self.join_inner(space, member).await;
        if let Ok((_, _, device)) = &result {
            let _ = self
                .refresh_history(&space.id, &member.account, device)
                .await;
        }
        let mut ledger = ledger::lock(&self.ledger);
        let record = ledger
            .spaces
            .get_mut(&space.id)
            .and_then(|record| record.members.get_mut(&member.account))
            .expect("member record");
        match result {
            Ok((joined_at, approval, device)) => {
                record.joined_at = Some(joined_at);
                record.queued = false;
                record.approval_requested = approval;
                drop(ledger);
                if let Some(space_id) = self.space_id(&space.id) {
                    let siblings: Vec<String> = self
                        .account(&member.account)
                        .devices
                        .iter()
                        .filter(|sibling| **sibling != device)
                        .cloned()
                        .collect();
                    self.probe(
                        "space_join",
                        "sibling",
                        siblings,
                        &format!("{} joins {}", member.account, space.id),
                        joined_at,
                        Shows::Space(space_id),
                    );
                }
            }
            Err(error) => record.error = Some(error),
        }
    }

    async fn join_inner(
        &self,
        space: &PlanSpace,
        member: &PlanMember,
    ) -> Result<(u64, bool, String), String> {
        let space_id = self.space_id(&space.id).ok_or("space_missing")?;
        let member_id = self
            .real_account(&member.account)
            .ok_or("account_missing")?;
        if member.via == "invite" {
            // The friend who is a member invites; one who may not (members
            // hold no `invite` by default) asks the owner, as a person would.
            let mut inviters = Vec::new();
            if member.inviter != space.owner && self.is_member_now(space, &member.inviter) {
                inviters.push(member.inviter.clone());
            }
            inviters.push(space.owner.clone());
            let mut link = None;
            let mut last_error = String::new();
            for (index, inviter) in inviters.iter().enumerate() {
                let last = index + 1 == inviters.len();
                match self
                    .act(Act {
                        kind: "invite_link",
                        key: &space.id,
                        account: inviter,
                        pref: 0,
                        device: None,
                        cmd: "invite_link",
                        args: json!({ "spaceId": space_id, "targetAccountId": member_id }),
                        timeout: self.command_timeout(),
                        retry: if last { Retry::Always } else { Retry::Optional },
                    })
                    .await
                {
                    Ok(done) => {
                        link = Some(done);
                        break;
                    }
                    Err(failed) => last_error = failed.error.code(),
                }
            }
            let link = link.ok_or_else(|| format!("invite_link: {last_error}"))?;
            let link_text = link.answer.result["linkText"]
                .as_str()
                .unwrap_or_default()
                .to_owned();
            let redeemed = self
                .act(Act {
                    kind: "redeem_invite",
                    key: &space.id,
                    account: &member.account,
                    pref: 0,
                    device: None,
                    cmd: "redeem_invite",
                    args: json!({
                        "linkText": link_text,
                        "spaceId": space_id,
                        "joinHistory": member.join_history,
                    }),
                    timeout: self.command_timeout(),
                    retry: Retry::Always,
                })
                .await
                .map_err(|failed| format!("redeem_invite: {}", failed.error.code()))?;
            return Ok((redeemed.answer.finished_ms, false, redeemed.device));
        }
        let approval = member.via == "approval_link";
        let (link_text, host) = self.join_link(space, approval).await?;
        let display_name = self.account(&member.account).display_name.clone();
        let host_slot = self.fleet.slot(&host).ok_or("host_missing")?;
        let deadline = Instant::now() + Self::secs(self.config.timeouts.action_retry_s * 2);
        let mut approved = false;
        let mut requested = false;
        loop {
            // The link's own device answers its redemptions.
            self.fleet
                .wait_online(&host_slot, Self::secs(self.config.churn.max_offline_s + 60))
                .await;
            let redeemed = self
                .act(Act {
                    kind: "redeem_join_link",
                    key: &space.id,
                    account: &member.account,
                    pref: 0,
                    device: None,
                    cmd: "redeem_join_link",
                    args: json!({
                        "linkText": link_text,
                        "spaceId": space_id,
                        "displayName": display_name,
                        "joinHistory": member.join_history,
                    }),
                    timeout: self.command_timeout(),
                    retry: Retry::Always,
                })
                .await
                .map_err(|failed| format!("redeem_join_link: {}", failed.error.code()))?;
            match redeemed.answer.result["outcome"].as_str() {
                Some("joined") => {
                    return Ok((redeemed.answer.finished_ms, requested, redeemed.device));
                }
                Some("requestPending") => requested = true,
                Some("queued") => {
                    // The app retries this join in the background. Do not
                    // turn a queued reply into a refusal or another dial.
                    {
                        let mut ledger = ledger::lock(&self.ledger);
                        let record = ledger
                            .spaces
                            .get_mut(&space.id)
                            .and_then(|space| space.members.get_mut(&member.account))
                            .ok_or("member record missing")?;
                        record.queued = true;
                        record.approval_requested = requested;
                    }
                    let (device, _, _) = self
                        .qualified_device(
                            &member.account,
                            0,
                            Self::secs(self.config.timeouts.request_arrival_s),
                            Probe::Space(&space_id),
                        )
                        .await;
                    return Ok((now_ms(), requested, device.ok_or("queued_join_pending")?));
                }
                other => return Err(format!("redeem_join_link answered {other:?}")),
            }
            if Instant::now() >= deadline {
                return Err("join_request_never_admitted".to_owned());
            }
            if !approved {
                approved = self
                    .approve_request(space, &space_id, &member_id, &host)
                    .await?;
            }
            tokio::time::sleep(Duration::from_secs(3)).await;
        }
    }

    /// Finds `requester`'s pending request on an owner device (the link's
    /// host first) and approves it.
    async fn approve_request(
        &self,
        space: &PlanSpace,
        space_id: &str,
        requester: &str,
        host: &str,
    ) -> Result<bool, String> {
        let deadline = Instant::now() + Self::secs(self.config.timeouts.request_arrival_s);
        let owner_devices = self.account(&space.owner).devices.clone();
        loop {
            let mut devices = vec![host.to_owned()];
            devices.extend(
                owner_devices
                    .iter()
                    .filter(|device| *device != host)
                    .cloned(),
            );
            for device in devices {
                let Some(slot) = self.fleet.slot(&device) else {
                    continue;
                };
                if !slot.is_online() {
                    continue;
                }
                let Ok(pending) = self
                    .fleet
                    .call(
                        &slot,
                        "pending_requests",
                        json!({ "spaceId": space_id }),
                        self.command_timeout(),
                    )
                    .await
                else {
                    continue;
                };
                let listed = pending.result["requests"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .any(|request| request["requesterAccountId"] == requester);
                if !listed {
                    continue;
                }
                let approved = self
                    .act(Act {
                        kind: "approve_request",
                        key: &space.id,
                        account: &space.owner,
                        pref: 0,
                        device: Some(&device),
                        cmd: "approve_request",
                        args: json!({ "spaceId": space_id, "requester": requester }),
                        timeout: self.command_timeout(),
                        retry: Retry::Always,
                    })
                    .await;
                if approved.is_ok() {
                    return Ok(true);
                }
            }
            if Instant::now() >= deadline {
                return Err("join_request_never_listed".to_owned());
            }
            tokio::time::sleep(Duration::from_secs(2)).await;
        }
    }

    // -- The activity window --------------------------------------------------

    fn t0(&self) -> Instant {
        *self.t0.get().expect("activity started")
    }

    /// The activity window's start, once it began.
    pub async fn activity_started(&self) -> Instant {
        loop {
            if let Some(t0) = self.t0.get() {
                return *t0;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }

    /// Waits until `offset_ms` into the activity window.
    pub async fn at(&self, offset_ms: u64) {
        tokio::time::sleep_until(self.t0() + Duration::from_millis(offset_ms)).await;
    }

    pub async fn activity(self: &Arc<Self>) {
        let _ = self.t0.set(Instant::now());
        ledger::lock(&self.ledger).activity_start = Some(now_ms());
        self.progress(&format!(
            "activity window: {} DMs, {} channel messages, {} churn events over {}s",
            self.plan.dms.len(),
            self.plan.space_msgs.len(),
            self.plan.churn.len(),
            self.plan.activity_ms / 1_000
        ));
        let mut tasks = tokio::task::JoinSet::new();
        for dm in self.plan.dms.clone() {
            let exec = Arc::clone(self);
            tasks.spawn(async move { exec.run_dm(&dm).await });
        }
        for message in self.plan.space_msgs.clone() {
            let exec = Arc::clone(self);
            tasks.spawn(async move { exec.run_space_message(&message).await });
        }
        for friendship in self
            .plan
            .friendships
            .iter()
            .filter(|f| f.at_ms.is_some())
            .cloned()
        {
            let exec = Arc::clone(self);
            tasks.spawn(async move {
                exec.at(friendship.at_ms.unwrap_or(0)).await;
                exec.befriend(&friendship, "befriend").await;
            });
        }
        for space in self.plan.spaces.clone() {
            for member in space
                .members
                .iter()
                .filter(|member| member.at_ms.is_some())
                .cloned()
            {
                let exec = Arc::clone(self);
                let space = space.clone();
                tasks.spawn(async move {
                    exec.at(member.at_ms.unwrap_or(0)).await;
                    exec.join(&space, &member).await;
                });
            }
            let exec = Arc::clone(self);
            tasks.spawn(async move { exec.run_space_governance(&space).await });
        }
        if let Some(block) = self.plan.block.clone() {
            let exec = Arc::clone(self);
            tasks.spawn(async move { exec.run_block(&block).await });
        }
        for churn in self.plan.churn.clone() {
            let exec = Arc::clone(self);
            tasks.spawn(async move { exec.run_churn(&churn).await });
        }
        for voice in self.plan.voice.clone() {
            for speaker in voice.speakers.clone() {
                let exec = Arc::clone(self);
                let voice = voice.clone();
                tasks.spawn(async move { exec.run_voice_speaker(&voice, &speaker).await });
            }
            for session in voice.sessions.clone() {
                let exec = Arc::clone(self);
                let voice = voice.clone();
                tasks.spawn(async move { exec.run_voice_session(&voice, &session).await });
            }
            let exec = Arc::clone(self);
            tasks.spawn(async move { exec.run_voice_census(&voice).await });
        }
        let total = tasks.len();
        let reporter = {
            let exec = Arc::clone(self);
            tokio::spawn(async move {
                loop {
                    tokio::time::sleep(Duration::from_secs(30)).await;
                    let ledger = ledger::lock(&exec.ledger);
                    let sent = ledger
                        .items
                        .values()
                        .filter(|item| item.outcome == "ok")
                        .count();
                    let failed = ledger
                        .items
                        .values()
                        .filter(|item| item.outcome == "failed")
                        .count();
                    let offline = exec.fleet.slots().filter(|slot| !slot.is_online()).count();
                    let seen = ledger.seen_events;
                    drop(ledger);
                    exec.progress(&format!(
                        "activity: {sent} items sent, {failed} failed, {offline} bots offline, {seen} seen events"
                    ));
                }
            })
        };
        let hard_deadline =
            self.t0() + Duration::from_millis(self.plan.activity_ms) + Duration::from_secs(900);
        let mut finished = 0;
        loop {
            match tokio::time::timeout_at(hard_deadline, tasks.join_next()).await {
                Ok(Some(_)) => finished += 1,
                Ok(None) => break,
                Err(_) => {
                    self.progress(&format!(
                        "activity overran by 15 minutes; abandoning {} of {total} tasks",
                        total - finished
                    ));
                    tasks.abort_all();
                    break;
                }
            }
        }
        reporter.abort();
        self.progress("activity window done");
    }

    pub(super) async fn wait_until(&self, wait: Duration, check: impl Fn() -> bool) -> bool {
        let deadline = Instant::now() + wait;
        loop {
            if check() {
                return true;
            }
            if Instant::now() >= deadline {
                return false;
            }
            tokio::time::sleep(Duration::from_millis(500)).await;
        }
    }

    fn file_args(files: &[PlanFile]) -> Value {
        Value::Array(
            files
                .iter()
                .map(|file| match &file.kind {
                    Some(kind) => json!({
                        "name": file.name, "size": file.size, "seed": file.seed, "kind": kind,
                    }),
                    None => json!({ "name": file.name, "size": file.size, "seed": file.seed }),
                })
                .collect(),
        )
    }

    /// The files of a send, with the SHA-256 the orchestrator computes
    /// itself from each file's seed; a bot that wrote other bytes is a
    /// harness fault, logged.
    fn file_records(&self, answer: Option<&Answer>, files: &[PlanFile]) -> Vec<FileRecord> {
        let reported = answer
            .and_then(|answer| answer.result["files"].as_array().cloned())
            .unwrap_or_default();
        files
            .iter()
            .map(|file| {
                let entry = reported
                    .iter()
                    .find(|entry| entry["name"] == file.name.as_str());
                if let Some(kind) = file.kind.as_deref().filter(|kind| *kind != "bin") {
                    // A typed payload: the bytes the send carries (a photo's
                    // metadata stripped), as the bot reported them, else made
                    // again here from the seed.
                    let (sha256, size) = entry
                        .and_then(|entry| {
                            Some((
                                entry["sha256"].as_str()?.to_owned(),
                                entry["size"].as_u64()?,
                            ))
                        })
                        .or_else(|| typed_file_hash(kind, file.seed, file.size))
                        .unwrap_or_default();
                    return FileRecord {
                        name: file.name.clone(),
                        size,
                        sha256,
                    };
                }
                let sha256 = crate::files::random_sha256(file.seed, file.size);
                let written = entry.and_then(|entry| entry["sha256"].as_str());
                if written.is_some_and(|written| written != sha256) {
                    self.progress(&format!(
                        "harness fault: {} was written with another hash",
                        file.name
                    ));
                }
                FileRecord {
                    name: file.name.clone(),
                    size: file.size,
                    sha256,
                }
            })
            .collect()
    }

    fn record_item(&self, item: ItemRecord) {
        self.log.write(
            &json!({ "at": now_ms(), "event": "item", "key": item.key, "outcome": item.outcome }),
        );
        ledger::lock(&self.ledger)
            .items
            .insert(item.nonce.clone(), item);
    }

    fn record_change(&self, nonce: &str, change: ChangeRecord) {
        if let Some(item) = ledger::lock(&self.ledger).items.get_mut(nonce) {
            item.changes.push(change);
        }
    }

    async fn run_dm(&self, dm: &PlanDm) {
        self.at(dm.at_ms).await;
        let mut item = ItemRecord {
            key: dm.key.clone(),
            nonce: dm.nonce.clone(),
            kind: "dm".to_owned(),
            from: dm.from.clone(),
            to: Some(dm.to.clone()),
            text: dm.text.clone(),
            outcome: "skipped".to_owned(),
            ..ItemRecord::default()
        };
        let friends = self
            .wait_until(Duration::from_secs(90), || {
                self.friends_now(&dm.from, &dm.to)
            })
            .await;
        let Some(peer) = self.real_account(&dm.to) else {
            item.error = Some("account_missing".to_owned());
            self.record_item(item);
            return;
        };
        if !friends {
            item.error = Some("not_friends".to_owned());
            self.record_item(item);
            return;
        }
        let (cmd, args, timeout) = if dm.files.is_empty() {
            (
                "send_dm",
                json!({ "peer": peer, "text": dm.text }),
                self.command_timeout(),
            )
        } else {
            (
                "send_dm_files",
                json!({ "peer": peer, "text": dm.text, "files": Self::file_args(&dm.files) }),
                Self::secs(self.config.timeouts.attachment_s),
            )
        };
        let (device, waited, preferred) = self
            .qualified_device(
                &dm.from,
                dm.device_pref,
                Duration::from_secs(60),
                Probe::Friend(&peer),
            )
            .await;
        item.qualify_wait_ms = Some(waited);
        if device.is_none() {
            item.note = Some("no device of the sender listed the friend within 60s".to_owned());
        } else if !preferred {
            item.note = Some("the preferred device did not list the friend yet".to_owned());
        }
        let sent = self
            .act(Act {
                kind: cmd,
                key: &dm.key,
                account: &dm.from,
                pref: dm.device_pref,
                device: device.as_deref(),
                cmd,
                args,
                timeout,
                retry: Retry::Safe,
            })
            .await;
        match sent {
            Ok(done) => {
                item.outcome = "ok".to_owned();
                item.device = Some(done.device.clone());
                item.sent_at = Some(done.answer.started_ms);
                item.done_at = Some(done.answer.finished_ms);
                item.attempts = done.attempts;
                item.delivery_path = done.answer.result["deliveryPath"]
                    .as_str()
                    .map(str::to_owned);
                item.files = self.file_records(Some(&done.answer), &dm.files);
            }
            Err(failed) => {
                item.outcome = if failed.ambiguous {
                    "ambiguous"
                } else {
                    "failed"
                }
                .to_owned();
                item.device = failed.device.clone();
                item.sent_at = Some(now_ms());
                item.attempts = failed.attempts;
                item.error = Some(failed.error.code());
                item.files = self.file_records(None, &dm.files);
            }
        }
        let sent_ok = item.outcome == "ok" || item.outcome == "ambiguous";
        self.record_item(item);
        if !sent_ok {
            return;
        }
        let mut followups: Vec<(u64, Followup)> = Vec::new();
        if let Some(edit) = &dm.edit {
            followups.push((edit.at_ms, Followup::Edit(edit.clone())));
        }
        if let Some(at) = dm.delete_at_ms {
            followups.push((at, Followup::Delete));
        }
        for reaction in &dm.reactions {
            followups.push((reaction.at_ms, Followup::React(reaction.clone())));
        }
        followups.sort_by_key(|(at, _)| *at);
        for (at, followup) in followups {
            self.at(at).await;
            self.dm_followup(dm, &peer, followup).await;
        }
    }

    async fn dm_followup(&self, dm: &PlanDm, recipient_id: &str, followup: Followup) {
        let (kind, by, pref, cmd, args, emoji, nonce, text) = match &followup {
            Followup::Edit(edit) => (
                "edit",
                dm.from.clone(),
                edit.device_pref,
                "edit_dm",
                json!({ "peer": recipient_id, "nonce": dm.nonce, "text": edit.text }),
                None,
                Some(edit.nonce.clone()),
                Some(edit.text.clone()),
            ),
            Followup::Delete => (
                "delete",
                dm.from.clone(),
                dm.delete_device_pref.unwrap_or(dm.device_pref),
                "delete_dm",
                json!({ "peer": recipient_id, "nonce": dm.nonce }),
                None,
                None,
                None,
            ),
            Followup::React(reaction) => {
                let peer = if reaction.by == dm.from {
                    recipient_id.to_owned()
                } else {
                    self.real_account(&dm.from).unwrap_or_default()
                };
                (
                    "react",
                    reaction.by.clone(),
                    reaction.device_pref,
                    "react_dm",
                    json!({ "peer": peer, "nonce": dm.nonce, "emoji": reaction.emoji, "present": true }),
                    Some(reaction.emoji.clone()),
                    None,
                    None,
                )
            }
            Followup::Pin(_) => return,
        };
        let started = now_ms();
        let result = self
            .act(Act {
                kind: &format!("dm_{kind}"),
                key: &dm.key,
                account: &by,
                pref,
                device: None,
                cmd,
                args,
                timeout: self.command_timeout(),
                retry: Retry::Always,
            })
            .await;
        self.record_change(
            &dm.nonce,
            change_record(kind, &by, started, emoji, nonce, text, result),
        );
    }

    /// The account ids and composer references of a message's mentions:
    /// each `@<display name>` in the text names that member.
    fn mention_references(&self, message: &PlanSpaceMsg) -> (Vec<String>, Vec<Value>) {
        let mut mentions = Vec::new();
        let mut references = Vec::new();
        for account in &message.mentions {
            let Some(id) = self.real_account(account) else {
                continue;
            };
            let name = format!("@{}", self.account(account).display_name);
            let Some(at) = message.text.find(&name) else {
                continue;
            };
            let start = message.text[..at].encode_utf16().count();
            let end = start + name.encode_utf16().count();
            references.push(json!({ "start": start, "end": end, "kind": "member", "id": id }));
            mentions.push(id);
        }
        (mentions, references)
    }

    /// The author's device shows "typing" in the message's channel (best
    /// effort: a person who types and gets no indicator still sends).
    async fn show_typing(&self, message: &PlanSpaceMsg) {
        let (space_id, channel_id) = {
            let ledger = ledger::lock(&self.ledger);
            let record = ledger.spaces.get(&message.space);
            (
                record.and_then(|record| record.space_id.clone()),
                record.and_then(|record| {
                    record
                        .channels
                        .get(message.channel as usize)
                        .cloned()
                        .flatten()
                }),
            )
        };
        let (Some(space_id), Some(channel_id)) = (space_id, channel_id) else {
            return;
        };
        let devices = &self.account(&message.author).devices;
        let device = &devices[message.device_pref as usize % devices.len()];
        if let Some(slot) = self.fleet.slot(device)
            && slot.is_online()
        {
            let _ = self
                .fleet
                .call(
                    &slot,
                    "bloat_typing",
                    json!({ "spaceId": space_id, "channelId": channel_id, "typing": true }),
                    Duration::from_secs(10),
                )
                .await;
        }
    }

    async fn run_space_message(&self, message: &PlanSpaceMsg) {
        if message.typing_ms > 0 {
            self.at(message.at_ms.saturating_sub(message.typing_ms))
                .await;
            self.show_typing(message).await;
        }
        self.at(message.at_ms).await;
        let space = self
            .plan
            .spaces
            .iter()
            .find(|space| space.id == message.space)
            .expect("plan space")
            .clone();
        let mut item = ItemRecord {
            key: message.key.clone(),
            nonce: message.nonce.clone(),
            kind: "space".to_owned(),
            from: message.author.clone(),
            space: Some(message.space.clone()),
            text: message.text.clone(),
            outcome: "skipped".to_owned(),
            ..ItemRecord::default()
        };
        let member = self
            .wait_until(Duration::from_secs(90), || {
                self.is_member_now(&space, &message.author)
            })
            .await;
        let (space_id, channel_id) = {
            let ledger = ledger::lock(&self.ledger);
            let record = ledger.spaces.get(&message.space);
            (
                record.and_then(|record| record.space_id.clone()),
                record.and_then(|record| {
                    record
                        .channels
                        .get(message.channel as usize)
                        .cloned()
                        .flatten()
                }),
            )
        };
        item.channel.clone_from(&channel_id);
        let (Some(space_id), Some(channel_id)) = (space_id, channel_id) else {
            item.error = Some("space_or_channel_missing".to_owned());
            self.record_item(item);
            return;
        };
        if !member {
            item.error = Some("author_not_member".to_owned());
            self.record_item(item);
            return;
        }
        let (cmd, args, timeout) = if message.files.is_empty() {
            let mut args =
                json!({ "spaceId": space_id, "channelId": channel_id, "text": message.text });
            if let Some(parent) = message
                .reply_to
                .as_ref()
                .and_then(|key| self.plan.space_msgs.iter().find(|other| other.key == *key))
            {
                args["replyTo"] = json!(parent.nonce);
            }
            let (mentions, references) = self.mention_references(message);
            if !mentions.is_empty() {
                args["mentions"] = json!(mentions);
                args["references"] = json!(references);
            }
            ("send_space", args, self.command_timeout())
        } else {
            (
                "send_space_files",
                json!({
                    "spaceId": space_id,
                    "channelId": channel_id,
                    "text": message.text,
                    "files": Self::file_args(&message.files),
                }),
                Self::secs(self.config.timeouts.attachment_s),
            )
        };
        let (device, waited, preferred) = self
            .qualified_device(
                &message.author,
                message.device_pref,
                Duration::from_secs(60),
                Probe::Space(&space_id),
            )
            .await;
        item.qualify_wait_ms = Some(waited);
        if device.is_none() {
            item.note =
                Some("no device of the author listed the Space as joined within 60s".to_owned());
        } else if !preferred {
            item.note =
                Some("the preferred device did not list the Space as joined yet".to_owned());
        }
        let sent = self
            .act(Act {
                kind: cmd,
                key: &message.key,
                account: &message.author,
                pref: message.device_pref,
                device: device.as_deref(),
                cmd,
                args,
                timeout,
                retry: Retry::Safe,
            })
            .await;
        match sent {
            Ok(done) => {
                item.outcome = "ok".to_owned();
                item.device = Some(done.device.clone());
                item.sent_at = Some(done.answer.started_ms);
                item.created_at_ms = done.answer.result["createdAtMs"].as_u64();
                item.done_at = Some(done.answer.finished_ms);
                item.attempts = done.attempts;
                item.files = self.file_records(Some(&done.answer), &message.files);
            }
            Err(failed) => {
                item.outcome = if failed.ambiguous {
                    "ambiguous"
                } else {
                    "failed"
                }
                .to_owned();
                item.device = failed.device.clone();
                item.sent_at = Some(now_ms());
                item.attempts = failed.attempts;
                item.error = Some(failed.error.code());
                item.files = self.file_records(None, &message.files);
            }
        }
        let sent_ok = item.outcome == "ok" || item.outcome == "ambiguous";
        self.record_item(item);
        if !sent_ok {
            return;
        }
        let mut followups: Vec<(u64, Followup)> = Vec::new();
        if let Some(edit) = &message.edit {
            followups.push((edit.at_ms, Followup::Edit(edit.clone())));
        }
        if let Some(at) = message.delete_at_ms {
            followups.push((at, Followup::Delete));
        }
        for reaction in &message.reactions {
            followups.push((reaction.at_ms, Followup::React(reaction.clone())));
        }
        for pin in space.pins.iter().filter(|pin| pin.message == message.key) {
            followups.push((pin.at_ms, Followup::Pin(pin.device_pref.unwrap_or(0))));
        }
        followups.sort_by_key(|(at, _)| *at);
        for (at, followup) in followups {
            self.at(at).await;
            self.space_followup(&space, message, &space_id, &channel_id, followup)
                .await;
        }
    }

    async fn space_followup(
        &self,
        space: &PlanSpace,
        message: &PlanSpaceMsg,
        space_id: &str,
        channel_id: &str,
        followup: Followup,
    ) {
        let base = json!({ "spaceId": space_id, "channelId": channel_id, "nonce": message.nonce });
        let with = |extra: Value| {
            let mut args = base.clone();
            if let (Some(args), Some(extra)) = (args.as_object_mut(), extra.as_object()) {
                for (key, value) in extra {
                    args.insert(key.clone(), value.clone());
                }
            }
            args
        };
        let (kind, by, pref, cmd, args, emoji, nonce, text) = match &followup {
            Followup::Edit(edit) => (
                "edit",
                message.author.clone(),
                edit.device_pref,
                "edit_space",
                with(json!({ "text": edit.text })),
                None,
                Some(edit.nonce.clone()),
                Some(edit.text.clone()),
            ),
            Followup::Delete => (
                "delete",
                message.author.clone(),
                message.delete_device_pref.unwrap_or(message.device_pref),
                "delete_space",
                base.clone(),
                None,
                None,
                None,
            ),
            Followup::React(reaction) => (
                "react",
                reaction.by.clone(),
                reaction.device_pref,
                "react_space",
                with(json!({ "emoji": reaction.emoji, "present": true })),
                Some(reaction.emoji.clone()),
                None,
                None,
            ),
            Followup::Pin(pref) => (
                "pin",
                space.owner.clone(),
                *pref,
                "pin_space",
                base.clone(),
                None,
                None,
                None,
            ),
        };
        if !self.is_member_now(space, &by) {
            self.record_change(
                &message.nonce,
                ChangeRecord {
                    kind: kind.to_owned(),
                    by,
                    outcome: "skipped".to_owned(),
                    error: Some("not_member".to_owned()),
                    ..ChangeRecord::default()
                },
            );
            return;
        }
        let started = now_ms();
        let result = self
            .act(Act {
                kind: &format!("space_{kind}"),
                key: &message.key,
                account: &by,
                pref,
                device: None,
                cmd,
                args,
                timeout: self.command_timeout(),
                retry: Retry::Always,
            })
            .await;
        self.record_change(
            &message.nonce,
            change_record(kind, &by, started, emoji, nonce, text, result),
        );
    }

    /// The role changes, the kick, the leave and the new channels of one
    /// Space, at their times (at equal times in that order).
    async fn run_space_governance(&self, space: &PlanSpace) {
        const ROLE: u8 = 0;
        const KICK: u8 = 1;
        const LEAVE: u8 = 2;
        const CHANNEL: u8 = 3;
        let mut events: Vec<(u64, u8, usize)> = Vec::new();
        for (index, role) in space.roles.iter().enumerate() {
            events.push((role.at_ms, ROLE, index));
        }
        if let Some(kick) = &space.kick {
            events.push((kick.at_ms, KICK, 0));
        }
        if let Some(leave) = &space.leave {
            events.push((leave.at_ms, LEAVE, 0));
        }
        for (index, channel) in space.new_channels.iter().enumerate() {
            events.push((channel.at_ms, CHANNEL, index));
        }
        events.sort_unstable();
        for (at, which, index) in events {
            self.at(at).await;
            let Some(space_id) = self.space_id(&space.id) else {
                return;
            };
            match which {
                CHANNEL => self.create_channel(space, &space_id, index).await,
                KICK | LEAVE => {
                    let removal = if which == KICK {
                        space.kick.as_ref()
                    } else {
                        space.leave.as_ref()
                    };
                    let Some(removal) = removal else { continue };
                    if !self.is_member_now(space, &removal.account) {
                        continue;
                    }
                    let Some(target) = self.real_account(&removal.account) else {
                        continue;
                    };
                    self.prefetch_before_removal(
                        space,
                        &space_id,
                        &removal.account,
                        if which == KICK { "kick" } else { "leave" },
                    )
                    .await;
                    let (kind, actor, cmd, args) = if which == KICK {
                        (
                            "kick",
                            space.owner.clone(),
                            "kick",
                            json!({ "spaceId": space_id, "accountId": target }),
                        )
                    } else {
                        (
                            "leave",
                            removal.account.clone(),
                            "leave",
                            json!({ "spaceId": space_id }),
                        )
                    };
                    let done = self
                        .act(Act {
                            kind,
                            key: &space.id,
                            account: &actor,
                            pref: 0,
                            device: None,
                            cmd,
                            args,
                            timeout: self.command_timeout(),
                            retry: Retry::Always,
                        })
                        .await;
                    if let Ok(done) = done {
                        ledger::lock(&self.ledger)
                            .spaces
                            .get_mut(&space.id)
                            .expect("space record")
                            .removed
                            .insert(
                                removal.account.clone(),
                                (kind.to_owned(), done.answer.started_ms),
                            );
                    }
                }
                _ => {
                    let Some(role) = space.roles.get(index) else {
                        continue;
                    };
                    if !self.is_member_now(space, &role.target) {
                        continue;
                    }
                    let Some(target) = self.real_account(&role.target) else {
                        continue;
                    };
                    let defined = self
                        .act(Act {
                            kind: "define_role",
                            key: &space.id,
                            account: &space.owner,
                            pref: 0,
                            device: None,
                            cmd: "define_role",
                            args: json!({ "spaceId": space_id, "name": role.name, "permissions": role.permissions }),
                            timeout: self.command_timeout(),
                            retry: Retry::Never,
                        })
                        .await;
                    let Ok(defined) = defined else { continue };
                    let role_id = defined.answer.result["roleId"]
                        .as_str()
                        .unwrap_or_default()
                        .to_owned();
                    let assigned = self
                        .act(Act {
                            kind: "assign_role",
                            key: &space.id,
                            account: &space.owner,
                            pref: 0,
                            device: Some(&defined.device),
                            cmd: "assign_role",
                            args: json!({ "spaceId": space_id, "roleId": role_id, "accountId": target }),
                            timeout: self.command_timeout(),
                            retry: Retry::Always,
                        })
                        .await;
                    if let Ok(assigned) = assigned {
                        ledger::lock(&self.ledger)
                            .spaces
                            .get_mut(&space.id)
                            .expect("space record")
                            .roles
                            .push((role_id, role.target.clone(), assigned.answer.finished_ms));
                    }
                }
            }
        }
    }

    /// Creates `space`'s new text channel `index` from an owner device and
    /// records its id, so every member device is expected to list it.
    async fn create_channel(&self, space: &PlanSpace, space_id: &str, index: usize) {
        let Some(channel) = space.new_channels.get(index) else {
            return;
        };
        let created = self
            .act(Act {
                kind: "create_channel",
                key: &space.id,
                account: &space.owner,
                pref: 0,
                device: None,
                cmd: "create_channel",
                args: json!({ "spaceId": space_id, "name": channel.name }),
                timeout: self.command_timeout(),
                retry: Retry::Never,
            })
            .await;
        if let Ok(done) = created
            && let Some(channel_id) = done.answer.result["channelId"].as_str()
            && let Some(record) = ledger::lock(&self.ledger).spaces.get_mut(&space.id)
        {
            record.created_channels.push(CreatedChannel {
                name: channel.name.clone(),
                channel_id: channel_id.to_owned(),
                at: done.answer.finished_ms,
            });
        }
    }

    /// Before `author` leaves `space` or is kicked from it, up to
    /// [`PREFETCH_MEMBERS`] other members who stay -- never all of them, when
    /// more than one stays -- open up to [`PREFETCH_FILES`] of the author's
    /// files there that their history entitles them to read
    /// ([`super::verify::history_entitles`], using the reported channel history),
    /// as people who saw them would have: the Space then has
    /// holders besides the author, and the file check expects those files
    /// to stay fetchable by the members who did not open them
    /// (`file_fetch_failed`), while a file nobody opened
    /// before the removal has no holder left (`file_unheld_after_author_left`,
    /// soft). Each fetch goes through the viewer's download, export and hash
    /// (`fetch_verify`); what it gave lands in the Space's ledger record.
    async fn prefetch_before_removal(
        &self,
        space: &PlanSpace,
        space_id: &str,
        author: &str,
        kind: &str,
    ) {
        let Some(exec) = self.me.upgrade() else {
            return;
        };
        let leaving: BTreeSet<&str> = [space.kick.as_ref(), space.leave.as_ref()]
            .into_iter()
            .flatten()
            .map(|removal| removal.account.as_str())
            .collect();
        let mut fetchers: Vec<String> = std::iter::once(&space.owner)
            .chain(space.members.iter().map(|member| &member.account))
            .filter(|account| account.as_str() != author && !leaving.contains(account.as_str()))
            .filter(|account| self.is_member_now(space, account))
            .cloned()
            .collect();
        fetchers.sort();
        fetchers.dedup();
        crate::prng::Rng::stream(self.config.seed, &format!("prefetch-{}-{author}", space.id))
            .shuffle(&mut fetchers);
        // At least one member that stays never opens them here, so the file
        // check sees a member fetch them from the others after the removal.
        let openers = fetchers.len().saturating_sub(1).clamp(1, PREFETCH_MEMBERS);
        fetchers.truncate(openers);
        for account in &fetchers {
            if let Some(device) = self
                .account(account)
                .devices
                .iter()
                .find(|device| self.fleet.slot(device).is_some_and(|slot| slot.is_online()))
            {
                let _ = self.refresh_history(&space.id, account, device).await;
            }
        }
        // Each opener opens only what its current signed channel history shows.
        let per_fetcher: Vec<(String, Vec<PrefetchFile>)> = {
            let ledger = ledger::lock(&self.ledger);
            let Some(record) = ledger.spaces.get(&space.id) else {
                return;
            };
            let mut items: Vec<&ItemRecord> = ledger
                .items
                .values()
                .filter(|item| {
                    item.kind == "space"
                        && item.space.as_deref() == Some(space.id.as_str())
                        && item.from == author
                        && item.outcome == "ok"
                        && item.channel.is_some()
                        && !item
                            .changes
                            .iter()
                            .any(|change| change.kind == "delete" && change.outcome != "failed")
                })
                .collect();
            items.sort_by_key(|item| item.sent_at);
            fetchers
                .into_iter()
                .map(|account| {
                    let files: Vec<PrefetchFile> = items
                        .iter()
                        .filter(|item| {
                            item.created_at_ms.is_some_and(|created| {
                                super::verify::history_entitles(
                                    record,
                                    &account,
                                    item.channel.as_deref().unwrap_or_default(),
                                    created,
                                )
                            })
                        })
                        .flat_map(|item| {
                            item.files.iter().map(|file| PrefetchFile {
                                nonce: item.nonce.clone(),
                                channel: item.channel.clone().unwrap_or_default(),
                                file: file.name.clone(),
                                sha256: file.sha256.clone(),
                            })
                        })
                        .take(PREFETCH_FILES)
                        .collect();
                    (account, files)
                })
                .filter(|(_, files)| !files.is_empty())
                .collect()
        };
        if per_fetcher.is_empty() {
            return;
        }
        self.progress(&format!(
            "{} member(s) open up to {} of {author}'s files in {} they may read before the {kind}",
            per_fetcher.len(),
            per_fetcher
                .iter()
                .map(|(_, files)| files.len())
                .max()
                .unwrap_or(0),
            space.id
        ));
        let mut tasks = tokio::task::JoinSet::new();
        for (account, files) in per_fetcher {
            let exec = Arc::clone(&exec);
            let items: Vec<Value> = files
                .iter()
                .map(|file| {
                    json!({
                        "key": format!("{}/{}", file.nonce, file.file),
                        "kind": "space",
                        "spaceId": space_id,
                        "channelId": file.channel,
                        "nonce": file.nonce,
                        "fileName": file.file,
                        "timeoutMs": 60_000,
                    })
                })
                .collect();
            tasks.spawn(async move {
                let Some(slot) = exec.pick_device(&account, 0, Duration::from_secs(30)).await
                else {
                    return (account, None, files, Err("bot_offline".to_owned()));
                };
                let answer = {
                    let _permit = exec.slots.acquire().await;
                    exec.fleet
                        .call(
                            &slot,
                            "fetch_verify",
                            json!({ "items": items }),
                            Self::secs(exec.config.timeouts.attachment_s),
                        )
                        .await
                };
                let results = answer
                    .map(|answer| {
                        answer.result["results"]
                            .as_array()
                            .cloned()
                            .unwrap_or_default()
                    })
                    .map_err(|error| error.code());
                (account, Some(slot.id.clone()), files, results)
            });
        }
        let at = now_ms();
        let mut records = Vec::new();
        while let Some(joined) = tasks.join_next().await {
            let Ok((account, device, files, results)) = joined else {
                continue;
            };
            for (index, opened) in files.iter().enumerate() {
                let (ok, error) = match &results {
                    Err(error) => (false, Some(error.clone())),
                    Ok(results) => match results.get(index) {
                        Some(result) if result["ok"] == true => {
                            if result["sha256"].as_str() == Some(opened.sha256.as_str()) {
                                (true, None)
                            } else {
                                (false, Some("hash_mismatch".to_owned()))
                            }
                        }
                        Some(result) => (
                            false,
                            Some(format!(
                                "{} {}",
                                result["error"].as_str().unwrap_or_default(),
                                result["detail"].as_str().unwrap_or_default()
                            )),
                        ),
                        None => (false, Some("no_result".to_owned())),
                    },
                };
                records.push(PrefetchRecord {
                    author: author.to_owned(),
                    account: account.clone(),
                    device: device.clone().unwrap_or_default(),
                    item: opened.nonce.clone(),
                    file: opened.file.clone(),
                    at,
                    ok,
                    error,
                });
            }
        }
        for record in &records {
            self.log
                .write(&json!({ "at": record.at, "event": "prefetch", "prefetch": record }));
        }
        if let Some(space) = ledger::lock(&self.ledger).spaces.get_mut(&space.id) {
            space.prefetched.extend(records);
        }
    }

    /// The block: the blocker blocks, the blocked one tries a DM (which must
    /// not reach the blocker), the blocker unblocks, and they befriend again.
    async fn run_block(&self, block: &PlanBlock) {
        self.at(block.at_ms).await;
        let mut record = BlockRecord {
            blocker: block.blocker.clone(),
            blocked: block.blocked.clone(),
            ..BlockRecord::default()
        };
        let (Some(blocker_id), Some(blocked_id)) = (
            self.real_account(&block.blocker),
            self.real_account(&block.blocked),
        ) else {
            record.error = Some("account_missing".to_owned());
            ledger::lock(&self.ledger).block = Some(record);
            return;
        };
        let blocked = self
            .act(Act {
                kind: "block",
                key: "block",
                account: &block.blocker,
                pref: 0,
                device: None,
                cmd: "block",
                args: json!({ "peer": blocked_id }),
                timeout: self.command_timeout(),
                retry: Retry::Always,
            })
            .await;
        match blocked {
            Ok(done) => record.blocked_at = Some(done.answer.started_ms),
            Err(failed) => {
                record.error = Some(format!("block: {}", failed.error.code()));
                ledger::lock(&self.ledger).block = Some(record);
                return;
            }
        }
        ledger::lock(&self.ledger).block = Some(record.clone());
        tokio::time::sleep(Duration::from_secs(10)).await;
        let text = format!(
            "{} probe while blocked",
            crate::nonce::item_marker(&block.probe_nonce)
        );
        let mut probe = ItemRecord {
            key: block.probe_key.clone(),
            nonce: block.probe_nonce.clone(),
            kind: "dm".to_owned(),
            from: block.blocked.clone(),
            to: Some(block.blocker.clone()),
            text: text.clone(),
            forbidden_for_recipient: true,
            ..ItemRecord::default()
        };
        let sent = self
            .act(Act {
                kind: "send_dm_blocked",
                key: &block.probe_key,
                account: &block.blocked,
                pref: 0,
                device: None,
                cmd: "send_dm",
                args: json!({ "peer": blocker_id, "text": text }),
                timeout: self.command_timeout(),
                retry: Retry::Optional,
            })
            .await;
        match sent {
            Ok(done) => {
                probe.outcome = "ok".to_owned();
                probe.device = Some(done.device);
                probe.sent_at = Some(done.answer.started_ms);
                probe.delivery_path = done.answer.result["deliveryPath"]
                    .as_str()
                    .map(str::to_owned);
            }
            Err(failed) => {
                probe.outcome = "expected_refusal".to_owned();
                probe.error = Some(failed.error.code());
            }
        }
        self.record_item(probe);
        self.at(block.at_ms + block.unblock_after_ms).await;
        let unblocked = self
            .act(Act {
                kind: "unblock",
                key: "block",
                account: &block.blocker,
                pref: 0,
                device: None,
                cmd: "unblock",
                args: json!({ "peer": blocked_id }),
                timeout: self.command_timeout(),
                retry: Retry::Always,
            })
            .await;
        match unblocked {
            Ok(done) => record.unblocked_at = Some(done.answer.started_ms),
            Err(failed) => {
                record.error = Some(format!("unblock: {}", failed.error.code()));
                ledger::lock(&self.ledger).block = Some(record);
                return;
            }
        }
        ledger::lock(&self.ledger).block = Some(record.clone());
        let refriend = PlanFriendship {
            id: "refriend".to_owned(),
            requester: block.blocker.clone(),
            target: block.blocked.clone(),
            method: block.refriend_method.clone(),
            at_ms: None,
        };
        self.befriend(&refriend, "refriend").await;
        let refriended = ledger::lock(&self.ledger)
            .friends
            .iter()
            .rev()
            .find(|friend| friend.purpose == "refriend")
            .and_then(|friend| friend.decided_at);
        record.refriended_at = refriended;
        ledger::lock(&self.ledger).block = Some(record);
    }

    async fn run_churn(&self, churn: &PlanChurn) {
        self.at(churn.at_ms).await;
        let mut record = ChurnRecord {
            device: churn.device.clone(),
            mode: churn.mode.clone(),
            planned_at_ms: churn.at_ms,
            ..ChurnRecord::default()
        };
        if self.fleet.slot(&churn.device).is_none() {
            return;
        }
        if !self.take_down(&mut record).await {
            ledger::lock(&self.ledger).churn.push(record);
            return;
        }
        tokio::time::sleep(Duration::from_millis(churn.down_ms)).await;
        self.bring_up(&mut record).await;
        ledger::lock(&self.ledger).churn.push(record);
    }

    /// Takes `record.device` down by `record.mode` (`kill`: TerminateProcess
    /// or kill -9; else a graceful quit) and notes when; false, noted as
    /// skipped, when it was not online.
    pub async fn take_down(&self, record: &mut ChurnRecord) -> bool {
        let Some(slot) = self.fleet.slot(&record.device) else {
            return false;
        };
        if !slot.is_online() {
            record.skipped = Some("not_online".to_owned());
            return false;
        }
        record.down_at = Some(now_ms());
        self.log.write(&json!({ "at": now_ms(), "event": "churn_down", "device": record.device, "mode": record.mode }));
        if record.mode == "kill" {
            self.fleet.kill(&slot).await;
        } else {
            self.fleet.quit(&slot, Duration::from_secs(30)).await;
        }
        true
    }

    /// Starts `record.device` again on its data directory and waits for its
    /// ready event (up to `timeouts.startup_s`), noting both times.
    pub async fn bring_up(&self, record: &mut ChurnRecord) {
        let Some(slot) = self.fleet.slot(&record.device) else {
            return;
        };
        record.restart_at = Some(now_ms());
        if let Err(error) = self.fleet.start(&slot).await {
            record.skipped = Some(format!("restart failed: {error}"));
        } else if self
            .fleet
            .wait_online(&slot, Self::secs(self.config.timeouts.startup_s))
            .await
        {
            record.ready_at = Some(now_ms());
        }
        self.log.write(&json!({ "at": now_ms(), "event": "churn_up", "device": record.device, "ready": record.ready_at.is_some() }));
    }

    // -- Voice ----------------------------------------------------------------

    fn voice_channel_id(&self, space: &str, channel: &str) -> Option<(String, String)> {
        let ledger = ledger::lock(&self.ledger);
        let record = ledger.spaces.get(space)?;
        Some((
            record.space_id.clone()?,
            record.voice_channels.get(channel)?.clone(),
        ))
    }

    /// Joins `device` to `channel` and records the segment; answers its
    /// index in the ledger.
    #[allow(clippy::too_many_arguments)]
    async fn voice_enter(
        &self,
        voice: &PlanVoice,
        session: &str,
        role: &str,
        account: &str,
        device: &str,
        channel: &str,
        by_switch: bool,
    ) -> Option<usize> {
        let (space_id, channel_id) = self.voice_channel_id(&voice.space, channel)?;
        // A person joins voice from a device that shows the Space: wait (up
        // to two minutes) until this one lists it as joined.
        let wait_started = Instant::now();
        let mut space_listed_after_ms = by_switch.then_some(0);
        if !by_switch && let Some(slot) = self.fleet.slot(device) {
            let deadline = wait_started + Duration::from_secs(120);
            while Instant::now() < deadline {
                if let Ok(answer) = self
                    .fleet
                    .call(&slot, "spaces", json!({}), self.command_timeout())
                    .await
                    && answer.result["spaces"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .any(|listed| {
                            listed["spaceId"] == space_id.as_str() && listed["isMember"] == true
                        })
                {
                    space_listed_after_ms =
                        Some(u64::try_from(wait_started.elapsed().as_millis()).unwrap_or(u64::MAX));
                    break;
                }
                tokio::time::sleep(Duration::from_secs(2)).await;
            }
        }
        let device_id = ledger::lock(&self.ledger)
            .devices
            .get(device)
            .and_then(|record| record.device_id.clone());
        let index = {
            let mut ledger = ledger::lock(&self.ledger);
            ledger.voice.push(VoiceSegment {
                session: session.to_owned(),
                role: role.to_owned(),
                account: account.to_owned(),
                device: device.to_owned(),
                device_id,
                space: voice.space.clone(),
                channel: channel.to_owned(),
                channel_id: Some(channel_id.clone()),
                join_started_at: now_ms(),
                by_switch,
                space_listed_after_ms,
                ended_by: "open".to_owned(),
                ..VoiceSegment::default()
            });
            ledger.voice.len() - 1
        };
        let joined = self
            .act(Act {
                kind: if by_switch {
                    "voice_switch"
                } else {
                    "voice_join"
                },
                key: session,
                account,
                pref: 0,
                device: Some(device),
                cmd: "voice_join",
                args: json!({ "spaceId": space_id, "channelId": channel_id }),
                timeout: self.command_timeout(),
                // A device that never listed the Space is tried anyway (to
                // see what the app does), but its refusal is the soft
                // `voice_space_not_listed`, not a failed action.
                retry: if space_listed_after_ms.is_some() {
                    Retry::Never
                } else {
                    Retry::Optional
                },
            })
            .await;
        let mut ledger = ledger::lock(&self.ledger);
        let segment = &mut ledger.voice[index];
        match joined {
            Ok(done) => {
                segment.joined_at = Some(done.answer.finished_ms);
                Some(index)
            }
            Err(failed) => {
                segment.join_error = Some(format!(
                    "{} {}",
                    failed.error.code(),
                    failed.error.detail().unwrap_or_default()
                ));
                None
            }
        }
    }

    /// Ends segment `index`: by leaving (`leave`), or by the switch that
    /// already moved it (`switch`, at `at`).
    async fn voice_exit(&self, index: usize, account: &str, device: &str, session: &str, by: &str) {
        if by == "switch" {
            let mut ledger = ledger::lock(&self.ledger);
            let segment = &mut ledger.voice[index];
            segment.left_at = Some(now_ms());
            segment.ended_by = "switch".to_owned();
            return;
        }
        let left = self
            .act(Act {
                kind: "voice_leave",
                key: session,
                account,
                pref: 0,
                device: Some(device),
                cmd: "voice_leave",
                args: json!({}),
                timeout: self.command_timeout(),
                retry: Retry::Never,
            })
            .await;
        let mut ledger = ledger::lock(&self.ledger);
        let segment = &mut ledger.voice[index];
        match left {
            Ok(done) => {
                segment.left_at = Some(done.answer.started_ms);
                segment.ended_by = "leave".to_owned();
            }
            Err(failed) => {
                segment.leave_error = Some(failed.error.code());
                segment.left_at = Some(now_ms());
                segment.ended_by = "leave".to_owned();
            }
        }
    }

    /// A channel's speaker: in the channel for the whole voice window,
    /// sending the synthetic burst signal.
    async fn run_voice_speaker(&self, voice: &PlanVoice, speaker: &PlanVoiceSpeaker) {
        self.at(voice.start_ms).await;
        let channel = voice.channels[speaker.channel as usize].clone();
        let session = format!("{}-speaker-{}", voice.space, speaker.channel);
        let Some(slot) = self.fleet.slot(&speaker.device) else {
            return;
        };
        let _ = self
            .fleet
            .call(
                &slot,
                "voice_speaker",
                json!({ "on": true }),
                self.command_timeout(),
            )
            .await;
        if !self.config.voice.speaker_noise_suppression {
            let _ = self
                .fleet
                .call(
                    &slot,
                    "voice_noise_suppression",
                    json!({ "enabled": false }),
                    self.command_timeout(),
                )
                .await;
        }
        let entered = self
            .voice_enter(
                voice,
                &session,
                "speaker",
                &speaker.account,
                &speaker.device,
                &channel,
                false,
            )
            .await;
        self.at(voice.end_ms).await;
        if let Some(index) = entered {
            self.voice_exit(index, &speaker.account, &speaker.device, &session, "leave")
                .await;
        }
        let _ = self
            .fleet
            .call(
                &slot,
                "voice_speaker",
                json!({ "on": false }),
                self.command_timeout(),
            )
            .await;
    }

    /// A listener session: join, mute and unmute, maybe switch, leave.
    async fn run_voice_session(&self, voice: &PlanVoice, session: &PlanVoiceSession) {
        self.at(session.join_ms).await;
        let mut channel = session.channel;
        let Some(mut index) = self
            .voice_enter(
                voice,
                &session.id,
                "listener",
                &session.account,
                &session.device,
                &voice.channels[channel as usize],
                false,
            )
            .await
        else {
            return;
        };
        let mut events: Vec<(u64, Option<bool>)> = session
            .mutes
            .iter()
            .map(|(at, muted)| (*at, Some(*muted)))
            .collect();
        if let Some(switch) = &session.switch {
            events.push((switch.at_ms, None));
        }
        events.sort_by_key(|(at, _)| *at);
        for (at, event) in events {
            self.at(at).await;
            match event {
                Some(muted) => {
                    let flagged = self
                        .act(Act {
                            kind: "voice_flags",
                            key: &session.id,
                            account: &session.account,
                            pref: 0,
                            device: Some(&session.device),
                            cmd: "voice_flags",
                            args: json!({ "muted": muted, "deafened": false }),
                            timeout: self.command_timeout(),
                            retry: Retry::Never,
                        })
                        .await;
                    if let Ok(done) = flagged {
                        ledger::lock(&self.ledger).voice[index]
                            .flags
                            .push((done.answer.finished_ms, muted));
                    }
                }
                None => {
                    let to = session.switch.as_ref().map_or(channel, |switch| switch.to);
                    self.voice_exit(
                        index,
                        &session.account,
                        &session.device,
                        &session.id,
                        "switch",
                    )
                    .await;
                    channel = to;
                    match self
                        .voice_enter(
                            voice,
                            &session.id,
                            "listener",
                            &session.account,
                            &session.device,
                            &voice.channels[channel as usize],
                            true,
                        )
                        .await
                    {
                        Some(next) => index = next,
                        None => return,
                    }
                }
            }
        }
        self.at(session.leave_ms).await;
        self.voice_exit(
            index,
            &session.account,
            &session.device,
            &session.id,
            "leave",
        )
        .await;
    }

    /// Asks member devices who is in each voice channel, every
    /// `census_interval_s`, from the voice window's start until the changes
    /// after its end had time to converge.
    async fn run_voice_census(&self, voice: &PlanVoice) {
        self.at(voice.start_ms).await;
        let config = &self.config.voice;
        let stop = self.t0()
            + Duration::from_millis(voice.end_ms)
            + Duration::from_secs(
                config.membership_converge_s.max(config.missed_change_s)
                    + config.census_interval_s * 2,
            );
        let observers: Vec<String> = {
            let ledger = ledger::lock(&self.ledger);
            let space = ledger.spaces.get(&voice.space);
            let removed: BTreeSet<String> = space
                .map(|space| space.removed.keys().cloned().collect())
                .unwrap_or_default();
            let mut accounts: Vec<String> = space
                .map(|space| {
                    std::iter::once(space.owner.clone())
                        .chain(
                            space
                                .members
                                .iter()
                                .filter(|(_, member)| member.joined_at.is_some())
                                .map(|(account, _)| account.clone()),
                        )
                        .collect()
                })
                .unwrap_or_default();
            accounts.retain(|account| !removed.contains(account));
            accounts
                .iter()
                .flat_map(|account| self.account(account).devices.clone())
                .collect()
        };
        let channels: Vec<(String, String, String)> = voice
            .channels
            .iter()
            .filter_map(|name| {
                let (space_id, channel_id) = self.voice_channel_id(&voice.space, name)?;
                Some((name.clone(), space_id, channel_id))
            })
            .collect();
        if observers.is_empty() || channels.is_empty() {
            return;
        }
        let per_round = (config.census_observers as usize).clamp(1, observers.len());
        let mut round = 0_usize;
        while Instant::now() < stop {
            for offset in 0..per_round {
                let observer = &observers[(round * per_round + offset) % observers.len()];
                let Some(slot) = self.fleet.slot(observer) else {
                    continue;
                };
                if !slot.is_online() {
                    continue;
                }
                for (name, space_id, channel_id) in &channels {
                    let answer = self
                        .fleet
                        .call(
                            &slot,
                            "voice_participants",
                            json!({ "spaceId": space_id, "channelId": channel_id }),
                            Duration::from_secs(20),
                        )
                        .await;
                    let mut census = VoiceCensus {
                        at: now_ms(),
                        observer: observer.clone(),
                        space: voice.space.clone(),
                        channel: name.clone(),
                        ..VoiceCensus::default()
                    };
                    match answer {
                        Ok(answer) => {
                            census.at = answer.finished_ms;
                            for participant in answer.result["participants"]
                                .as_array()
                                .into_iter()
                                .flatten()
                            {
                                let Some(device) = participant["deviceId"].as_str() else {
                                    continue;
                                };
                                census.devices.push(device.to_owned());
                                let link = &participant["link"];
                                let state = match link["state"].as_str() {
                                    Some("connected") => format!(
                                        "connected:{}",
                                        link["path"].as_str().unwrap_or("unknown")
                                    ),
                                    Some(other) => other.to_owned(),
                                    None => "none".to_owned(),
                                };
                                census.links.insert(device.to_owned(), state);
                            }
                        }
                        Err(error) => census.error = Some(error.code()),
                    }
                    ledger::lock(&self.ledger).voice_census.push(census);
                }
            }
            round += 1;
            tokio::time::sleep(Duration::from_secs(config.census_interval_s.max(1))).await;
        }
    }

    /// Starts every bot that is not running and waits for all to be ready.
    pub async fn ensure_all_online(&self) -> usize {
        let mut tasks = tokio::task::JoinSet::new();
        for slot in self.fleet.slots() {
            if slot.is_online() {
                continue;
            }
            let slot = Arc::clone(slot);
            let fleet = Arc::clone(&self.fleet);
            let startup = Self::secs(self.config.timeouts.startup_s);
            tasks.spawn(async move {
                let _ = fleet.start(&slot).await;
                fleet.wait_online(&slot, startup).await
            });
        }
        while tasks.join_next().await.is_some() {}
        self.fleet.slots().filter(|slot| slot.is_online()).count()
    }
}

/// What a sending device must already show.
#[derive(Clone, Copy, Debug)]
pub(super) enum Probe<'a> {
    Friend(&'a str),
    Space(&'a str),
}

#[derive(Clone, Debug)]
enum Followup {
    Edit(PlanEdit),
    Delete,
    React(PlanReaction),
    /// By the owner, from this device of it first.
    Pin(u32),
}

#[allow(clippy::too_many_arguments)]
fn change_record(
    kind: &str,
    by: &str,
    started: u64,
    emoji: Option<String>,
    nonce: Option<String>,
    text: Option<String>,
    result: Result<Done, Failed>,
) -> ChangeRecord {
    let mut change = ChangeRecord {
        kind: kind.to_owned(),
        by: by.to_owned(),
        at: Some(started),
        emoji,
        nonce,
        text,
        ..ChangeRecord::default()
    };
    match result {
        Ok(done) => {
            change.device = Some(done.device);
            change.at = Some(done.answer.started_ms);
            change.done_at = Some(done.answer.finished_ms);
            change.outcome = "ok".to_owned();
        }
        Err(failed) => {
            change.device = failed.device;
            change.outcome = if failed.ambiguous {
                "ambiguous"
            } else {
                "failed"
            }
            .to_owned();
            change.error = Some(failed.error.code());
        }
    }
    change
}
