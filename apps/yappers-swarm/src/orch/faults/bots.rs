//! The faults on dedicated bots, outside the main plan: a pairing killed
//! midway (the joiner before and during the approval, the approver during
//! it), a corrupted newest backup, a full disk, and files an unclean
//! shutdown leaves half-written. Each checks what it needs itself while it
//! runs; at the end the fault bots are dumped and judged like main devices
//! against their own ledger ([`Faults::verify_bots`]: account, devices,
//! friends, every DM between them exactly once).

use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};

use serde_json::{Value, json};
use tokio::time::Instant;

use super::{FaultRecord, Faults};
use crate::{
    now_ms,
    orch::{
        ledger::{self, AccountRecord, DeviceRecord, FriendRecord, ItemRecord, Ledger},
        plan::{Plan, PlanDevice},
        procs::CallError,
        verify,
    },
};

/// The pairing fault's rounds, each a check of that name.
pub(super) const PAIRING_ROUNDS: [&str; 3] = [
    "joiner_killed_before_approval",
    "joiner_killed_during_approval",
    "approver_killed_during_approval",
];

// Follow the current proposal across explicit setup restarts. Checking the
// original device after a fresh code would miss that fresh device's approval.
fn pairing_device_id(code: &str) -> Option<String> {
    hub_core::pairing_code::decode_pairing_qr(code)
        .ok()
        .map(|qr| data_encoding::HEXLOWER.encode(qr.offer.initiator_device_id.as_bytes()))
}

fn may_start_fresh(pairing: &Value) -> bool {
    pairing.is_null()
}

// Only the unconfirmed exchange with the killed approver can be stranded.
// Never cancel a later proposal, installation or recoverable authorization.
fn interrupted_comparison(pairing: &Value, killed_session: Option<&str>) -> bool {
    let Some(session) = killed_session.filter(|id| !id.is_empty()) else {
        return false;
    };
    let current = pairing["session_id"]
        .as_str()
        .or_else(|| pairing["sessionId"].as_str());
    current == Some(session)
        && (pairing["state"] == "connecting"
            || (pairing["state"] == "comparing" && pairing["confirmed"] == false))
}

#[test]
fn pairing_restart_requires_the_old_session_to_be_gone() {
    for state in [
        "connecting",
        "comparing",
        "catching_up",
        "installing",
        "cancelling",
        "recovery",
        "unknown",
    ] {
        assert!(
            !may_start_fresh(&json!({"state":state, "sessionId":"held"})),
            "{state}"
        );
    }
    assert!(!may_start_fresh(&json!({"session_id":"held"})));
    assert!(may_start_fresh(&Value::Null));
}

#[test]
fn pairing_restart_only_cancels_the_interrupted_unconfirmed_exchange() {
    let mut pairing = json!({"state": "comparing", "sessionId": "old", "confirmed": false});
    assert!(interrupted_comparison(&pairing, Some("old")));
    assert!(!interrupted_comparison(&pairing, None));
    assert!(!interrupted_comparison(&pairing, Some("other")));
    pairing["confirmed"] = json!(true);
    assert!(!interrupted_comparison(&pairing, Some("old")));
    for state in ["installing", "catching_up", "recovery"] {
        let pairing = json!({"state": state, "session_id": "old"});
        assert!(!interrupted_comparison(&pairing, Some("old")));
    }
}

/// The half-written fault's rounds, each a check of that name.
pub(super) fn half_written_rounds() -> Vec<String> {
    [
        "leftover_temp_files",
        "torn_unsynced_settings",
        "half_written_vault_temp",
    ]
    .into_iter()
    .map(str::to_owned)
    .chain(JOURNAL_TEMPS.into_iter().map(journal_round))
    .collect()
}

/// The half-written round of one journal's temp file.
fn journal_round(name: &str) -> String {
    format!("empty_{}", name.replace(['.', '-'], "_"))
}

impl Faults {
    fn bot_account(&self, id: &str) -> Option<String> {
        self.accounts
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .get(id)
            .cloned()
    }

    fn devices_of(&self, id: &str) -> Vec<String> {
        self.plan
            .accounts
            .iter()
            .find(|account| account.id == id)
            .map(|account| account.devices.clone())
            .unwrap_or_default()
    }

    /// Starts every fault bot and creates the accounts (the first device of
    /// each; the pairing subject's others stay empty for the pairing fault),
    /// and befriends the storage subject and the pairing subject with the
    /// observer (the pairing subject's paired devices must list it and read
    /// its DMs).
    pub(super) async fn setup_bots(self: &Arc<Self>) {
        if self.plan.accounts.is_empty() {
            return;
        }
        let startup = Duration::from_secs(self.config.timeouts.startup_s);
        let mut tasks = tokio::task::JoinSet::new();
        for device in self.plan.devices() {
            let faults = Arc::clone(self);
            tasks.spawn(async move {
                if let Some(slot) = faults.fleet.slot(&device) {
                    let _ = faults.fleet.start(&slot).await;
                    faults.fleet.wait_online(&slot, startup).await;
                }
            });
        }
        while tasks.join_next().await.is_some() {}
        for account in self.plan.accounts.clone() {
            let Some(first) = account.devices.first() else {
                continue;
            };
            let created = self
                .call_device(
                    first,
                    "create_account",
                    json!({ "displayName": account.display_name }),
                    Duration::from_secs(self.config.timeouts.pairing_s),
                    Duration::from_secs(60),
                )
                .await;
            match created {
                Ok(answer) => {
                    if let Some(id) = answer.result["accountId"].as_str() {
                        self.accounts
                            .lock()
                            .unwrap_or_else(std::sync::PoisonError::into_inner)
                            .insert(account.id.clone(), id.to_owned());
                    }
                    if let Some(id) = answer.result["deviceId"].as_str() {
                        self.lock_bot_ledger()
                            .device_ids
                            .insert(first.clone(), id.to_owned());
                    }
                }
                Err(error) => self.progress(&format!(
                    "{} did not create its account: {}",
                    account.id,
                    error.code()
                )),
            }
        }
        for (requester, role) in [("fs", "storage"), ("fp", "pairing")] {
            if self.bot_account(requester).is_some()
                && self.bot_account("fo").is_some()
                && let Err(error) = self.befriend_bots(requester, "fo").await
            {
                self.progress(&format!("the {role} subject has no friend: {error}"));
            }
        }
        self.progress("fault bots ready");
    }

