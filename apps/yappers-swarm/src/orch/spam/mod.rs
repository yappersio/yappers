//! Adversary personas among the honest bots (P-SPAM-DEFENSE-2 section 5):
//! a Sybil friend-request farm, a Space raid cleaned by a moderator bot, a
//! cross-Space spam wave, a DM flood around a block, and a mailbox flood.
//! Each vector is measured: what got through, which gate stopped the rest,
//! what the spammers paid, and what honest users lost.
//!
//! The spam population is its own: honest accounts (a Space owner who
//! moderates, one friend-request target per request setting, a mailbox
//! target) and spammer accounts, one device each, in the same fleet as the
//! main scenario but outside its plan, so the main verification never reads
//! them. Setup ([`Spam::setup`]) runs beside the main setup phases; the
//! vectors ([`Spam::run`]) run in their own phase after the main activity
//! window, one after another, each in its own window, after a baseline
//! window every vector is compared with. `analysis.rs` turns the spam
//! ledger into the report's "Spam" section.
//!
//! Spammers use the real app core (`DesktopState`) as a modified client
//! would: the only things they skip are client-side refusals, through
//! hub-app's `swarm_hooks` switches (see `docs/operations/bot-swarm.md`),
//! so every check here is a check of what the honest receivers enforce.

pub mod analysis;
mod record;
mod vectors;

use std::{
    collections::BTreeMap,
    sync::{Arc, Mutex, MutexGuard, PoisonError},
    time::Duration,
};

use serde::Serialize;
use serde_json::{Value, json};

pub use self::record::SpamLedger;
use super::{
    ledger::EventLog,
    procs::{Answer, CallError, Fleet, sample_process},
};
use crate::{config::Config, now_ms};

/// The spam vectors' modified-client switches: bits 0 to 2 of `hub_app::swarm_hooks::ALL`
/// (bit 3, the Yapp realtime bucket, is `--coverage app-live`'s own).
const MODIFIED_CLIENT_ALL: u64 = 0b111;

/// One account of the spam population (one device, `<id>-d1`).
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SpamAccount {
    pub id: String,
    pub device: String,
    pub display_name: String,
    /// `moderator`, `target`, `mailbox_target` or `spammer`.
    pub role: String,
    /// A target's request setting.
    pub setting: Option<String>,
}

/// One planned friend request of the Sybil farm, with what the receiver's
/// rules make of it (`hub_app::friend_request_policy`, see [`verdict`]): a
/// target that keeps "people who have my code" on admits a stranger that
/// reached it through its code; one that keeps "members of Spaces we share"
/// on admits a member who is not a newcomer on probation, whose request
/// counts as that source alone since member cards carry no code
/// (R-FRIEND-1); with neither, nobody. No work is asked below half the
/// pending window.
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PlannedRequest {
    pub spammer: String,
    pub target: String,
    pub path: String,
    pub setting: String,
    pub expected: String,
    pub gate: String,
}

/// The spam population and who does what, from the seed and configuration
/// alone (`spam-plan.json`).
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SpamPlan {
    pub moderator: SpamAccount,
    pub targets: Vec<SpamAccount>,
    pub mailbox_target: SpamAccount,
    pub spammers: Vec<SpamAccount>,
    /// The spammer that befriends the DM-flood target and floods it.
    pub flooder: String,
    /// The spammer that befriends the mailbox target and floods its mailbox.
    pub mailbox_flooder: String,
    pub wave_spammers: Vec<String>,
    pub requests: Vec<PlannedRequest>,
}

impl SpamPlan {
    #[must_use]
    pub fn generate(config: &Config) -> Self {
        let spam = &config.spam;
        let account = |id: String, role: &str, name: &str, setting: Option<String>| SpamAccount {
            device: format!("{id}-d1"),
            display_name: format!("{name}-{id}"),
            id,
            role: role.to_owned(),
            setting,
        };
        let moderator = account("m0".to_owned(), "moderator", "Mod", None);
        let targets: Vec<SpamAccount> = spam
            .sybil
            .targets
            .iter()
            .enumerate()
            .map(|(index, setting)| {
                account(
                    format!("t{}", index + 1),
                    "target",
                    "Target",
                    Some(setting.clone()),
                )
            })
            .collect();
        let mailbox_target = account(
            "mb".to_owned(),
            "mailbox_target",
            "Inbox",
            Some("both".to_owned()),
        );
        let spammers: Vec<SpamAccount> = (0..spam.spammers.max(3))
            .map(|index| account(format!("z{index:02}"), "spammer", "Spam", None))
            .collect();
        // Two flooders, so the DM flood's backlog in the first one's outbox
        // never delays the mailbox flood.
        let flooder = spammers[0].id.clone();
        let mailbox_flooder = spammers[1].id.clone();
        // The farm's spammers: all but the flooders, which befriend their
        // targets during setup.
        let farm: Vec<&SpamAccount> = spammers.iter().skip(2).collect();
        let wave_spammers: Vec<String> = farm
            .iter()
            .take(spam.wave.spammers as usize)
            .map(|spammer| spammer.id.clone())
            .collect();
        let mut requests = Vec::new();
        if spam.sybil.enabled {
            for (index, spammer) in farm.iter().enumerate() {
                let mut paths = vec!["code"];
                if spam.raid.enabled {
                    paths.push("space_probation");
                }
                if spam.wave.enabled && wave_spammers.contains(&spammer.id) {
                    paths.push("space_member");
                }
                for (offset, target) in targets.iter().enumerate() {
                    let path = paths[(index + offset) % paths.len()];
                    let setting = target.setting.clone().unwrap_or_default();
                    let (expected, gate) = verdict(&setting, path);
                    requests.push(PlannedRequest {
                        spammer: spammer.id.clone(),
                        target: target.id.clone(),
                        path: path.to_owned(),
                        setting,
                        expected: expected.to_owned(),
                        gate: gate.to_owned(),
                    });
                }
                if spam.mailbox_flood.enabled {
                    requests.push(PlannedRequest {
                        spammer: spammer.id.clone(),
                        target: mailbox_target.id.clone(),
                        path: "code_mailbox".to_owned(),
                        setting: "both".to_owned(),
                        expected: "admit".to_owned(),
                        gate: "open".to_owned(),
                    });
                }
            }
        }
        Self {
            moderator,
            targets,
            mailbox_target,
            spammers,
            flooder,
            mailbox_flooder,
            wave_spammers,
            requests,
        }
    }

