//! The mirror step: a Space mirror on the real network, on six dedicated
//! bots of its own (outside the main plan, which never sees its Space), run
//! beside the activity window.
//!
//! - [`plan`]: the accounts, the files of both waves and the text history.
//! - This module runs it, in order, judging as it goes:
//!   1. **Refusal.** The plain mirror account's request is refused with
//!      `scoped_mirror_not_permitted`, and nobody's member list shows a
//!      mirror badge.
//!   2. **History.** The writers send the text history; the uploaders send
//!      the first wave of files (a few MB among them, some in the second
//!      channel). The mirror device never opens a file.
//!   3. **Read markers.** Once the mirror device shows all of it, it marks
//!      every channel read and its unread counts are noted.
//!   4. **Grant.** The owner defines a role with `invite` and `mirror_space`
//!      and assigns it; the same request then succeeds within the role
//!      bound. From here the members chatter until the serving.
//!   5. **Files.** Within the fetch bound the mirror holds every file: each
//!      shows `available` on its device and `mirror_status`'s held bytes are
//!      their ciphertext total; the other members' member lists show the
//!      mirror badge for it alone. Live presence is sampled, and the unread
//!      counts may grow by the others' chatter only.
//!   6. **Offline wave.** The mirror device goes offline, the uploaders send
//!      the second wave, the device comes back, mirrored still, and holds it
//!      too within the bound.
//!   7. **Serving.** Every other member goes offline; the mirror makes a
//!      join link, the newcomer joins through it and must show the whole
//!      history (every message the mirror showed) and open every file, each
//!      matching what was sent.
//!   8. **Revocation.** The holders come back, the owner takes the role:
//!      the mirror turns off, the revocation is told once, the saved consent
//!      is gone, a new request is refused, and the badge goes.
//!   9. **Health.** From the grant to the end, no bot's log may show a
//!      protocol-error session end repeating for one session pair.
//! - [`analysis`]: the report's "Mirror" section.

pub mod analysis;
pub mod plan;

use std::{
    collections::{BTreeMap, BTreeSet},
    io::{Read, Seek, SeekFrom},
    path::Path,
    sync::{
        Arc, Mutex, MutexGuard, PoisonError,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

use serde::Serialize;
use serde_json::{Value, json};
use tokio::time::Instant;

use self::plan::{MEMBER, MIRROR, MirrorPlan, NEWCOMER, OWNER, UPLOADERS, WRITERS};
use super::{
    ledger::EventLog,
    plan::PlanFile,
    procs::{Answer, CallError, Fleet},
    verify::Finding,
};
use crate::{config::Config, nonce, now_ms, prng::Rng};

/// The stable code a mirror request without the standing is refused with.
pub const NOT_PERMITTED: &str = "scoped_mirror_not_permitted";

/// How often the step reads a device's mirror state and presence.
const POLL: Duration = Duration::from_secs(5);
/// How often it reads a device's whole channels (the bots' own reread
/// cadence).
const VIEW_POLL: Duration = Duration::from_secs(15);
/// How long the mirror device may take to show what was sent before its
/// channels are marked read, and before the holders leave.
const SHOWN_BOUND: Duration = Duration::from_secs(120);
/// How long a member may take to list the Space after its join.
const LISTED_BOUND: Duration = Duration::from_secs(120);

/// The log line of a session end, and its protocol-error reason.
const SESSION_ENDED: &str = "session ended; scheduling a retry";
const PROTOCOL_REASON: &str = "reason=Protocol";

/// One step, as it ran.
#[derive(Clone, Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct StepRecord {
    pub name: String,
    pub started_at: u64,
    pub done_at: u64,
    /// `ok`, `failed` or `skipped`.
    pub outcome: String,
    pub detail: Option<String>,
}

/// One message the step sent.
#[derive(Clone, Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SentRecord {
    pub key: String,
    pub nonce: String,
    pub author: String,
    pub channel: u32,
    pub text: String,
    pub chatter: bool,
    /// Sent while the mirror device was offline.
    pub offline: bool,
    pub file: Option<FileExpect>,
    pub sent_at: Option<u64>,
    pub done_at: Option<u64>,
    /// `ok`, `ambiguous` (no answer: it may have gone out) or `failed`.
    pub outcome: String,
    pub error: Option<String>,
}

impl SentRecord {
    fn delivered(&self) -> bool {
        self.outcome == "ok"
    }
}

/// A file as sent: what every device must open.
#[derive(Clone, Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FileExpect {
    pub name: String,
    pub size: u64,
    pub sha256: String,
}

/// One read of what the mirror holds.
#[derive(Clone, Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HeldSample {
    pub at: u64,
    /// `first_wave` or `after_reconnect`.
    pub phase: String,
    pub held_bytes: Option<u64>,
    pub paused_for_disk: bool,
    pub expected_files: usize,
    pub available_files: usize,
    /// The ciphertext total of the expected files the device lists.
    pub expected_bytes: u64,
}

/// One channel's unread counts on the mirror device, around the grant.
#[derive(Clone, Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UnreadRecord {
    pub channel_id: String,
    pub before_unread: u64,
    pub before_mentions: u64,
    pub after_unread: u64,
    pub after_mentions: u64,
    /// Messages the others sent to the channel after the markers.
    pub others_sent: u64,
}

impl UnreadRecord {
    /// More unread than the others' new messages, or a new mention (none
    /// was sent).
    #[must_use]
    pub fn inflated(&self) -> bool {
        self.after_unread > self.before_unread + self.others_sent
            || self.after_mentions > self.before_mentions
    }
}

/// How one member's device showed another member.
#[derive(Clone, Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PresenceSample {
    pub at: u64,
    pub observer: String,
    pub subject: String,
    /// The subject hides its status.
    pub hidden: bool,
    /// The observer holds a live session with it.
    pub link: bool,
    pub online: bool,
}

/// The newcomer's join through the mirror alone.
#[derive(Clone, Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ServeRecord {
    pub offline_holders: Vec<String>,
    pub link_at: Option<u64>,
    pub joined_at: Option<u64>,
    pub shown_at: Option<u64>,
    pub expected_messages: usize,
    pub shown_messages: usize,
    pub missing: Vec<String>,
    pub mismatched: Vec<String>,
    pub files_ok: usize,
    pub files_failed: Vec<String>,
}

/// What the step did.
#[derive(Clone, Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MirrorRecord {
    pub space_id: Option<String>,
    /// The Space's text channel ids, by index.
    pub channels: Vec<String>,
    /// Plan account -> account id.
    pub accounts: BTreeMap<String, String>,
    pub role_id: Option<String>,
    pub steps: Vec<StepRecord>,
    pub sent: BTreeMap<String, SentRecord>,
    pub mark_read_at: Option<u64>,
    pub mirror_on_at: Option<u64>,
    /// `grant` (the assignment to the mirror turning on), `badge`, `held`,
    /// `held_after_reconnect`, `serve` (the join to the whole history),
    /// `revoke`, `badge_gone`, in ms.
    pub latencies: BTreeMap<String, u64>,
    pub held: Vec<HeldSample>,
    pub unread: Vec<UnreadRecord>,
    pub presence: Vec<PresenceSample>,
    /// Protocol-error session ends from the grant to the end, per device
    /// and per `device room peer`.
    pub protocol_ends: BTreeMap<String, u64>,
    pub protocol_pairs: BTreeMap<String, u64>,
    pub serving: ServeRecord,
    pub revoked_at: Vec<u64>,
}