    /// `requester` asks `target` (fault bots, first devices) through the code
    /// `target` shows; `target` accepts.
    async fn befriend_bots(&self, requester: &str, target: &str) -> Result<(), String> {
        let (Some(requester_id), Some(target_id)) =
            (self.bot_account(requester), self.bot_account(target))
        else {
            return Err("account_missing".to_owned());
        };
        let (requester_device, target_device) = (format!("{requester}-d1"), format!("{target}-d1"));
        // The long invite: it needs no code lookup on either network.
        let kind = "invite";
        let mut code = None;
        for _ in 0..20 {
            match self
                .call(&target_device, "friend_code", json!({ "kind": kind }))
                .await
            {
                Ok(answer) => {
                    code = answer.result["code"].as_str().map(str::to_owned);
                    break;
                }
                Err(_) => tokio::time::sleep(Duration::from_secs(3)).await,
            }
        }
        let code = code.ok_or("friend_code")?;
        let mut requested = false;
        for _ in 0..10 {
            if self
                .call(
                    &requester_device,
                    "request_friend",
                    json!({ "kind": kind, "code": code, "displayName": requester, "expectedAccountId": target_id }),
                )
                .await
                .is_ok()
            {
                requested = true;
                break;
            }
            tokio::time::sleep(Duration::from_secs(3)).await;
        }
        if !requested {
            return Err("request_friend".to_owned());
        }
        let deadline = Instant::now() + Duration::from_secs(self.config.timeouts.request_arrival_s);
        while Instant::now() < deadline {
            if self
                .call(
                    &target_device,
                    "accept_friend",
                    json!({ "peer": requester_id }),
                )
                .await
                .is_ok()
            {
                self.lock_bot_ledger()
                    .friends
                    .push((requester.to_owned(), target.to_owned()));
                return Ok(());
            }
            tokio::time::sleep(Duration::from_secs(2)).await;
        }
        Err("request_never_accepted".to_owned())
    }

    /// Whether fault bots `a` and `b` became friends.
    fn bot_friends(&self, a: &str, b: &str) -> bool {
        self.lock_bot_ledger()
            .friends
            .iter()
            .any(|(x, y)| (x == a && y == b) || (x == b && y == a))
    }

    /// The fault bots' faults: the pairing subject's beside the storage
    /// subject's, which run one after another.
    pub(super) async fn run_bot_faults(self: Arc<Self>) {
        let pairing = {
            let faults = Arc::clone(&self);
            tokio::spawn(async move {
                if faults.config.faults.pairing.enabled && faults.bot_account("fp").is_some() {
                    let record = faults.pairing().await;
                    faults.push(record);
                }
            })
        };
        if self.bot_account("fs").is_some() {
            if self.config.faults.backup.enabled {
                let record = self.backup().await;
                self.push(record);
            }
            if let Some(at) = self.plan.disk_full_at_ms {
                self.at(at).await;
                let record = self.disk_full().await;
                self.push(record);
            }
            if let Some(at) = self.plan.half_written_at_ms {
                self.at(at).await;
                let record = self.half_written().await;
                self.push(record);
            }
        }
        let _ = pairing.await;
    }

    // -- Bot DMs ----------------------------------------------------------------

    /// A DM between fault bots (first devices); answers its nonce and
    /// whether the sender's app took it. It lands in the fault bots' ledger,
    /// which their end state is judged against.
    async fn bot_dm(&self, key: &str, from: &str, to: &str) -> (String, Result<(), String>) {
        let nonce = crate::nonce::item_nonce(self.config.seed, key);
        let text = format!("{} {key}", crate::nonce::item_marker(&nonce));
        let device = format!("{from}-d1");
        let mut item = ItemRecord {
            key: key.to_owned(),
            nonce: nonce.clone(),
            kind: "dm".to_owned(),
            from: from.to_owned(),
            to: Some(to.to_owned()),
            device: Some(device.clone()),
            text: text.clone(),
            outcome: "failed".to_owned(),
            attempts: 1,
            ..ItemRecord::default()
        };
        let Some(peer) = self.bot_account(to) else {
            item.error = Some("account_missing".to_owned());
            self.lock_bot_ledger().items.insert(nonce.clone(), item);
            return (nonce, Err("account_missing".to_owned()));
        };
        let started = now_ms();
        let sent = self
            .call(&device, "send_dm", json!({ "peer": peer, "text": text }))
            .await;
        super::fill_outcome(&mut item, sent.as_ref(), started);
        self.lock_bot_ledger().items.insert(nonce.clone(), item);
        (
            nonce,
            sent.map(|_| ()).map_err(|error| {
                format!("{} {}", error.code(), error.detail().unwrap_or_default())
            }),
        )
    }

    /// How many times each nonce shows in `account`'s conversation with
    /// `peer` (fault bots, first devices).
    async fn shown(&self, account: &str, peer: &str) -> Option<BTreeMap<String, usize>> {
        self.shown_on(&format!("{account}-d1"), peer).await
    }

    /// How many times each nonce shows on fault-bot `device` in its
    /// conversation with fault bot `peer`.
    async fn shown_on(&self, device: &str, peer: &str) -> Option<BTreeMap<String, usize>> {
        let peer_id = self.bot_account(peer)?;
        let answer = self
            .call(
                device,
                "spam_conversation",
                json!({ "peer": peer_id, "pages": 30 }),
            )
            .await
            .ok()?;
        let mut counts = BTreeMap::new();
        for item in answer.result["items"].as_array().into_iter().flatten() {
            if let Some(nonce) = item["nonce"].as_str() {
                *counts.entry(nonce.to_owned()).or_default() += 1;
            }
        }
        Some(counts)
    }

    /// Waits (every 3 s, up to `settle_s`) until `account` shows every one
    /// of `wanted` from its conversation with `peer`; answers the counts
    /// last read.
    async fn wait_shown(
        &self,
        account: &str,
        peer: &str,
        wanted: &[String],
    ) -> BTreeMap<String, usize> {
        let deadline = Instant::now() + Duration::from_secs(self.config.faults.settle_s);
        let mut last = BTreeMap::new();
        loop {
            if let Some(counts) = self.shown(account, peer).await {
                let done = wanted.iter().all(|nonce| counts.contains_key(nonce));
                last = counts;
                if done {
                    return last;
                }
            }
            if Instant::now() >= deadline {
                return last;
            }
            tokio::time::sleep(Duration::from_secs(3)).await;
        }
    }

    // -- Pairing ----------------------------------------------------------------

    async fn info(&self, device: &str) -> Option<Value> {
        self.call_device(
            device,
            "info",
            json!({}),
            Duration::from_secs(30),
            Duration::from_secs(30),
        )
        .await
        .ok()
        .map(|answer| answer.result)
    }