    /// Every account: the honest ones first.
    pub fn accounts(&self) -> impl Iterator<Item = &SpamAccount> {
        std::iter::once(&self.moderator)
            .chain(self.targets.iter())
            .chain(std::iter::once(&self.mailbox_target))
            .chain(self.spammers.iter())
    }

    /// The honest accounts.
    pub fn honest(&self) -> impl Iterator<Item = &SpamAccount> {
        std::iter::once(&self.moderator)
            .chain(self.targets.iter())
            .chain(std::iter::once(&self.mailbox_target))
    }

    #[must_use]
    pub fn devices(&self) -> Vec<String> {
        self.accounts()
            .map(|account| account.device.clone())
            .collect()
    }

    #[must_use]
    pub fn is_spammer_device(&self, device: &str) -> bool {
        self.spammers.iter().any(|spammer| spammer.device == device)
    }

    #[must_use]
    pub fn account(&self, id: &str) -> Option<&SpamAccount> {
        self.accounts().find(|account| account.id == id)
    }
}

/// What a target with `setting` makes of a request through `path`
/// (`hub_app::FriendRequestSources::verdict`, no work asked): `(expected,
/// gate)`. R-FRIEND-1: a co-member's request is the Spaces source whatever
/// it carried, and the target's device hands a co-member its friend invite
/// only while that source is on, never to a newcomer on probation (who
/// would count as a stranger with the code); a stranger's request follows
/// the code source.
#[must_use]
pub fn verdict(setting: &str, path: &str) -> (&'static str, &'static str) {
    let with_code = matches!(setting, "both" | "code_only");
    let from_spaces = matches!(setting, "both" | "spaces_only");
    match path {
        "space_member" if from_spaces => ("admit", "open"),
        "space_member" => ("refuse", "request_source"),
        "space_probation" => ("refuse", "newcomer_probation"),
        _ if with_code => ("admit", "open"),
        _ => ("refuse", "request_source"),
    }
}

/// An app refusal that comes before anything was done, worth another try.
fn transient(code: &str) -> bool {
    code == "scoped_action_changed"
        || code == "state_unavailable"
        || code == "scoped_storage_unavailable"
        || code == "friend_control_failed"
        || code.contains("network_unavailable")
        || code.contains("unreachable")
        || code.contains("device_unlock")
        // The friend invite a code stands for is published once the network
        // runs, which a fresh account's may not yet.
        || code.starts_with("friend_invite_")
        || code == "short_code_failed"
}

/// The spam vectors' runner (see the module doc).
pub struct Spam {
    pub config: Config,
    pub plan: SpamPlan,
    fleet: Arc<Fleet>,
    log: EventLog,
    mailbox: Option<Arc<hub_mailbox::Service>>,
    record: Mutex<SpamLedger>,
}

impl Spam {
    pub fn new(
        config: Config,
        plan: SpamPlan,
        fleet: Arc<Fleet>,
        log: EventLog,
        mailbox: Option<Arc<hub_mailbox::Service>>,
    ) -> Arc<Self> {
        Arc::new(Self {
            config,
            plan,
            fleet,
            log,
            mailbox,
            record: Mutex::new(SpamLedger::default()),
        })
    }

    fn rec(&self) -> MutexGuard<'_, SpamLedger> {
        self.record.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// A copy of the spam ledger.
    #[must_use]
    pub fn ledger_snapshot(&self) -> SpamLedger {
        self.rec().clone()
    }

    fn progress(&self, message: &str) {
        println!("[{}] spam: {message}", crate::orch::clock());
        self.log.write(
            &json!({ "at": now_ms(), "event": "progress", "message": format!("spam: {message}") }),
        );
    }

    fn note(&self, note: String) {
        self.progress(&note);
        self.rec().notes.push(note);
    }

