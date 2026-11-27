//! The fault schedule (audit assurance item AS-2), on in `--faults`.
//!
//! - **Process faults** on the smoke's own devices: a freeze past every
//!   session timeout, a kill -9 while a burst of DMs and a file upload are in
//!   flight, a stay offline longer than the retry backoff's cap.
//! - **Network faults** on them: a partition of whole accounts from the
//!   rest while both sides write, then the heal; duplicated and delayed
//!   sends; a network-change notification after a controlled path outage,
//!   with queued messages recovering in both directions without mailbox fallback.
//! - **Storage and recovery faults** on dedicated bots: a full disk, files
//!   an unclean shutdown leaves half-written, a device killed mid-pairing,
//!   and a corrupted newest backup.
//!
//! The main-population faults write their items into the main ledger, so
//! the main verification judges them like any other (every item on every
//! device exactly once, edits, reactions, files); the fault bots keep their
//! own ledger, and their end views are judged by the same rules
//! ([`Faults::verify_bots`]). `analysis.rs` adds each fault's own
//! invariants, reads the findings about its items and devices, and fails a
//! fault that did not exercise what it is for (`fault_not_exercised`). The
//! hooks are hub's test-only `swarm-hooks` switches
//! (`hub_desktop_lib::swarm_hooks::faults`), off until a bot sets them.

pub mod analysis;
mod bots;
mod main_faults;
mod network_change;
pub(super) mod os;
pub mod plan;

use std::{
    collections::BTreeMap,
    sync::{Arc, Mutex, MutexGuard, PoisonError},
    time::Duration,
};

use serde::Serialize;
use serde_json::{Value, json};
use tokio::time::Instant;

use self::plan::{FaultPlan, MainFault};
use super::{
    ledger::{self, EventLog, ItemRecord, SharedLedger},
    procs::{Answer, CallError, Fleet},
};
use crate::{config::Config, now_ms};

/// One check a fault made, or the analysis made of it.
#[derive(Clone, Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Check {
    pub name: String,
    pub pass: bool,
    pub detail: String,
}

/// What one fault did.
#[derive(Clone, Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FaultRecord {
    pub kind: String,
    pub devices: Vec<String>,
    pub accounts: Vec<String>,
    pub started_at: Option<u64>,
    pub ended_at: Option<u64>,
    /// Item nonces written for the fault (main ledger items for the main
    /// population; the fault bots' own otherwise).
    pub items: Vec<String>,
    pub checks: Vec<Check>,
    /// Why it could not do what it is for (no friend to write to it, a
    /// switch that never took hold, an evidence read that failed): each is
    /// the HARD `fault_not_exercised` (see `analysis`).
    pub not_exercised: Vec<String>,
    pub notes: Vec<String>,
    /// The fault cannot work on a remote host and was skipped by design.
    #[serde(default)]
    pub skipped: bool,
    pub data: BTreeMap<String, Value>,
}

impl FaultRecord {
    fn new(kind: &str, devices: Vec<String>, accounts: Vec<String>) -> Self {
        Self {
            kind: kind.to_owned(),
            devices,
            accounts,
            started_at: Some(now_ms()),
            ..Self::default()
        }
    }

    fn check(&mut self, name: &str, pass: bool, detail: impl Into<String>) {
        self.checks.push(Check {
            name: name.to_owned(),
            pass,
            detail: detail.into(),
        });
    }

    /// Records why the fault could not exercise (part of) what it is for.
    fn not_exercised(&mut self, reason: impl Into<String>) {
        self.not_exercised.push(reason.into());
    }
}

/// The fault schedule's runner (see the module doc).
pub struct Faults {
    pub config: Config,
    pub plan: FaultPlan,
    fleet: Arc<Fleet>,
    ledger: SharedLedger,
    log: EventLog,
    records: Mutex<Vec<FaultRecord>>,
    /// Fault-bot plan id -> account id.
    accounts: Mutex<BTreeMap<String, String>>,
    /// The fault bots' own ledger, for their end state: their DMs (by
    /// nonce), the friendships that formed (`(requester, target)` plan ids)
    /// and the app device id of each device in its account.
    bot_ledger: Mutex<BotLedger>,
    /// The fault bots' end-state findings, from the last convergence round;
    /// `None` until they were dumped.
    bot_findings: Mutex<Option<Vec<super::verify::Finding>>>,
    t0: std::sync::OnceLock<Instant>,
}