    /// Starts pairing on `joiner`; answers its code. A start refused because
    /// the joiner's network had no route for a code yet is started again a
    /// few seconds later, as a person would.
    async fn pairing_code(&self, joiner: &str) -> Result<(String, String), String> {
        let mut attempts = 0;
        let answer = loop {
            attempts += 1;
            match self.call(joiner, "start_pairing", json!({})).await {
                Ok(answer) => break answer,
                Err(error) if error.code() == "pairing_network_not_ready" && attempts < 3 => {
                    tokio::time::sleep(Duration::from_secs(3)).await;
                }
                Err(error) => return Err(format!("start_pairing {}", error.code())),
            }
        };
        let code = answer.result["pairingCode"]
            .as_str()
            .ok_or("no pairing code")?;
        let session = answer.result["sessionId"]
            .as_str()
            .ok_or("no pairing session")?;
        Ok((code.to_owned(), session.to_owned()))
    }

    /// `approver` approves `code`, as a person would: again a few seconds
    /// later when it fails (a device that just started may not run its
    /// network yet). Answers whether it did.
    async fn approve(
        &self,
        joiner: &str,
        approver: &str,
        code: &str,
        label: &str,
        steps: &mut Vec<String>,
    ) -> bool {
        let wait = Duration::from_secs(self.config.timeouts.pairing_s);
        for attempt in 0..3 {
            if attempt > 0 {
                tokio::time::sleep(Duration::from_secs(5)).await;
            }
            let words =
                crate::orch::exec::Exec::answer_pairing_words(&self.fleet, joiner, approver);
            let approved = self
                .call_device(
                    approver,
                    "approve_pairing",
                    json!({ "code": code }),
                    wait,
                    Duration::from_secs(60),
                )
                .await;
            words.abort();
            match approved {
                Ok(_) => {
                    steps.push(format!("{label} approved"));
                    return true;
                }
                Err(error) => steps.push(format!(
                    "{label} approval refused: {} {}",
                    error.code(),
                    error.detail().unwrap_or_default()
                )),
            }
        }
        false
    }

    /// Brings `joiner` to a ready account after a kill, as a person would:
    /// resumes a pairing left to resume, discards one left to discard,
    /// approves a waiting code again, and when that code no longer works
    /// cancels it and pairs afresh (`approver` approves). Records the steps.
    async fn finish_pairing(
        &self,
        joiner: &str,
        approver: &str,
        proposed_device: Option<&str>,
        killed_session: Option<&str>,
        steps: &mut Vec<String>,
    ) -> bool {
        let wait = Duration::from_secs(self.config.timeouts.pairing_s);
        let mut proposed_device = proposed_device.map(str::to_owned);
        for _ in 0..4 {
            let Some(info) = self.info(joiner).await else {
                steps.push("no answer".to_owned());
                return false;
            };
            if info["accountReady"] == true {
                return true;
            }
            let Some(pairing) = info.get("pairing") else {
                steps.push("pairing status missing".to_owned());
                return false;
            };
            let state = pairing["state"].as_str().unwrap_or("none").to_owned();
            let session = pairing["session_id"]
                .as_str()
                .or_else(|| pairing["sessionId"].as_str())
                .unwrap_or_default()
                .to_owned();
            steps.push(format!("state {state}"));
            let cancel = |steps: &mut Vec<String>, outcome: Result<(), String>| {
                steps.push(format!(
                    "cancel {}",
                    outcome.map_or_else(|code| code, |()| "ok".to_owned())
                ));
            };
            if interrupted_comparison(pairing, killed_session)
                && self
                    .approver_has_no_device(approver, proposed_device.as_deref())
                    .await
            {
                let cancelled = self
                    .call(joiner, "pairing_cancel", json!({"sessionId": session}))
                    .await;
                cancel(steps, cancelled.map(|_| ()).map_err(|error| error.code()));
                // Cancellation is asynchronous. Re-read the native state
                // before deciding whether another code can be started.
                tokio::time::sleep(Duration::from_secs(3)).await;
                continue;
            }
            match state.as_str() {
                "recovery" => {
                    // A previous resume completed without a bootstrap. The
                    // approval may never have received the staged proposal.
                    // Choose the product's explicit return-to-setup action;
                    // no denial or network timeout itself deletes credentials.
                    if pairing["bootstrap_pending"] == true
                        && pairing["reason"] == "source_unavailable"
                        && self
                            .approver_has_no_device(approver, proposed_device.as_deref())
                            .await
                    {
                        let cancelled = self
                            .call(joiner, "pairing_cancel", json!({ "sessionId": session }))
                            .await;
                        cancel(steps, cancelled.map(|_| ()).map_err(|error| error.code()));
                        tokio::time::sleep(Duration::from_secs(3)).await;
                        continue;
                    }
                    let resumed = self
                        .call(joiner, "pairing_resume", json!({ "sessionId": session }))
                        .await;
                    steps.push(format!(
                        "resume {}",
                        resumed
                            .as_ref()
                            .map_or_else(CallError::code, |_| "ok".to_owned())
                    ));
                }
                "discard_required" | "failed" | "cancelling" => {
                    let cancelled = self
                        .call(joiner, "pairing_cancel", json!({ "sessionId": session }))
                        .await;
                    cancel(steps, cancelled.map(|_| ()).map_err(|error| error.code()));
                    tokio::time::sleep(Duration::from_secs(3)).await;
                    continue;
                }
                "connecting" | "comparing" | "catching_up" | "installing" => {}
                "waiting" => {
                    // The approval never reached it: approve its code again;
                    // a code that no longer works is cancelled.
                    let code = pairing["pairing_code"]
                        .as_str()
                        .or_else(|| pairing["pairingCode"].as_str())
                        .unwrap_or_default()
                        .to_owned();
                    proposed_device = pairing_device_id(&code);
                    if !self
                        .approve(joiner, approver, &code, "the waiting code", steps)
                        .await
                    {
                        let cancelled = self
                            .call(joiner, "pairing_cancel", json!({ "sessionId": session }))
                            .await;
                        cancel(steps, cancelled.map(|_| ()).map_err(|error| error.code()));
                        tokio::time::sleep(Duration::from_secs(3)).await;
                        continue;
                    }
                }
                _ if may_start_fresh(pairing) => {
                    // Nothing left to resume: pair afresh.
                    match self.pairing_code(joiner).await {
                        Ok((code, _)) => {
                            proposed_device = pairing_device_id(&code);
                            if !self
                                .approve(joiner, approver, &code, "a fresh code", steps)
                                .await
                            {
                                continue;
                            }
                        }
                        Err(error) => {
                            steps.push(error);
                            tokio::time::sleep(Duration::from_secs(3)).await;
                            continue;
                        }
                    }
                }
                _ => {}
            }
            let words = matches!(state.as_str(), "connecting" | "comparing").then(|| {
                crate::orch::exec::Exec::answer_pairing_words(&self.fleet, joiner, approver)
            });
            let ready = self
                .call_device(
                    joiner,
                    "wait_ready",
                    json!({ "timeoutMs": wait.as_millis() as u64 }),
                    wait + Duration::from_secs(10),
                    Duration::from_secs(30),
                )
                .await;
            if let Some(words) = words {
                words.abort();
            }
            if ready.is_ok() {
                return true;
            }
            steps.push(format!(
                "not ready: {}",
                ready.err().map(|error| error.code()).unwrap_or_default()
            ));
        }
        false
    }