    fn command_timeout(&self) -> Duration {
        Duration::from_secs(self.config.timeouts.command_s)
    }

    fn account_id(&self, account: &str) -> Option<String> {
        self.rec().accounts.get(account).cloned()
    }

    /// The warning lines of `account`'s bot log from its last start on that
    /// match `needle` (at most 5), for the report's notes.
    #[must_use]
    pub fn log_lines_since_start(&self, account: &str, needle: &str) -> Vec<String> {
        let Some(slot) = self.fleet.slot(&self.device(account)) else {
            return Vec::new();
        };
        let Ok(log) = std::fs::read_to_string(&slot.log) else {
            return Vec::new();
        };
        let start = log.rfind("bot starting").unwrap_or(0);
        log[start..]
            .lines()
            .filter(|line| line.contains(needle))
            .take(5)
            .map(|line| line.chars().take(300).collect())
            .collect()
    }

    fn device(&self, account: &str) -> String {
        format!("{account}-d1")
    }

    /// The friend code kind the vectors hand out.
    fn code_kind(&self) -> String {
        if self.config.local_only() {
            "invite".to_owned()
        } else {
            self.config.spam.sybil.code_kind.clone()
        }
    }

    fn count(&self, kind: &str, ok: bool) {
        let mut record = self.rec();
        let entry = record.actions.entry(kind.to_owned()).or_default();
        entry.0 += 1;
        if !ok {
            entry.1 += 1;
        }
    }

    /// Calls `cmd` on `account`'s device, waiting up to a minute for it to
    /// be online.
    async fn call(
        &self,
        account: &str,
        cmd: &str,
        args: Value,
        timeout: Duration,
    ) -> Result<Answer, CallError> {
        let Some(slot) = self.fleet.slot(&self.device(account)) else {
            return Err(CallError::Harness(format!("no device for {account}")));
        };
        if !self.fleet.wait_online(&slot, Duration::from_secs(60)).await {
            self.count(cmd, false);
            return Err(CallError::Offline);
        }
        let result = self.fleet.call(&slot, cmd, args, timeout).await;
        self.count(cmd, result.is_ok());
        result
    }

    /// [`Self::call`], again (for up to 90 s, a growing pause between) while
    /// the app refuses before acting: a concurrent change, the network not
    /// up yet. Never after a timeout, whose outcome is unknown.
    async fn call_retry(
        &self,
        account: &str,
        cmd: &str,
        args: Value,
        timeout: Duration,
    ) -> Result<Answer, CallError> {
        let deadline = tokio::time::Instant::now() + Duration::from_secs(90);
        let mut attempt: u64 = 0;
        loop {
            attempt += 1;
            let result = self.call(account, cmd, args.clone(), timeout).await;
            let retry = match &result {
                Err(error @ CallError::App { .. }) => transient(&error.code()),
                Err(CallError::Offline) => true,
                _ => false,
            };
            if !retry || tokio::time::Instant::now() >= deadline {
                return result;
            }
            tokio::time::sleep(Duration::from_millis((1_500 * attempt).min(5_000))).await;
        }
    }

    /// [`Self::call`] with the CPU time `account`'s process spent meanwhile.
    async fn call_measured(
        &self,
        account: &str,
        cmd: &str,
        args: Value,
        timeout: Duration,
    ) -> (Result<Answer, CallError>, Option<u64>) {
        let slot = self.fleet.slot(&self.device(account));
        let before = slot
            .as_ref()
            .filter(|slot| !slot.is_remote())
            .map(|slot| slot.pid())
            .and_then(|pid| sample_process(pid).map(|sample| (pid, sample.cpu_ms)));
        let result = self.call(account, cmd, args, timeout).await;
        let cpu = before.and_then(|(pid, before)| {
            let slot = slot.as_ref()?;
            (slot.pid() == pid)
                .then(|| sample_process(pid))
                .flatten()
                .map(|after| after.cpu_ms.saturating_sub(before))
        });
        (result, cpu)
    }

    fn window_start(&self, name: &str) {
        self.progress(&format!("{name} begins"));
        self.rec().windows.push(record::Window {
            name: name.to_owned(),
            start: now_ms(),
            end: None,
        });
    }

    fn window_end(&self, name: &str) {
        let mut record = self.rec();
        if let Some(window) = record
            .windows
            .iter_mut()
            .rev()
            .find(|window| window.name == name)
        {
            window.end = Some(now_ms());
        }
    }

    // -- Setup ----------------------------------------------------------------