/// What the fault bots did that their end state is judged against.
#[derive(Default)]
struct BotLedger {
    items: BTreeMap<String, ItemRecord>,
    friends: Vec<(String, String)>,
    device_ids: BTreeMap<String, String>,
}

impl Faults {
    pub fn new(
        config: Config,
        plan: FaultPlan,
        fleet: Arc<Fleet>,
        ledger: SharedLedger,
        log: EventLog,
    ) -> Arc<Self> {
        Arc::new(Self {
            config,
            plan,
            fleet,
            ledger,
            log,
            records: Mutex::new(Vec::new()),
            accounts: Mutex::new(BTreeMap::new()),
            bot_ledger: Mutex::new(BotLedger::default()),
            bot_findings: Mutex::new(None),
            t0: std::sync::OnceLock::new(),
        })
    }

    /// Every fault's record so far.
    #[must_use]
    pub fn records(&self) -> Vec<FaultRecord> {
        self.lock_records().clone()
    }

    /// The fault bots' end-state findings (see [`Self::verify_bots`]);
    /// `None` when they were never dumped.
    #[must_use]
    pub fn bot_findings(&self) -> Option<Vec<super::verify::Finding>> {
        self.bot_findings
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    fn lock_bot_ledger(&self) -> MutexGuard<'_, BotLedger> {
        self.bot_ledger
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    fn lock_records(&self) -> MutexGuard<'_, Vec<FaultRecord>> {
        self.records.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn push(&self, record: FaultRecord) {
        let mut record = record;
        record.ended_at = Some(now_ms());
        self.log
            .write(&json!({ "at": now_ms(), "event": "fault", "record": record }));
        self.lock_records().push(record);
    }

    fn progress(&self, message: &str) {
        println!("[{}] faults: {message}", crate::orch::clock());
        self.log.write(
            &json!({ "at": now_ms(), "event": "progress", "message": format!("faults: {message}") }),
        );
    }

    fn command_timeout(&self) -> Duration {
        Duration::from_secs(self.config.timeouts.command_s)
    }

    /// Waits until `offset_ms` into the activity window.
    async fn at(&self, offset_ms: u64) {
        let t0 = *self.t0.get_or_init(Instant::now);
        tokio::time::sleep_until(t0 + Duration::from_millis(offset_ms)).await;
    }

    /// Calls `cmd` on `device`, waiting up to `wait_online` for it.
    async fn call_device(
        &self,
        device: &str,
        cmd: &str,
        args: Value,
        timeout: Duration,
        wait_online: Duration,
    ) -> Result<Answer, CallError> {
        let Some(slot) = self.fleet.slot(device) else {
            return Err(CallError::Harness(format!("no device {device}")));
        };
        if !self.fleet.wait_online(&slot, wait_online).await {
            return Err(CallError::Offline);
        }
        self.fleet.call(&slot, cmd, args, timeout).await
    }

    async fn call(&self, device: &str, cmd: &str, args: Value) -> Result<Answer, CallError> {
        self.call_device(
            device,
            cmd,
            args,
            self.command_timeout(),
            Duration::from_secs(60),
        )
        .await
    }

    /// Kills `device` (TerminateProcess / kill -9).
    async fn kill(&self, device: &str) {
        if let Some(slot) = self.fleet.slot(device) {
            self.fleet.kill(&slot).await;
        }
    }

    /// Quits `device` gracefully.
    async fn quit(&self, device: &str) {
        if let Some(slot) = self.fleet.slot(device) {
            self.fleet.quit(&slot, Duration::from_secs(30)).await;
        }
    }

    /// Starts `device` again on its data directory; answers how long it took
    /// to be ready, `None` when it was not within the startup timeout.
    async fn restart(&self, device: &str) -> Option<u64> {
        let slot = self.fleet.slot(device)?;
        let started = now_ms();
        self.fleet.start(&slot).await.ok()?;
        self.fleet
            .wait_online(&slot, Duration::from_secs(self.config.timeouts.startup_s))
            .await
            .then(|| now_ms().saturating_sub(started))
    }

    /// A main-plan account's app account id.
    fn main_account_id(&self, account: &str) -> Option<String> {
        ledger::lock(&self.ledger).account_id(account)
    }

    /// The main-plan accounts `account` is an accepted friend of now.
    fn main_friends(&self, account: &str) -> Vec<String> {
        let ledger = ledger::lock(&self.ledger);
        let blocked: Vec<(String, String)> = ledger
            .block
            .iter()
            .map(|block| (block.blocker.clone(), block.blocked.clone()))
            .collect();
        let mut friends: Vec<String> = ledger
            .friends
            .iter()
            .filter(|record| record.outcome == "accepted")
            .filter_map(|record| {
                if record.requester == account {
                    Some(record.target.clone())
                } else if record.target == account {
                    Some(record.requester.clone())
                } else {
                    None
                }
            })
            .filter(|peer| {
                !blocked
                    .iter()
                    .any(|(a, b)| (a == account && b == peer) || (a == peer && b == account))
            })
            .collect();
        friends.sort();
        friends.dedup();
        friends
    }

    /// The main-plan Spaces `account` is a member of now, with their text
    /// channel ids: `(plan id, space id, channels)`.
    fn main_spaces(&self, account: &str) -> Vec<(String, String, Vec<String>)> {
        let ledger = ledger::lock(&self.ledger);
        ledger
            .spaces
            .values()
            .filter(|space| {
                !space.removed.contains_key(account)
                    && (space.owner == account
                        || space
                            .members
                            .get(account)
                            .is_some_and(|member| member.joined_at.is_some()))
            })
            .filter_map(|space| {
                Some((
                    space.plan_id.clone(),
                    space.space_id.clone()?,
                    space.channels.iter().flatten().cloned().collect(),
                ))
            })
            .collect()
    }

    /// Records a main-population item in the main ledger, so the main
    /// verification judges it.
    fn record_main_item(&self, item: ItemRecord) {
        self.log.write(
            &json!({ "at": now_ms(), "event": "item", "key": item.key, "outcome": item.outcome }),
        );
        ledger::lock(&self.ledger)
            .items
            .insert(item.nonce.clone(), item);
    }

    /// Sends a DM from `device` (of main account `from`) to main account
    /// `to`, records it in the main ledger and answers its nonce.
    async fn main_dm(&self, key: &str, device: &str, from: &str, to: &str, words: &str) -> String {
        self.main_dm_with(key, device, from, to, words, None).await
    }

    /// [`Self::main_dm`], with a file of `file` bytes when given.
    async fn main_dm_with(
        &self,
        key: &str,
        device: &str,
        from: &str,
        to: &str,
        words: &str,
        file: Option<u64>,
    ) -> String {
        let nonce = crate::nonce::item_nonce(self.config.seed, key);
        let text = format!("{} {words}", crate::nonce::item_marker(&nonce));
        let mut item = ItemRecord {
            key: key.to_owned(),
            nonce: nonce.clone(),
            kind: "dm".to_owned(),
            from: from.to_owned(),
            to: Some(to.to_owned()),
            device: Some(device.to_owned()),
            text: text.clone(),
            outcome: "failed".to_owned(),
            ..ItemRecord::default()
        };
        let Some(peer) = self.main_account_id(to) else {
            item.error = Some("account_missing".to_owned());
            self.record_main_item(item);
            return nonce;
        };
        let started = now_ms();
        let sent = match file {
            Some(size) => {
                let seed = crate::prng::fnv1a(key.as_bytes());
                let name = format!("{nonce}-0.bin");
                item.files.push(super::ledger::FileRecord {
                    name: name.clone(),
                    size,
                    sha256: crate::files::random_sha256(seed, size),
                });
                self.call_device(
                    device,
                    "send_dm_files",
                    json!({
                        "peer": peer,
                        "text": text,
                        "files": [{ "name": name, "size": size, "seed": seed }],
                    }),
                    Duration::from_secs(self.config.timeouts.attachment_s),
                    Duration::from_secs(60),
                )
                .await
            }
            None => {
                self.call(device, "send_dm", json!({ "peer": peer, "text": text }))
                    .await
            }
        };
        item.attempts = 1;
        fill_outcome(&mut item, sent.as_ref(), started);
        self.record_main_item(item);
        nonce
    }

    /// Sends a channel message from `device` (of main account `author`) into
    /// a main Space, with a file of `file` bytes when given; records it.
    #[allow(clippy::too_many_arguments)]
    async fn main_space_message(
        &self,
        key: &str,
        device: &str,
        author: &str,
        space: &(String, String, Vec<String>),
        channel: usize,
        words: &str,
        file: Option<u64>,
    ) -> String {
        let nonce = crate::nonce::item_nonce(self.config.seed, key);
        let text = format!("{} {words}", crate::nonce::item_marker(&nonce));
        let channel_id = space.2.get(channel).or_else(|| space.2.first()).cloned();
        let mut item = ItemRecord {
            key: key.to_owned(),
            nonce: nonce.clone(),
            kind: "space".to_owned(),
            from: author.to_owned(),
            space: Some(space.0.clone()),
            channel: channel_id.clone(),
            device: Some(device.to_owned()),
            text: text.clone(),
            outcome: "failed".to_owned(),
            ..ItemRecord::default()
        };
        let Some(channel_id) = channel_id else {
            item.error = Some("channel_missing".to_owned());
            self.record_main_item(item);
            return nonce;
        };
        let started = now_ms();
        let mut attempts = 1;
        let sent = match file {
            Some(size) => {
                let seed = crate::prng::fnv1a(key.as_bytes());
                let name = format!("{nonce}-0.bin");
                item.files.push(super::ledger::FileRecord {
                    name: name.clone(),
                    size,
                    sha256: crate::files::random_sha256(seed, size),
                });
                self.call_device(
                    device,
                    "send_space_files",
                    json!({
                        "spaceId": space.1,
                        "channelId": channel_id,
                        "text": text,
                        "files": [{ "name": name, "size": size, "seed": seed }],
                    }),
                    Duration::from_secs(self.config.timeouts.attachment_s),
                    Duration::from_secs(60),
                )
                .await
            }
            None => {
                // The same intent survives a changed local admission context; a receipt
                // answers a committed retry without authoring a second message.
                let args = json!({"spaceId":space.1,"channelId":channel_id,"text":text,
                    "requestId":format!("{nonce:0>32}")});
                loop {
                    let result = self.call(device, "send_space", args.clone()).await;
                    if matches!(&result, Err(error) if error.code() == "scoped_action_changed")
                        && attempts < 3
                    {
                        attempts += 1;
                        tokio::time::sleep(Duration::from_millis(100)).await;
                    } else {
                        break result;
                    }
                }
            }
        };
        item.attempts = attempts;
        fill_outcome(&mut item, sent.as_ref(), started);
        self.record_main_item(item);
        nonce
    }

    // -- The run ----------------------------------------------------------------

    /// Starts the fault bots and sets them up; beside the main setup phases.
    pub async fn setup(self: Arc<Self>) {
        self.setup_bots().await;
    }

    /// Every fault at its time; started with the main activity window, it
    /// returns when the last fault is done.
    pub async fn run(self: Arc<Self>) {
        let _ = self.t0.set(Instant::now());
        let mut tasks = tokio::task::JoinSet::new();
        for fault in self.plan.main.clone() {
            let faults = Arc::clone(&self);
            tasks.spawn(async move { faults.run_main_fault(&fault).await });
        }
        {
            let faults = Arc::clone(&self);
            tasks.spawn(async move { faults.run_bot_faults().await });
        }
        while tasks.join_next().await.is_some() {}
        self.progress("every fault ran");
    }

    async fn run_main_fault(self: Arc<Self>, fault: &MainFault) {
        self.at(fault.at_ms).await;
        self.progress(&format!("{} on {:?}", fault.kind, fault.devices));
        let record = match fault.kind.as_str() {
            "long_offline" => self.long_offline(fault).await,
            "freeze" => self.freeze(fault).await,
            "kill_burst" => self.kill_burst(fault).await,
            "partition" => self.partition(fault).await,
            "dup_delay" => self.dup_delay(fault).await,
            "network_change" => self.network_change(fault).await,
            other => {
                let mut record = FaultRecord::new(other, fault.devices.clone(), Vec::new());
                record.not_exercised("unknown fault");
                record
            }
        };
        self.progress(&format!(
            "{} done: {} of {} checks pass",
            record.kind,
            record.checks.iter().filter(|check| check.pass).count(),
            record.checks.len()
        ));
        self.push(record);
    }
}

/// Fills `item`'s outcome from a send's answer: `ok`, `ambiguous` (no
/// answer: the bot timed out or died mid-call) or `failed`.
fn fill_outcome(item: &mut ItemRecord, sent: Result<&Answer, &CallError>, started: u64) {
    match sent {
        Ok(answer) => {
            item.outcome = "ok".to_owned();
            item.sent_at = Some(answer.started_ms);
            item.created_at_ms = answer.result["createdAtMs"].as_u64();
            item.done_at = Some(answer.finished_ms);
            item.delivery_path = answer.result["deliveryPath"].as_str().map(str::to_owned);
        }
        Err(error) => {
            item.outcome = if matches!(error, CallError::Timeout | CallError::Exited) {
                "ambiguous"
            } else {
                "failed"
            }
            .to_owned();
            item.sent_at = Some(started);
            item.error = Some(error.code());
        }
    }
}