    /// Only choose a fresh setup when the live approver also lists no
    /// authorization for the proposed device (including pending generations).
    /// A missing answer or an already-authorized target must retain recovery.
    async fn approver_has_no_device(&self, approver: &str, proposed: Option<&str>) -> bool {
        let (Some(proposed), Some(info)) = (proposed, self.info(approver).await) else {
            return false;
        };
        info["accountReady"] == true
            && info["devices"].as_array().is_some_and(|devices| {
                !devices.is_empty()
                    && devices
                        .iter()
                        .all(|device| device["deviceId"].as_str().is_some_and(|id| id != proposed))
            })
    }

    /// Three pairings of the pairing subject, each with a kill: the joiner
    /// before the approval, the joiner while the approval runs, the approver
    /// while it approves. Every joiner must end ready, the account's device
    /// list must name exactly the devices that are, and every ready device
    /// must be usable: list the account's friend and read a DM from it.
    #[allow(clippy::too_many_lines)]
    async fn pairing(&self) -> FaultRecord {
        let devices = self.devices_of("fp");
        let mut record = FaultRecord::new("pairing", devices.clone(), vec!["fp".to_owned()]);
        let Some(approver) = devices.first().cloned() else {
            record.not_exercised("the pairing subject has no device");
            return record;
        };
        let account = self.bot_account("fp").unwrap_or_default();
        let rounds = [
            (PAIRING_ROUNDS[0], 1_usize, None),
            (PAIRING_ROUNDS[1], 2, Some(300_u64)),
            (PAIRING_ROUNDS[2], 3, Some(200)),
        ];
        let wait = Duration::from_secs(self.config.timeouts.pairing_s);
        for (round, index, kill_after) in rounds {
            let Some(joiner) = devices.get(index).cloned() else {
                record.not_exercised(format!(
                    "{round}: the pairing subject has no device {} to join",
                    index + 1
                ));
                continue;
            };
            let mut steps = Vec::new();
            let (code, session) = match self.pairing_code(&joiner).await {
                Ok(code) => code,
                Err(error) => {
                    record.check(round, false, error);
                    continue;
                }
            };
            let killed = if round == "approver_killed_during_approval" {
                approver.clone()
            } else {
                joiner.clone()
            };
            match kill_after {
                None => {
                    self.kill(&joiner).await;
                    steps.push("joiner killed before the approval".to_owned());
                }
                Some(after) => {
                    let words = crate::orch::exec::Exec::answer_pairing_words(
                        &self.fleet,
                        &joiner,
                        &approver,
                    );
                    let approval = {
                        let fleet = Arc::clone(&self.fleet);
                        let approver = approver.clone();
                        let code = code.clone();
                        tokio::spawn(async move {
                            let slot = fleet.slot(&approver)?;
                            Some(
                                fleet
                                    .call(&slot, "approve_pairing", json!({ "code": code }), wait)
                                    .await,
                            )
                        })
                    };
                    tokio::time::sleep(Duration::from_millis(after)).await;
                    self.kill(&killed).await;
                    words.abort();
                    steps.push(format!("{killed} killed {after} ms into the approval"));
                    let outcome = approval.await.ok().flatten();
                    steps.push(format!(
                        "approval {}",
                        match outcome {
                            Some(Ok(_)) => "answered".to_owned(),
                            Some(Err(error)) => error.code(),
                            None => "not sent".to_owned(),
                        }
                    ));
                }
            }
            let restarted = self.restart(&killed).await;
            record.check(
                &format!("{round}: restarts"),
                restarted.is_some(),
                restarted.map_or_else(
                    || format!("{killed} was not ready within the startup timeout"),
                    |ms| format!("{killed} ready {ms} ms after its start"),
                ),
            );
            let proposed_device = pairing_device_id(&code);
            let ready = self
                .finish_pairing(
                    &joiner,
                    &approver,
                    proposed_device.as_deref(),
                    (killed == approver).then_some(session.as_str()),
                    &mut steps,
                )
                .await;
            let joined = self
                .info(&joiner)
                .await
                .and_then(|info| info["accountId"].as_str().map(str::to_owned));
            record.check(
                round,
                ready && joined.as_deref() == Some(account.as_str()),
                format!("{}: {}", joiner, steps.join(", ")),
            );
        }
        // Exactly the ready devices are active in the account.
        let mut ready_ids = BTreeSet::new();
        let mut ready_devices = Vec::new();
        for device in &devices {
            if let Some(info) = self.info(device).await
                && info["accountReady"] == true
                && info["accountId"].as_str() == Some(account.as_str())
                && let Some(id) = info["deviceId"].as_str()
            {
                ready_ids.insert(id.to_owned());
                ready_devices.push(device.clone());
                self.lock_bot_ledger()
                    .device_ids
                    .insert(device.clone(), id.to_owned());
            }
        }
        let deadline = Instant::now() + Duration::from_secs(120);
        let mut listed = BTreeSet::new();
        let mut list = Value::Null;
        while Instant::now() < deadline {
            list = self
                .info(&approver)
                .await
                .map_or(Value::Null, |info| info["devices"].clone());
            listed = list
                .as_array()
                .into_iter()
                .flatten()
                .filter(|device| device["status"] == "active")
                .filter_map(|device| device["deviceId"].as_str().map(str::to_owned))
                .collect();
            if listed == ready_ids {
                break;
            }
            tokio::time::sleep(Duration::from_secs(3)).await;
        }
        record.data.insert("approverDeviceList".to_owned(), list);
        record
            .data
            .insert("readyDevices".to_owned(), json!(ready_ids));
        record.check(
            "device_list_exact",
            listed == ready_ids,
            format!(
                "{} ready devices; active devices missing {:?}, extra {:?}",
                ready_ids.len(),
                ready_ids.difference(&listed).collect::<Vec<_>>(),
                listed.difference(&ready_ids).collect::<Vec<_>>()
            ),
        );
        self.paired_devices_usable(&ready_devices, &mut record)
            .await;
        record
    }