    /// Starts the spam population's bots, creates its accounts, friendships
    /// and Spaces, and sets the targets' request settings and the raid
    /// Space's moderation. Runs beside the main setup phases.
    pub async fn setup(self: Arc<Self>) {
        self.progress(&format!(
            "starting {} honest and {} spammer bots",
            self.plan.honest().count(),
            self.plan.spammers.len()
        ));
        let startup = Duration::from_secs(self.config.timeouts.startup_s);
        let parallel = usize::try_from(self.config.activity.spawn_parallelism.max(1)).unwrap_or(4);
        let devices = self.plan.devices();
        for chunk in devices.chunks(parallel) {
            let mut tasks = tokio::task::JoinSet::new();
            for device in chunk {
                let spam = Arc::clone(&self);
                let device = device.clone();
                tasks.spawn(async move {
                    let Some(slot) = spam.fleet.slot(&device) else {
                        return;
                    };
                    if let Err(error) = spam.fleet.start(&slot).await {
                        spam.rec()
                            .setup_errors
                            .push(format!("{device} did not spawn: {error}"));
                        return;
                    }
                    if !spam.fleet.wait_online(&slot, startup).await {
                        spam.rec()
                            .setup_errors
                            .push(format!("{device} was not ready within {startup:?}"));
                    }
                });
            }
            while tasks.join_next().await.is_some() {}
        }
        self.setup_accounts().await;
        self.setup_friends().await;
        self.setup_spaces().await;
        self.setup_settings().await;
        let errors = self.rec().setup_errors.clone();
        self.progress(&format!("setup done ({} setup errors)", errors.len()));
        for error in errors {
            self.progress(&format!("setup error: {error}"));
        }
    }

    async fn setup_accounts(self: &Arc<Self>) {
        let mut tasks = tokio::task::JoinSet::new();
        for account in self.plan.accounts().cloned().collect::<Vec<_>>() {
            let spam = Arc::clone(self);
            tasks.spawn(async move {
                let created = spam
                    .call(
                        &account.id,
                        "create_account",
                        json!({ "displayName": account.display_name }),
                        Duration::from_secs(spam.config.timeouts.pairing_s),
                    )
                    .await;
                let account_id = match created {
                    Ok(answer) => answer.result["accountId"].as_str().map(str::to_owned),
                    Err(error) => {
                        spam.rec().setup_errors.push(format!(
                            "{} create_account: {} {}",
                            account.id,
                            error.code(),
                            error.detail().unwrap_or_default()
                        ));
                        None
                    }
                };
                let Some(account_id) = account_id else {
                    return;
                };
                spam.rec()
                    .accounts
                    .insert(account.id.clone(), account_id.clone());
                if account.role == "spammer" {
                    let flags = spam
                        .call_retry(
                            &account.id,
                            "spam_modified_client",
                            json!({ "flags": MODIFIED_CLIENT_ALL }),
                            spam.command_timeout(),
                        )
                        .await;
                    if let Err(error) = flags {
                        spam.rec().setup_errors.push(format!(
                            "{} spam_modified_client: {}",
                            account.id,
                            error.code()
                        ));
                    }
                } else if !spam.config.local_only() {
                    // A live short code, and with it the current card whose
                    // invite this device hands Space members (R-FRIEND-1).
                    let code = spam
                        .call_retry(
                            &account.id,
                            "friend_code",
                            json!({ "kind": "short" }),
                            spam.command_timeout(),
                        )
                        .await;
                    if let Err(error) = code {
                        spam.rec().setup_errors.push(format!(
                            "{} short code: {}",
                            account.id,
                            error.code()
                        ));
                    }
                }
            });
        }
        while tasks.join_next().await.is_some() {}
        let ready = self.rec().accounts.len();
        self.progress(&format!(
            "{ready}/{} spam population accounts ready",
            self.plan.accounts().count()
        ));
    }

    /// `requester` asks `target` through the code `target` shows; `target`
    /// accepts once a device lists it. Answers when it accepted.
    async fn befriend(&self, requester: &str, target: &str) -> Result<u64, String> {
        let (Some(requester_id), Some(target_id)) =
            (self.account_id(requester), self.account_id(target))
        else {
            return Err("account_missing".to_owned());
        };
        let kind = self.code_kind();
        let code = self
            .call_retry(
                target,
                "friend_code",
                json!({ "kind": kind }),
                self.command_timeout(),
            )
            .await
            .map_err(|error| format!("friend_code: {}", error.code()))?;
        let code = code.result["code"].as_str().unwrap_or_default().to_owned();
        let display_name = self
            .plan
            .account(requester)
            .map(|account| account.display_name.clone())
            .unwrap_or_default();
        let mut last = String::new();
        let mut requested = false;
        for _ in 0..4 {
            match self
                .call(
                    requester,
                    "request_friend",
                    json!({
                        "kind": kind,
                        "code": code,
                        "displayName": display_name,
                        "expectedAccountId": target_id,
                    }),
                    self.command_timeout(),
                )
                .await
            {
                Ok(_) => {
                    requested = true;
                    break;
                }
                Err(error) => last = error.code(),
            }
            tokio::time::sleep(Duration::from_secs(3)).await;
        }
        if !requested {
            return Err(format!("request_friend: {last}"));
        }
        let deadline = tokio::time::Instant::now()
            + Duration::from_secs(self.config.timeouts.request_arrival_s);
        loop {
            if let Ok(answer) = self
                .call(target, "contacts", json!({}), self.command_timeout())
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
                break;
            }
            if tokio::time::Instant::now() >= deadline {
                return Err("request_never_arrived".to_owned());
            }
            tokio::time::sleep(Duration::from_secs(1)).await;
        }
        let mut accepted = None;
        for _ in 0..4 {
            match self
                .call_retry(
                    target,
                    "accept_friend",
                    json!({ "peer": requester_id }),
                    self.command_timeout(),
                )
                .await
            {
                Ok(answer) => {
                    accepted = Some(answer.finished_ms);
                    break;
                }
                Err(error) => last = error.code(),
            }
            tokio::time::sleep(Duration::from_secs(3)).await;
        }
        let accepted = accepted.ok_or_else(|| format!("accept_friend: {last}"))?;
        // The requester sends once it lists the friend, as a person would.
        let deadline = tokio::time::Instant::now() + Duration::from_secs(90);
        while tokio::time::Instant::now() < deadline {
            if let Ok(answer) = self
                .call(requester, "contacts", json!({}), self.command_timeout())
                .await
                && answer.result["contacts"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .any(|contact| {
                        contact["accountId"] == target_id.as_str() && contact["state"] == "accepted"
                    })
            {
                return Ok(accepted);
            }
            tokio::time::sleep(Duration::from_secs(1)).await;
        }
        Ok(accepted)
    }