/// The mirror step's runner (see the module doc).
pub struct Mirror {
    pub config: Config,
    pub plan: MirrorPlan,
    fleet: Arc<Fleet>,
    log: EventLog,
    record: Mutex<MirrorRecord>,
    findings: Mutex<Vec<Finding>>,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

fn elapsed_ms(since: Instant) -> u64 {
    u64::try_from(since.elapsed().as_millis()).unwrap_or(u64::MAX)
}

/// A refusal the app made before anything was sent, or a bot that was not
/// online: a send may be made again.
fn transient(error: &CallError) -> bool {
    match error {
        CallError::Offline => true,
        CallError::App { code, .. } => {
            code.contains("network_unavailable")
                || code.contains("unreachable")
                || code.contains("device_unlock")
                || matches!(
                    code.as_str(),
                    "state_unavailable"
                        | "scoped_not_member"
                        | "scoped_action_changed"
                        | "scoped_send_paced"
                        | "scoped_storage_unavailable"
                        | "scoped_stale_binding"
                )
        }
        _ => false,
    }
}

/// A read or an idempotent change may be made again after anything but a
/// harness refusal.
fn repeatable(error: &CallError) -> bool {
    !matches!(error, CallError::App { code, .. } if code == "bad_args" || code == "unknown_command")
}

fn refused_with(error: &CallError, wanted: &str) -> bool {
    matches!(error, CallError::App { code, .. } if code == wanted)
}

/// The session pair of a protocol-error session end in one bot log line:
/// `room peer` as the line prints them.
#[must_use]
pub fn protocol_end(line: &str) -> Option<String> {
    if !line.contains(SESSION_ENDED) || !line.contains(PROTOCOL_REASON) {
        return None;
    }
    let field = |name: &str, until: &str| {
        line.split_once(name)
            .map(|(_, rest)| rest.split_once(until).map_or(rest, |(value, _)| value))
            .unwrap_or_default()
    };
    Some(format!(
        "{} {}",
        field("room=", " peer="),
        field("peer=", " outbound=")
    ))
}

/// Per `(observer, subject)`: how many samples could be judged and how many
/// were wrong. A hidden subject must never show online; any other must show
/// online wherever the observer holds a live session with it.
#[must_use]
pub fn presence_verdicts(samples: &[PresenceSample]) -> BTreeMap<(String, String), (u32, u32)> {
    let mut verdicts: BTreeMap<(String, String), (u32, u32)> = BTreeMap::new();
    for sample in samples {
        let wrong = if sample.hidden {
            sample.online
        } else if sample.link {
            !sample.online
        } else {
            continue;
        };
        let entry = verdicts
            .entry((sample.observer.clone(), sample.subject.clone()))
            .or_default();
        entry.0 += 1;
        entry.1 += u32::from(wrong);
    }
    verdicts
}

/// The bytes of `path` from `from` on, as text.
fn log_tail(path: &Path, from: u64) -> String {
    let Ok(mut file) = std::fs::File::open(path) else {
        return String::new();
    };
    if file.seek(SeekFrom::Start(from)).is_err() {
        return String::new();
    }
    let mut bytes = Vec::new();
    let _ = file.read_to_end(&mut bytes);
    String::from_utf8_lossy(&bytes).into_owned()
}

/// Every message of a `mirror_view` answer by the item nonce its text
/// carries.
fn view_index(view: &Value) -> BTreeMap<String, Value> {
    let mut found = BTreeMap::new();
    for channel in view["channels"].as_array().into_iter().flatten() {
        for message in channel["messages"].as_array().into_iter().flatten() {
            if let Some(item) = message["text"].as_str().and_then(nonce::item_of) {
                found.entry(item).or_insert_with(|| message.clone());
            }
        }
    }
    found
}

impl Mirror {
    #[must_use]
    pub fn new(config: Config, plan: MirrorPlan, fleet: Arc<Fleet>, log: EventLog) -> Arc<Self> {
        Arc::new(Self {
            config,
            plan,
            fleet,
            log,
            record: Mutex::new(MirrorRecord::default()),
            findings: Mutex::new(Vec::new()),
        })
    }

    /// What the step did so far.
    #[must_use]
    pub fn record(&self) -> MirrorRecord {
        lock(&self.record).clone()
    }

    /// What it found.
    #[must_use]
    pub fn findings(&self) -> Vec<Finding> {
        lock(&self.findings).clone()
    }

    fn progress(&self, message: &str) {
        println!("[{}] mirror: {message}", crate::orch::clock());
        self.log.write(
            &json!({ "at": now_ms(), "event": "progress", "message": format!("mirror: {message}") }),
        );
    }

    fn find(&self, category: &str, hard: bool, account: Option<&str>, detail: String) {
        self.progress(&format!(
            "{} {category}: {detail}",
            if hard { "HARD" } else { "soft" }
        ));
        lock(&self.findings).push(Finding {
            category: category.to_owned(),
            hard,
            device: account.map(|account| self.plan.device(account)),
            account: account.map(str::to_owned),
            item: None,
            detail,
        });
    }

    fn step(&self, name: &str, started_at: u64, outcome: &str, detail: Option<String>) {
        self.progress(&format!(
            "{name}: {outcome}{}",
            detail
                .as_deref()
                .map(|detail| format!(" ({detail})"))
                .unwrap_or_default()
        ));
        lock(&self.record).steps.push(StepRecord {
            name: name.to_owned(),
            started_at,
            done_at: now_ms(),
            outcome: outcome.to_owned(),
            detail,
        });
    }

    fn latency(&self, name: &str, ms: u64) {
        lock(&self.record).latencies.insert(name.to_owned(), ms);
    }

    fn command_timeout(&self) -> Duration {
        Duration::from_secs(self.config.timeouts.command_s)
    }

    fn retry_budget(&self) -> Duration {
        Duration::from_secs(self.config.timeouts.action_retry_s)
    }

    fn account_id(&self, account: &str) -> Option<String> {
        lock(&self.record).accounts.get(account).cloned()
    }

    fn channel_id(&self, channel: u32) -> Option<String> {
        lock(&self.record).channels.get(channel as usize).cloned()
    }

    /// `cmd` on `account`'s device, once it is online (up to a minute).
    async fn call(
        &self,
        account: &str,
        cmd: &str,
        args: Value,
        timeout: Duration,
    ) -> Result<Answer, CallError> {
        let device = self.plan.device(account);
        let Some(slot) = self.fleet.slot(&device) else {
            return Err(CallError::Harness(format!("no device {device}")));
        };
        if !self.fleet.wait_online(&slot, Duration::from_secs(60)).await {
            return Err(CallError::Offline);
        }
        self.fleet.call(&slot, cmd, args, timeout).await
    }

    /// [`Self::call`] again while `retry` holds for its error, within
    /// `budget`.
    async fn call_until(
        &self,
        account: &str,
        cmd: &str,
        args: &Value,
        timeout: Duration,
        budget: Duration,
        retry: impl Fn(&CallError) -> bool,
    ) -> Result<Answer, CallError> {
        let deadline = Instant::now() + budget;
        let mut attempts = 0_u64;
        loop {
            attempts += 1;
            match self.call(account, cmd, args.clone(), timeout).await {
                Ok(answer) => return Ok(answer),
                Err(error) => {
                    if !retry(&error) || Instant::now() >= deadline {
                        return Err(error);
                    }
                    let pause = Duration::from_secs(2 * attempts.min(5));
                    tokio::time::sleep(
                        pause.min(deadline.saturating_duration_since(Instant::now())),
                    )
                    .await;
                }
            }
        }
    }

    async fn quit(&self, account: &str) {
        if let Some(slot) = self.fleet.slot(&self.plan.device(account)) {
            self.fleet.quit(&slot, Duration::from_secs(30)).await;
        }
    }

    /// Starts `account`'s device again; answers whether it was ready within
    /// the startup timeout.
    async fn start(&self, account: &str) -> bool {
        let Some(slot) = self.fleet.slot(&self.plan.device(account)) else {
            return false;
        };
        if slot.is_online() {
            return true;
        }
        if self.fleet.start(&slot).await.is_err() {
            return false;
        }
        self.fleet
            .wait_online(&slot, Duration::from_secs(self.config.timeouts.startup_s))
            .await
    }