    /// Every ready device of the pairing subject is usable, not only
    /// listed: it lists the account's friend (the observer, befriended
    /// before the pairings) as an accepted contact and shows, exactly once,
    /// a DM the friend sends now (waiting up to `settle_s`).
    async fn paired_devices_usable(&self, ready: &[String], record: &mut FaultRecord) {
        if ready.is_empty() {
            record.not_exercised("no device of the pairing subject was ready to use");
            return;
        }
        let Some(friend) = self
            .bot_account("fo")
            .filter(|_| self.bot_friends("fp", "fo"))
        else {
            record.not_exercised(
                "the pairing subject never befriended the observer, so its paired devices' contacts and DMs could not be checked",
            );
            return;
        };
        let (nonce, sent) = self.bot_dm("pairing/after", "fo", "fp").await;
        record.items.push(nonce.clone());
        if let Err(error) = sent {
            record.not_exercised(format!(
                "the observer's DM to the paired devices was not taken: {error}"
            ));
            return;
        }
        let deadline = Instant::now() + Duration::from_secs(self.config.faults.settle_s);
        let mut states: BTreeMap<String, String> = BTreeMap::new();
        let mut usable: BTreeSet<String> = BTreeSet::new();
        loop {
            let pending: Vec<&String> = ready
                .iter()
                .filter(|device| !usable.contains(*device))
                .collect();
            for device in pending {
                let contact = self
                    .call(device, "contacts", json!({}))
                    .await
                    .ok()
                    .and_then(|answer| {
                        answer.result["contacts"]
                            .as_array()
                            .into_iter()
                            .flatten()
                            .find(|contact| contact["accountId"] == friend.as_str())
                            .map(|contact| contact["state"].as_str().unwrap_or("?").to_owned())
                    });
                let shown = self
                    .shown_on(device, "fo")
                    .await
                    .and_then(|counts| counts.get(&nonce).copied())
                    .unwrap_or(0);
                let listed = contact.as_deref() == Some("accepted");
                states.insert(
                    device.clone(),
                    format!(
                        "contact {}, the DM shown {shown} times",
                        contact.as_deref().unwrap_or("missing")
                    ),
                );
                if listed && shown == 1 {
                    usable.insert(device.clone());
                }
            }
            if usable.len() == ready.len() || Instant::now() >= deadline {
                break;
            }
            tokio::time::sleep(Duration::from_secs(3)).await;
        }
        record.check(
            "paired_devices_usable",
            usable.len() == ready.len(),
            format!(
                "{} of {} ready devices list the friend and show its DM once: {}",
                usable.len(),
                ready.len(),
                states
                    .iter()
                    .map(|(device, state)| format!("{device} {state}"))
                    .collect::<Vec<_>>()
                    .join("; ")
            ),
        );
    }

    // -- Backup -----------------------------------------------------------------

    /// What `holder` holds of `owner`'s backup: `(version counter, hash)`.
    async fn held(&self, holder: &str, owner: &str) -> Option<(u64, String)> {
        let owner_id = self.bot_account(owner)?;
        let answer = self
            .call(&format!("{holder}-d1"), "backup_held", json!({}))
            .await
            .ok()?;
        answer.result["held"]
            .as_array()
            .into_iter()
            .flatten()
            .find(|held| held[0] == owner_id.as_str())
            .map(|held| {
                (
                    held[1].as_u64().unwrap_or(0),
                    held[2].as_str().unwrap_or_default().to_owned(),
                )
            })
    }

    /// Waits (every 3 s, up to `settle_s`) until `fo` holds a copy of `fs`'s
    /// backup newer than `above`.
    async fn wait_held_above(&self, above: u64) -> Option<(u64, String)> {
        let deadline = Instant::now() + Duration::from_secs(self.config.faults.settle_s);
        while Instant::now() < deadline {
            if let Some(held) = self.held("fo", "fs").await
                && held.0 > above
            {
                return Some(held);
            }
            tokio::time::sleep(Duration::from_secs(3)).await;
        }
        None
    }

    /// The storage subject backs up to its friend twice, then a third time
    /// with every offer corrupted on the way: the friend must refuse it and
    /// keep the second, the newest valid copy; then a clean fourth replaces it.
    async fn backup(&self) -> FaultRecord {
        let mut record = FaultRecord::new(
            "backup",
            vec!["fs-d1".to_owned(), "fo-d1".to_owned()],
            vec!["fs".to_owned(), "fo".to_owned()],
        );
        let (Some(fs), Some(fo)) = (self.bot_account("fs"), self.bot_account("fo")) else {
            record.check("planned", false, "accounts missing");
            return record;
        };
        for (device, own, peer) in [("fs-d1", &fs, &fo), ("fo-d1", &fo, &fs)] {
            let enabled = self.call(device, "backup_enable", json!({})).await;
            let trusted = self
                .call(
                    device,
                    "backup_trust",
                    json!({ "accountId": own, "peers": [peer] }),
                )
                .await;
            if enabled.is_err() || trusted.is_err() {
                record.check(
                    "buddies",
                    false,
                    format!(
                        "{device}: enable {:?} trust {:?}",
                        enabled.err().map(|error| error.code()),
                        trusted.err().map(|error| format!(
                            "{} {}",
                            error.code(),
                            error.detail().unwrap_or_default()
                        ))
                    ),
                );
                return record;
            }
        }
        let mut versions = Vec::new();
        let mut last = 0;
        for step in ["v1", "v2"] {
            let made = self
                .call("fs-d1", "backup_now", json!({ "accountId": fs }))
                .await;
            if let Err(error) = made {
                record.check(
                    step,
                    false,
                    format!(
                        "backup_now {} {}",
                        error.code(),
                        error.detail().unwrap_or_default()
                    ),
                );
                return record;
            }
            match self.wait_held_above(last).await {
                Some(held) => {
                    last = held.0;
                    versions.push(held.clone());
                    record.check(step, true, format!("the friend holds version {}", held.0));
                }
                None => {
                    record.check(step, false, "the friend never held the new copy");
                    return record;
                }
            }
        }
        let valid = versions.last().cloned().unwrap_or_default();
        // The newest copy, corrupted on the way.
        let _ = self
            .call(
                "fs-d1",
                "fault_switches",
                json!({ "corruptBackupOffers": true }),
            )
            .await;
        let _ = self
            .call("fs-d1", "backup_now", json!({ "accountId": fs }))
            .await;
        let deadline = Instant::now() + Duration::from_secs(self.config.faults.settle_s);
        let mut corrupted = 0;
        while Instant::now() < deadline {
            corrupted = self
                .call("fs-d1", "fault_counters", json!({}))
                .await
                .map_or(0, |answer| {
                    answer.result["counters"]["corruptedBackupOffers"]
                        .as_u64()
                        .unwrap_or(0)
                });
            if corrupted > 0 {
                break;
            }
            tokio::time::sleep(Duration::from_secs(3)).await;
        }
        tokio::time::sleep(Duration::from_secs(10)).await;
        let held = self.held("fo", "fs").await;
        record.data.insert("validCopy".to_owned(), json!(valid));
        record
            .data
            .insert("heldAfterCorruptOffer".to_owned(), json!(held));
        record.check(
            "corrupted_offer_made",
            corrupted > 0,
            format!("{corrupted} corrupted offers reached the friend"),
        );
        record.check(
            "newest_valid_kept",
            held.as_ref() == Some(&valid),
            format!("the friend holds {held:?} (the newest valid copy was {valid:?})"),
        );
        let _ = self.call("fs-d1", "fault_switches", json!({})).await;
        let _ = self
            .call("fs-d1", "backup_now", json!({ "accountId": fs }))
            .await;
        let recovered = self.wait_held_above(valid.0).await;
        record.check(
            "clean_copy_replaces_it",
            recovered.is_some(),
            format!("the friend holds {recovered:?} after a clean backup"),
        );
        record
    }