    async fn setup_friends(self: &Arc<Self>) {
        let first_target = self.plan.targets.first().map(|target| target.id.clone());
        let second_target = self.plan.targets.get(1).map(|target| target.id.clone());
        let mailbox = self.plan.mailbox_target.id.clone();
        let flooder = self.plan.flooder.clone();
        let mailbox_flooder = self.plan.mailbox_flooder.clone();
        let mut pairs: Vec<(String, String)> = Vec::new();
        if let Some(first) = &first_target {
            // The DM flood's probes come from a friend of its target, and the
            // mailbox flood's honest DMs from a friend of the mailbox target.
            if let Some(second) = &second_target {
                pairs.push((second.clone(), first.clone()));
            }
            pairs.push((first.clone(), mailbox.clone()));
            if self.config.spam.dm_flood.enabled {
                pairs.push((flooder.clone(), first.clone()));
            }
        }
        if self.config.spam.mailbox_flood.enabled {
            pairs.push((mailbox_flooder, mailbox));
        }
        let mut tasks = tokio::task::JoinSet::new();
        for (requester, target) in pairs {
            let spam = Arc::clone(self);
            tasks.spawn(async move {
                if let Err(error) = spam.befriend(&requester, &target).await {
                    spam.rec()
                        .setup_errors
                        .push(format!("friendship {requester} -> {target}: {error}"));
                }
            });
        }
        while tasks.join_next().await.is_some() {}
    }

    /// Creates one Space owned by the moderator, with `extra` text channels,
    /// joins `members` through targeted invites, and makes its public join
    /// link.
    async fn create_space(&self, key: &str, name: &str, extra: &[&str], members: &[String]) {
        let owner = self.plan.moderator.id.clone();
        let created = self
            .call_retry(
                &owner,
                "create_space",
                json!({
                    "name": name,
                    "historyPolicy": "all_retained",
                    "joinPolicy": "open",
                    "extraChannels": extra,
                }),
                self.command_timeout(),
            )
            .await;
        let created = match created {
            Ok(answer) => answer.result,
            Err(error) => {
                self.rec()
                    .setup_errors
                    .push(format!("{key} create_space: {}", error.code()));
                return;
            }
        };
        let space_id = created["spaceId"].as_str().unwrap_or_default().to_owned();
        let listed = created["channels"].as_array().cloned().unwrap_or_default();
        let channels: Vec<String> = std::iter::once("general-chat")
            .chain(extra.iter().copied())
            .filter_map(|wanted| {
                listed
                    .iter()
                    .find(|channel| channel["name"] == wanted)
                    .and_then(|channel| channel["channelId"].as_str().map(str::to_owned))
            })
            .collect();
        self.rec().spaces.insert(
            key.to_owned(),
            record::SpamSpace {
                space_id: space_id.clone(),
                channels,
                link_text: None,
                honest_members: std::iter::once(owner.clone())
                    .chain(members.iter().cloned())
                    .collect(),
            },
        );
        for member in members {
            let Some(member_id) = self.account_id(member) else {
                continue;
            };
            let mut joined = false;
            let mut last = String::new();
            for _ in 0..4 {
                let link = self
                    .call_retry(
                        &owner,
                        "invite_link",
                        json!({ "spaceId": space_id, "targetAccountId": member_id }),
                        self.command_timeout(),
                    )
                    .await;
                let link = match link {
                    Ok(answer) => answer.result["linkText"]
                        .as_str()
                        .unwrap_or_default()
                        .to_owned(),
                    Err(error) => {
                        last = format!("invite_link {}", error.code());
                        tokio::time::sleep(Duration::from_secs(3)).await;
                        continue;
                    }
                };
                match self
                    .call_retry(
                        member,
                        "redeem_invite",
                        json!({ "linkText": link, "spaceId": space_id, "joinHistory": "all" }),
                        self.command_timeout(),
                    )
                    .await
                {
                    Ok(_) => {
                        joined = true;
                        break;
                    }
                    Err(error) => last = format!("redeem_invite {}", error.code()),
                }
                tokio::time::sleep(Duration::from_secs(3)).await;
            }
            if !joined {
                self.rec()
                    .setup_errors
                    .push(format!("{key}: {member} did not join: {last}"));
            }
        }
        let link = self
            .call_retry(
                &owner,
                "join_link",
                json!({ "spaceId": space_id, "requiresApproval": false }),
                self.command_timeout(),
            )
            .await;
        match link {
            Ok(answer) => {
                if let Some(space) = self.rec().spaces.get_mut(key) {
                    space.link_text = answer.result["linkText"].as_str().map(str::to_owned);
                }
            }
            Err(error) => self
                .rec()
                .setup_errors
                .push(format!("{key} join_link: {}", error.code())),
        }
    }