    /// Whether `account`'s device lists `space` as joined within `wait`.
    async fn lists_space(&self, account: &str, space: &str, wait: Duration) -> bool {
        let deadline = Instant::now() + wait;
        loop {
            if let Ok(answer) = self
                .call(account, "spaces", json!({}), self.command_timeout())
                .await
                && answer.result["spaces"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .any(|listed| listed["spaceId"] == space && listed["isMember"] == true)
            {
                return true;
            }
            if Instant::now() >= deadline {
                return false;
            }
            tokio::time::sleep(POLL).await;
        }
    }

    // -- Setup ----------------------------------------------------------------

    /// Starts the step's bots, creates their accounts, the Space (open,
    /// every message retained, a second text channel) and its join link,
    /// and joins every member but the newcomer; the plain member hides its
    /// status. Runs beside the main setup.
    pub async fn setup(self: Arc<Self>) {
        let started = now_ms();
        let startup = Duration::from_secs(self.config.timeouts.startup_s);
        let mut tasks = tokio::task::JoinSet::new();
        for device in self.plan.devices() {
            let fleet = Arc::clone(&self.fleet);
            tasks.spawn(async move {
                if let Some(slot) = fleet.slot(&device) {
                    let _ = fleet.start(&slot).await;
                    fleet.wait_online(&slot, startup).await;
                }
            });
        }
        while tasks.join_next().await.is_some() {}
        match self.setup_inner().await {
            Ok(()) => self.step("setup", started, "ok", None),
            Err(error) => {
                self.step("setup", started, "failed", Some(error.clone()));
                self.find("mirror_setup_failed", true, None, error);
            }
        }
    }

    async fn setup_inner(self: &Arc<Self>) -> Result<(), String> {
        let mut tasks = tokio::task::JoinSet::new();
        for account in self.plan.accounts.clone() {
            let mirror = Arc::clone(self);
            tasks.spawn(async move {
                let created = mirror
                    .call_until(
                        &account.id,
                        "create_account",
                        &json!({ "displayName": account.display_name }),
                        Duration::from_secs(mirror.config.timeouts.pairing_s),
                        Duration::from_secs(60),
                        |error| matches!(error, CallError::Offline),
                    )
                    .await;
                (account.id, created)
            });
        }
        while let Some(joined) = tasks.join_next().await {
            let Ok((account, created)) = joined else {
                continue;
            };
            let created = created.map_err(|error| {
                format!("{account} did not create its account: {}", error.code())
            })?;
            let id = created.result["accountId"]
                .as_str()
                .ok_or_else(|| format!("{account}: no account id"))?;
            lock(&self.record).accounts.insert(account, id.to_owned());
        }
        self.call_until(
            MEMBER,
            "presence_settings",
            &json!({ "shareStatus": false }),
            self.command_timeout(),
            self.retry_budget(),
            repeatable,
        )
        .await
        .map_err(|error| format!("hiding {MEMBER}'s status: {}", error.code()))?;
        let created = self
            .call_until(
                OWNER,
                "create_space",
                &json!({
                    "name": self.plan.space_name,
                    "historyPolicy": "all_retained",
                    "joinPolicy": "open",
                    "extraChannels": [self.plan.second_channel],
                }),
                self.command_timeout(),
                Duration::from_secs(60),
                |error| matches!(error, CallError::Offline),
            )
            .await
            .map_err(|error| format!("create_space: {}", error.code()))?;
        let space = created.result["spaceId"]
            .as_str()
            .ok_or("create_space: no space id")?
            .to_owned();
        let listed = created.result["channels"]
            .as_array()
            .cloned()
            .unwrap_or_default();
        let channels: Vec<String> = ["general-chat", self.plan.second_channel.as_str()]
            .into_iter()
            .filter_map(|name| {
                listed
                    .iter()
                    .find(|channel| channel["name"] == name)
                    .and_then(|channel| channel["channelId"].as_str().map(str::to_owned))
            })
            .collect();
        if channels.len() != 2 {
            return Err(format!("create_space: channels {listed:?}"));
        }
        {
            let mut record = lock(&self.record);
            record.space_id = Some(space.clone());
            record.channels = channels;
        }
        let link = self
            .call_until(
                OWNER,
                "join_link",
                &json!({ "spaceId": space, "requiresApproval": false }),
                self.command_timeout(),
                self.retry_budget(),
                transient,
            )
            .await
            .map_err(|error| format!("join_link: {}", error.code()))?;
        let link = link.result["linkText"]
            .as_str()
            .ok_or("join_link: no link text")?
            .to_owned();
        let mut joins = tokio::task::JoinSet::new();
        for account in [UPLOADERS[0], UPLOADERS[1], MIRROR, MEMBER] {
            let mirror = Arc::clone(self);
            let space = space.clone();
            let link = link.clone();
            joins.spawn(async move { mirror.join(account, &space, &link).await });
        }
        while let Some(joined) = joins.join_next().await {
            if let Ok(Err(error)) = joined {
                return Err(error);
            }
        }
        Ok(())
    }

    /// `account` redeems `link` with the whole history and lists the Space.
    async fn join(&self, account: &str, space: &str, link: &str) -> Result<(), String> {
        let redeemed = self
            .call_until(
                account,
                "redeem_join_link",
                &json!({
                    "linkText": link,
                    "spaceId": space,
                    "displayName": self.plan.display_name(account),
                    "joinHistory": "all",
                }),
                self.command_timeout(),
                self.retry_budget(),
                |error| transient(error) || matches!(error, CallError::Timeout),
            )
            .await;
        let outcome = match &redeemed {
            Ok(answer) => answer.result["outcome"]
                .as_str()
                .unwrap_or_default()
                .to_owned(),
            Err(error) => error.code(),
        };
        // A retried redemption may answer an error for the join the first
        // one made; the listing decides.
        if self.lists_space(account, space, LISTED_BOUND).await {
            return Ok(());
        }
        Err(format!(
            "{account} did not join through the link ({outcome})"
        ))
    }

    // -- The run ---------------------------------------------------------------

    /// Every step in order (see the module doc), started at the activity
    /// window's start once the setup is done.
    pub async fn run(self: Arc<Self>) {
        let Some(space) = lock(&self.record).space_id.clone() else {
            self.progress("no Space; skipped");
            return;
        };
        self.refusal(&space, "refused_before_grant").await;
        self.send_history(&space).await;
        let baseline = self.mark_read(&space).await;
        let window = self.log_offsets();
        if self.grant(&space).await {
            let stop = Arc::new(AtomicBool::new(false));
            let chatter = tokio::spawn(Arc::clone(&self).chatter(space.clone(), Arc::clone(&stop)));
            self.wait_held(&space, "first_wave", false).await;
            self.badge(&space, true).await;
            self.sample_presence(&space).await;
            self.unread_after(&space, baseline).await;
            self.offline_wave(&space).await;
            stop.store(true, Ordering::Release);
            let _ = chatter.await;
            self.serve(&space).await;
            self.revoke(&space).await;
        }
        self.health(&window);
        let hard = self
            .findings()
            .iter()
            .filter(|finding| finding.hard)
            .count();
        self.progress(&format!("done, {hard} hard findings"));
    }

    /// The mirror account asks to mirror without the standing: refused with
    /// [`NOT_PERMITTED`], and the switch stays off.
    async fn refusal(&self, space: &str, name: &str) {
        let started = now_ms();
        let asked = self
            .call_until(
                MIRROR,
                "mirror_set",
                &json!({ "spaceId": space, "enabled": true }),
                self.command_timeout(),
                Duration::from_secs(60),
                transient,
            )
            .await;
        match asked {
            Err(error) if refused_with(&error, NOT_PERMITTED) => {}
            Err(error) => {
                self.find(
                    "mirror_refusal_code",
                    true,
                    Some(MIRROR),
                    format!(
                        "{name}: refused with {} instead of {NOT_PERMITTED}",
                        error.code()
                    ),
                );
            }
            Ok(_) => {
                self.find(
                    "mirror_permitted_without_standing",
                    true,
                    Some(MIRROR),
                    format!("{name}: a member without the standing turned the mirror on"),
                );
                let _ = self
                    .call(
                        MIRROR,
                        "mirror_set",
                        json!({ "spaceId": space, "enabled": false }),
                        self.command_timeout(),
                    )
                    .await;
            }
        }
        match self
            .call(
                MIRROR,
                "mirror_state",
                json!({ "spaceId": space }),
                self.command_timeout(),
            )
            .await
        {
            Ok(state) => {
                let saved = state.result["settings"]["spaceIds"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .any(|listed| listed == space);
                if state.result["mirrored"] == true || saved {
                    self.find(
                        "mirror_on_without_standing",
                        true,
                        Some(MIRROR),
                        format!(
                            "{name}: mirrored {}, consent saved {saved}",
                            state.result["mirrored"]
                        ),
                    );
                }
            }
            Err(error) => self.find(
                "mirror_state_unread",
                false,
                Some(MIRROR),
                format!("{name}: {}", error.code()),
            ),
        }
        if name == "refused_before_grant" {
            for observer in [OWNER, MEMBER] {
                self.unexpected_badges(observer, space).await;
            }
        }
        self.step(name, started, "ok", None);
    }

    /// One message from `author`, with `file` when set; recorded.
    #[allow(clippy::too_many_arguments)]
    async fn send(
        &self,
        space: &str,
        key: &str,
        nonce: &str,
        author: &str,
        channel: u32,
        text: &str,
        file: Option<&PlanFile>,
        chatter: bool,
        offline: bool,
    ) -> bool {
        let mut record = SentRecord {
            key: key.to_owned(),
            nonce: nonce.to_owned(),
            author: author.to_owned(),
            channel,
            text: text.to_owned(),
            chatter,
            offline,
            file: file.map(|file| FileExpect {
                name: file.name.clone(),
                size: file.size,
                sha256: crate::files::random_sha256(file.seed, file.size),
            }),
            outcome: "failed".to_owned(),
            ..SentRecord::default()
        };
        let Some(channel_id) = self.channel_id(channel) else {
            record.error = Some("no_channel".to_owned());
            lock(&self.record).sent.insert(key.to_owned(), record);
            return false;
        };
        let (cmd, args, timeout) = match file {
            None => (
                "send_space",
                json!({ "spaceId": space, "channelId": channel_id, "text": text }),
                self.command_timeout(),
            ),
            Some(file) => (
                "send_space_files",
                json!({
                    "spaceId": space,
                    "channelId": channel_id,
                    "text": text,
                    "files": [{ "name": file.name, "size": file.size, "seed": file.seed }],
                }),
                Duration::from_secs(self.config.timeouts.attachment_s),
            ),
        };
        let started = now_ms();
        let sent = self
            .call_until(
                author,
                cmd,
                &args,
                timeout,
                Duration::from_secs(60),
                transient,
            )
            .await;
        match sent {
            Ok(answer) => {
                record.outcome = "ok".to_owned();
                record.sent_at = Some(answer.started_ms);
                record.done_at = Some(answer.finished_ms);
            }
            Err(error) => {
                record.outcome = if matches!(error, CallError::Timeout | CallError::Exited) {
                    "ambiguous"
                } else {
                    "failed"
                }
                .to_owned();
                record.sent_at = Some(started);
                record.error = Some(error.code());
            }
        }
        let delivered = record.delivered();
        if !delivered && !chatter {
            self.find(
                "mirror_send_failed",
                false,
                Some(author),
                format!(
                    "{key}: {} {}",
                    record.outcome,
                    record.error.clone().unwrap_or_default()
                ),
            );
        }
        lock(&self.record).sent.insert(key.to_owned(), record);
        delivered
    }

    /// The text history, then the first wave of files.
    async fn send_history(&self, space: &str) {
        let started = now_ms();
        for message in self.plan.history.clone() {
            self.send(
                space,
                &message.key,
                &message.nonce,
                &message.author,
                message.channel,
                &message.text,
                None,
                false,
                false,
            )
            .await;
        }
        for file in self
            .plan
            .files
            .clone()
            .into_iter()
            .filter(|file| !file.offline)
        {
            self.send(
                space,
                &file.key,
                &file.nonce,
                &file.uploader,
                file.channel,
                &file.text,
                Some(&file.file),
                false,
                false,
            )
            .await;
        }
        let sent = lock(&self.record)
            .sent
            .values()
            .filter(|sent| sent.delivered())
            .count();
        self.step("history", started, "ok", Some(format!("{sent} sent")));
    }

    /// `mirror_view` on `account`'s device.
    async fn view(&self, account: &str, space: &str) -> Option<Value> {
        self.call(
            account,
            "mirror_view",
            json!({ "spaceId": space }),
            Duration::from_secs(self.config.timeouts.dump_s),
        )
        .await
        .ok()
        .map(|answer| answer.result)
    }

    /// The delivered messages `account`'s device does not show yet, waiting
    /// up to `wait` for them.
    async fn wait_shown(&self, account: &str, space: &str, wait: Duration) -> Vec<String> {
        let deadline = Instant::now() + wait;
        loop {
            let expected: Vec<(String, String)> = lock(&self.record)
                .sent
                .values()
                .filter(|sent| sent.delivered())
                .map(|sent| (sent.key.clone(), sent.nonce.clone()))
                .collect();
            let shown = match self.view(account, space).await {
                Some(view) => view_index(&view),
                None => BTreeMap::new(),
            };
            let missing: Vec<String> = expected
                .into_iter()
                .filter(|(_, nonce)| !shown.contains_key(nonce))
                .map(|(key, _)| key)
                .collect();
            if missing.is_empty() || Instant::now() >= deadline {
                return missing;
            }
            tokio::time::sleep(VIEW_POLL).await;
        }
    }

    /// The mirror device's unread counts, per channel: `(unread, mentions)`.
    async fn unread_counts(&self, space: &str) -> Option<BTreeMap<String, (u64, u64)>> {
        let answer = self
            .call(
                MIRROR,
                "dashboard",
                json!({ "spaceId": space }),
                self.command_timeout(),
            )
            .await
            .ok()?;
        let channels = answer.result["channels"].as_array()?;
        Some(
            channels
                .iter()
                .filter_map(|channel| {
                    Some((
                        channel["channelId"].as_str()?.to_owned(),
                        (
                            channel["unreadCount"].as_u64().unwrap_or(0),
                            channel["mentionCount"].as_u64().unwrap_or(0),
                        ),
                    ))
                })
                .collect(),
        )
    }

    /// Once the mirror device shows everything sent, it marks every channel
    /// read; answers its unread counts then, `None` when it did not show
    /// everything in time (the unread check is then soft) or they were not
    /// read.
    async fn mark_read(&self, space: &str) -> Option<BTreeMap<String, (u64, u64)>> {
        let started = now_ms();
        let missing = self.wait_shown(MIRROR, space, SHOWN_BOUND).await;
        let marked = self
            .call_until(
                MIRROR,
                "mark_read",
                &json!({ "spaceId": space }),
                self.command_timeout(),
                self.retry_budget(),
                repeatable,
            )
            .await;
        if let Err(error) = marked {
            self.step("mark_read", started, "failed", Some(error.code()));
            return None;
        }
        lock(&self.record).mark_read_at = Some(now_ms());
        let counts = self.unread_counts(space).await;
        if !missing.is_empty() {
            self.find(
                "mirror_unread_baseline_incomplete",
                false,
                Some(MIRROR),
                format!(
                    "the mirror device did not show {} sent messages within {}s before its channels were marked read: {}",
                    missing.len(),
                    SHOWN_BOUND.as_secs(),
                    missing.join(", ")
                ),
            );
            self.step(
                "mark_read",
                started,
                "ok",
                Some("baseline incomplete".to_owned()),
            );
            return None;
        }
        self.step(
            "mark_read",
            started,
            if counts.is_some() { "ok" } else { "failed" },
            None,
        );
        counts
    }

    /// The owner defines and assigns the role; the mirror account's request
    /// succeeds once the role reached its device.
    async fn grant(&self, space: &str) -> bool {
        let started = now_ms();
        let Some(mirror_id) = self.account_id(MIRROR) else {
            self.step("grant", started, "failed", Some("no account".to_owned()));
            return false;
        };
        let defined = self
            .call_until(
                OWNER,
                "define_role",
                &json!({
                    "spaceId": space,
                    "name": "Keepers",
                    "permissions": ["invite", "mirror_space"],
                }),
                self.command_timeout(),
                self.retry_budget(),
                transient,
            )
            .await;
        let role = match &defined {
            Ok(answer) => answer.result["roleId"].as_str().map(str::to_owned),
            Err(_) => None,
        };
        let Some(role) = role else {
            let error = match defined {
                Ok(_) => "no role id".to_owned(),
                Err(error) => error.code(),
            };
            self.step(
                "grant",
                started,
                "failed",
                Some(format!("define_role: {error}")),
            );
            self.find(
                "mirror_grant_failed",
                true,
                Some(OWNER),
                format!("define_role: {error}"),
            );
            return false;
        };
        lock(&self.record).role_id = Some(role.clone());
        let assigned = self
            .call_until(
                OWNER,
                "assign_role",
                &json!({ "spaceId": space, "roleId": role, "accountId": mirror_id }),
                self.command_timeout(),
                self.retry_budget(),
                transient,
            )
            .await;
        let assigned_at = match assigned {
            Ok(answer) => answer.finished_ms,
            Err(error) => {
                self.step(
                    "grant",
                    started,
                    "failed",
                    Some(format!("assign_role: {}", error.code())),
                );
                self.find(
                    "mirror_grant_failed",
                    true,
                    Some(OWNER),
                    format!("assign_role: {}", error.code()),
                );
                return false;
            }
        };
        let turned_on = self
            .call_until(
                MIRROR,
                "mirror_set",
                &json!({ "spaceId": space, "enabled": true }),
                self.command_timeout(),
                Duration::from_secs(self.config.mirror.role_bound_s),
                |error| transient(error) || refused_with(error, NOT_PERMITTED),
            )
            .await;
        let answer = match turned_on {
            Ok(answer) => answer,
            Err(error) => {
                self.step("grant", started, "failed", Some(error.code()));
                self.find(
                    "mirror_grant_never_effective",
                    true,
                    Some(MIRROR),
                    format!(
                        "the request still failed {}s after the role was assigned: {}",
                        self.config.mirror.role_bound_s,
                        error.code()
                    ),
                );
                return false;
            }
        };
        let listed = answer.result["spaceIds"]
            .as_array()
            .into_iter()
            .flatten()
            .any(|listed| listed == space);
        if !listed {
            self.find(
                "mirror_consent_missing",
                true,
                Some(MIRROR),
                format!("the accepted request lists {}", answer.result["spaceIds"]),
            );
        }
        if answer.result["saved"] != true {
            self.find(
                "mirror_consent_unsaved",
                false,
                Some(MIRROR),
                "the accepted request was not saved for a restart".to_owned(),
            );
        }
        {
            let mut record = lock(&self.record);
            record.mirror_on_at = Some(answer.finished_ms);
            record.latencies.insert(
                "grant".to_owned(),
                answer.finished_ms.saturating_sub(assigned_at),
            );
        }
        let mirrored = self
            .call(
                MIRROR,
                "mirror_state",
                json!({ "spaceId": space }),
                self.command_timeout(),
            )
            .await
            .is_ok_and(|state| state.result["mirrored"] == true);
        if !mirrored {
            self.find(
                "mirror_not_on",
                true,
                Some(MIRROR),
                "hub-app's switch is off after an accepted request".to_owned(),
            );
        }
        self.step("grant", started, "ok", None);
        true
    }

    /// The writers chatter, one message every `chatter_interval_ms`, until
    /// `stop`.
    async fn chatter(self: Arc<Self>, space: String, stop: Arc<AtomicBool>) {
        let mut rng = Rng::stream(self.config.seed, "mirror-chatter");
        let interval = Duration::from_millis(self.config.mirror.chatter_interval_ms.max(500));
        let mut index = 0_u32;
        while !stop.load(Ordering::Acquire) {
            let key = format!("mx-chat-{index:04}");
            index += 1;
            let (nonce, text) = plan::marked_text(self.config.seed, &key, &mut rng);
            let author = WRITERS[rng.index(WRITERS.len())];
            let channel = u32::from(rng.chance(0.5));
            let online = self
                .fleet
                .slot(&self.plan.device(author))
                .is_some_and(|slot| slot.is_online());
            if online {
                self.send(
                    &space, &key, &nonce, author, channel, &text, None, true, false,
                )
                .await;
            }
            tokio::time::sleep(interval).await;
        }
        let sent = lock(&self.record)
            .sent
            .values()
            .filter(|sent| sent.chatter && sent.delivered())
            .count();
        self.progress(&format!("chatter stopped, {sent} messages sent"));
    }

    /// One read of what the mirror holds against the delivered files (the
    /// second wave too with `offline`): the sample, what is not held yet,
    /// and whether all of it is held.
    async fn held_sample(
        &self,
        space: &str,
        phase: &str,
        offline: bool,
        view: Option<&Value>,
    ) -> (HeldSample, Vec<String>, bool) {
        let expected: Vec<SentRecord> = lock(&self.record)
            .sent
            .values()
            .filter(|sent| sent.file.is_some() && sent.delivered() && (offline || !sent.offline))
            .cloned()
            .collect();
        let state = self
            .call(
                MIRROR,
                "mirror_state",
                json!({ "spaceId": space }),
                self.command_timeout(),
            )
            .await
            .ok();
        let status = state.as_ref().and_then(|state| {
            state.result["settings"]["status"]
                .as_array()
                .into_iter()
                .flatten()
                .find(|status| status["spaceId"] == space)
                .cloned()
        });
        let held_bytes = status
            .as_ref()
            .and_then(|status| status["heldBytes"].as_u64());
        let paused_for_disk = status
            .as_ref()
            .is_some_and(|status| status["pausedForDisk"] == true);
        let shown = view.map(view_index).unwrap_or_default();
        let mut missing = Vec::new();
        let mut available = 0;
        let mut expected_bytes = 0;
        for sent in &expected {
            let Some(file) = &sent.file else {
                continue;
            };
            let attachment = shown.get(&sent.nonce).and_then(|message| {
                message["attachments"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .find(|attachment| attachment["fileName"] == file.name.as_str())
                    .cloned()
            });
            match attachment {
                Some(attachment) => {
                    expected_bytes += attachment["ciphertextBytes"].as_u64().unwrap_or(0);
                    if attachment["state"] == "available" {
                        available += 1;
                    } else {
                        missing.push(format!("{} {}", sent.key, attachment["state"]));
                    }
                }
                None => missing.push(format!("{} not listed", sent.key)),
            }
        }
        if view.is_some() && missing.is_empty() && held_bytes != Some(expected_bytes) {
            missing.push(format!(
                "held {held_bytes:?} bytes of {expected_bytes} (the files' ciphertext)"
            ));
        }
        let done = view.is_some() && missing.is_empty();
        let sample = HeldSample {
            at: now_ms(),
            phase: phase.to_owned(),
            held_bytes,
            paused_for_disk,
            expected_files: expected.len(),
            available_files: available,
            expected_bytes,
        };
        lock(&self.record).held.push(sample.clone());
        (sample, missing, done)
    }

    /// Waits up to the fetch bound until the mirror holds every delivered
    /// file (the second wave too with `offline`); a pause for a full disk
    /// makes a miss soft.
    async fn wait_held(&self, space: &str, phase: &str, offline: bool) {
        let started = now_ms();
        let from = Instant::now();
        let deadline = from + Duration::from_secs(self.config.mirror.fetch_bound_s);
        let mut paused = false;
        let mut rounds = 0_u32;
        let mut last_view: Option<Value> = None;
        let missing = loop {
            // The whole channels every third round, the cheap state between.
            let view = if rounds % 3 == 0 {
                last_view = self.view(MIRROR, space).await;
                last_view.as_ref()
            } else {
                None
            };
            rounds += 1;
            let (sample, missing, done) = self.held_sample(space, phase, offline, view).await;
            paused |= sample.paused_for_disk;
            if done {
                break Vec::new();
            }
            if Instant::now() >= deadline {
                break missing;
            }
            tokio::time::sleep(POLL).await;
        };
        let took = elapsed_ms(from);
        let name = if offline {
            "held_after_reconnect"
        } else {
            "held"
        };
        if missing.is_empty() {
            self.latency(name, took);
            if took > self.config.mirror.slow_s * 1_000 {
                self.find(
                    "mirror_slow",
                    false,
                    Some(MIRROR),
                    format!("{phase}: every file held after {}s", took / 1_000),
                );
            }
            self.step(name, started, "ok", Some(format!("{}s", took / 1_000)));
            return;
        }
        let category = if offline {
            "mirror_offline_files_not_held"
        } else {
            "mirror_files_not_held"
        };
        let detail = format!(
            "{phase}: after {}s: {}",
            self.config.mirror.fetch_bound_s,
            missing.join(", ")
        );
        if paused {
            self.find(
                "mirror_paused_for_disk",
                false,
                Some(MIRROR),
                detail.clone(),
            );
        } else {
            self.find(category, true, Some(MIRROR), detail.clone());
        }
        self.step(name, started, "failed", Some(detail));
    }

    /// The accounts `observer`'s device shows as mirrors of `space`, `None`
    /// when it could not be read.
    async fn badges(&self, observer: &str, space: &str) -> Option<BTreeSet<String>> {
        let answer = self
            .call(
                observer,
                "presence",
                json!({ "spaceId": space }),
                self.command_timeout(),
            )
            .await
            .ok()?;
        Some(
            answer.result["members"]
                .as_array()
                .into_iter()
                .flatten()
                .filter(|member| member["mirror"] == true)
                .filter_map(|member| member["accountId"].as_str().map(str::to_owned))
                .collect(),
        )
    }

    /// The plan account of an account id.
    fn plan_account(&self, account_id: &str) -> String {
        lock(&self.record)
            .accounts
            .iter()
            .find(|(_, id)| *id == account_id)
            .map_or_else(|| account_id.to_owned(), |(account, _)| account.clone())
    }

    /// Before the grant, any mirror badge on `observer`'s device is a
    /// finding.
    async fn unexpected_badges(&self, observer: &str, space: &str) {
        let Some(badges) = self.badges(observer, space).await else {
            return;
        };
        for badge in &badges {
            self.find(
                "mirror_badge_unexpected",
                true,
                Some(observer),
                format!("shows {} as a mirror", self.plan_account(badge)),
            );
        }
    }

    /// Waits until every other member's device shows the mirror badge for
    /// the mirror account (`on`) or for nobody (not `on`), up to the role
    /// bound.
    async fn badge(&self, space: &str, on: bool) {
        let started = now_ms();
        let Some(mirror_id) = self.account_id(MIRROR) else {
            return;
        };
        let from = Instant::now();
        let deadline = from + Duration::from_secs(self.config.mirror.role_bound_s);
        let mut pending: Vec<&str> = vec![OWNER, UPLOADERS[0], UPLOADERS[1], MEMBER];
        loop {
            let mut still = Vec::new();
            for observer in pending {
                match self.badges(observer, space).await {
                    Some(badges) if badges.contains(&mirror_id) == on => {
                        for other in badges.iter().filter(|badge| **badge != mirror_id) {
                            self.find(
                                "mirror_badge_unexpected",
                                true,
                                Some(observer),
                                format!("shows {} as a mirror", self.plan_account(other)),
                            );
                        }
                    }
                    _ => still.push(observer),
                }
            }
            pending = still;
            if pending.is_empty() || Instant::now() >= deadline {
                break;
            }
            tokio::time::sleep(POLL).await;
        }
        let name = if on { "badge" } else { "badge_gone" };
        if pending.is_empty() {
            self.latency(name, elapsed_ms(from));
            self.step(name, started, "ok", None);
            return;
        }
        let detail = format!(
            "{} after {}s on {}",
            if on {
                "no mirror badge for the mirror"
            } else {
                "the mirror badge still shows"
            },
            self.config.mirror.role_bound_s,
            pending.join(", ")
        );
        self.find(
            if on {
                "mirror_badge_missing"
            } else {
                "mirror_badge_after_revocation"
            },
            true,
            None,
            detail.clone(),
        );
        self.step(name, started, "failed", Some(detail));
    }

    /// Live presence, `presence_rounds` times 10 s apart: how every member's
    /// device shows every other member; judged by [`presence_verdicts`].
    async fn sample_presence(&self, space: &str) {
        let started = now_ms();
        let members = [OWNER, UPLOADERS[0], UPLOADERS[1], MIRROR, MEMBER];
        for round in 0..self.config.mirror.presence_rounds {
            if round > 0 {
                tokio::time::sleep(Duration::from_secs(10)).await;
            }
            for observer in members {
                let Ok(answer) = self
                    .call(
                        observer,
                        "presence",
                        json!({ "spaceId": space }),
                        self.command_timeout(),
                    )
                    .await
                else {
                    continue;
                };
                let own = self.account_id(observer);
                for member in answer.result["members"].as_array().into_iter().flatten() {
                    let Some(id) = member["accountId"].as_str() else {
                        continue;
                    };
                    if own.as_deref() == Some(id) {
                        continue;
                    }
                    let subject = self.plan_account(id);
                    let sample = PresenceSample {
                        at: answer.finished_ms,
                        observer: observer.to_owned(),
                        hidden: subject == MEMBER,
                        subject,
                        link: !member["link"].is_null(),
                        online: member["online"] == true,
                    };
                    lock(&self.record).presence.push(sample);
                }
            }
        }
        let samples = lock(&self.record).presence.clone();
        let verdicts = presence_verdicts(&samples);
        let judged: u32 = verdicts.values().map(|(judged, _)| judged).sum();
        if judged == 0 {
            self.find(
                "mirror_presence_not_exercised",
                false,
                None,
                "no sample showed a live session or a hidden member".to_owned(),
            );
        }
        for ((observer, subject), (judged, wrong)) in &verdicts {
            if *wrong == 0 {
                continue;
            }
            let hidden = *subject == MEMBER;
            let detail = format!(
                "{subject} shown {} in {wrong} of {judged} samples{}",
                if hidden { "online" } else { "offline" },
                if hidden {
                    " (it hides its status)"
                } else {
                    " with a live session"
                }
            );
            if *judged >= 2 && wrong == judged {
                self.find(
                    "mirror_presence_wrong",
                    true,
                    Some(observer.as_str()),
                    detail,
                );
            } else {
                self.find(
                    "mirror_presence_flaky",
                    false,
                    Some(observer.as_str()),
                    detail,
                );
            }
        }
        self.step(
            "presence",
            started,
            "ok",
            Some(format!("{} samples, {judged} judged", samples.len())),
        );
    }

    /// The mirror device's unread counts against its counts at the markers:
    /// each channel may only grow by what the others sent there since.
    async fn unread_after(&self, space: &str, baseline: Option<BTreeMap<String, (u64, u64)>>) {
        let started = now_ms();
        let after = self.unread_counts(space).await;
        let (Some(before), Some(after)) = (baseline, after) else {
            self.step(
                "unread",
                started,
                "skipped",
                Some("no complete baseline or no dashboard".to_owned()),
            );
            return;
        };
        let (channels, marked_at, sent) = {
            let record = lock(&self.record);
            (
                record.channels.clone(),
                record.mark_read_at.unwrap_or(0),
                record.sent.values().cloned().collect::<Vec<_>>(),
            )
        };
        let mut records = Vec::new();
        for (index, channel) in channels.iter().enumerate() {
            let (before_unread, before_mentions) = before.get(channel).copied().unwrap_or_default();
            let (after_unread, after_mentions) = after.get(channel).copied().unwrap_or_default();
            let others_sent = sent
                .iter()
                .filter(|sent| {
                    sent.author != MIRROR
                        && sent.channel as usize == index
                        && sent.outcome != "failed"
                        && sent.sent_at.is_some_and(|at| at + 2_000 >= marked_at)
                })
                .count();
            let others_sent = u64::try_from(others_sent).unwrap_or(u64::MAX);
            let record = UnreadRecord {
                channel_id: channel.clone(),
                before_unread,
                before_mentions,
                after_unread,
                after_mentions,
                others_sent,
            };
            if record.inflated() {
                self.find(
                    "mirror_unread_inflation",
                    true,
                    Some(MIRROR),
                    format!(
                        "channel {index}: unread {before_unread} -> {after_unread} with {others_sent} new messages from others, mentions {before_mentions} -> {after_mentions}"
                    ),
                );
            }
            records.push(record);
        }
        lock(&self.record).unread = records;
        self.step("unread", started, "ok", None);
    }

    /// The mirror device goes offline, the second wave is sent, the device
    /// comes back still mirroring and holds it too.
    async fn offline_wave(&self, space: &str) {
        let started = now_ms();
        self.quit(MIRROR).await;
        for file in self
            .plan
            .files
            .clone()
            .into_iter()
            .filter(|file| file.offline)
        {
            self.send(
                space,
                &file.key,
                &file.nonce,
                &file.uploader,
                file.channel,
                &file.text,
                Some(&file.file),
                false,
                true,
            )
            .await;
        }
        if !self.start(MIRROR).await {
            self.find(
                "mirror_device_not_back",
                true,
                Some(MIRROR),
                "the mirror device did not start again".to_owned(),
            );
            self.step("offline_wave", started, "failed", None);
            return;
        }
        let mirrored = self
            .call_until(
                MIRROR,
                "mirror_state",
                &json!({ "spaceId": space }),
                self.command_timeout(),
                Duration::from_secs(30),
                repeatable,
            )
            .await
            .is_ok_and(|state| state.result["mirrored"] == true);
        if !mirrored {
            self.find(
                "mirror_off_after_restart",
                true,
                Some(MIRROR),
                "the saved consent did not turn the mirror on again at the start".to_owned(),
            );
        }
        self.step("offline_wave", started, "ok", None);
        self.wait_held(space, "after_reconnect", true).await;
    }

    /// Every other member leaves; the newcomer joins through the mirror's
    /// link and must show the whole history and open every file. The holders
    /// come back at the end.
    async fn serve(&self, space: &str) {
        let started = now_ms();
        let lacking = self.wait_shown(MIRROR, space, SHOWN_BOUND).await;
        if !lacking.is_empty() {
            self.find(
                "mirror_lacks_messages",
                false,
                Some(MIRROR),
                format!(
                    "{} delivered messages not on the mirror before the holders left (not expected from it): {}",
                    lacking.len(),
                    lacking.join(", ")
                ),
            );
        }
        let expected: Vec<SentRecord> = lock(&self.record)
            .sent
            .values()
            .filter(|sent| sent.delivered() && !lacking.contains(&sent.key))
            .cloned()
            .collect();
        let holders = [OWNER, UPLOADERS[0], UPLOADERS[1], MEMBER];
        for holder in holders {
            self.quit(holder).await;
        }
        lock(&self.record).serving.offline_holders =
            holders.iter().map(|holder| (*holder).to_owned()).collect();
        let result = self.serve_newcomer(space, &expected).await;
        let mut back = Vec::new();
        for holder in holders {
            if !self.start(holder).await {
                back.push(holder);
            }
        }
        if !back.is_empty() {
            self.find(
                "mirror_holder_not_back",
                false,
                None,
                format!("did not start again: {}", back.join(", ")),
            );
        }
        match result {
            Ok(detail) => self.step("serve", started, "ok", Some(detail)),
            Err(detail) => self.step("serve", started, "failed", Some(detail)),
        }
    }

    async fn serve_newcomer(&self, space: &str, expected: &[SentRecord]) -> Result<String, String> {
        let link = self
            .call_until(
                MIRROR,
                "join_link",
                &json!({ "spaceId": space, "requiresApproval": false }),
                self.command_timeout(),
                self.retry_budget(),
                transient,
            )
            .await
            .map_err(|error| {
                let detail = format!("the mirror made no join link: {}", error.code());
                self.find(
                    "mirror_join_link_failed",
                    true,
                    Some(MIRROR),
                    detail.clone(),
                );
                detail
            })?;
        let link = link.result["linkText"]
            .as_str()
            .unwrap_or_default()
            .to_owned();
        lock(&self.record).serving.link_at = Some(now_ms());
        let joined_from = Instant::now();
        self.join(NEWCOMER, space, &link).await.map_err(|error| {
            self.find(
                "mirror_newcomer_join_failed",
                true,
                Some(NEWCOMER),
                error.clone(),
            );
            error
        })?;
        lock(&self.record).serving.joined_at = Some(now_ms());
        // The whole history, as sent.
        let deadline = Instant::now() + Duration::from_secs(self.config.mirror.serve_bound_s);
        let (missing, mismatched) = loop {
            let shown = match self.view(NEWCOMER, space).await {
                Some(view) => view_index(&view),
                None => BTreeMap::new(),
            };
            let mut missing = Vec::new();
            let mut mismatched = Vec::new();
            for sent in expected {
                match shown.get(&sent.nonce) {
                    None => missing.push(sent.key.clone()),
                    Some(message) if message["text"] != sent.text.as_str() => mismatched.push(
                        format!("{} shows {} {}", sent.key, message["kind"], message["text"]),
                    ),
                    Some(_) => {}
                }
            }
            if (missing.is_empty() && mismatched.is_empty()) || Instant::now() >= deadline {
                break (missing, mismatched);
            }
            tokio::time::sleep(VIEW_POLL).await;
        };
        {
            let mut record = lock(&self.record);
            record.serving.expected_messages = expected.len();
            record.serving.shown_messages = expected.len() - missing.len() - mismatched.len();
            record.serving.missing.clone_from(&missing);
            record.serving.mismatched.clone_from(&mismatched);
            if missing.is_empty() && mismatched.is_empty() {
                record.serving.shown_at = Some(now_ms());
                record
                    .latencies
                    .insert("serve".to_owned(), elapsed_ms(joined_from));
            }
        }
        if !missing.is_empty() {
            self.find(
                "mirror_newcomer_history_missing",
                true,
                Some(NEWCOMER),
                format!(
                    "{} of {} messages missing after {}s with only the mirror online: {}",
                    missing.len(),
                    expected.len(),
                    self.config.mirror.serve_bound_s,
                    missing.join(", ")
                ),
            );
        }
        if !mismatched.is_empty() {
            self.find(
                "mirror_newcomer_text_mismatch",
                true,
                Some(NEWCOMER),
                mismatched.join("; "),
            );
        }
        // Every file, opened and hashed.
        let channels = lock(&self.record).channels.clone();
        let files: Vec<&SentRecord> = expected.iter().filter(|sent| sent.file.is_some()).collect();
        let items: Vec<Value> = files
            .iter()
            .filter_map(|sent| {
                let file = sent.file.as_ref()?;
                Some(json!({
                    "key": sent.key,
                    "kind": "space",
                    "spaceId": space,
                    "channelId": channels.get(sent.channel as usize),
                    "nonce": sent.nonce,
                    "fileName": file.name,
                    "timeoutMs": 180_000,
                }))
            })
            .collect();
        let fetched = self
            .call(
                NEWCOMER,
                "fetch_verify",
                json!({ "items": items }),
                Duration::from_secs(self.config.timeouts.attachment_s),
            )
            .await;
        let mut failed = Vec::new();
        let mut opened = 0;
        match fetched {
            Ok(answer) => {
                let results = answer.result["results"]
                    .as_array()
                    .cloned()
                    .unwrap_or_default();
                for (sent, result) in files.iter().zip(results.iter()) {
                    let Some(file) = &sent.file else {
                        continue;
                    };
                    if result["ok"] != true {
                        failed.push(format!(
                            "{}: {} {}",
                            sent.key,
                            result["error"].as_str().unwrap_or_default(),
                            result["detail"].as_str().unwrap_or_default()
                        ));
                    } else if result["sha256"] != file.sha256.as_str()
                        || result["size"].as_u64() != Some(file.size)
                    {
                        failed.push(format!(
                            "{}: {} bytes {}, sent {} bytes {}",
                            sent.key, result["size"], result["sha256"], file.size, file.sha256
                        ));
                    } else {
                        opened += 1;
                    }
                }
                if results.len() < files.len() {
                    failed.push(format!(
                        "{} of {} files answered",
                        results.len(),
                        files.len()
                    ));
                }
            }
            Err(error) => failed.push(format!("fetch_verify: {}", error.code())),
        }
        {
            let mut record = lock(&self.record);
            record.serving.files_ok = opened;
            record.serving.files_failed.clone_from(&failed);
        }
        if !failed.is_empty() {
            self.find(
                "mirror_newcomer_file_failed",
                true,
                Some(NEWCOMER),
                format!(
                    "{} of {} files with only the mirror online: {}",
                    failed.len(),
                    files.len(),
                    failed.join("; ")
                ),
            );
        }
        Ok(format!(
            "{} of {} messages, {opened} of {} files",
            expected.len() - missing.len() - mismatched.len(),
            expected.len(),
            files.len()
        ))
    }

    /// The owner takes the role: the mirror turns off, the revocation is
    /// told once and the consent goes; a new request is refused and the
    /// badge goes.
    async fn revoke(&self, space: &str) {
        let started = now_ms();
        let role = lock(&self.record).role_id.clone();
        let (Some(role), Some(mirror_id)) = (role, self.account_id(MIRROR)) else {
            self.step("revoke", started, "skipped", None);
            return;
        };
        let taken = self
            .call_until(
                OWNER,
                "unassign_role",
                &json!({ "spaceId": space, "roleId": role, "accountId": mirror_id }),
                self.command_timeout(),
                self.retry_budget(),
                transient,
            )
            .await;
        if let Err(error) = taken {
            self.find(
                "mirror_revocation_failed",
                true,
                Some(OWNER),
                format!("unassign_role: {}", error.code()),
            );
            self.step("revoke", started, "failed", Some(error.code()));
            return;
        }
        let from = Instant::now();
        let deadline = from + Duration::from_secs(self.config.mirror.role_bound_s);
        let mut last = Value::Null;
        let revoked = loop {
            if let Ok(state) = self
                .call(
                    MIRROR,
                    "mirror_state",
                    json!({ "spaceId": space }),
                    self.command_timeout(),
                )
                .await
            {
                last = state.result;
                if last["mirrored"] == false
                    && last["revokedAt"]
                        .as_array()
                        .is_some_and(|told| !told.is_empty())
                {
                    break true;
                }
            }
            if Instant::now() >= deadline {
                break false;
            }
            tokio::time::sleep(POLL).await;
        };
        if revoked {
            self.latency("revoke", elapsed_ms(from));
            // Told once: nothing more after a while.
            tokio::time::sleep(Duration::from_secs(10)).await;
            if let Ok(state) = self
                .call(
                    MIRROR,
                    "mirror_state",
                    json!({ "spaceId": space }),
                    self.command_timeout(),
                )
                .await
            {
                last = state.result;
            }
        } else {
            self.find(
                if last["mirrored"] == false {
                    "mirror_revocation_not_told"
                } else {
                    "mirror_not_revoked"
                },
                true,
                Some(MIRROR),
                format!(
                    "{}s after the role was taken: mirrored {}, told {}",
                    self.config.mirror.role_bound_s, last["mirrored"], last["revokedAt"]
                ),
            );
        }
        let told: Vec<u64> = last["revokedAt"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_u64)
            .collect();
        if told.len() > 1 {
            self.find(
                "mirror_revocation_told_twice",
                true,
                Some(MIRROR),
                format!("told {} times", told.len()),
            );
        }
        let kept = last["settings"]["spaceIds"]
            .as_array()
            .into_iter()
            .flatten()
            .any(|listed| listed == space);
        if revoked && kept {
            self.find(
                "mirror_consent_kept",
                true,
                Some(MIRROR),
                "the saved consent survived the revocation".to_owned(),
            );
        }
        lock(&self.record).revoked_at = told;
        self.step(
            "revoke",
            started,
            if revoked { "ok" } else { "failed" },
            None,
        );
        self.refusal(space, "refused_after_revocation").await;
        self.badge(space, false).await;
    }

    /// Where every step bot's log ends now: the health window's start.
    fn log_offsets(&self) -> BTreeMap<String, u64> {
        self.plan
            .devices()
            .into_iter()
            .filter_map(|device| {
                let slot = self.fleet.slot(&device)?;
                let length = std::fs::metadata(&slot.log).map_or(0, |meta| meta.len());
                Some((device, length))
            })
            .collect()
    }

    /// The protocol-error session ends every step bot logged since
    /// `window`: soft above `protocol_end_soft` on one bot, hard at
    /// `protocol_end_repeat` for one session pair.
    fn health(&self, window: &BTreeMap<String, u64>) {
        let started = now_ms();
        let mirror = &self.config.mirror;
        let mut per_device = BTreeMap::new();
        let mut per_pair: BTreeMap<String, u64> = BTreeMap::new();
        for (device, from) in window {
            let Some(slot) = self.fleet.slot(device) else {
                continue;
            };
            let mut count = 0_u64;
            for pair in log_tail(&slot.log, *from).lines().filter_map(protocol_end) {
                count += 1;
                *per_pair.entry(format!("{device} {pair}")).or_default() += 1;
            }
            per_device.insert(device.clone(), count);
            if count > u64::from(mirror.protocol_end_soft) {
                self.find(
                    "mirror_protocol_session_ends",
                    false,
                    None,
                    format!("{device}: {count} protocol-error session ends while the mirror turned on and off"),
                );
            }
        }
        for (pair, count) in &per_pair {
            if *count >= u64::from(mirror.protocol_end_repeat) {
                self.find(
                    "mirror_session_teardown_loop",
                    true,
                    None,
                    format!("{pair}: {count} protocol-error session ends"),
                );
            }
        }
        let total: u64 = per_device.values().sum();
        {
            let mut record = lock(&self.record);
            record.protocol_ends = per_device;
            record.protocol_pairs = per_pair;
        }
        self.step(
            "health",
            started,
            "ok",
            Some(format!("{total} protocol-error session ends")),
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_protocol_session_end_names_its_pair_and_nothing_else_counts() {
        let line = "2026-10-22T10:00:00.000000Z  INFO ThreadId(07) hub_app::scoped_room::session_runtime: scoped session runtime: session ended; scheduling a retry account=AccountId(aa) room=RoomId(bb) peer=PeerSlot { account: cc, device: dd } outbound=true lasted=1.2s reason=Protocol result=Err(..) floor=Some(30s)";
        assert_eq!(
            protocol_end(line).as_deref(),
            Some("RoomId(bb) PeerSlot { account: cc, device: dd }")
        );
        assert_eq!(
            protocol_end(&line.replace("reason=Protocol", "reason=Transport")),
            None
        );
        assert_eq!(protocol_end("reason=Protocol but another line"), None);
    }

    fn sample(
        observer: &str,
        subject: &str,
        hidden: bool,
        link: bool,
        online: bool,
    ) -> PresenceSample {
        PresenceSample {
            at: 0,
            observer: observer.to_owned(),
            subject: subject.to_owned(),
            hidden,
            link,
            online,
        }
    }

    #[test]
    fn presence_judges_live_sessions_and_hidden_members_only() {
        let verdicts = presence_verdicts(&[
            sample("mo", "mu1", false, true, true),
            sample("mo", "mu1", false, true, false),
            sample("mo", "mu2", false, false, false),
            sample("mo", "mp", true, false, false),
            sample("mo", "mp", true, true, true),
        ]);
        assert_eq!(verdicts[&("mo".to_owned(), "mu1".to_owned())], (2, 1));
        assert!(!verdicts.contains_key(&("mo".to_owned(), "mu2".to_owned())));
        assert_eq!(verdicts[&("mo".to_owned(), "mp".to_owned())], (2, 1));
    }

    #[test]
    fn unread_may_grow_by_the_others_new_messages_only() {
        let mut record = UnreadRecord {
            before_unread: 0,
            after_unread: 4,
            others_sent: 4,
            ..UnreadRecord::default()
        };
        assert!(!record.inflated());
        record.after_unread = 5;
        assert!(record.inflated());
        record.after_unread = 0;
        record.after_mentions = 1;
        assert!(record.inflated());
    }
}