    // -- Disk full --------------------------------------------------------------

    /// Every store write of the subject fails as on a full disk while DMs go
    /// both ways; then space returns, and the subject is killed and starts
    /// again. Nothing stored before may be lost, the refused sends must be
    /// refused (not lost after an "ok"), and what its friend sent meanwhile
    /// must arrive once.
    #[allow(clippy::too_many_lines)]
    async fn disk_full(&self) -> FaultRecord {
        let mut record =
            FaultRecord::new("disk_full", vec!["fs-d1".to_owned()], vec!["fs".to_owned()]);
        let config = self.config.faults.disk_full.clone();
        let account_before = self
            .info("fs-d1")
            .await
            .and_then(|info| info["accountId"].as_str().map(str::to_owned));
        let mut baseline = Vec::new();
        for (key, from, to) in [
            ("disk/baseline/out", "fs", "fo"),
            ("disk/baseline/in", "fo", "fs"),
        ] {
            let (nonce, sent) = self.bot_dm(key, from, to).await;
            if sent.is_ok() {
                baseline.push(nonce);
            }
        }
        let shown = self.wait_shown("fs", "fo", &baseline).await;
        record.check(
            "baseline",
            baseline.iter().all(|nonce| shown.contains_key(nonce)) && baseline.len() == 2,
            format!(
                "{} of 2 baseline DMs shown before the fault",
                baseline
                    .iter()
                    .filter(|nonce| shown.contains_key(*nonce))
                    .count()
            ),
        );
        let full = self
            .call("fs-d1", "fault_switches", json!({ "storageFull": true }))
            .await;
        record.check(
            "disk_full_on",
            full.is_ok(),
            full.as_ref()
                .map_or_else(CallError::code, |_| "on".to_owned()),
        );
        let full_at = now_ms();
        let mut refused = Vec::new();
        let mut taken = Vec::new();
        let mut inbound = Vec::new();
        for index in 0..config.writes {
            let (nonce, sent) = self
                .bot_dm(&format!("disk/full/out{index}"), "fs", "fo")
                .await;
            match sent {
                Ok(()) => taken.push(nonce),
                Err(error) => refused.push(error),
            }
            let (nonce, sent) = self
                .bot_dm(&format!("disk/full/in{index}"), "fo", "fs")
                .await;
            if sent.is_ok() {
                inbound.push(nonce);
            }
        }
        let readable = self.call("fs-d1", "contacts", json!({})).await.is_ok();
        let counters = self
            .call("fs-d1", "fault_counters", json!({}))
            .await
            .map_or(Value::Null, |answer| answer.result["counters"].clone());
        record.data.insert("counters".to_owned(), counters.clone());
        record.data.insert("refused".to_owned(), json!(refused));
        // The switch must have taken hold: without a refused store write the
        // sends' errors are not the full disk's.
        match counters["refusedWrites"].as_u64() {
            Some(0) => record.not_exercised(
                "the full disk refused no store write (refusedWrites 0), so the switch never took hold",
            ),
            None => record.not_exercised(format!(
                "the refused store writes could not be read (counters {counters})"
            )),
            Some(_) => {}
        }
        record.check(
            "errors_reported",
            taken.is_empty() && !refused.is_empty(),
            format!(
                "{} sends refused with an error, {} taken while the disk was full; {} writes refused; reads {}",
                refused.len(),
                taken.len(),
                counters["refusedWrites"],
                if readable { "work" } else { "fail" }
            ),
        );
        let until = full_at + config.full_s * 1_000;
        tokio::time::sleep(Duration::from_millis(until.saturating_sub(now_ms()))).await;
        let _ = self
            .call("fs-d1", "fault_switches", json!({ "storageFull": false }))
            .await;
        // Space is back: does the running app write again, or only after a
        // restart? A send every 5 s for 45 s (the store retries opening
        // its database at most 15 s apart).
        let back_at = now_ms();
        let mut tries = Vec::new();
        let (mut after_nonce, mut after) = (String::new(), Err(String::new()));
        for attempt in 0..10 {
            if attempt > 0 {
                tokio::time::sleep(Duration::from_secs(5)).await;
            }
            (after_nonce, after) = self
                .bot_dm(&format!("disk/space_back/out{attempt}"), "fs", "fo")
                .await;
            tries.push(format!(
                "{} ms: {}",
                now_ms().saturating_sub(back_at),
                after
                    .as_ref()
                    .map_or_else(Clone::clone, |()| "ok".to_owned())
            ));
            if after.is_ok() {
                break;
            }
        }
        record.check(
            "writes_again_without_restart",
            after.is_ok(),
            format!("sends after the space returned: {}", tries.join("; ")),
        );
        self.kill("fs-d1").await;
        let ready = self.restart("fs-d1").await;
        let account_after = self
            .info("fs-d1")
            .await
            .and_then(|info| info["accountId"].as_str().map(str::to_owned));
        record.check(
            "starts_after_restart",
            ready.is_some() && account_after.is_some() && account_after == account_before,
            format!("ready {ready:?} ms; account {account_after:?} (was {account_before:?})"),
        );
        let (restart_nonce, restarted_send) = self.bot_dm("disk/restarted/out", "fs", "fo").await;
        let mut expected_on_fs = baseline.clone();
        expected_on_fs.extend(inbound.iter().cloned());
        expected_on_fs.extend(taken.iter().cloned());
        if after.is_ok() {
            expected_on_fs.push(after_nonce);
        }
        if restarted_send.is_ok() {
            expected_on_fs.push(restart_nonce.clone());
        }
        let on_fs = self.wait_shown("fs", "fo", &expected_on_fs).await;
        let on_fo = self
            .wait_shown("fo", "fs", std::slice::from_ref(&restart_nonce))
            .await;
        let missing: Vec<&String> = expected_on_fs
            .iter()
            .filter(|nonce| !on_fs.contains_key(*nonce))
            .collect();
        let doubled: Vec<&String> = on_fs
            .iter()
            .filter(|(_, count)| **count > 1)
            .map(|(nonce, _)| nonce)
            .collect();
        record.items = expected_on_fs.clone();
        record.check(
            "no_data_lost",
            baseline.iter().all(|nonce| on_fs.contains_key(nonce)),
            format!(
                "{} baseline DMs still shown after the restart",
                baseline
                    .iter()
                    .filter(|nonce| on_fs.contains_key(*nonce))
                    .count()
            ),
        );
        record.check(
            "recovers",
            missing.is_empty() && restarted_send.is_ok() && on_fo.contains_key(&restart_nonce),
            format!(
                "missing on the subject {missing:?}; the restarted subject's send {}",
                if restarted_send.is_ok() {
                    "went out"
                } else {
                    "failed"
                }
            ),
        );
        record.check(
            "exactly_once",
            doubled.is_empty(),
            format!("shown twice: {doubled:?}"),
        );
        record
    }