    async fn setup_spaces(self: &Arc<Self>) {
        let members: Vec<String> = self
            .plan
            .targets
            .iter()
            .map(|target| target.id.clone())
            .chain(std::iter::once(self.plan.mailbox_target.id.clone()))
            .collect();
        // One after another: the owner's device signs each Space's first
        // operations, and concurrent creates race (`scoped_action_changed`).
        if self.config.spam.raid.enabled || self.config.spam.sybil.enabled {
            self.create_space("raid", "Spam raid", &["chat-2"], &members)
                .await;
        }
        if self.config.spam.wave.enabled {
            for index in 1..=self.config.spam.wave.spaces {
                self.create_space(
                    &format!("wave{index}"),
                    &format!("Spam wave {index}"),
                    &[],
                    &members,
                )
                .await;
            }
        }
    }

    /// The targets' request settings, and the raid Space's new-member wait
    /// (which turns newcomer probation on) and slow mode, set once every
    /// honest member joined.
    async fn setup_settings(self: &Arc<Self>) {
        for target in self.plan.targets.clone() {
            let setting = target.setting.clone().unwrap_or_default();
            let (with_code, from_spaces) = match setting.as_str() {
                "code_only" => (true, false),
                "spaces_only" => (false, true),
                "none" => (false, false),
                _ => (true, true),
            };
            if let Err(error) = self
                .call_retry(
                    &target.id,
                    "spam_request_sources",
                    json!({ "withCode": with_code, "fromSpaces": from_spaces }),
                    self.command_timeout(),
                )
                .await
            {
                self.rec().setup_errors.push(format!(
                    "{} request setting: {}",
                    target.id,
                    error.code()
                ));
            }
        }
        let raid = self.rec().spaces.get("raid").cloned();
        let Some(raid) = raid else {
            return;
        };
        let owner = self.plan.moderator.id.clone();
        let raid_config = &self.config.spam.raid;
        if raid_config.new_member_wait_minutes > 0
            && let Err(error) = self
                .call_retry(
                    &owner,
                    "spam_new_member_wait",
                    json!({ "spaceId": raid.space_id, "minutes": raid_config.new_member_wait_minutes }),
                    self.command_timeout(),
                )
                .await
        {
            self.rec()
                .setup_errors
                .push(format!("raid new-member wait: {}", error.code()));
        }
        if raid_config.slow_mode_seconds > 0
            && let Some(general) = raid.channels.first()
            && let Err(error) = self
                .call_retry(
                    &owner,
                    "spam_slow_mode",
                    json!({
                        "spaceId": raid.space_id,
                        "channelId": general,
                        "seconds": raid_config.slow_mode_seconds,
                    }),
                    self.command_timeout(),
                )
                .await
        {
            self.rec()
                .setup_errors
                .push(format!("raid slow mode: {}", error.code()));
        }
    }

    // -- The vectors ------------------------------------------------------------

    /// The vectors, one after another after the baseline window, then the
    /// final reads.
    pub async fn run(self: &Arc<Self>) {
        let config = self.config.spam.clone();
        let (stop_probes, probes_stopped) = tokio::sync::watch::channel(false);
        let (stop_sampler, sampler_stopped) = tokio::sync::watch::channel(false);
        let probes = tokio::spawn(Arc::clone(self).run_probes(probes_stopped));
        let sampler = tokio::spawn(Arc::clone(self).run_sampler(sampler_stopped));
        self.window_start("baseline");
        tokio::time::sleep(Duration::from_secs(config.baseline_s)).await;
        self.window_end("baseline");
        if config.sybil.enabled {
            self.window_start("sybil");
            self.sybil().await;
            self.window_end("sybil");
        }
        if config.raid.enabled {
            self.window_start("raid");
            self.raid().await;
            self.window_end("raid");
        }
        if config.wave.enabled {
            self.window_start("wave");
            self.wave().await;
            self.window_end("wave");
        }
        if config.dm_flood.enabled {
            self.window_start("dm_flood");
            self.dm_flood().await;
            self.window_end("dm_flood");
        }
        let _ = stop_probes.send(true);
        let _ = probes.await;
        if config.mailbox_flood.enabled {
            self.window_start("mailbox_flood");
            self.mailbox_flood().await;
            self.window_end("mailbox_flood");
        }
        self.window_start("final");
        self.final_reads().await;
        self.window_end("final");
        let _ = stop_sampler.send(true);
        let _ = sampler.await;
    }

