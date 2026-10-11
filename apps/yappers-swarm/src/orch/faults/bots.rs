//! The faults on dedicated bots, outside the main plan: a pairing killed
//! midway (the joiner before and during the approval, the approver during
//! it), a corrupted newest backup, a full disk, and files an unclean
//! shutdown leaves half-written. Each checks what it needs itself: the main
//! verification never reads these bots.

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
    orch::{ledger, procs::CallError},
};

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
    /// and befriends the storage subject and its observer.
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
                }
                Err(error) => self.progress(&format!(
                    "{} did not create its account: {}",
                    account.id,
                    error.code()
                )),
            }
        }
        if self.bot_account("fs").is_some()
            && self.bot_account("fo").is_some()
            && let Err(error) = self.befriend_bots("fs", "fo").await
        {
            self.progress(&format!("the storage subject has no friend: {error}"));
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
                return Ok(());
            }
            tokio::time::sleep(Duration::from_secs(2)).await;
        }
        Err("request_never_accepted".to_owned())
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

    /// A DM between fault bots; answers its nonce and whether the sender's
    /// app took it.
    async fn bot_dm(&self, key: &str, from: &str, to: &str) -> (String, Result<(), String>) {
        let nonce = crate::nonce::item_nonce(self.config.seed, key);
        let text = format!("{} {key}", crate::nonce::item_marker(&nonce));
        let Some(peer) = self.bot_account(to) else {
            return (nonce, Err("account_missing".to_owned()));
        };
        let sent = self
            .call(
                &format!("{from}-d1"),
                "send_dm",
                json!({ "peer": peer, "text": text }),
            )
            .await;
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
        let peer_id = self.bot_account(peer)?;
        let answer = self
            .call(
                &format!("{account}-d1"),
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

    /// Starts pairing on `joiner`; answers its code.
    async fn pairing_code(&self, joiner: &str) -> Result<String, String> {
        let answer = self
            .call(joiner, "start_pairing", json!({}))
            .await
            .map_err(|error| format!("start_pairing {}", error.code()))?;
        answer.result["pairingCode"]
            .as_str()
            .map(str::to_owned)
            .ok_or_else(|| "no pairing code".to_owned())
    }

    /// `approver` approves `code`, as a person would: again a few seconds
    /// later when it fails (a device that just started may not run its
    /// network yet). Answers whether it did.
    async fn approve(
        &self,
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
            let approved = self
                .call_device(
                    approver,
                    "approve_pairing",
                    json!({ "code": code }),
                    wait,
                    Duration::from_secs(60),
                )
                .await;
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
    async fn finish_pairing(&self, joiner: &str, approver: &str, steps: &mut Vec<String>) -> bool {
        let wait = Duration::from_secs(self.config.timeouts.pairing_s);
        for _ in 0..4 {
            let Some(info) = self.info(joiner).await else {
                steps.push("no answer".to_owned());
                return false;
            };
            if info["accountReady"] == true {
                return true;
            }
            let pairing = &info["pairing"];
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
            match state.as_str() {
                "recovery" => {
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
                "catching_up" | "installing" => {}
                "waiting" => {
                    // The approval never reached it: approve its code again;
                    // a code that no longer works is cancelled.
                    let code = pairing["pairing_code"]
                        .as_str()
                        .or_else(|| pairing["pairingCode"].as_str())
                        .unwrap_or_default()
                        .to_owned();
                    if !self
                        .approve(approver, &code, "the waiting code", steps)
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
                _ => {
                    // Nothing left to resume: pair afresh.
                    match self.pairing_code(joiner).await {
                        Ok(code) => {
                            if !self.approve(approver, &code, "a fresh code", steps).await {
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
            }
            let ready = self
                .call_device(
                    joiner,
                    "wait_ready",
                    json!({ "timeoutMs": wait.as_millis() as u64 }),
                    wait + Duration::from_secs(10),
                    Duration::from_secs(30),
                )
                .await;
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

    /// Three pairings of the pairing subject, each with a kill: the joiner
    /// before the approval, the joiner while the approval runs, the approver
    /// while it approves. Every joiner must end ready, and the account's
    /// device list must name exactly the devices that are.
    #[allow(clippy::too_many_lines)]
    async fn pairing(&self) -> FaultRecord {
        let devices = self.devices_of("fp");
        let mut record = FaultRecord::new("pairing", devices.clone(), vec!["fp".to_owned()]);
        let Some(approver) = devices.first().cloned() else {
            return record;
        };
        let account = self.bot_account("fp").unwrap_or_default();
        let rounds = [
            ("joiner_killed_before_approval", 1_usize, None),
            ("joiner_killed_during_approval", 2, Some(300_u64)),
            ("approver_killed_during_approval", 3, Some(200)),
        ];
        let wait = Duration::from_secs(self.config.timeouts.pairing_s);
        for (round, index, kill_after) in rounds {
            let Some(joiner) = devices.get(index).cloned() else {
                continue;
            };
            let mut steps = Vec::new();
            let code = match self.pairing_code(&joiner).await {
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
            let ready = self.finish_pairing(&joiner, &approver, &mut steps).await;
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
        for device in &devices {
            if let Some(info) = self.info(device).await
                && info["accountReady"] == true
                && let Some(id) = info["deviceId"].as_str()
            {
                ready_ids.insert(id.to_owned());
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
        record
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
        let Some(data) = self.data_dir(device) else {
            return record;
        };
        let account_before = self
            .info(device)
            .await
            .and_then(|info| info["accountId"].as_str().map(str::to_owned));
        let history_before: BTreeSet<String> = self
            .shown("fs", "fo")
            .await
            .map(|counts| counts.into_keys().collect())
            .unwrap_or_default();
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
                format!("empty_{}", name.replace(['.', '-'], "_")),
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