    // -- Half-written files -----------------------------------------------------

    fn data_dir(&self, device: &str) -> Option<PathBuf> {
        self.fleet.slot(device).map(|slot| slot.data_dir.clone())
    }

    /// Rounds of files an unclean shutdown leaves half-written, each planted
    /// while the subject is down: it must start, keep its account and
    /// history, and send again.
    #[allow(clippy::too_many_lines)]
    async fn half_written(&self) -> FaultRecord {
        let device = "fs-d1";
        let mut record = FaultRecord::new(
            "half_written",
            vec![device.to_owned()],
            vec!["fs".to_owned()],
        );
        if let Some(slot) = self.fleet.slot(device)
            && slot.is_remote()
        {
            record.skipped = true;
            record.notes.push(format!(
                "half_written plants files in the store directory directly and cannot run on remote host `{}`; skipped there",
                slot.host.name
            ));
            return record;
        }
        let Some(data) = self.data_dir(device) else {
            record.not_exercised(format!("no data directory for {device}"));
            return record;
        };
        let account_before = self
            .info(device)
            .await
            .and_then(|info| info["accountId"].as_str().map(str::to_owned));
        if account_before.is_none() {
            record.not_exercised(
                "the account id could not be read before the rounds, so keeping it is not checked",
            );
        }
        // The history each round must keep. Without one (the disk-full fault
        // off or failed early), a DM each way makes one first.
        let mut history_before = self.shown("fs", "fo").await;
        if history_before.as_ref().is_some_and(BTreeMap::is_empty) {
            let mut wanted = Vec::new();
            for (key, from, to) in [
                ("half/baseline/out", "fs", "fo"),
                ("half/baseline/in", "fo", "fs"),
            ] {
                let (nonce, sent) = self.bot_dm(key, from, to).await;
                if sent.is_ok() {
                    wanted.push(nonce);
                }
            }
            history_before = Some(self.wait_shown("fs", "fo", &wanted).await);
        }
        let history_before: BTreeSet<String> = match history_before {
            Some(counts) if !counts.is_empty() => counts.into_keys().collect(),
            Some(_) => {
                record.not_exercised(
                    "the subject showed no earlier DM before the rounds, so keeping its history is not checked",
                );
                BTreeSet::new()
            }
            None => {
                record.not_exercised(
                    "the subject's history could not be read before the rounds, so keeping it is not checked",
                );
                BTreeSet::new()
            }
        };
        let mut rounds: Vec<(String, Planter)> = vec![
            ("leftover_temp_files".to_owned(), Box::new(plant_temp_files)),
            (
                "torn_unsynced_settings".to_owned(),
                Box::new(plant_torn_settings),
            ),
            (
                "half_written_vault_temp".to_owned(),
                Box::new(plant_vault_temps),
            ),
        ];
        // One round per journal, so a failure names its file.
        for name in JOURNAL_TEMPS {
            rounds.push((
                journal_round(name),
                Box::new(move |data: &Path| plant_journal_temp(data, name)),
            ));
        }
        for (index, (round, plant)) in rounds.into_iter().enumerate() {
            let round = round.as_str();
            self.quit(device).await;
            let planted = plant(&data);
            let restart_at = now_ms();
            let ready = self.restart(device).await;
            let fatal = {
                let ledger = ledger::lock(&self.ledger);
                ledger
                    .incidents
                    .iter()
                    .filter(|incident| incident.device == device && incident.at >= restart_at)
                    .map(|incident| format!("{}: {}", incident.kind, incident.detail))
                    .collect::<Vec<_>>()
            };
            let planted_text = planted
                .iter()
                .map(|path| {
                    path.strip_prefix(&data)
                        .unwrap_or(path)
                        .display()
                        .to_string()
                })
                .collect::<Vec<_>>()
                .join(", ");
            if ready.is_none() {
                record.check(
                    round,
                    false,
                    format!(
                        "planted {planted_text}; not ready within the startup timeout; startup failures {fatal:?}"
                    ),
                );
                self.remove_planted(device, &planted, index, &mut record)
                    .await;
                continue;
            }
            let info = self.info(device).await;
            let account_after = info
                .as_ref()
                .and_then(|info| info["accountId"].as_str().map(str::to_owned));
            let account_ready = info
                .as_ref()
                .is_some_and(|info| info["accountReady"] == true);
            let history: BTreeSet<String> = self
                .shown("fs", "fo")
                .await
                .map(|counts| counts.into_keys().collect())
                .unwrap_or_default();
            let (nonce, sent) = self.bot_dm(&format!("half/{round}"), "fs", "fo").await;
            let arrived = sent.is_ok()
                && self
                    .wait_shown("fo", "fs", std::slice::from_ref(&nonce))
                    .await
                    .contains_key(&nonce);
            record.items.push(nonce);
            let pass = ready.is_some()
                && fatal.is_empty()
                && account_ready
                && account_after == account_before
                && history_before.is_subset(&history)
                && arrived;
            record.check(
                round,
                pass,
                format!(
                    "planted {planted_text}; ready {ready:?}; startup failures {fatal:?}; account ready {account_ready}, same {}; {} of {} earlier DMs shown; a new DM {}",
                    account_after == account_before,
                    history_before.intersection(&history).count(),
                    history_before.len(),
                    if arrived { "arrived" } else { "did not arrive" },
                ),
            );
            if !pass {
                self.remove_planted(device, &planted, index, &mut record)
                    .await;
            }
        }
        record
    }

    /// Takes a failed round's files away, so the next round starts from a
    /// device that starts.
    async fn remove_planted(
        &self,
        device: &str,
        planted: &[PathBuf],
        index: usize,
        record: &mut FaultRecord,
    ) {
        self.quit(device).await;
        for path in planted {
            let _ = std::fs::remove_file(path);
        }
        let again = self.restart(device).await;
        record.notes.push(format!(
            "round {} failed; its files removed, the device {}",
            index + 1,
            if again.is_some() {
                "starts again"
            } else {
                "still does not start"
            }
        ));
    }

    // -- End state --------------------------------------------------------------

    /// The fault bots' devices, and the account ids whose conversations
    /// their dumps read (every fault bot's).
    #[must_use]
    pub fn bot_dump_targets(&self) -> (Vec<String>, Vec<String>) {
        let peers = self
            .accounts
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .values()
            .cloned()
            .collect();
        (self.plan.devices(), peers)
    }