    /// Honest probes: a channel message in the raid Space's `chat-2` from the
    /// honest members in turn, and a DM to the DM-flood target from its
    /// friend, every `probe_interval_ms` (the DM every other time), until
    /// stopped. Their send-to-seen latency is the honest latency of each
    /// window.
    async fn run_probes(self: Arc<Self>, mut stop: tokio::sync::watch::Receiver<bool>) {
        let raid = self.rec().spaces.get("raid").cloned();
        let authors: Vec<String> = raid
            .as_ref()
            .map(|raid| raid.honest_members.clone())
            .unwrap_or_default();
        let dm_pair = match (self.plan.targets.get(1), self.plan.targets.first()) {
            (Some(from), Some(to)) => self
                .account_id(&to.id)
                .map(|to_id| (from.id.clone(), to_id)),
            _ => None,
        };
        let mut ticker = tokio::time::interval(Duration::from_millis(
            self.config.spam.probe_interval_ms.max(200),
        ));
        ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        let mut index: u64 = 0;
        let mut tasks = tokio::task::JoinSet::new();
        loop {
            tokio::select! {
                changed = stop.changed() => {
                    if changed.is_err() || *stop.borrow() {
                        break;
                    }
                }
                _ = ticker.tick() => {}
            }
            if let Some(raid) = &raid
                && let Some(channel) = raid.channels.get(1)
                && !authors.is_empty()
            {
                let author = authors[usize::try_from(index).unwrap_or(0) % authors.len()].clone();
                let spam = Arc::clone(&self);
                let space = raid.space_id.clone();
                let channel = channel.clone();
                tasks.spawn(async move {
                    let nonce = crate::nonce::item_nonce(
                        spam.config.seed,
                        &format!("spam/probe/space/{index}"),
                    );
                    let text = format!("{} probe {index}", crate::nonce::item_marker(&nonce));
                    let started_at = now_ms();
                    let sent = spam
                        .call(
                            &author,
                            "send_space",
                            json!({ "spaceId": space, "channelId": channel, "text": text }),
                            spam.command_timeout(),
                        )
                        .await;
                    spam.rec().probes.push(record::ProbeRecord {
                        nonce,
                        kind: "space".to_owned(),
                        author,
                        started_at: sent.as_ref().map_or(started_at, |answer| answer.started_ms),
                        ok: sent.is_ok(),
                        error: sent.err().map(|error| error.code()),
                    });
                });
            }
            if index.is_multiple_of(2)
                && let Some((from, to_id)) = dm_pair.clone()
            {
                let spam = Arc::clone(&self);
                tasks.spawn(async move {
                    let nonce = crate::nonce::item_nonce(
                        spam.config.seed,
                        &format!("spam/probe/dm/{index}"),
                    );
                    let text = format!("{} dm probe {index}", crate::nonce::item_marker(&nonce));
                    let started_at = now_ms();
                    let sent = spam
                        .call(
                            &from,
                            "send_dm",
                            json!({ "peer": to_id, "text": text }),
                            spam.command_timeout(),
                        )
                        .await;
                    spam.rec().probes.push(record::ProbeRecord {
                        nonce,
                        kind: "dm".to_owned(),
                        author: from,
                        started_at: sent.as_ref().map_or(started_at, |answer| answer.started_ms),
                        ok: sent.is_ok(),
                        error: sent.err().map(|error| error.code()),
                    });
                });
            }
            index += 1;
            while tasks.try_join_next().is_some() {}
        }
        while tasks.join_next().await.is_some() {}
    }

    /// Samples the honest bots' CPU time and memory, and the run's own
    /// mailbox queue, every `sample_interval_ms` until stopped.
    async fn run_sampler(self: Arc<Self>, mut stop: tokio::sync::watch::Receiver<bool>) {
        let honest: Vec<String> = self
            .plan
            .honest()
            .map(|account| account.device.clone())
            .collect();
        let mut ticker = tokio::time::interval(Duration::from_millis(
            self.config.spam.sample_interval_ms.max(500),
        ));
        ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        loop {
            tokio::select! {
                changed = stop.changed() => {
                    if changed.is_err() || *stop.borrow() {
                        break;
                    }
                }
                _ = ticker.tick() => {}
            }
            let at = now_ms();
            let mut samples = Vec::new();
            for device in &honest {
                let Some(slot) = self.fleet.slot(device) else {
                    continue;
                };
                if slot.is_remote() {
                    continue;
                }
                let pid = slot.pid();
                if let Some(sample) = sample_process(pid) {
                    samples.push(record::ProcSample {
                        at,
                        device: device.clone(),
                        pid,
                        cpu_ms: sample.cpu_ms,
                        rss_bytes: sample.rss_bytes,
                    });
                }
            }
            let queue = self
                .mailbox
                .as_ref()
                .and_then(|health| health.statistics().ok())
                .map(|snapshot| {
                    (
                        at,
                        snapshot.store.resident_items,
                        snapshot.store.retained_identities,
                    )
                });
            let mut record = self.rec();
            record.honest_samples.extend(samples);
            if let Some(queue) = queue {
                record.mailbox_custody.push(queue);
            }
        }
    }

    /// What the honest devices show at the end: the raid and wave Spaces'
    /// channels, the DM-flood and mailbox conversations, and the targets'
    /// contacts.
    async fn final_reads(self: &Arc<Self>) {
        tokio::time::sleep(Duration::from_secs(10)).await;
        let spaces = self.rec().spaces.clone();
        let mut reads: Vec<(String, String, String, Value)> = Vec::new();
        for (key, space) in &spaces {
            for member in &space.honest_members {
                for (index, channel) in space.channels.iter().enumerate() {
                    reads.push((
                        member.clone(),
                        format!("{key}/{index}"),
                        "spam_channel_tail".to_owned(),
                        json!({ "spaceId": space.space_id, "channelId": channel, "limit": 1_000 }),
                    ));
                }
            }
        }
        for account in self.plan.honest() {
            reads.push((
                account.id.clone(),
                "contacts".to_owned(),
                "contacts".to_owned(),
                json!({}),
            ));
        }
        let mut tasks = tokio::task::JoinSet::new();
        let slots = Arc::new(tokio::sync::Semaphore::new(6));
        for (account, key, cmd, args) in reads {
            let spam = Arc::clone(self);
            let slots = Arc::clone(&slots);
            tasks.spawn(async move {
                let _slot = slots.acquire_owned().await;
                let answer = spam
                    .call(
                        &account,
                        &cmd,
                        args,
                        Duration::from_secs(spam.config.timeouts.dump_s),
                    )
                    .await;
                let value = match answer {
                    Ok(answer) => answer.result,
                    Err(error) => json!({ "error": error.code() }),
                };
                (account, key, value)
            });
        }
        let mut results = Vec::new();
        while let Some(joined) = tasks.join_next().await {
            if let Ok(result) = joined {
                results.push(result);
            }
        }
        let mut record = self.rec();
        for (account, key, value) in results {
            record
                .final_reads
                .entry(self.device(&account))
                .or_default()
                .insert(key, value);
        }
    }
}

/// The CPU time and peak memory of `samples` between `start` and `end`, per
/// device: `(mean percent of a core, peak RSS bytes)`.
#[must_use]
pub fn usage_between(
    samples: &[record::ProcSample],
    start: u64,
    end: u64,
) -> BTreeMap<String, (f64, u64)> {
    let mut by_device: BTreeMap<&str, Vec<&record::ProcSample>> = BTreeMap::new();
    for sample in samples
        .iter()
        .filter(|sample| sample.at >= start && sample.at <= end)
    {
        by_device.entry(&sample.device).or_default().push(sample);
    }
    by_device
        .into_iter()
        .map(|(device, samples)| {
            let peak = samples
                .iter()
                .map(|sample| sample.rss_bytes)
                .max()
                .unwrap_or(0);
            let mut cpu_ms = 0;
            let mut wall_ms = 0;
            for pair in samples.windows(2) {
                if pair[0].pid == pair[1].pid {
                    cpu_ms += pair[1].cpu_ms.saturating_sub(pair[0].cpu_ms);
                    wall_ms += pair[1].at.saturating_sub(pair[0].at);
                }
            }
            #[allow(clippy::cast_precision_loss)]
            let percent = if wall_ms == 0 {
                0.0
            } else {
                cpu_ms as f64 * 100.0 / wall_ms as f64
            };
            (device.to_owned(), (percent, peak))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn verdicts_follow_the_request_setting() {
        assert_eq!(verdict("both", "code"), ("admit", "open"));
        assert_eq!(verdict("code_only", "code"), ("admit", "open"));
        assert_eq!(verdict("spaces_only", "code"), ("refuse", "request_source"));
        for setting in ["both", "code_only", "spaces_only", "none"] {
            assert_eq!(
                verdict(setting, "space_probation"),
                ("refuse", "newcomer_probation"),
                "{setting}"
            );
        }
        assert_eq!(verdict("both", "space_member"), ("admit", "open"));
        assert_eq!(verdict("spaces_only", "space_member"), ("admit", "open"));
        assert_eq!(
            verdict("code_only", "space_member"),
            ("refuse", "request_source")
        );
        assert_eq!(
            verdict("none", "space_member"),
            ("refuse", "request_source")
        );
    }

    #[test]
    fn the_plan_covers_every_target_and_path() {
        let config = Config::spam_smoke();
        let plan = SpamPlan::generate(&config);
        assert_eq!(plan.spammers.len(), config.spam.spammers as usize);
        assert!(plan.requests.iter().all(|request| {
            request.spammer != plan.flooder && request.spammer != plan.mailbox_flooder
        }));
        for target in &plan.targets {
            for path in ["code", "space_probation", "space_member"] {
                assert!(
                    plan.requests
                        .iter()
                        .any(|request| request.target == target.id && request.path == path),
                    "{} lacks {path}",
                    target.id
                );
            }
        }
        let first = serde_json::to_string(&plan).unwrap();
        assert_eq!(
            first,
            serde_json::to_string(&SpamPlan::generate(&config)).unwrap()
        );
        // The spam devices never collide with the main plan's.
        let main = crate::orch::plan::generate(&config);
        for device in plan.devices() {
            assert!(main.devices.iter().all(|main| main.id != device));
        }
    }
}