    /// Judges the fault bots' end views (`dumps`, by device) like main
    /// devices, against their own ledger ([`Self::bot_view`]): the account
    /// ready, exactly its ready devices active, exactly the friendships
    /// that formed, and every DM between the fault bots that was taken
    /// shown exactly once, with its text, on every device of both accounts
    /// (a refused one is not judged). Keeps the findings for the faults'
    /// verdicts and answers how many are hard.
    pub fn verify_bots(&self, dumps: &BTreeMap<String, Result<Value, String>>) -> usize {
        let (ledger, plan) = self.bot_view();
        let verification = verify::verify(&plan, &ledger, dumps, None);
        let hard = verification.hard_count();
        *self
            .bot_findings
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(verification.findings);
        hard
    }

    /// The fault bots as a main plan and ledger, for [`verify::verify`].
    fn bot_view(&self) -> (Ledger, Plan) {
        let accounts = self
            .accounts
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone();
        let bot = self.lock_bot_ledger();
        let mut ledger = Ledger::default();
        let mut devices = Vec::new();
        for account in &self.plan.accounts {
            ledger.accounts.insert(
                account.id.clone(),
                AccountRecord {
                    account_id: accounts.get(&account.id).cloned(),
                    display_name: account.display_name.clone(),
                    created_at: None,
                },
            );
            for (index, device) in account.devices.iter().enumerate() {
                ledger.devices.insert(
                    device.clone(),
                    DeviceRecord {
                        account: account.id.clone(),
                        device_id: bot.device_ids.get(device).cloned(),
                        ..DeviceRecord::default()
                    },
                );
                devices.push(PlanDevice {
                    id: device.clone(),
                    account: account.id.clone(),
                    index: u32::try_from(index + 1).unwrap_or(u32::MAX),
                    endpoint_mode: None,
                });
            }
        }
        ledger.friends = bot
            .friends
            .iter()
            .map(|(requester, target)| FriendRecord {
                plan_id: format!("{requester}-{target}"),
                requester: requester.clone(),
                target: target.clone(),
                method: "invite".to_owned(),
                purpose: "befriend".to_owned(),
                outcome: "accepted".to_owned(),
                ..FriendRecord::default()
            })
            .collect();
        ledger.items = bot.items.clone();
        let plan = Plan {
            coverage: Vec::new(),
            seed: self.config.seed,
            activity_ms: 0,
            persons: Vec::new(),
            accounts: Vec::new(),
            devices,
            friendships: Vec::new(),
            declines: Vec::new(),
            block: None,
            spaces: Vec::new(),
            dms: Vec::new(),
            space_msgs: Vec::new(),
            churn: Vec::new(),
            voice: Vec::new(),
            moderation: Vec::new(),
            deferred_accounts: Vec::new(),
        };
        (ledger, plan)
    }
}

/// Plants one round's files in a data directory; answers what it wrote.
type Planter = Box<dyn Fn(&Path) -> Vec<PathBuf> + Send + Sync>;

/// The identity, pairing and backup journals' temp files
/// (`identity_init`, `pairing_attempt`, `account_backup`).
const JOURNAL_TEMPS: [&str; 5] = [
    "identity.current.tmp",
    "identity-init.pending.tmp",
    "paired-identity.pending.tmp",
    "pairing-attempt.current.tmp",
    "account-backup.pending.tmp",
];

/// Garbage of `bytes` pseudo-random bytes.
fn garbage(seed: u64, bytes: usize) -> Vec<u8> {
    let mut rng = crate::prng::Rng::stream(seed, "garbage");
    (0..bytes)
        .map(|_| u8::try_from(rng.below(256)).unwrap_or(0))
        .collect()
}

fn plant(path: PathBuf, bytes: &[u8], planted: &mut Vec<PathBuf>) {
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    if std::fs::write(&path, bytes).is_ok() {
        planted.push(path);
    }
}

/// Temp files of atomic writers that died before the rename, as the
/// writers name them (`settings_file.rs`'s `*.json.tmp`, `deadhand.bin.tmp`,
/// the friend recovery probes', tempfile's `.tmpXXXXXX` in the data folder
/// and the content staging folder).
fn plant_temp_files(data: &Path) -> Vec<PathBuf> {
    let mut planted = Vec::new();
    for (index, name) in [
        "relay-settings.json.tmp",
        "presence-settings.json.tmp",
        "backup-settings.json.tmp",
        "device-book.json.tmp",
        "deadhand.bin.tmp",
        "friend-recovery-probes.bin.tmp",
        ".tmpQ7f3Kz",
        "scoped-content-staging/.tmpW2b9Lx",
    ]
    .into_iter()
    .enumerate()
    {
        plant(data.join(name), &garbage(index as u64, 700), &mut planted);
    }
    planted
}

/// Settings written without a sync before the rename
/// (`mailbox-settings.json`, `voice-settings.json`): after a power loss the
/// renamed file can be torn. An existing one is cut to half its length.
fn plant_torn_settings(data: &Path) -> Vec<PathBuf> {
    let mut planted = Vec::new();
    for name in ["mailbox-settings.json", "voice-settings.json"] {
        let path = data.join(name);
        let torn = match std::fs::read(&path) {
            Ok(bytes) if bytes.len() > 2 => bytes[..bytes.len() / 2].to_vec(),
            _ => b"{\"mailbox".to_vec(),
        };
        plant(path, &torn, &mut planted);
    }
    planted
}

/// A vault write that died before its rename leaves `<name>.vault.tmp`
/// beside the vault: one garbage, one a torn copy of the real file.
fn plant_vault_temps(data: &Path) -> Vec<PathBuf> {
    let mut planted = Vec::new();
    let vault = data.join("vault");
    let Ok(entries) = std::fs::read_dir(&vault) else {
        return planted;
    };
    for (index, entry) in entries.flatten().enumerate() {
        let path = entry.path();
        if path.extension().and_then(|extension| extension.to_str()) != Some("vault") {
            continue;
        }
        let temp = path.with_extension("vault.tmp");
        let bytes = if index % 2 == 0 {
            garbage(100 + index as u64, 512)
        } else {
            std::fs::read(&path)
                .map(|bytes| bytes[..bytes.len() / 2].to_vec())
                .unwrap_or_default()
        };
        plant(temp, &bytes, &mut planted);
    }
    planted
}

/// A journal write that died between creating its temp file and writing
/// it (`create_new`, then `write_all` and `sync_all`) leaves it empty.
fn plant_journal_temp(data: &Path, name: &str) -> Vec<PathBuf> {
    let mut planted = Vec::new();
    plant(data.join(name), &[], &mut planted);
    planted
}
