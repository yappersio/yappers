//! The life scenario (`--life`): after the ordinary setup, each person keeps
//! making seeded social decisions for the activity window. See
//! [`plan`] for the schedule, [`ledger`] for the expected-state ledger,
//! [`oracle`] for the rules and [`analysis`] for the report.
//!
//! The loop drives the real product through the bot commands: a friend
//! request by short code, permanent code or a link read out of a DM; Space
//! and group links shared inside messages and joined from the message, not a
//! side channel; blocks and later unbans; kicks and bans with an old link
//! void and a new link working; polls, files, voice, device churn and
//! pairing. Every bot call goes through [`Exec::act`], so failures land in
//! the ordinary action ledger, while the life ledger holds what the oracle
//! expects.

pub mod analysis;
pub mod ledger;
pub mod oracle;
pub mod plan;

use std::{
    collections::{BTreeMap, BTreeSet},
    sync::{Arc, Mutex, MutexGuard, PoisonError},
    time::Duration,
};

use hub_app::{SCOPED_INVITE_LINK_PREFIX, SCOPED_JOIN_LINK_PREFIX};
use hub_core::friend_invite::FRIEND_INVITE_PREFIX;
use serde_json::{Value, json};

use self::{
    ledger::{
        BlockRecord, CheckpointRecord, JoinRecord, LifeActionRecord, LifeGroup, LifeLedger,
        LifeSpace, LinkRecord, MemberState, MessageRecord, PendingRecord, PollRecord,
        RemovalRecord, SharedLifeLedger, VoiceRecord, hard, soft,
    },
    oracle::{
        BlockObservation, LinkJoinObservation, MembershipExpectation, MembershipObservation,
        RemovalObservation,
    },
    plan::{LifeAction, LifePlan},
};
use super::{
    exec::{Done, Exec, Retry},
    ledger as main_ledger,
    plan::{Plan, PlanAccount, PlanFile},
};
use crate::{config::Config, nonce, now_ms, orch::verify::Finding};

pub struct Life {
    pub config: Config,
    pub plan: LifePlan,
    pub base: Plan,
    pub ledger: SharedLifeLedger,
    queries: tokio::sync::Semaphore,
}

impl Life {
    #[must_use]
    pub fn new(config: Config, plan: LifePlan, base: &Plan) -> Arc<Self> {
        let mut ledger = LifeLedger {
            seed: config.seed,
            ..LifeLedger::default()
        };
        for account in &base.accounts {
            ledger.devices.insert(
                account.id.clone(),
                account.devices.iter().cloned().collect(),
            );
            for device in &account.devices {
                ledger
                    .device_accounts
                    .insert(device.clone(), account.id.clone());
            }
        }
        Arc::new(Self {
            config,
            plan,
            base: base.clone(),
            ledger: Arc::new(Mutex::new(ledger)),
            queries: tokio::sync::Semaphore::new(8),
        })
    }

    fn lock(&self) -> MutexGuard<'_, LifeLedger> {
        self.ledger.lock().unwrap_or_else(PoisonError::into_inner)
    }

    #[must_use]
    pub fn snapshot(&self) -> LifeLedger {
        self.lock().clone()
    }

    fn progress(exec: &Exec, message: &str) {
        exec.log
            .write(&json!({ "at": now_ms(), "event": "life", "message": message }));
        println!("[{}] life: {message}", crate::orch::clock());
    }

    /// Runs every planned action at its time and the oracle's checkpoints.
    pub async fn run(self: Arc<Self>, exec: Arc<Exec>) {
        // Multi-host: every bot timestamp below is compared on this machine's
        // clock, not the bot's own. Offsets are measured before this starts.
        self.lock().clock_offsets = exec.fleet.device_clock_offsets();
        exec.activity_started().await;
        self.seed(&exec);
        Self::progress(
            &exec,
            &format!(
                "{} actions, {} checkpoints, {} spares",
                self.plan.actions.len(),
                self.plan.checkpoints.len(),
                self.plan.spares.len()
            ),
        );
        let mut checkpoints = self.plan.checkpoints.iter().copied().peekable();
        for action in self.plan.actions.clone() {
            while let Some(at) = checkpoints.peek().copied() {
                if at > action.at_ms {
                    break;
                }
                exec.at(at).await;
                self.checkpoint(&exec).await;
                checkpoints.next();
            }
            self.run_action(&exec, action).await;
        }
        for at in checkpoints {
            exec.at(at).await;
            self.checkpoint(&exec).await;
        }
        Self::progress(&exec, "activity done");
    }

    fn sync_expectations(&self, exec: &Exec) {
        let life = self.lock();
        let mut main = main_ledger::lock(&exec.ledger);
        let mut devices = BTreeMap::new();
        for (account, plan_devices) in &life.devices {
            let mut ids = BTreeSet::new();
            for device in plan_devices {
                if let Some(record) = main.devices.get(device)
                    && let Some(id) = &record.device_id
                {
                    ids.insert(id.clone());
                }
            }
            devices.insert(account.clone(), ids);
        }
        let paired: BTreeSet<&String> = life.devices.values().flatten().collect();
        let unpaired = self
            .plan
            .spares
            .iter()
            .map(|spare| spare.device.clone())
            .filter(|device| !paired.contains(device))
            .collect();
        let mut friends: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
        for (a, b) in &life.friends {
            if let (Some(a_id), Some(b_id)) = (life.account_ids.get(a), life.account_ids.get(b)) {
                friends.entry(a.clone()).or_default().insert(b_id.clone());
                friends.entry(b.clone()).or_default().insert(a_id.clone());
            }
        }
        main.life_devices = devices;
        main.life_friends = friends;
        main.life_unpaired = unpaired;
        main.life_removed_devices = life.removed_devices.clone();
        main.life_ignored_device_ids = life.ignored_device_ids.clone();
    }

    fn seed(&self, exec: &Exec) {
        let main = main_ledger::lock(&exec.ledger);
        let mut ledger = self.lock();
        for (id, record) in &main.accounts {
            if let Some(account_id) = &record.account_id {
                ledger.account_ids.insert(id.clone(), account_id.clone());
            }
        }
        for record in main
            .friends
            .iter()
            .filter(|record| record.outcome == "accepted")
        {
            ledger.add_friend(&record.requester, &record.target);
        }
        for (id, record) in &main.spaces {
            let Some(space_id) = &record.space_id else {
                continue;
            };
            let channels: Vec<(String, String)> = record
                .channels
                .iter()
                .enumerate()
                .filter_map(|(index, channel)| {
                    let name = if index == 0 {
                        "general-chat".to_owned()
                    } else {
                        format!("chat-{}", index + 1)
                    };
                    Some((name, channel.clone()?))
                })
                .collect();
            let members = record
                .members
                .iter()
                .filter(|(_, member)| member.joined_at.is_some())
                .map(|(account, member)| {
                    (
                        account.clone(),
                        MemberState {
                            joined_at: member.joined_at,
                            via: member.via.clone(),
                            history: "all_retained".to_owned(),
                            ..MemberState::default()
                        },
                    )
                })
                .collect();
            ledger.spaces.insert(
                id.clone(),
                LifeSpace {
                    life_id: id.clone(),
                    space_id: Some(space_id.clone()),
                    owner: record.owner.clone(),
                    name: record.plan_id.clone(),
                    history: record.history.clone(),
                    join_policy: record.join_policy.clone(),
                    channels,
                    voice_channels: record.voice_channels.clone().into_iter().collect(),
                    members,
                    created_at: record.created_at,
                    error: None,
                    seeded: true,
                },
            );
        }
        drop(ledger);
        drop(main);
        self.sync_expectations(exec);
    }

    async fn run_action(self: &Arc<Self>, exec: &Arc<Exec>, action: LifeAction) {
        exec.at(action.at_ms).await;
        {
            let mut ledger = self.lock();
            ledger.actions.push(LifeActionRecord {
                id: action.id.clone(),
                kind: action.kind.clone(),
                actor: action.actor.clone(),
                device: action.device.clone(),
                planned_at: action.at_ms,
                started_at: Some(now_ms()),
                required: action.required,
                ..LifeActionRecord::default()
            });
        }
        let budget = action_budget_s(
            &action.kind,
            self.config.life.action_timeout_s,
            self.config.timeouts.request_arrival_s,
        );
        let result =
            match tokio::time::timeout(Duration::from_secs(budget), self.perform(exec, &action))
                .await
            {
                Ok(result) => result,
                Err(_) => Err(format!("action timed out after {budget} s")),
            };
        let at = now_ms();
        let (outcome, finding) = classify_life_result(&action.kind, action.required, &result);
        let mut ledger = self.lock();
        ledger.action_done(
            &action.id,
            None,
            &outcome,
            result
                .as_ref()
                .err()
                .cloned()
                .or_else(|| result.as_ref().ok().and_then(std::clone::Clone::clone)),
            at,
        );
        if let Some(mut finding) = finding {
            // Which action, by whom, on which device and when: where to look.
            if finding.device.is_none() {
                finding.device.clone_from(&action.device);
            }
            if finding.account.is_none() {
                finding.account = Some(action.actor.clone());
            }
            finding.item.get_or_insert_with(|| action.id.clone());
            finding.detail = format!(
                "{} (action {} at {} s into the window{})",
                finding.detail,
                action.id,
                action.at_ms / 1_000,
                if action.space.is_empty() {
                    String::new()
                } else {
                    format!(", in {}", action.space)
                }
            );
            ledger.findings.push(finding);
        }
    }

    #[allow(clippy::too_many_lines)]
    async fn perform(
        &self,
        exec: &Arc<Exec>,
        action: &LifeAction,
    ) -> Result<Option<String>, String> {
        match action.kind.as_str() {
            "friend_request" => self.friend_request(exec, action).await,
            "friend_decision" => self.friend_decision(exec, action).await,
            "share_space_invite" => self.share_space_invite(exec, action).await,
            "join_from_message" => self.join_from_message(exec, action).await,
            "create_space" => self.create_space(exec, action).await,
            "create_group" => self.create_group(exec, action).await,
            "dm" => self.send_dm(exec, action).await,
            // A file in a Space or group is a channel message, not a DM.
            "send_file" if action.space.is_empty() => self.send_dm(exec, action).await,
            "send_file" => self.send_space(exec, action).await,
            "post" | "reply" | "group_message" => self.send_space(exec, action).await,
            "react" | "edit" => self.change_message(exec, action).await,
            "create_poll" => self.create_poll(exec, action).await,
            "vote" => self.vote(exec, action).await,
            "voice_join" => self.voice_join(exec, action).await,
            "voice_leave" => self.voice_leave(exec, action).await,
            "leave_space" | "leave_group" => self.leave(exec, action).await,
            "rejoin_after_removal" | "join_space" => self.rejoin(exec, action).await,
            "removal_sentinel" => self.removal_sentinel(exec, action).await,
            "block" => self.block(exec, action).await,
            "block_probe_dm" => self.block_probe(exec, action).await,
            "blocked_friend_request" => self.blocked_friend_request(exec, action).await,
            "unblock" => self.unblock(exec, action).await,
            "remove_friend" => self.remove_friend(exec, action).await,
            "kick" | "ban" => self.remove_member(exec, action).await,
            "unban" => self.unban(exec, action).await,
            "banned_old_link" => self.banned_old_link(exec, action).await,
            "promote" | "demote" => self.role_change(exec, action).await,
            "device_offline" | "device_restart" => self.device_churn(exec, action).await,
            "pair_device" => self.pair_device(exec, action).await,
            "remove_device" => self.remove_device(exec, action).await,
            other => Err(format!("unknown life action `{other}`")),
        }
    }

    fn account(&self, id: &str) -> Option<&PlanAccount> {
        self.base.accounts.iter().find(|account| account.id == id)
    }

    fn real(&self, _exec: &Exec, id: &str) -> Option<String> {
        self.lock().account_ids.get(id).cloned()
    }

    async fn online_device(
        &self,
        exec: &Arc<Exec>,
        account: &str,
        prefer: Option<&str>,
        wait: Duration,
    ) -> Option<String> {
        let devices: Vec<String> = {
            let ledger = self.lock();
            let mut devices: Vec<String> = ledger.device_set(account).into_iter().collect();
            if let Some(prefer) = prefer
                && let Some(index) = devices.iter().position(|device| device == prefer)
            {
                let device = devices.remove(index);
                devices.insert(0, device);
            }
            devices
        };
        let started = tokio::time::Instant::now();
        loop {
            for device in &devices {
                if exec.fleet.slot(device).is_some_and(|slot| slot.is_online()) {
                    return Some(device.clone());
                }
            }
            if started.elapsed() >= wait {
                return None;
            }
            tokio::time::sleep(Duration::from_millis(500)).await;
        }
    }

    async fn call(
        &self,
        exec: &Arc<Exec>,
        device: &str,
        cmd: &str,
        args: Value,
        timeout: Duration,
    ) -> Result<Value, String> {
        let Some(slot) = exec.fleet.slot(device) else {
            return Err("no such device".to_owned());
        };
        if !exec.fleet.wait_online(&slot, Duration::from_secs(30)).await {
            return Err("bot_offline".to_owned());
        }
        let _permit = self.queries.acquire().await;
        exec.fleet
            .call(&slot, cmd, args, timeout.min(Duration::from_secs(20)))
            .await
            .map(|answer| answer.result)
            .map_err(|error| error.code())
    }

    async fn wait_dm_text(
        &self,
        exec: &Arc<Exec>,
        device: &str,
        peer: &str,
        nonce_value: &str,
        wait_s: u64,
    ) -> Result<String, String> {
        let deadline = tokio::time::Instant::now() + Duration::from_secs(wait_s.max(1));
        loop {
            if let Ok(found) = self
                .call(
                    exec,
                    device,
                    "dm_find",
                    json!({ "peer": peer, "nonce": nonce_value }),
                    exec.command_timeout(),
                )
                .await
                && let Some(text) = found["text"].as_str()
                && !text.is_empty()
            {
                return Ok(text.to_owned());
            }
            if tokio::time::Instant::now() >= deadline {
                return Err("dm_not_found".to_owned());
            }
            tokio::time::sleep(Duration::from_secs(1)).await;
        }
    }

    async fn wait_space_text(
        &self,
        exec: &Arc<Exec>,
        device: &str,
        space_id: &str,
        channel_id: &str,
        nonce_value: &str,
        wait_s: u64,
    ) -> Result<String, String> {
        let deadline = tokio::time::Instant::now() + Duration::from_secs(wait_s.max(1));
        loop {
            if let Ok(found) = self
                .call(
                    exec,
                    device,
                    "space_find",
                    json!({ "spaceId": space_id, "channelId": channel_id, "nonce": nonce_value }),
                    exec.command_timeout(),
                )
                .await
                && found["content"]["kind"] == "available"
                && let Some(text) = found["content"]["text"].as_str()
            {
                return Ok(text.to_owned());
            }
            if tokio::time::Instant::now() >= deadline {
                return Err("space_message_not_found".to_owned());
            }
            tokio::time::sleep(Duration::from_secs(1)).await;
        }
    }

    #[allow(clippy::too_many_arguments)]
    async fn act(
        &self,
        exec: &Arc<Exec>,
        _kind: &str,
        _key: &str,
        account: &str,
        device: Option<&str>,
        cmd: &str,
        args: Value,
        timeout: Duration,
        _retry: Retry,
    ) -> Result<Done, String> {
        // The life loop keeps its own per-action deadline and its own
        // ledger; it drives the same bot commands directly, without the
        // fixed scenario's action semaphore.
        let device = if let Some(device) = device {
            device.to_owned()
        } else {
            self.online_device(exec, account, None, Duration::from_secs(20))
                .await
                .ok_or("bot_offline")?
        };
        let slot = exec.fleet.slot(&device).ok_or("no such device")?;
        if !exec.fleet.wait_online(&slot, Duration::from_secs(10)).await {
            return Err("bot_offline".to_owned());
        }
        let _permit = self.queries.acquire().await;
        let answer = exec
            .fleet
            .call(&slot, cmd, args, timeout.min(Duration::from_secs(45)))
            .await
            .map_err(|error| error.code())?;
        Ok(Done {
            device,
            answer,
            attempts: 1,
        })
    }

    #[allow(clippy::too_many_arguments)]
    fn register_item(
        &self,
        exec: &Exec,
        kind: &str,
        nonce_value: &str,
        from: &str,
        to: Option<&str>,
        space: Option<&str>,
        channel: Option<&str>,
        text: &str,
        files: &[PlanFile],
        sent_at: u64,
        done_at: u64,
        forbidden: bool,
    ) {
        let mut item = main_ledger::ItemRecord {
            key: format!("life-{nonce_value}"),
            nonce: nonce_value.to_owned(),
            kind: kind.to_owned(),
            from: from.to_owned(),
            to: to.map(str::to_owned),
            space: space.map(str::to_owned),
            channel: channel.map(str::to_owned),
            text: text.to_owned(),
            outcome: "life".to_owned(),
            sent_at: Some(sent_at),
            done_at: Some(done_at),
            forbidden_for_recipient: forbidden,
            note: Some("life mode: judged by the life oracle".to_owned()),
            files: files
                .iter()
                .map(|file| main_ledger::FileRecord {
                    name: file.name.clone(),
                    size: file.size,
                    sha256: crate::files::random_sha256(file.seed, file.size),
                })
                .collect(),
            ..main_ledger::ItemRecord::default()
        };
        if !forbidden {
            item.forbidden_for_recipient = false;
        }
        main_ledger::lock(&exec.ledger)
            .items
            .insert(item.nonce.clone(), item);
    }

    fn seen_snapshot(exec: &Exec) -> BTreeMap<(String, String), u64> {
        let started = std::time::Instant::now();
        loop {
            if let Ok(ledger) = exec.ledger.try_lock() {
                return ledger.seen.clone();
            }
            if started.elapsed() > std::time::Duration::from_secs(2) {
                return BTreeMap::new();
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
    }

    fn account_of(&self, device: &str) -> String {
        self.lock()
            .device_accounts
            .get(device)
            .cloned()
            .unwrap_or_default()
    }

    fn readers(
        &self,
        space_or_group: Option<&str>,
        sender: &str,
    ) -> BTreeMap<String, BTreeSet<String>> {
        let ledger = self.lock();
        let accounts: BTreeSet<String> = if let Some(space) = space_or_group {
            ledger.members(space)
        } else {
            BTreeSet::new()
        };
        accounts
            .into_iter()
            .filter(|account| account != sender)
            .map(|account| {
                let devices = ledger.device_set(&account);
                (account, devices)
            })
            .collect()
    }

    fn record_message(&self, mut message: MessageRecord) {
        let key = message.nonce.clone();
        let mut ledger = self.lock();
        if let Some(existing) = ledger.messages.iter_mut().find(|item| item.nonce == key) {
            message
                .readers
                .extend(std::mem::take(&mut existing.readers));
            *existing = message;
        } else {
            ledger.messages.push(message);
        }
    }

    /// A DM that meets a contact whose device is restarting fails at
    /// authoring time; the same message succeeds once the device is back.
    /// Retry only those transient delivery answers.
    #[allow(clippy::too_many_arguments)]
    async fn send_dm_retrying(
        &self,
        exec: &Arc<Exec>,
        id: &str,
        account: &str,
        device: Option<&str>,
        peer: &str,
        text: &str,
        wait: Duration,
    ) -> Result<(), String> {
        let deadline = tokio::time::Instant::now() + wait;
        loop {
            let result = self
                .act(
                    exec,
                    "life_dm_retry",
                    id,
                    account,
                    device,
                    "send_dm",
                    json!({ "peer": peer, "text": text }),
                    exec.command_timeout(),
                    Retry::Safe,
                )
                .await;
            match result {
                Ok(_) => return Ok(()),
                Err(error)
                    if matches!(
                        error.as_str(),
                        "packet_delivery_failed" | "bot_offline" | "timeout"
                    ) && tokio::time::Instant::now() < deadline =>
                {
                    tokio::time::sleep(Duration::from_secs(2)).await;
                }
                Err(error) => return Err(error),
            }
        }
    }

    async fn send_dm(
        &self,
        exec: &Arc<Exec>,
        action: &LifeAction,
    ) -> Result<Option<String>, String> {
        self.lock().require_friend(&action.actor, &action.peer)?;
        let Some(peer) = self.real(exec, &action.peer) else {
            return Err("account_missing".to_owned());
        };
        let nonce_value = action_nonce(action);
        let args = if action.files.is_empty() {
            json!({ "peer": peer, "text": action.text })
        } else {
            json!({
                "peer": peer,
                "text": action.text,
                "files": file_args(&action.files),
            })
        };
        let cmd = if action.files.is_empty() {
            "send_dm"
        } else {
            "send_dm_files"
        };
        let timeout = if action.files.is_empty() {
            exec.command_timeout()
        } else {
            Duration::from_secs(self.config.timeouts.attachment_s)
        };
        let done = if action.files.is_empty() {
            self.act(
                exec,
                "life_dm",
                &action.id,
                &action.actor,
                action.device.as_deref(),
                cmd,
                args,
                timeout,
                Retry::Safe,
            )
            .await?
        } else {
            // A just-restarted contact can answer the attachment path with
            // an internal error before its routes settle; the same files
            // send once it does.
            let deadline = tokio::time::Instant::now() + Duration::from_secs(20);
            loop {
                let result = self
                    .act(
                        exec,
                        "life_dm",
                        &action.id,
                        &action.actor,
                        action.device.as_deref(),
                        cmd,
                        args.clone(),
                        timeout,
                        Retry::Safe,
                    )
                    .await;
                match result {
                    Ok(done) => break done,
                    Err(error)
                        if error == "dm_attachment_internal"
                            && tokio::time::Instant::now() < deadline =>
                    {
                        tokio::time::sleep(Duration::from_secs(2)).await;
                    }
                    Err(error) => return Err(error),
                }
            }
        };
        self.register_item(
            exec,
            "dm",
            &nonce_value,
            &action.actor,
            Some(&action.peer),
            None,
            None,
            &action.text,
            &action.files,
            done.answer.started_ms,
            done.answer.finished_ms,
            false,
        );
        let readers = BTreeMap::from([(action.peer.clone(), self.lock().device_set(&action.peer))]);
        self.record_message(MessageRecord {
            nonce: nonce_value.clone(),
            kind: "dm".to_owned(),
            from: action.actor.clone(),
            to: Some(action.peer.clone()),
            sent_at: done.answer.started_ms,
            readers,
            text: action.text.clone(),
            files: action.files.iter().map(|file| file.name.clone()).collect(),
            outcome: "ok".to_owned(),
            ..MessageRecord::default()
        });
        let mut ledger = self.lock();
        if let Some(block) = ledger.blocks.iter_mut().rev().find(|block| {
            block.blocker == action.peer
                && block.blocked == action.actor
                && block.unblocked_at.is_some()
                && block.after_unblock_nonce.is_none()
        }) {
            block.after_unblock_nonce = Some(nonce_value);
            block.after_unblock_at = Some(done.answer.started_ms);
        }
        Ok(None)
    }

    async fn send_space(
        &self,
        exec: &Arc<Exec>,
        action: &LifeAction,
    ) -> Result<Option<String>, String> {
        let (space_id, channel_id) =
            self.channel(exec, &action.space, action.group, action.channel)?;
        if !self.lock().member(&action.space, &action.actor) {
            return Err("not_member".to_owned());
        }
        let nonce_value = action_nonce(action);
        let mut args = json!({
            "spaceId": space_id,
            "channelId": channel_id,
            "text": action.text,
        });
        if !action.item.is_empty() {
            args["replyTo"] = json!(action.item);
        }
        if !action.files.is_empty() {
            args["files"] = file_args(&action.files);
        }
        let done = self
            .act(
                exec,
                "life_space_send",
                &action.id,
                &action.actor,
                action.device.as_deref(),
                "bloat_send",
                args,
                Duration::from_secs(self.config.timeouts.attachment_s),
                Retry::Safe,
            )
            .await?;
        let replied = done.answer.result["replied"].as_bool().unwrap_or(false);
        self.register_item(
            exec,
            if action.group { "group" } else { "space" },
            &nonce_value,
            &action.actor,
            None,
            Some(&action.space),
            Some(&channel_id),
            &action.text,
            &action.files,
            done.answer.started_ms,
            done.answer.finished_ms,
            false,
        );
        self.record_message(MessageRecord {
            nonce: nonce_value,
            kind: if action.group { "group" } else { "space" }.to_owned(),
            from: action.actor.clone(),
            space: Some(action.space.clone()),
            channel: Some(channel_id),
            sent_at: done.answer.started_ms,
            readers: self.readers(Some(&action.space), &action.actor),
            text: action.text.clone(),
            files: action.files.iter().map(|file| file.name.clone()).collect(),
            reply_to: (!action.item.is_empty()).then(|| action.item.clone()),
            outcome: "ok".to_owned(),
            ..MessageRecord::default()
        });
        Ok((!action.item.is_empty() && !replied)
            .then(|| "reply target not listed; sent as a plain message".to_owned()))
    }

    fn channel(
        &self,
        _exec: &Exec,
        space: &str,
        group: bool,
        index: u32,
    ) -> Result<(String, String), String> {
        let ledger = self.lock();
        if group {
            let group = ledger.groups.get(space).ok_or("group_missing")?;
            let group_id = group.group_id.clone().ok_or("group_not_created")?;
            let channel = group
                .text_channel_id
                .clone()
                .ok_or("group_channel_missing")?;
            return Ok((group_id, channel));
        }
        let space = ledger.spaces.get(space).ok_or("space_missing")?;
        let space_id = space.space_id.clone().ok_or("space_not_created")?;
        let channel = space
            .channels
            .get(index as usize)
            .map(|(_, id)| id.clone())
            .or_else(|| space.channels.first().map(|(_, id)| id.clone()))
            .ok_or("space_channel_missing")?;
        Ok((space_id, channel))
    }

    async fn friend_request(
        &self,
        exec: &Arc<Exec>,
        action: &LifeAction,
    ) -> Result<Option<String>, String> {
        let Some(target) = self.real(exec, &action.peer) else {
            return Err("account_missing".to_owned());
        };
        let display = self
            .account(&action.actor)
            .map(|account| account.display_name.clone())
            .unwrap_or_else(|| action.actor.clone());
        let mut message_nonce = None;
        let code = if action.method == "invite" {
            let code = self
                .act(
                    exec,
                    "life_friend_code",
                    &action.id,
                    &action.peer,
                    None,
                    "friend_code",
                    json!({ "kind": "invite" }),
                    exec.command_timeout(),
                    Retry::Always,
                )
                .await?
                .answer
                .result["code"]
                .as_str()
                .unwrap_or_default()
                .to_owned();
            if code.is_empty() {
                return Err("friend invite code missing".to_owned());
            }
            let nonce_value = action_nonce(action);
            message_nonce = Some(nonce_value.clone());
            let text = format!("{} friend invite: {code}", nonce::item_marker(&nonce_value));
            self.act(
                exec,
                "life_friend_invite_dm",
                &action.id,
                &action.peer,
                None,
                "send_dm",
                json!({ "peer": self.real(exec, &action.actor), "text": text }),
                exec.command_timeout(),
                Retry::Safe,
            )
            .await?;
            self.register_item(
                exec,
                "dm",
                &nonce_value,
                &action.peer,
                Some(&action.actor),
                None,
                None,
                &text,
                &[],
                now_ms(),
                now_ms(),
                false,
            );
            let device = self
                .online_device(
                    exec,
                    &action.actor,
                    action.device.as_deref(),
                    Duration::from_secs(60),
                )
                .await
                .ok_or("requester_offline")?;
            let text = self
                .wait_dm_text(
                    exec,
                    &device,
                    &target,
                    &nonce_value,
                    self.config.timeouts.request_arrival_s.min(45),
                )
                .await?;
            link_in_text(&text)
                .ok_or("friend invite link not found in the message")?
                .to_owned()
        } else {
            self.act(
                exec,
                "life_friend_code",
                &action.id,
                &action.peer,
                None,
                "friend_code",
                json!({ "kind": action.method }),
                exec.command_timeout(),
                Retry::Always,
            )
            .await?
            .answer
            .result["code"]
                .as_str()
                .unwrap_or_default()
                .to_owned()
        };
        if code.is_empty() {
            return Err("friend code missing".to_owned());
        }
        let requested = self
            .act(
                exec,
                "life_request_friend",
                &action.id,
                &action.actor,
                None,
                "request_friend",
                json!({
                    "kind": action.method,
                    "code": code,
                    "displayName": display,
                    "expectedAccountId": target,
                }),
                exec.command_timeout(),
                Retry::Safe,
            )
            .await?;
        let mut ledger = self.lock();
        ledger.pending.insert(
            ledger::pending_key(&action.actor, &action.peer),
            ledger::PendingRecord {
                requester: action.actor.clone(),
                target: action.peer.clone(),
                method: action.method.clone(),
                requested_at: requested.answer.started_ms,
                message_nonce,
                ignored: false,
            },
        );
        Ok(None)
    }

    async fn friend_decision(
        &self,
        exec: &Arc<Exec>,
        action: &LifeAction,
    ) -> Result<Option<String>, String> {
        let pending = self
            .lock()
            .pending
            .get(&ledger::pending_key(&action.peer, &action.actor))
            .cloned();
        let Some(_pending) = pending else {
            return Err("no pending request".to_owned());
        };
        if action.decision == "ignore" {
            if let Some(pending) = self
                .lock()
                .pending
                .get_mut(&ledger::pending_key(&action.peer, &action.actor))
            {
                pending.ignored = true;
            }
            return Ok(Some("ignored".to_owned()));
        }
        let Some(requester) = self.real(exec, &action.peer) else {
            return Err("account_missing".to_owned());
        };
        let device = self
            .online_device(exec, &action.actor, None, Duration::from_secs(30))
            .await
            .ok_or("bot_offline")?;
        let deadline = tokio::time::Instant::now()
            + Duration::from_secs(self.config.timeouts.request_arrival_s.min(60));
        let accepting = action.decision == "accept";
        let mut retries = 0;
        let mut failed: Option<(String, String)> = None;
        loop {
            let contacts = self
                .call(exec, &device, "contacts", json!({}), exec.command_timeout())
                .await?;
            let contact = contacts["contacts"]
                .as_array()
                .into_iter()
                .flatten()
                .find(|contact| contact["accountId"] == requester.as_str());
            let listed = contact.and_then(|row| row["state"].as_str());
            if listed == Some("accepted") {
                // A crossed request or another device already completed it.
                self.lock().add_friend(&action.actor, &action.peer);
                break;
            }
            if listed == Some("blocked") {
                return Err("contact_blocked".to_owned());
            }
            if tokio::time::Instant::now() >= deadline {
                return Err(format!("request_never_listed:{listed:?}"));
            }
            if let Some((error, request)) = failed.take() {
                if !retry_accept(&error, contact, &request, retries) {
                    return Err(error);
                }
                retries += 1;
            }
            let flag = if accepting { "canAccept" } else { "canIgnore" };
            let Some(id) = contact
                .filter(|row| listed == Some("pending") && row[flag] == true)
                .and_then(|row| row["requestId"].as_str())
            else {
                tokio::time::sleep(Duration::from_secs(1)).await;
                continue;
            };
            let (kind, decision) = if accepting {
                ("life_accept_friend", "accept_friend")
            } else {
                ("life_decline_friend", "decline_friend")
            };
            let acted = self
                .act(
                    exec,
                    kind,
                    &action.id,
                    &action.actor,
                    Some(&device),
                    decision,
                    json!({ "peer": requester, "requestId": id }),
                    exec.command_timeout(),
                    Retry::Optional,
                )
                .await;
            match acted {
                Ok(_) => {
                    if accepting {
                        self.lock().add_friend(&action.actor, &action.peer);
                    }
                    break;
                }
                Err(error) => {
                    if !accepting {
                        return Err(error);
                    }
                    // Re-read even an ambiguous result before deciding whether
                    // it committed. Only a definite pre-signing route failure
                    // permits a second command for this exact request.
                    if error == "friend_route_unavailable" && retries < 2 {
                        tokio::time::sleep(Duration::from_secs(u64::from(retries) + 1)).await;
                    }
                    failed = Some((error, id.to_owned()));
                }
            }
        }
        self.lock()
            .pending
            .remove(&ledger::pending_key(&action.peer, &action.actor));
        Ok(None)
    }

    async fn share_space_invite(
        &self,
        exec: &Arc<Exec>,
        action: &LifeAction,
    ) -> Result<Option<String>, String> {
        if !self.lock().friend(&action.actor, &action.peer) {
            self.lock().skip_link(&action_nonce(action));
            return Err("not_friends".to_owned());
        }
        let (space_id, channel_id) = self.channel(exec, &action.space, action.group, 0)?;
        let admin = {
            let ledger = self.lock();
            ledger
                .groups
                .get(&action.space)
                .map(|group| group.owner.clone())
                .or_else(|| {
                    ledger
                        .spaces
                        .get(&action.space)
                        .map(|space| space.owner.clone())
                })
                .unwrap_or_else(|| action.actor.clone())
        };
        let (kind, link) = if action.group {
            let made = self
                .act(
                    exec,
                    "life_group_link",
                    &action.id,
                    &admin,
                    None,
                    "group_link",
                    json!({ "groupId": space_id, "requiresApproval": false }),
                    exec.command_timeout(),
                    Retry::Never,
                )
                .await?;
            (
                "join_link",
                made.answer.result["linkText"]
                    .as_str()
                    .unwrap_or_default()
                    .to_owned(),
            )
        } else if action.method == "invite_link" {
            let target = self.real(exec, &action.peer).ok_or("account_missing")?;
            let made = self
                .act(
                    exec,
                    "life_invite_link",
                    &action.id,
                    &admin,
                    None,
                    "invite_link",
                    json!({ "spaceId": space_id, "targetAccountId": target }),
                    exec.command_timeout(),
                    Retry::Always,
                )
                .await?;
            (
                "invite_link",
                made.answer.result["linkText"]
                    .as_str()
                    .unwrap_or_default()
                    .to_owned(),
            )
        } else {
            let made = self
                .act(
                    exec,
                    "life_join_link",
                    &action.id,
                    &admin,
                    None,
                    "join_link",
                    json!({ "spaceId": space_id, "requiresApproval": action.approval }),
                    exec.command_timeout(),
                    Retry::Always,
                )
                .await?;
            (
                "join_link",
                made.answer.result["linkText"]
                    .as_str()
                    .unwrap_or_default()
                    .to_owned(),
            )
        };
        let nonce_value = action_nonce(action);
        let text = format!("{} {}", action.text, link);
        // A targeted group invite goes in a DM: a person outside the group
        // cannot read its chat to find the link. A join link shared into a
        // group the actor already belongs to goes in that chat.
        let sent_in_group = false;
        let sent = if sent_in_group {
            self.act(
                exec,
                "life_group_link",
                &action.id,
                &action.actor,
                action.device.as_deref(),
                "bloat_send",
                json!({ "spaceId": space_id, "channelId": channel_id, "text": text }),
                exec.command_timeout(),
                Retry::Safe,
            )
            .await?
        } else {
            let peer = self.real(exec, &action.peer).ok_or("account_missing")?;
            self.act(
                exec,
                "life_dm_link",
                &action.id,
                &action.actor,
                action.device.as_deref(),
                "send_dm",
                json!({ "peer": peer, "text": text }),
                exec.command_timeout(),
                Retry::Safe,
            )
            .await?
        };
        self.register_item(
            exec,
            share_message_kind(sent_in_group),
            &nonce_value,
            &action.actor,
            Some(&action.peer),
            sent_in_group.then_some(action.space.as_str()),
            sent_in_group.then_some(channel_id.as_str()),
            &text,
            &[],
            sent.answer.started_ms,
            sent.answer.finished_ms,
            false,
        );
        if !sent_in_group {
            let readers =
                BTreeMap::from([(action.peer.clone(), self.lock().device_set(&action.peer))]);
            self.record_message(MessageRecord {
                nonce: nonce_value.clone(),
                kind: share_message_kind(false).to_owned(),
                from: action.actor.clone(),
                to: Some(action.peer.clone()),
                sent_at: sent.answer.started_ms,
                readers,
                text,
                outcome: "ok".to_owned(),
                ..MessageRecord::default()
            });
        } else {
            self.record_message(MessageRecord {
                nonce: nonce_value.clone(),
                kind: share_message_kind(true).to_owned(),
                from: action.actor.clone(),
                space: Some(action.space.clone()),
                channel: Some(channel_id),
                sent_at: sent.answer.started_ms,
                readers: self.readers(Some(&action.space), &action.actor),
                text,
                outcome: "ok".to_owned(),
                ..MessageRecord::default()
            });
        }
        self.lock().links.insert(
            nonce_value,
            LinkRecord {
                message_nonce: action_nonce(action),
                kind: kind.to_owned(),
                group: action.group,
                from: action.actor.clone(),
                admin: admin.clone(),
                peer: action.peer.clone(),
                space: action.space.clone(),
                approval: action.approval,
                approve: action.approve,
                history: action.history.clone(),
                link_text: Some(link),
                created_at: sent.answer.started_ms,
                in_group: sent_in_group,
                ..LinkRecord::default()
            },
        );
        Ok(None)
    }

    async fn join_from_message(
        &self,
        exec: &Arc<Exec>,
        action: &LifeAction,
    ) -> Result<Option<String>, String> {
        // Already a member (a kicked member who rejoined by a newer link): a
        // redeem lands in the Space whatever the owner decides about this link.
        let member_before = self.member_current(&action.space, &action.actor);
        let link = self.lock().links.get(&action.item).cloned();
        let Some(link) = link else {
            if self.lock().link_skipped(&action.item) {
                return Ok(Some("link share skipped: not friends".to_owned()));
            }
            self.lock().joins.push(JoinRecord {
                message_nonce: action.item.clone(),
                account: action.actor.clone(),
                space: action.space.clone(),
                group: action.group,
                history: action.history.clone(),
                outcome: "skipped".to_owned(),
                link_found: false,
                error: Some("no planned link".to_owned()),
                ..JoinRecord::default()
            });
            return Err("no planned link".to_owned());
        };
        let device = self
            .online_device(exec, &action.actor, None, Duration::from_secs(60))
            .await
            .ok_or("joiner_offline")?;
        let text = if link.kind == "invite_link" || !link.in_group {
            // A targeted invite reaches its person in a DM, including a
            // group invite.
            let peer = self.real(exec, &link.from).ok_or("account_missing")?;
            self.wait_dm_text(
                exec,
                &device,
                &peer,
                &action.item,
                self.config.timeouts.request_arrival_s.min(45),
            )
            .await
            .unwrap_or_default()
        } else {
            // A join link shared into a group the joiner already reads.
            let (space_id, channel_id) = self
                .channel(exec, &action.space, true, 0)
                .map_err(|error| error.to_string())?;
            self.wait_space_text(
                exec,
                &device,
                &space_id,
                &channel_id,
                &action.item,
                self.config.timeouts.request_arrival_s.min(45),
            )
            .await
            .unwrap_or_default()
        };
        let found = link_in_text(&text).is_some();
        {
            let mut ledger = self.lock();
            ledger
                .links
                .entry(action.item.clone())
                .and_modify(|record| {
                    record.used_by = Some(action.actor.clone());
                    record.used_at = Some(now_ms());
                });
        }
        let space_id = {
            let ledger = self.lock();
            ledger
                .spaces
                .get(&action.space)
                .and_then(|space| space.space_id.clone())
                .or_else(|| {
                    ledger
                        .groups
                        .get(&action.space)
                        .and_then(|group| group.group_id.clone())
                })
        };
        let Some(space_id) = space_id else {
            self.lock().joins.push(JoinRecord {
                message_nonce: action.item.clone(),
                account: action.actor.clone(),
                space: action.space.clone(),
                group: action.group,
                history: action.history.clone(),
                outcome: "skipped".to_owned(),
                link_found: found,
                error: Some("space_not_created".to_owned()),
                ..JoinRecord::default()
            });
            return Err("space_not_created".to_owned());
        };
        if !found {
            self.lock().joins.push(JoinRecord {
                message_nonce: action.item.clone(),
                account: action.actor.clone(),
                space: action.space.clone(),
                group: action.group,
                history: action.history.clone(),
                outcome: "failed".to_owned(),
                link_found: false,
                error: Some(format!("link_not_in_message: {text}")),
                ..JoinRecord::default()
            });
            return Err("link_not_in_message".to_owned());
        }
        let link_text = link_in_text(&text).unwrap_or_default().to_owned();
        let join_history = if action.history == "from_grant" {
            "last_7_days"
        } else {
            "all"
        };
        let display = self
            .account(&action.actor)
            .map(|account| account.display_name.clone())
            .unwrap_or_default();
        let accept = if link.kind == "invite_link" {
            self.act(
                exec,
                "life_redeem_invite",
                &action.id,
                &action.actor,
                Some(&device),
                "redeem_invite",
                json!({
                    "linkText": link_text,
                    "spaceId": space_id,
                    "joinHistory": join_history,
                }),
                exec.command_timeout(),
                Retry::Always,
            )
            .await
        } else {
            self.act(
                exec,
                "life_redeem_join_link",
                &action.id,
                &action.actor,
                Some(&device),
                "redeem_join_link",
                json!({
                    "linkText": link_text,
                    "spaceId": space_id,
                    "displayName": display,
                    "joinHistory": join_history,
                }),
                exec.command_timeout(),
                Retry::Always,
            )
            .await
        };
        let (joined, admin_decision, outcome) = match accept {
            Ok(done) => {
                let outcome = done.answer.result["outcome"].as_str().unwrap_or("joined");
                if outcome == "joined" {
                    (true, None, "joined".to_owned())
                } else if outcome == "requestPending" && action.approval {
                    let decision = self
                        .decide_join(exec, action, &link, &space_id, &device)
                        .await?;
                    let retried = self
                        .act(
                            exec,
                            "life_redeem_join_link_retry",
                            &action.id,
                            &action.actor,
                            Some(&device),
                            "redeem_join_link",
                            json!({
                                "linkText": link_text,
                                "spaceId": space_id,
                                "displayName": display,
                                "joinHistory": join_history,
                            }),
                            exec.command_timeout(),
                            Retry::Always,
                        )
                        .await;
                    let joined = retried
                        .as_ref()
                        .is_ok_and(|done| done.answer.result["outcome"] == "joined");
                    if decision {
                        (
                            joined,
                            Some("approved".to_owned()),
                            "pending_approved".to_owned(),
                        )
                    } else {
                        (
                            false,
                            Some("rejected".to_owned()),
                            "pending_rejected".to_owned(),
                        )
                    }
                } else {
                    (false, None, "refused".to_owned())
                }
            }
            Err(error) => (false, None, format!("failed: {error}")),
        };
        let joined_at = joined.then(now_ms);
        // A member rejoining after a leave or removal already had a history
        // window; a pre-join message from that earlier membership is not a
        // history violation.
        let previously_member = {
            let ledger = self.lock();
            let member = ledger
                .spaces
                .get(&action.space)
                .and_then(|space| space.members.get(&action.actor))
                .or_else(|| {
                    ledger
                        .groups
                        .get(&action.space)
                        .and_then(|group| group.members.get(&action.actor))
                });
            member.is_some_and(|member| {
                member.joined_at.is_some()
                    || member.left_at.is_some()
                    || member.removed_at.is_some()
            })
        };
        if joined {
            self.add_member(
                &action.space,
                &action.actor,
                joined_at,
                "link",
                &action.history,
                Some(&action.item),
            );
        }
        let pre_join = if previously_member {
            (None, None)
        } else {
            self.pre_join_check(exec, action, &device).await
        };
        self.lock().joins.push(JoinRecord {
            message_nonce: action.item.clone(),
            account: action.actor.clone(),
            space: action.space.clone(),
            group: action.group,
            history: action.history.clone(),
            attempted_at: Some(now_ms()),
            joined_at,
            device: Some(device),
            outcome,
            link_found: true,
            expected_join: member_before
                || !(action.approval && link.kind != "invite_link")
                || action.approve,
            admin_decision,
            pre_join_nonce: pre_join.0,
            pre_join_visible: pre_join.1,
            ..JoinRecord::default()
        });
        Ok(None)
    }

    async fn decide_join(
        &self,
        exec: &Arc<Exec>,
        action: &LifeAction,
        link: &LinkRecord,
        space_id: &str,
        _device: &str,
    ) -> Result<bool, String> {
        let owner_device = self
            .online_device(exec, &link.admin, None, Duration::from_secs(60))
            .await
            .ok_or("owner_offline")?;
        let requester = self.real(exec, &action.actor).ok_or("account_missing")?;
        if link.approve {
            self.act(
                exec,
                "life_approve_join",
                &action.id,
                &link.admin,
                Some(&owner_device),
                "approve_request",
                json!({ "spaceId": space_id, "requester": requester }),
                exec.command_timeout(),
                Retry::Always,
            )
            .await?;
            Ok(true)
        } else {
            self.act(
                exec,
                "life_reject_join",
                &action.id,
                &link.admin,
                Some(&owner_device),
                "spam_deny_request",
                json!({ "spaceId": space_id, "requester": requester }),
                exec.command_timeout(),
                Retry::Always,
            )
            .await?;
            Ok(false)
        }
    }

    async fn pre_join_check(
        &self,
        exec: &Arc<Exec>,
        action: &LifeAction,
        device: &str,
    ) -> (Option<String>, Option<bool>) {
        if action.group {
            return (None, None);
        }
        let (space_id, default_channel) = match self.channel(exec, &action.space, action.group, 0) {
            Ok(value) => value,
            Err(_) => return (None, None),
        };
        let item = {
            let ledger = self.lock();
            ledger
                .messages
                .iter()
                .filter(|message| message.space.as_deref() == Some(action.space.as_str()))
                .filter(|message| {
                    local_ms_with(&ledger.clock_offsets, None, message.sent_at) < now_ms()
                })
                .filter(|message| message.from != action.actor)
                .max_by_key(|message| message.sent_at)
                .map(|message| {
                    (
                        message.nonce.clone(),
                        selected_channel(message, &default_channel),
                    )
                })
        };
        let Some((item, channel_id)) = item else {
            return (None, None);
        };
        let shown = self
            .wait_space_text(exec, device, &space_id, &channel_id, &item, 20)
            .await
            .is_ok();
        (Some(item), Some(shown))
    }

    fn add_member(
        &self,
        space: &str,
        account: &str,
        joined_at: Option<u64>,
        via: &str,
        history: &str,
        link_message: Option<&str>,
    ) {
        let mut ledger = self.lock();
        let member = MemberState {
            joined_at,
            via: via.to_owned(),
            history: history.to_owned(),
            link_message: link_message.map(str::to_owned),
            ..MemberState::default()
        };
        if let Some(space) = ledger.spaces.get_mut(space) {
            space.members.insert(account.to_owned(), member);
        } else if let Some(group) = ledger.groups.get_mut(space) {
            group.members.insert(account.to_owned(), member);
        }
    }

    async fn create_space(
        &self,
        exec: &Arc<Exec>,
        action: &LifeAction,
    ) -> Result<Option<String>, String> {
        let name = format!("Life {}", action.space);
        let done = self
            .act(
                exec,
                "life_create_space",
                &action.id,
                &action.actor,
                action.device.as_deref(),
                "create_space",
                json!({
                    "name": name,
                    "historyPolicy": action.history,
                    "joinPolicy": action.method,
                    "extraChannels": action.extra_channels,
                    "extraVoiceChannels": [],
                }),
                exec.command_timeout(),
                Retry::Never,
            )
            .await?;
        let space_id = done.answer.result["spaceId"]
            .as_str()
            .map(str::to_owned)
            .ok_or("space_id_missing")?;
        let mut channels = Vec::new();
        if let Some(list) = done.answer.result["channels"].as_array() {
            for channel in list {
                if let (Some(channel_name), Some(channel_id)) =
                    (channel["name"].as_str(), channel["channelId"].as_str())
                {
                    channels.push((channel_name.to_owned(), channel_id.to_owned()));
                }
            }
        }
        let voice_channels: Vec<(String, String)> = done.answer.result["voiceChannels"]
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
        let share_space_id = space_id.clone();
        let share_name = name.clone();
        {
            let mut ledger = self.lock();
            ledger.spaces.insert(
                action.space.clone(),
                LifeSpace {
                    life_id: action.space.clone(),
                    space_id: Some(space_id),
                    owner: action.actor.clone(),
                    name,
                    history: action.history.clone(),
                    join_policy: action.method.clone(),
                    channels,
                    voice_channels,
                    members: BTreeMap::from([(
                        action.actor.clone(),
                        MemberState {
                            joined_at: Some(done.answer.finished_ms),
                            via: "owner".to_owned(),
                            history: action.history.clone(),
                            ..MemberState::default()
                        },
                    )]),
                    created_at: Some(done.answer.finished_ms),
                    error: None,
                    seeded: false,
                },
            );
        }
        exec.share_link_for(
            &action.id,
            &action.actor,
            action.device.as_deref(),
            &share_space_id,
            &share_name,
        )
        .await;
        Ok(None)
    }

    async fn create_group(
        &self,
        exec: &Arc<Exec>,
        action: &LifeAction,
    ) -> Result<Option<String>, String> {
        let name = format!("Life group {}", action.space);
        let done = self
            .act(
                exec,
                "life_create_group",
                &action.id,
                &action.actor,
                action.device.as_deref(),
                "group_create",
                json!({ "name": name, "members": [] }),
                exec.command_timeout(),
                Retry::Never,
            )
            .await?;
        let group = &done.answer.result["group"];
        let group_id = group["groupId"]
            .as_str()
            .map(str::to_owned)
            .ok_or("group_id_missing")?;
        let text_channel_id = group["textChannelId"].as_str().map(str::to_owned);
        let voice_channel_id = group["voiceChannelId"].as_str().map(str::to_owned);
        let history = group["history"]
            .as_str()
            .unwrap_or("all_retained")
            .to_owned();
        let mut ledger = self.lock();
        ledger.groups.insert(
            action.space.clone(),
            LifeGroup {
                life_id: action.space.clone(),
                group_id: Some(group_id),
                owner: action.actor.clone(),
                name,
                text_channel_id,
                voice_channel_id,
                history,
                members: BTreeMap::from([(
                    action.actor.clone(),
                    MemberState {
                        joined_at: Some(done.answer.finished_ms),
                        via: "owner".to_owned(),
                        history: "all_retained".to_owned(),
                        ..MemberState::default()
                    },
                )]),
                created_at: Some(done.answer.finished_ms),
                error: None,
            },
        );
        Ok(None)
    }

    async fn change_message(
        &self,
        exec: &Arc<Exec>,
        action: &LifeAction,
    ) -> Result<Option<String>, String> {
        let (space_id, channel_id) =
            self.channel(exec, &action.space, action.group, action.channel)?;
        if !self.lock().member(&action.space, &action.actor) {
            return Err("not_member".to_owned());
        }
        if action.kind == "react" {
            self.act(
                exec,
                "life_react",
                &action.id,
                &action.actor,
                action.device.as_deref(),
                "react_space",
                json!({
                    "spaceId": space_id,
                    "channelId": channel_id,
                    "nonce": action.item,
                    "emoji": "👍",
                    "present": true,
                }),
                exec.command_timeout(),
                Retry::Optional,
            )
            .await?;
        } else {
            self.act(
                exec,
                "life_edit",
                &action.id,
                &action.actor,
                action.device.as_deref(),
                "edit_space",
                json!({
                    "spaceId": space_id,
                    "channelId": channel_id,
                    "nonce": action.item,
                    "text": action.text,
                }),
                exec.command_timeout(),
                Retry::Optional,
            )
            .await?;
        }
        Ok(None)
    }

    async fn create_poll(
        &self,
        exec: &Arc<Exec>,
        action: &LifeAction,
    ) -> Result<Option<String>, String> {
        let (space_id, channel_id) = self.channel(exec, &action.space, false, action.channel)?;
        let done = self
            .act(
                exec,
                "life_poll",
                &action.id,
                &action.actor,
                action.device.as_deref(),
                "poll_create",
                json!({
                    "spaceId": space_id,
                    "channelId": channel_id,
                    "question": action.text,
                    "options": action.options,
                }),
                exec.command_timeout(),
                Retry::Safe,
            )
            .await?;
        self.record_message(MessageRecord {
            nonce: action.item.clone(),
            kind: "space".to_owned(),
            from: action.actor.clone(),
            space: Some(action.space.clone()),
            channel: Some(channel_id.clone()),
            sent_at: done.answer.started_ms,
            readers: self.readers(Some(&action.space), &action.actor),
            text: action.text.clone(),
            outcome: "ok".to_owned(),
            ..MessageRecord::default()
        });
        self.lock().polls.insert(
            action.item.clone(),
            PollRecord {
                nonce: action.item.clone(),
                space: action.space.clone(),
                channel: channel_id,
                question: action.text.clone(),
                options: action.options.clone(),
                created_at: Some(done.answer.finished_ms),
                ..PollRecord::default()
            },
        );
        Ok(None)
    }

    async fn vote(&self, exec: &Arc<Exec>, action: &LifeAction) -> Result<Option<String>, String> {
        let poll = self.lock().polls.get(&action.item).cloned();
        let Some(poll) = poll else {
            return Err("poll_missing".to_owned());
        };
        let (space_id, channel_id) = self.channel(exec, &poll.space, false, 0)?;
        let choices = 1_u64 << action.choice.min(15);
        self.act(
            exec,
            "life_vote",
            &action.id,
            &action.actor,
            action.device.as_deref(),
            "poll_vote",
            json!({
                "spaceId": space_id,
                "channelId": channel_id,
                "nonce": poll.nonce,
                "choices": choices,
            }),
            exec.command_timeout(),
            Retry::Safe,
        )
        .await?;
        if let Some(poll) = self.lock().polls.get_mut(&action.item) {
            poll.votes.insert(action.actor.clone(), action.choice);
        }
        Ok(None)
    }

    async fn voice_join(
        &self,
        exec: &Arc<Exec>,
        action: &LifeAction,
    ) -> Result<Option<String>, String> {
        let (space_id, _) = self.channel(exec, &action.space, false, 0)?;
        let channel_id = self
            .lock()
            .spaces
            .get(&action.space)
            .and_then(|space| space.voice_channels.first().map(|(_, id)| id.clone()))
            .ok_or("voice_channel_missing")?;
        let device = self
            .online_device(
                exec,
                &action.actor,
                action.device.as_deref(),
                Duration::from_secs(30),
            )
            .await
            .ok_or("bot_offline")?;
        let first = {
            let ledger = self.lock();
            !ledger
                .voice
                .iter()
                .any(|voice| voice.space == action.space && voice.joined && !voice.left)
        };
        let mut joined = None;
        for attempt in 0..20 {
            let result = self
                .act(
                    exec,
                    "life_voice_join",
                    &action.id,
                    &action.actor,
                    Some(&device),
                    "voice_join",
                    json!({ "spaceId": space_id, "channelId": channel_id }),
                    exec.command_timeout(),
                    Retry::Safe,
                )
                .await;
            match result {
                Ok(done) => {
                    joined = Some(done);
                    break;
                }
                Err(error) if error == "scoped_no_channel_access" && attempt < 19 => {
                    tokio::time::sleep(Duration::from_secs(1)).await;
                }
                Err(error) => return Err(error),
            }
        }
        let _done = joined.ok_or("voice_join_did_not_finish")?;
        if first {
            let _ = self
                .act(
                    exec,
                    "life_voice_speaker",
                    &action.id,
                    &action.actor,
                    Some(&device),
                    "voice_speaker",
                    json!({ "on": true }),
                    exec.command_timeout(),
                    Retry::Optional,
                )
                .await;
        }
        self.lock().voice.push(VoiceRecord {
            id: action.id.clone(),
            account: action.actor.clone(),
            device: Some(device),
            space: action.space.clone(),
            channel: channel_id,
            join_at: Some(now_ms()),
            joined: true,
            ..VoiceRecord::default()
        });
        Ok(None)
    }

    async fn voice_leave(
        &self,
        exec: &Arc<Exec>,
        action: &LifeAction,
    ) -> Result<Option<String>, String> {
        let voice = self
            .lock()
            .voice
            .iter()
            .rev()
            .find(|voice| voice.id == action.item)
            .cloned();
        let Some(voice) = voice else {
            return Err("voice_session_missing".to_owned());
        };
        let Some(device) = voice.device.clone() else {
            return Err("voice_device_missing".to_owned());
        };
        self.act(
            exec,
            "life_voice_leave",
            &action.id,
            &action.actor,
            Some(&device),
            "voice_leave",
            json!({}),
            exec.command_timeout(),
            Retry::Always,
        )
        .await?;
        if let Some(voice) = self
            .lock()
            .voice
            .iter_mut()
            .find(|voice| voice.id == action.item)
        {
            voice.left = true;
            voice.leave_at = Some(now_ms());
        }
        Ok(None)
    }

    async fn leave(&self, exec: &Arc<Exec>, action: &LifeAction) -> Result<Option<String>, String> {
        let (space_id, _) = self.channel(exec, &action.space, action.group, 0)?;
        if action.group {
            self.act(
                exec,
                "life_group_leave",
                &action.id,
                &action.actor,
                action.device.as_deref(),
                "group_action",
                json!({ "groupId": space_id, "action": "leave" }),
                exec.command_timeout(),
                Retry::Always,
            )
            .await?;
        } else {
            self.act(
                exec,
                "life_space_leave",
                &action.id,
                &action.actor,
                action.device.as_deref(),
                "leave",
                json!({ "spaceId": space_id }),
                exec.command_timeout(),
                Retry::Never,
            )
            .await?;
        }
        self.mark_left(&action.space, &action.actor);
        Ok(None)
    }

    fn mark_left(&self, space: &str, account: &str) {
        let mut ledger = self.lock();
        let at = now_ms();
        // As on a removal: a member who leaves gives up its role.
        if let Some(roles) = ledger.roles.get_mut(space) {
            roles.remove(account);
        }
        if let Some(space) = ledger.spaces.get_mut(space) {
            if let Some(member) = space.members.get_mut(account) {
                member.left_at = Some(at);
            }
        } else if let Some(group) = ledger.groups.get_mut(space)
            && let Some(member) = group.members.get_mut(account)
        {
            member.left_at = Some(at);
        }
    }

    async fn rejoin(
        &self,
        exec: &Arc<Exec>,
        action: &LifeAction,
    ) -> Result<Option<String>, String> {
        // A new targeted invite from the owner, sent in a DM and redeemed
        // from what the joiner's own conversation shows.
        let nonce_value = nonce::item_nonce(self.config.seed, &format!("{}-rejoin", action.id));
        {
            let mut ledger = self.lock();
            if let Some(removal) = ledger
                .removals
                .iter_mut()
                .rev()
                .find(|removal| removal.space == action.space && removal.account == action.peer)
            {
                removal.new_link_nonce = Some(nonce_value.clone());
                removal.new_expected = true;
            }
        }
        let (space_id, _) = self.channel(exec, &action.space, action.group, 0)?;
        let target = self.real(exec, &action.peer).ok_or("account_missing")?;
        let device = self
            .online_device(exec, &action.peer, None, Duration::from_secs(30))
            .await
            .ok_or("joiner_offline")?;
        let made = self
            .act(
                exec,
                "life_rejoin_link",
                &action.id,
                &action.actor,
                action.device.as_deref(),
                "invite_link",
                json!({ "spaceId": space_id, "targetAccountId": target }),
                exec.command_timeout(),
                Retry::Always,
            )
            .await?;
        let link_text = made.answer.result["linkText"]
            .as_str()
            .unwrap_or_default()
            .to_owned();
        let text = format!("{} rejoin: {link_text}", nonce::item_marker(&nonce_value));
        let owner = self.real(exec, &action.actor).ok_or("account_missing")?;
        self.send_dm_retrying(
            exec,
            &action.id,
            &action.actor,
            action.device.as_deref(),
            &target,
            &text,
            Duration::from_secs(30),
        )
        .await?;
        self.register_item(
            exec,
            "dm",
            &nonce_value,
            &action.actor,
            Some(&action.peer),
            None,
            None,
            &text,
            &[],
            now_ms(),
            now_ms(),
            false,
        );
        let found = self
            .wait_dm_text(
                exec,
                &device,
                &owner,
                &nonce_value,
                self.config.timeouts.request_arrival_s.min(45),
            )
            .await;
        let join_history = if action.history == "from_grant" {
            "last_7_days"
        } else {
            "all"
        };
        let joined = if let Ok(text) = found {
            if let Some(link) = link_in_text(&text) {
                let redeemed = self
                    .act(
                        exec,
                        "life_rejoin_redeem",
                        &action.id,
                        &action.peer,
                        Some(&device),
                        "redeem_invite",
                        json!({
                            "linkText": link,
                            "spaceId": space_id,
                            "joinHistory": join_history,
                        }),
                        exec.command_timeout(),
                        Retry::Always,
                    )
                    .await;
                invite_redeemed(&redeemed)
            } else {
                false
            }
        } else {
            false
        };
        if joined {
            self.add_member(
                &action.space,
                &action.peer,
                Some(now_ms()),
                "link",
                &action.history,
                Some(&nonce_value),
            );
        }
        let mut ledger = self.lock();
        if let Some(removal) = ledger
            .removals
            .iter_mut()
            .rev()
            .find(|removal| removal.space == action.space && removal.account == action.peer)
        {
            removal.new_joined_at = joined.then(now_ms);
            removal.new_joined = Some(joined);
        }
        Ok(None)
    }

    /// Waits until `account`'s own view no longer lists `space`, so a
    /// post-removal probe runs after the removal landed instead of racing
    /// its propagation.
    async fn wait_not_member(
        &self,
        exec: &Arc<Exec>,
        space: &str,
        account: &str,
    ) -> Result<(), String> {
        let deadline = tokio::time::Instant::now() + Duration::from_secs(30);
        loop {
            if self
                .online_device(exec, account, None, Duration::ZERO)
                .await
                .is_some()
                && self.current_space_of(exec, account, space).await.is_none()
            {
                return Ok(());
            }
            if tokio::time::Instant::now() >= deadline {
                return Err("removal_not_observed".to_owned());
            }
            tokio::time::sleep(Duration::from_secs(1)).await;
        }
    }

    async fn removal_sentinel(
        &self,
        exec: &Arc<Exec>,
        action: &LifeAction,
    ) -> Result<Option<String>, String> {
        let account = {
            let ledger = self.lock();
            ledger
                .removals
                .iter()
                .rev()
                .find(|removal| removal.space == action.space)
                .map(|removal| removal.account.clone())
        };
        if let Some(account) = account {
            self.wait_not_member(exec, &action.space, &account).await?;
        }
        let (space_id, channel_id) = self.channel(exec, &action.space, action.group, 0)?;
        let done = self
            .act(
                exec,
                "life_removal_sentinel",
                &action.id,
                &action.actor,
                action.device.as_deref(),
                "bloat_send",
                json!({ "spaceId": space_id, "channelId": channel_id, "text": action.text }),
                exec.command_timeout(),
                Retry::Safe,
            )
            .await?;
        let nonce_value = nonce::item_of(&action.text).unwrap_or_else(|| action_nonce(action));
        self.register_item(
            exec,
            if action.group { "group" } else { "space" },
            &nonce_value,
            &action.actor,
            None,
            Some(&action.space),
            Some(&channel_id),
            &action.text,
            &[],
            done.answer.started_ms,
            done.answer.finished_ms,
            false,
        );
        self.record_message(MessageRecord {
            nonce: nonce_value.clone(),
            kind: if action.group { "group" } else { "space" }.to_owned(),
            from: action.actor.clone(),
            space: Some(action.space.clone()),
            channel: Some(channel_id),
            sent_at: done.answer.started_ms,
            readers: self.readers(Some(&action.space), &action.actor),
            text: action.text.clone(),
            outcome: "ok".to_owned(),
            ..MessageRecord::default()
        });
        let removal = {
            let mut ledger = self.lock();
            ledger
                .removals
                .iter_mut()
                .rev()
                .find(|removal| removal.space == action.space && removal.sentinel_nonce.is_none())
                .map(|removal| {
                    removal.sentinel_nonce = Some(nonce_value.clone());
                    removal.sentinel_at = Some(done.answer.started_ms);
                    removal.account.clone()
                })
        };
        if let Some(account) = removal {
            tokio::time::sleep(Duration::from_secs(self.config.life.removal_grace_s.max(1))).await;
            let seen = self
                .seen_on_space(exec, &account, &action.space, action.group, &nonce_value)
                .await?;
            if let Some(removal) = self
                .lock()
                .removals
                .iter_mut()
                .find(|removal| removal.sentinel_nonce.as_deref() == Some(nonce_value.as_str()))
            {
                removal.sentinel_visible = Some(!seen.is_empty());
            }
        }
        Ok(None)
    }

    async fn seen_on_space(
        &self,
        exec: &Arc<Exec>,
        account: &str,
        space: &str,
        group: bool,
        nonce_value: &str,
    ) -> Result<Vec<String>, String> {
        let (space_id, channel_id) = self.channel(exec, space, group, 0)?;
        let devices: Vec<String> = self.lock().device_set(account).into_iter().collect();
        let mut seen = Vec::new();
        for device in devices {
            if let Ok(found) = self
                .call(
                    exec,
                    &device,
                    "space_find",
                    json!({ "spaceId": space_id, "channelId": channel_id, "nonce": nonce_value }),
                    exec.command_timeout(),
                )
                .await
                && found["content"]["kind"] == "available"
            {
                seen.push(device);
            }
        }
        Ok(seen)
    }

    async fn block(&self, exec: &Arc<Exec>, action: &LifeAction) -> Result<Option<String>, String> {
        let Some(peer) = self.real(exec, &action.peer) else {
            return Err("account_missing".to_owned());
        };
        let blocked = self
            .act(
                exec,
                "life_block",
                &action.id,
                &action.actor,
                action.device.as_deref(),
                "block",
                json!({ "peer": peer }),
                exec.command_timeout(),
                Retry::Always,
            )
            .await?;
        let mut ledger = self.lock();
        ledger.block(&action.actor, &action.peer);
        ledger.blocks.push(BlockRecord {
            id: action.id.clone(),
            blocker: action.actor.clone(),
            blocked: action.peer.clone(),
            device: Some(blocked.device),
            blocked_at: Some(now_ms()),
            probe_nonce: action.note.clone(),
            ..BlockRecord::default()
        });
        Ok(None)
    }

    async fn block_probe(
        &self,
        exec: &Arc<Exec>,
        action: &LifeAction,
    ) -> Result<Option<String>, String> {
        let Some(peer) = self.real(exec, &action.peer) else {
            return Err("account_missing".to_owned());
        };
        let sent = self
            .act(
                exec,
                "life_block_probe",
                &action.id,
                &action.actor,
                None,
                "send_dm",
                json!({ "peer": peer, "text": action.text }),
                exec.command_timeout(),
                Retry::Optional,
            )
            .await;
        let outcome = match &sent {
            Ok(_) => "sent".to_owned(),
            Err(error) if error == "bot_offline" || error == "timeout" => {
                return Err(error.clone());
            }
            Err(error) => format!("refused: {error}"),
        };
        if let Some(block) = self
            .lock()
            .blocks
            .iter_mut()
            .rev()
            .find(|block| block.blocker == action.peer && block.blocked == action.actor)
        {
            block.probe_at = Some(now_ms());
            block.probe_outcome = outcome.clone();
        }
        if sent.is_ok() {
            self.register_item(
                exec,
                "dm",
                &action.note,
                &action.actor,
                Some(&action.peer),
                None,
                None,
                &action.text,
                &[],
                now_ms(),
                now_ms(),
                true,
            );
        }
        Ok(None)
    }

    async fn blocker_lists_request(
        &self,
        exec: &Arc<Exec>,
        blocker: &str,
        requester: &str,
        device: &Option<String>,
    ) -> Option<bool> {
        let requester_id = self.real(exec, requester)?;
        let current = device.clone().or_else(|| {
            self.lock()
                .blocks
                .iter()
                .rev()
                .find(|block| block.blocker == blocker && block.blocked == requester)
                .and_then(|block| block.device.clone())
        });
        let deadline = tokio::time::Instant::now()
            + Duration::from_secs(block_observation_s(self.config.timeouts.request_arrival_s));
        loop {
            let device = if let Some(device) = &current {
                Some(device.clone())
            } else {
                self.online_device(exec, blocker, None, Duration::from_secs(5))
                    .await
            };
            if let Some(device) = device
                && let Ok(contacts) = self
                    .call(exec, &device, "contacts", json!({}), exec.command_timeout())
                    .await
            {
                let listed = oracle::contact_lists_request(
                    contacts["contacts"].as_array().map_or(&[], Vec::as_slice),
                    &requester_id,
                );
                if listed || tokio::time::Instant::now() >= deadline {
                    return Some(listed);
                }
            }
            if tokio::time::Instant::now() >= deadline {
                return None;
            }
            tokio::time::sleep(Duration::from_secs(1)).await;
        }
    }

    async fn blocked_friend_request(
        &self,
        exec: &Arc<Exec>,
        action: &LifeAction,
    ) -> Result<Option<String>, String> {
        let Some(target) = self.real(exec, &action.peer) else {
            return Err("account_missing".to_owned());
        };
        let code_device = self
            .lock()
            .blocks
            .iter()
            .rev()
            .find(|block| block.blocker == action.peer && block.blocked == action.actor)
            .and_then(|block| block.device.clone());
        let code = self
            .act(
                exec,
                "life_blocked_code",
                &action.id,
                &action.peer,
                code_device.as_deref(),
                "friend_code",
                json!({ "kind": "permanent" }),
                exec.command_timeout(),
                Retry::Always,
            )
            .await?
            .answer
            .result["code"]
            .as_str()
            .ok_or("friend_code_missing")?
            .to_owned();
        let display = self
            .account(&action.actor)
            .map(|account| account.display_name.clone())
            .unwrap_or_default();
        let requested = self
            .act(
                exec,
                "life_blocked_request",
                &action.id,
                &action.actor,
                None,
                "request_friend",
                json!({
                    "kind": "permanent",
                    "code": code,
                    "displayName": display,
                    "expectedAccountId": target,
                }),
                exec.command_timeout(),
                Retry::Optional,
            )
            .await
            .map(|_| ());

        let refused = if blocked_request_sent(requested)? {
            // The request is kept, pending, even though the blocker does
            // not list it while the block stands. The plan accepts it
            // after the unblock.
            self.lock().pending.insert(
                ledger::pending_key(&action.actor, &action.peer),
                PendingRecord {
                    requester: action.actor.clone(),
                    target: action.peer.clone(),
                    method: "permanent".to_owned(),
                    requested_at: now_ms(),
                    message_nonce: None,
                    ignored: false,
                },
            );

            !self
                .blocker_lists_request(exec, &action.peer, &action.actor, &code_device)
                .await
                .ok_or("contacts_unreadable")?
        } else {
            true
        };
        if let Some(block) = self
            .lock()
            .blocks
            .iter_mut()
            .rev()
            .find(|block| block.blocker == action.peer && block.blocked == action.actor)
        {
            block.friend_request_refused = Some(refused);
        }
        Ok(None)
    }

    async fn unblock(
        &self,
        exec: &Arc<Exec>,
        action: &LifeAction,
    ) -> Result<Option<String>, String> {
        let Some(peer) = self.real(exec, &action.peer) else {
            return Err("account_missing".to_owned());
        };
        let device = action.device.clone().or_else(|| {
            self.lock()
                .blocks
                .iter()
                .rev()
                .find(|block| block.blocker == action.actor && block.blocked == action.peer)
                .and_then(|block| block.device.clone())
        });
        self.act(
            exec,
            "life_unblock",
            &action.id,
            &action.actor,
            device.as_deref(),
            "unblock",
            json!({ "peer": peer }),
            exec.command_timeout(),
            Retry::Always,
        )
        .await?;
        let mut ledger = self.lock();
        ledger.unblock(&action.actor, &action.peer);
        if let Some(block) = ledger
            .blocks
            .iter_mut()
            .rev()
            .find(|block| block.blocker == action.actor && block.blocked == action.peer)
        {
            block.unblocked_at = Some(now_ms());
        }
        Ok(None)
    }

    async fn remove_friend(
        &self,
        exec: &Arc<Exec>,
        action: &LifeAction,
    ) -> Result<Option<String>, String> {
        // Plans assume successful setup. Only the ledger knows which
        // requests were actually accepted. A refusal after this is real.
        self.lock().require_friend(&action.actor, &action.peer)?;
        let Some(peer) = self.real(exec, &action.peer) else {
            return Err("account_missing".to_owned());
        };
        self.act(
            exec,
            "life_unfriend",
            &action.id,
            &action.actor,
            None,
            "unfriend",
            json!({ "peer": peer }),
            exec.command_timeout(),
            Retry::Always,
        )
        .await?;
        self.lock().remove_friend(&action.actor, &action.peer);
        Ok(None)
    }

    async fn remove_member(
        &self,
        exec: &Arc<Exec>,
        action: &LifeAction,
    ) -> Result<Option<String>, String> {
        let (space_id, _) = self.channel(exec, &action.space, action.group, 0)?;
        if !self.lock().member(&action.space, &action.peer) {
            return Err("not_member".to_owned());
        }
        let Some(target) = self.real(exec, &action.peer) else {
            return Err("account_missing".to_owned());
        };
        let cmd = if action.kind == "ban" {
            "spam_ban"
        } else {
            "kick"
        };
        self.act(
            exec,
            if action.kind == "ban" {
                "life_ban"
            } else {
                "life_kick"
            },
            &action.id,
            &action.actor,
            action.device.as_deref(),
            cmd,
            json!({ "spaceId": space_id, "accountId": target }),
            exec.command_timeout(),
            Retry::Always,
        )
        .await?;
        let at = now_ms();
        let mut ledger = self.lock();
        if let Some(space) = ledger.spaces.get_mut(&action.space)
            && let Some(member) = space.members.get_mut(&action.peer)
        {
            member.removed_at = Some(at);
            member.removal_kind = Some(action.kind.clone());
        }
        // A role belongs to the membership it was assigned in: a removed member
        // comes back without it (2026-12-05: a00, promoted in s6, kicked and
        // rejoined, was still expected to hold its role).
        if let Some(roles) = ledger.roles.get_mut(&action.space) {
            roles.remove(&action.peer);
        }
        ledger.removals.push(RemovalRecord {
            id: action.id.clone(),
            space: action.space.clone(),
            account: action.peer.clone(),
            kind: action.kind.clone(),
            at: Some(at),
            ..RemovalRecord::default()
        });
        Ok(None)
    }

    async fn unban(&self, exec: &Arc<Exec>, action: &LifeAction) -> Result<Option<String>, String> {
        let (space_id, _) = self.channel(exec, &action.space, false, 0)?;
        let Some(target) = self.real(exec, &action.peer) else {
            return Err("account_missing".to_owned());
        };
        self.act(
            exec,
            "life_unban",
            &action.id,
            &action.actor,
            action.device.as_deref(),
            "unban",
            json!({ "spaceId": space_id, "accountId": target }),
            exec.command_timeout(),
            Retry::Always,
        )
        .await?;
        if let Some(removal) = self.lock().removals.iter_mut().rev().find(|removal| {
            removal.space == action.space && removal.account == action.peer && removal.kind == "ban"
        }) {
            removal.unbanned_at = Some(now_ms());
        }
        Ok(None)
    }

    async fn banned_old_link(
        &self,
        exec: &Arc<Exec>,
        action: &LifeAction,
    ) -> Result<Option<String>, String> {
        // The old link is only evidence against the ban once the ban has
        // reached the banned account; attempting it microseconds after the
        // ban command races the removal.
        self.wait_not_member(exec, &action.space, &action.actor)
            .await?;
        let (link, space_id) = {
            let ledger = self.lock();
            let link = ledger
                .links
                .values()
                .rev()
                .find(|link| {
                    link.space == action.space
                        && (link.used_by.as_deref() == Some(action.actor.as_str())
                            || link.peer == action.actor)
                })
                .cloned();
            let space_id = ledger
                .spaces
                .get(&action.space)
                .and_then(|space| space.space_id.clone());
            (link, space_id)
        };
        let (Some(link), Some(space_id)) = (link, space_id) else {
            return Err("no old link".to_owned());
        };
        let Some(link_text) = link.link_text.clone() else {
            return Err("old link text missing".to_owned());
        };
        let device = self
            .online_device(exec, &action.actor, None, Duration::from_secs(30))
            .await
            .ok_or("bot_offline")?;
        let tried = if link.kind == "join_link" {
            self.act(
                exec,
                "life_old_link",
                &action.id,
                &action.actor,
                Some(&device),
                "redeem_join_link",
                json!({
                    "linkText": link_text,
                    "spaceId": space_id,
                    "displayName": self.account(&action.actor).map(|account| account.display_name.clone()).unwrap_or_default(),
                    "joinHistory": "all",
                }),
                exec.command_timeout(),
                Retry::Always,
            )
            .await
        } else {
            self.act(
                exec,
                "life_old_link",
                &action.id,
                &action.actor,
                Some(&device),
                "redeem_invite",
                json!({
                    "linkText": link_text,
                    "spaceId": space_id,
                    "joinHistory": "all",
                }),
                exec.command_timeout(),
                Retry::Always,
            )
            .await
        };
        let joined = match &tried {
            Ok(done) if link.kind == "join_link" => done.answer.result["outcome"] == "joined",
            Ok(_) => invite_redeemed(&tried),
            Err(_) => false,
        };
        if let Some(removal) = self.lock().removals.iter_mut().rev().find(|removal| {
            removal.space == action.space
                && removal.account == action.actor
                && removal.kind == "ban"
        }) {
            removal.old_link_nonce = Some(link.message_nonce);
            removal.old_link_attempted_at = Some(now_ms());
            removal.old_link_joined = Some(joined);
        }
        Ok(None)
    }

    async fn role_change(
        &self,
        exec: &Arc<Exec>,
        action: &LifeAction,
    ) -> Result<Option<String>, String> {
        let (space_id, _) = self.channel(exec, &action.space, action.group, 0)?;
        let Some(target) = self.real(exec, &action.peer) else {
            return Err("account_missing".to_owned());
        };
        if action.group {
            self.act(
                exec,
                "life_group_role",
                &action.id,
                &action.actor,
                action.device.as_deref(),
                "group_action",
                json!({
                    "groupId": space_id,
                    "action": if action.kind == "promote" { "appoint_admin" } else { "remove_admin" },
                    "accountId": target,
                }),
                exec.command_timeout(),
                Retry::Always,
            )
            .await?;
            let mut ledger = self.lock();
            let roles = ledger.roles.entry(action.space.clone()).or_default();
            if action.kind == "promote" {
                roles.insert(
                    action.peer.clone(),
                    ("admin".to_owned(), group_admin_role().to_owned()),
                );
            } else {
                roles.remove(&action.peer);
            }
            return Ok(None);
        }
        let existing = self
            .lock()
            .roles
            .get(&action.space)
            .and_then(|roles| roles.values().find(|(name, _)| name == &action.role))
            .map(|(_, id)| id.clone());
        let role_id = if let Some(role_id) = existing {
            role_id
        } else {
            let defined = self
                .act(
                    exec,
                    "life_define_role",
                    &action.id,
                    &action.actor,
                    action.device.as_deref(),
                    "define_role",
                    json!({
                        "spaceId": space_id,
                        "name": action.role,
                        "permissions": ["invite", "kick"],
                    }),
                    exec.command_timeout(),
                    Retry::Never,
                )
                .await?;
            defined.answer.result["roleId"]
                .as_str()
                .unwrap_or_default()
                .to_owned()
        };
        if role_id.is_empty() {
            return Err("role id missing".to_owned());
        }
        if action.kind == "promote" {
            self.act(
                exec,
                "life_assign_role",
                &action.id,
                &action.actor,
                action.device.as_deref(),
                "assign_role",
                json!({ "spaceId": space_id, "roleId": role_id, "accountId": target }),
                exec.command_timeout(),
                Retry::Always,
            )
            .await?;
            self.lock()
                .roles
                .entry(action.space.clone())
                .or_default()
                .insert(action.peer.clone(), (action.role.clone(), role_id));
        } else {
            let recorded = self
                .lock()
                .roles
                .get(&action.space)
                .and_then(|roles| roles.get(&action.peer))
                .and_then(|(_, id)| (!id.is_empty()).then(|| id.clone()))
                .unwrap_or_else(|| role_id.clone());
            self.act(
                exec,
                "life_unassign_role",
                &action.id,
                &action.actor,
                action.device.as_deref(),
                "unassign_role",
                json!({ "spaceId": space_id, "roleId": recorded, "accountId": target }),
                exec.command_timeout(),
                Retry::Always,
            )
            .await?;
            if let Some(roles) = self.lock().roles.get_mut(&action.space) {
                roles.remove(&action.peer);
            }
        }
        Ok(None)
    }

    async fn device_churn(
        &self,
        exec: &Arc<Exec>,
        action: &LifeAction,
    ) -> Result<Option<String>, String> {
        let Some(device) = action.device.clone() else {
            return Err("device_missing".to_owned());
        };
        let mut record = main_ledger::ChurnRecord {
            device: device.clone(),
            mode: if action.kind == "device_restart" {
                "kill"
            } else {
                "quit"
            }
            .to_owned(),
            planned_at_ms: action.at_ms,
            ..main_ledger::ChurnRecord::default()
        };
        if !exec.take_down(&mut record).await {
            main_ledger::lock(&exec.ledger).churn.push(record);
            return Err("device_not_online".to_owned());
        }
        tokio::time::sleep(Duration::from_millis(action.down_ms.max(1_000))).await;
        exec.bring_up(&mut record).await;
        main_ledger::lock(&exec.ledger).churn.push(record);
        Ok(None)
    }

    async fn pair_device(
        &self,
        exec: &Arc<Exec>,
        action: &LifeAction,
    ) -> Result<Option<String>, String> {
        let Some(device) = action.device.clone() else {
            return Err("device_missing".to_owned());
        };
        let Some(account) = self.account(&action.actor).cloned() else {
            return Err("account_missing".to_owned());
        };
        let Some(primary) = account.devices.first().cloned() else {
            return Err("primary_missing".to_owned());
        };
        let real = self.real(exec, &action.actor);
        let before = self.active_device_ids(exec, &primary).await;
        exec.pair(&account, &primary, &device, real.as_deref())
            .await;
        let paired = main_ledger::lock(&exec.ledger)
            .devices
            .get(&device)
            .is_some_and(|record| record.device_id.is_some());
        if paired {
            let mut ledger = self.lock();
            ledger
                .devices
                .entry(action.actor.clone())
                .or_default()
                .insert(device.clone());
            ledger.device_accounts.insert(device, action.actor.clone());
            Ok(None)
        } else {
            // A pairing can register a device before it gives up on catch-up.
            // The account then lists an active id no planned device owns;
            // that id is not an expected device, so the verifier must not
            // read it as one.
            let after = self.active_device_ids(exec, &primary).await;
            let mut ledger = self.lock();
            ledger
                .ignored_device_ids
                .extend(after.difference(&before).cloned());
            Err("pairing_did_not_finish".to_owned())
        }
    }

    async fn active_device_ids(&self, exec: &Arc<Exec>, device: &str) -> BTreeSet<String> {
        self.call(exec, device, "info", json!({}), exec.command_timeout())
            .await
            .ok()
            .and_then(|info| {
                info["devices"].as_array().map(|items| {
                    items
                        .iter()
                        .filter(|item| item["status"] == "active")
                        .filter_map(|item| item["deviceId"].as_str().map(str::to_owned))
                        .collect()
                })
            })
            .unwrap_or_default()
    }

    async fn remove_device(
        &self,
        exec: &Arc<Exec>,
        action: &LifeAction,
    ) -> Result<Option<String>, String> {
        let Some(device) = action.device.clone() else {
            return Err("device_missing".to_owned());
        };
        let Some(primary) = self
            .account(&action.actor)
            .and_then(|account| account.devices.first().cloned())
        else {
            return Err("primary_missing".to_owned());
        };
        let target = main_ledger::lock(&exec.ledger)
            .devices
            .get(&device)
            .and_then(|record| record.device_id.clone());
        let Some(target) = target else {
            return Err("device_not_paired".to_owned());
        };
        let info = self
            .call(exec, &primary, "info", json!({}), exec.command_timeout())
            .await?;
        let generation = info["devices"]
            .as_array()
            .into_iter()
            .flatten()
            .find(|entry| entry["deviceId"] == target.as_str())
            .and_then(|entry| entry["deviceGeneration"].as_u64())
            .unwrap_or(1);
        self.act(
            exec,
            "life_remove_device",
            &action.id,
            &action.actor,
            Some(&primary),
            "remove_devices",
            json!({ "devices": [{ "deviceId": target, "deviceGeneration": generation }] }),
            exec.command_timeout(),
            Retry::Always,
        )
        .await?;
        {
            let mut ledger = self.lock();
            ledger
                .devices
                .entry(action.actor.clone())
                .or_default()
                .remove(&device);
            ledger.removed_devices.insert(device.clone());
        }
        // The main plan stops sending from it at once, not at the end check.
        main_ledger::lock(&exec.ledger)
            .life_removed_devices
            .insert(device);
        Ok(None)
    }

    /// One oracle checkpoint during the activity window.
    async fn checkpoint(&self, exec: &Arc<Exec>) {
        let at = now_ms();
        let mut findings = Vec::new();
        let mut checks = 0;
        let blocks = self.lock().blocks.clone();
        for block in blocks.iter().rev().take(4) {
            let observation = self.observe_block(exec, block).await;
            checks += 1;
            findings.extend(oracle::check_block(block, &observation));
        }
        let spaces = self.judged_spaces();
        for space in spaces.iter().take(2) {
            let expectation = self.membership_expectation(space);
            for device in self.sample_member_devices(exec, space, 2).await {
                let observation = self.observe_membership(exec, &device, space).await;
                checks += 1;
                findings.extend(oracle::check_membership(&expectation, &observation));
            }
        }
        let removals = self.lock().removals.clone();
        for removal in removals.iter().rev().take(2) {
            if removal.sentinel_visible.is_some() || removal.sentinel_nonce.is_none() {
                continue;
            }
            let observation = self.observe_removal(exec, removal).await;
            checks += 1;
            findings.extend(oracle::check_removal(removal, &observation));
        }
        let recent: Vec<MessageRecord> = {
            let ledger = self.lock();
            ledger.messages.iter().rev().take(4).cloned().collect()
        };
        let seen = Self::seen_snapshot(exec);
        for message in recent {
            checks += 1;
            if let Some(finding) = self.observe_message(exec, &seen, &message, true).await {
                findings.push(finding);
            }
        }
        self.lock().checkpoints.push(CheckpointRecord {
            at,
            checks,
            findings,
        });
    }

    /// The end check: the whole expected ledger against the bots, retried
    /// while what remains is only late sync.
    pub async fn end_check(self: &Arc<Self>, exec: &Arc<Exec>) {
        self.sync_expectations(exec);
        let deadline = tokio::time::Instant::now()
            + Duration::from_secs(self.config.life.converge_bound_s.max(5));
        loop {
            let findings = self.collect_end_findings(exec).await;
            let only_late = findings.iter().all(|finding| transient(&finding.category));
            if findings.is_empty() || !only_late || tokio::time::Instant::now() >= deadline {
                self.lock().findings.extend(findings);
                return;
            }
            tokio::time::sleep(Duration::from_secs(5)).await;
        }
    }

    async fn collect_end_findings(self: &Arc<Self>, exec: &Arc<Exec>) -> Vec<Finding> {
        let mut findings = Vec::new();
        {
            let ledger = self.lock();
            for account in &self.base.accounts {
                if !ledger.account_ids.contains_key(&account.id) {
                    findings.push(hard(
                        "life_account_not_ready",
                        None,
                        Some(&account.id),
                        None,
                        format!(
                            "account {} never became ready; the life loop could not run on it",
                            account.id
                        ),
                    ));
                }
            }
        }
        let blocks = self.lock().blocks.clone();
        for block in &blocks {
            let observation = self.observe_block(exec, block).await;
            findings.extend(oracle::check_block(block, &observation));
        }
        let removals = self.lock().removals.clone();
        for removal in &removals {
            let observation = self.observe_removal(exec, removal).await;
            findings.extend(oracle::check_removal(removal, &observation));
        }
        let joins = self.lock().joins.clone();
        for join in &joins {
            let expected_space = {
                let ledger = self.lock();
                ledger
                    .spaces
                    .get(&join.space)
                    .and_then(|space| space.space_id.clone())
                    .or_else(|| {
                        ledger
                            .groups
                            .get(&join.space)
                            .and_then(|group| group.group_id.clone())
                    })
            };
            let actual_space = self
                .current_space_of(exec, &join.account, &join.space)
                .await;
            let observation = LinkJoinObservation {
                link_found: join.link_found,
                no_link: join
                    .error
                    .as_deref()
                    .is_some_and(|error| error.contains("no planned link")),
                joined: join.joined_at.is_some(),
                expect_joined: join.expected_join,
                actual_space,
                pre_join_nonce: join.pre_join_nonce.clone(),
                pre_join_visible: join.pre_join_visible,
                expected_history: join.history.clone(),
            };
            // A join the app refused because the device had no network (a link
            // flap or outage of the intensive run) is the network's, not the
            // product's: reported, soft.
            let offline = join.outcome.contains("network_unavailable")
                || join
                    .error
                    .as_deref()
                    .is_some_and(|error| error.contains("network_unavailable"));
            findings.extend(
                oracle::check_link_join(
                    &join.account,
                    &join.space,
                    expected_space.as_deref(),
                    &observation,
                )
                .into_iter()
                .map(|mut finding| {
                    if offline {
                        finding.hard = false;
                        finding.category = "life_link_join_offline".to_owned();
                    }
                    finding
                }),
            );
        }
        let spaces = self.judged_spaces();
        for space in &spaces {
            let expectation = self.membership_expectation(space);
            for device in self.sample_member_devices(exec, space, 4).await {
                let observation = self.observe_membership(exec, &device, space).await;
                findings.extend(oracle::check_membership(&expectation, &observation));
            }
        }
        let groups: Vec<String> = self.lock().groups.keys().cloned().collect();
        for group in &groups {
            let expectation = self.membership_expectation(group);
            for device in self.sample_member_devices(exec, group, 3).await {
                let observation = self.observe_membership(exec, &device, group).await;
                findings.extend(oracle::check_membership(&expectation, &observation));
            }
        }
        let messages = self.lock().messages.clone();
        let seen = Arc::new(Self::seen_snapshot(exec));
        let slots = Arc::new(tokio::sync::Semaphore::new(8));
        let mut tasks = tokio::task::JoinSet::new();
        for message in messages {
            if message.outcome != "ok" {
                continue;
            }
            let life = Arc::clone(self);
            let exec = Arc::clone(exec);
            let seen = Arc::clone(&seen);
            let slots = Arc::clone(&slots);
            tasks.spawn(async move {
                let _permit = slots.acquire_owned().await.ok()?;
                life.observe_message(&exec, &seen, &message, false).await
            });
        }
        while let Some(joined) = tasks.join_next().await {
            if let Ok(Some(finding)) = joined {
                findings.push(finding);
            }
        }
        let voice = self.lock().voice.clone();
        for session in voice
            .iter()
            .filter(|session| session.joined && !session.left)
        {
            findings.push(hard(
                "life_voice_stuck",
                session.device.as_deref(),
                Some(&session.account),
                Some(&session.id),
                format!(
                    "{} stayed in {} voice from {} without a leave by the end",
                    session.account,
                    session.space,
                    session.join_at.unwrap_or_default()
                ),
            ));
        }
        findings
    }

    /// The Spaces life created itself: only those have a life-owned view of
    /// members, roles and channels to judge.
    fn judged_spaces(&self) -> Vec<String> {
        self.lock()
            .spaces
            .iter()
            .filter(|(_, space)| !space.seeded)
            .map(|(id, _)| id.clone())
            .collect()
    }

    fn membership_expectation(&self, space: &str) -> MembershipExpectation {
        let ledger = self.lock();
        let plan_members = ledger.members(space);
        let members: BTreeSet<String> = plan_members
            .iter()
            .filter_map(|account| ledger.account_ids.get(account).cloned())
            .collect();
        let roles = ledger
            .roles
            .get(space)
            .map(|roles| {
                roles
                    .iter()
                    .filter(|(account, _)| plan_members.contains(*account))
                    .filter_map(|(account, (_, id))| {
                        Some((ledger.account_ids.get(account)?.clone(), id.clone()))
                    })
                    .collect()
            })
            .unwrap_or_default();
        let channels = if let Some(space) = ledger.spaces.get(space) {
            space
                .channels
                .iter()
                .map(|(_, id)| id.clone())
                .chain(space.voice_channels.iter().map(|(_, id)| id.clone()))
                .collect()
        } else if let Some(group) = ledger.groups.get(space) {
            group
                .text_channel_id
                .iter()
                .chain(group.voice_channel_id.iter())
                .cloned()
                .collect()
        } else {
            BTreeSet::new()
        };
        MembershipExpectation {
            space: space.to_owned(),
            members,
            roles,
            channels,
            known: ledger.account_ids.values().cloned().collect(),
        }
    }

    async fn sample_member_devices(
        &self,
        exec: &Arc<Exec>,
        space: &str,
        count: usize,
    ) -> Vec<String> {
        let accounts = self.lock().members(space);
        let mut devices = Vec::new();
        for account in accounts {
            if let Some(device) = self
                .online_device(exec, &account, None, Duration::from_secs(5))
                .await
            {
                devices.push(device);
                if devices.len() >= count {
                    break;
                }
            }
        }
        devices
    }

    async fn observe_membership(
        &self,
        exec: &Arc<Exec>,
        device: &str,
        space: &str,
    ) -> MembershipObservation {
        let account = self.account_of(device);
        let known: BTreeSet<String> = self.lock().account_ids.values().cloned().collect();
        let mut observation = MembershipObservation {
            device: device.to_owned(),
            account: account.clone(),
            ..MembershipObservation::default()
        };
        let group = self.lock().groups.contains_key(space);
        if group {
            let group_id = self
                .lock()
                .groups
                .get(space)
                .and_then(|group| group.group_id.clone());
            let Some(group_id) = group_id else {
                return observation;
            };
            let list = self
                .call(exec, device, "groups", json!({}), exec.command_timeout())
                .await
                .unwrap_or(Value::Null);
            observation.listed = list["groups"]
                .as_array()
                .or_else(|| list.as_array())
                .into_iter()
                .flatten()
                .any(|entry| {
                    if entry["groupId"] == group_id.as_str() {
                        if let Some(id) = entry["textChannelId"].as_str() {
                            observation.channels.insert(id.to_owned());
                        }
                        if let Some(id) = entry["voiceChannelId"].as_str() {
                            observation.channels.insert(id.to_owned());
                        }
                        true
                    } else {
                        false
                    }
                });
            if let Ok(members) = self
                .call(
                    exec,
                    device,
                    "group_members",
                    json!({ "groupId": group_id }),
                    exec.command_timeout(),
                )
                .await
            {
                for member in members["members"].as_array().into_iter().flatten() {
                    if let Some(id) = member["accountId"].as_str() {
                        if !known.contains(id) {
                            observation.outside_members.insert(id.to_owned());
                            continue;
                        }
                        observation.members.insert(id.to_owned());
                        if member["isAdmin"] == true {
                            observation.roles.insert(id.to_owned(), "admin".to_owned());
                        }
                    }
                }
            }
            self.record_outside_members(&observation);
            observation
        } else {
            let space_id = self
                .lock()
                .spaces
                .get(space)
                .and_then(|space| space.space_id.clone());
            let Some(space_id) = space_id else {
                return observation;
            };
            let list = self
                .call(exec, device, "spaces", json!({}), exec.command_timeout())
                .await
                .unwrap_or(Value::Null);
            observation.listed = list["spaces"]
                .as_array()
                .into_iter()
                .flatten()
                .any(|entry| entry["spaceId"] == space_id.as_str() && entry["isMember"] == true);
            if let Ok(members) = self
                .call(
                    exec,
                    device,
                    "members",
                    json!({ "spaceId": space_id }),
                    exec.command_timeout(),
                )
                .await
            {
                for member in members["members"].as_array().into_iter().flatten() {
                    if let Some(id) = member["accountId"].as_str() {
                        if !known.contains(id) {
                            observation.outside_members.insert(id.to_owned());
                            continue;
                        }
                        observation.members.insert(id.to_owned());
                        if let Some(role) =
                            member["roleIds"].as_array().and_then(|roles| roles.first())
                            && let Some(role) = role.as_str()
                        {
                            observation.roles.insert(id.to_owned(), role.to_owned());
                        }
                    }
                }
            }
            if let Ok(channels) = self
                .call(
                    exec,
                    device,
                    "space_channels",
                    json!({ "spaceId": space_id }),
                    exec.command_timeout(),
                )
                .await
            {
                for channel in channels["channels"].as_array().into_iter().flatten() {
                    if let Some(id) = channel["channelId"].as_str() {
                        observation.channels.insert(id.to_owned());
                    }
                }
            }
            self.record_outside_members(&observation);
            observation
        }
    }

    fn record_outside_members(&self, observation: &MembershipObservation) {
        if !observation.outside_members.is_empty() {
            self.lock()
                .outside_members
                .extend(observation.outside_members.iter().cloned());
        }
    }

    async fn observe_block(&self, exec: &Arc<Exec>, block: &BlockRecord) -> BlockObservation {
        let mut observation = BlockObservation::default();
        let probe_devices = self.lock().device_set(&block.blocker);
        if let Some(peer) = self.real(exec, &block.blocked) {
            for device in probe_devices {
                if let Ok(found) = self
                    .call(
                        exec,
                        &device,
                        "dm_find",
                        json!({ "peer": peer, "nonce": block.probe_nonce }),
                        exec.command_timeout(),
                    )
                    .await
                    && found["text"].is_string()
                {
                    observation.probe_seen.push(device);
                }
            }
        }
        observation.friend_request_refused = block.friend_request_refused;
        if let Some(nonce_value) = &block.after_unblock_nonce
            && let Some(peer) = self.real(exec, &block.blocked)
        {
            observation.after_unblock_expected =
                self.lock().device_set(&block.blocker).into_iter().collect();
            for device in &observation.after_unblock_expected {
                if let Ok(found) = self
                    .call(
                        exec,
                        device,
                        "dm_find",
                        json!({ "peer": peer, "nonce": nonce_value }),
                        exec.command_timeout(),
                    )
                    .await
                    && found["text"].is_string()
                {
                    observation.after_unblock_seen.push(device.clone());
                }
            }
        }
        observation
    }

    async fn observe_removal(
        &self,
        exec: &Arc<Exec>,
        removal: &RemovalRecord,
    ) -> RemovalObservation {
        let mut observation = RemovalObservation {
            old_link_joined: removal.old_link_joined,
            new_joined: removal.new_joined,
            new_expected: removal.new_link_nonce.is_some() && removal.kind == "ban",
            ..RemovalObservation::default()
        };
        match removal.sentinel_visible {
            Some(true) => observation.sentinel_seen.push(removal.account.clone()),
            Some(false) => {}
            None => {
                if let Some(nonce_value) = &removal.sentinel_nonce
                    && let Ok(seen) = self
                        .seen_on_space(exec, &removal.account, &removal.space, false, nonce_value)
                        .await
                {
                    observation.sentinel_seen = seen;
                }
            }
        }
        observation
    }

    async fn current_space_of(
        &self,
        exec: &Arc<Exec>,
        account: &str,
        space: &str,
    ) -> Option<String> {
        let device = self
            .online_device(exec, account, None, Duration::from_secs(10))
            .await?;
        let group = self.lock().groups.contains_key(space);
        let (command, key) = if group {
            ("groups", "groupId")
        } else {
            ("spaces", "spaceId")
        };
        let list = self
            .call(exec, &device, command, json!({}), exec.command_timeout())
            .await
            .ok()?;
        let wanted = if group {
            self.lock()
                .groups
                .get(space)
                .and_then(|group| group.group_id.clone())?
        } else {
            self.lock()
                .spaces
                .get(space)
                .and_then(|space| space.space_id.clone())?
        };
        list[if group { "groups" } else { "spaces" }]
            .as_array()
            .or_else(|| list.as_array())
            .into_iter()
            .flatten()
            .find(|entry| entry[key] == wanted.as_str())
            .map(|entry| entry[key].as_str().unwrap_or_default().to_owned())
    }

    /// Checks one message: expected readers show it, nobody else does. With
    /// `sample`, only one reader device and no leak query (a checkpoint).
    async fn observe_message(
        &self,
        exec: &Arc<Exec>,
        seen: &BTreeMap<(String, String), u64>,
        message: &MessageRecord,
        sample: bool,
    ) -> Option<crate::orch::verify::Finding> {
        let sender = message.from.clone();
        for (account, devices) in &message.readers {
            // A member who left or was removed no longer holds the chat in
            // its own view; the removal checks cover what it must not read.
            if message.kind != "dm"
                && message
                    .space
                    .as_deref()
                    .is_some_and(|space| !self.member_current(space, account))
            {
                continue;
            }
            let current = self.lock().device_set(account);
            let mut targets: Vec<&String> = devices
                .iter()
                .filter(|device| current.contains(*device))
                .collect();
            if sample {
                targets.truncate(1);
            }
            for device in targets {
                if seen.contains_key(&(device.clone(), message.nonce.clone())) {
                    continue;
                }
                let shows = self
                    .message_shows(exec, device, message, account)
                    .await
                    .unwrap_or(false);
                if !shows {
                    return Some(hard(
                        "life_message_missing",
                        Some(device),
                        Some(account),
                        Some(&message.nonce),
                        format!(
                            "{} message from {} sent at {} to {} was not on {device} at the end",
                            message.kind, sender, message.sent_at, account
                        ),
                    ));
                }
            }
        }
        // A device that saw the marker but is neither the sender nor an
        // expected reader received a chat it was not in.
        for (device, nonce_value) in seen.keys() {
            if nonce_value != &message.nonce {
                continue;
            }
            let account = self.account_of(device);
            if account.is_empty() || !self.lock().device_set(&account).contains(device) {
                continue;
            }
            if account == sender
                || message.readers.contains_key(&account)
                || self.history_covers(message, &account)
            {
                continue;
            }
            return Some(hard(
                "life_message_leak",
                Some(device),
                Some(&account),
                Some(&message.nonce),
                format!(
                    "{} not in the chat (from {sender}) saw the {} message sent at {}",
                    account, message.kind, message.sent_at
                ),
            ));
        }
        if sample {
            return None;
        }
        // One outsider query per message, chosen deterministically from the
        // marker, so a message that never triggered a seen event is still
        // checked for a leak.
        let candidates: Vec<String> = {
            let ledger = self.lock();
            ledger
                .devices
                .keys()
                .filter(|account| *account != &sender && !message.readers.contains_key(*account))
                .cloned()
                .collect()
        };
        let candidates: Vec<String> = candidates
            .into_iter()
            .filter(|account| !self.history_covers(message, account))
            .collect();
        if candidates.is_empty() {
            return None;
        }
        let index = crate::prng::fnv1a(message.nonce.as_bytes()) as usize % candidates.len();
        let outsider = &candidates[index];
        if let Some(device) = self
            .online_device(exec, outsider, None, Duration::from_secs(5))
            .await
            && self
                .message_shows(exec, &device, message, outsider)
                .await
                .unwrap_or(false)
        {
            return Some(hard(
                "life_message_leak",
                Some(&device),
                Some(outsider),
                Some(&message.nonce),
                format!(
                    "{} was not in the chat but shows the {} message from {} sent at {}",
                    outsider, message.kind, sender, message.sent_at
                ),
            ));
        }
        None
    }

    /// Whether `account` may legitimately hold a Space message it was not a
    /// reader of when it was sent: an `all_retained` history backfills a
    /// later member, a `from_grant` Space does not.
    fn member_current(&self, space: &str, account: &str) -> bool {
        let ledger = self.lock();
        ledger
            .spaces
            .get(space)
            .and_then(|space| space.members.get(account))
            .or_else(|| {
                ledger
                    .groups
                    .get(space)
                    .and_then(|group| group.members.get(account))
            })
            .is_some_and(MemberState::current)
    }

    fn history_covers(&self, message: &MessageRecord, account: &str) -> bool {
        if message.kind == "dm" {
            return false;
        }
        let Some(space) = message.space.as_deref() else {
            return false;
        };
        let ledger = self.lock();
        let (history, member, group) = if let Some(group) = ledger.groups.get(space) {
            (group.history.as_str(), group.members.get(account), true)
        } else if let Some(space) = ledger.spaces.get(space) {
            (space.history.as_str(), space.members.get(account), false)
        } else {
            return false;
        };
        member.is_some_and(|member| {
            oracle::history_allows(
                history,
                member,
                local_ms_with(&ledger.clock_offsets, None, message.sent_at),
                group,
            )
        })
    }

    async fn message_shows(
        &self,
        exec: &Arc<Exec>,
        device: &str,
        message: &MessageRecord,
        account: &str,
    ) -> Result<bool, String> {
        if message.kind == "dm" {
            let other = if message.from == account {
                message.to.clone().unwrap_or_default()
            } else {
                message.from.clone()
            };
            let Some(peer) = self.real(exec, &other) else {
                return Ok(false);
            };
            let found = self
                .call(
                    exec,
                    device,
                    "dm_find",
                    json!({ "peer": peer, "nonce": message.nonce }),
                    exec.command_timeout(),
                )
                .await;
            Ok(found.is_ok_and(|found| found["text"].is_string()))
        } else {
            let space = message.space.as_deref().unwrap_or_default();
            let group = message.kind == "group";
            let (space_id, fallback_channel) = self.channel(exec, space, group, 0)?;
            let channel_id = selected_channel(message, &fallback_channel);
            let found = self
                .call(
                    exec,
                    device,
                    "space_find",
                    json!({ "spaceId": space_id, "channelId": channel_id, "nonce": message.nonce }),
                    exec.command_timeout(),
                )
                .await;
            Ok(found.is_ok_and(|found| found["content"]["kind"] == "available"))
        }
    }
}

fn expected_life_skip(detail: &str) -> bool {
    matches!(
        detail,
        "not_friends"
            | "no pending request"
            | "request_not_found"
            | "voice_session_missing"
            | "device_not_online"
            | "account_missing"
            | "bot_offline"
            | "space_not_created"
            | "group_missing"
            | "poll_missing"
            | "share_skipped"
            | "no planned link"
            | "not_member"
            | "no old link"
    ) || detail.contains("link share skipped")
}

fn retry_accept(error: &str, contact: Option<&Value>, request: &str, retries: u8) -> bool {
    error == "friend_route_unavailable"
        && retries < 2
        && contact.is_some_and(|row| {
            row["state"] == "pending" && row["canAccept"] == true && row["requestId"] == request
        })
}

fn blocked_request_sent(result: Result<(), String>) -> Result<bool, String> {
    match result {
        Ok(()) => Ok(true),
        Err(error)
            if matches!(
                error.as_str(),
                "timeout" | "bot_offline" | "bot_exited" | "harness"
            ) || error.contains("network_unavailable") =>
        {
            Err(error)
        }
        Err(_) => Ok(false),
    }
}

fn block_observation_s(arrival: u64) -> u64 {
    arrival.min(30)
}

// A negative probe must observe the entire delivery window after the send.
fn action_budget_s(kind: &str, timeout: u64, arrival: u64) -> u64 {
    let budget = timeout.max(5);
    if kind == "blocked_friend_request" {
        budget.saturating_add(block_observation_s(arrival))
    } else {
        budget
    }
}

/// Turns one action result into its ledger outcome and the finding the oracle
/// must show. The pure part is tested with the failing fixtures below.
fn classify_life_result(
    kind: &str,
    required: bool,
    result: &Result<Option<String>, String>,
) -> (String, Option<Finding>) {
    match result {
        Ok(note) => {
            if required && note.is_some() {
                (
                    "skipped".to_owned(),
                    Some(hard(
                        "life_probe_not_run",
                        None,
                        None,
                        None,
                        format!(
                            "required {kind} did not complete: {}",
                            note.clone().unwrap_or_default()
                        ),
                    )),
                )
            } else {
                ("ok".to_owned(), None)
            }
        }
        // The app answered that the device had no network (a link flap or an
        // outage the intensive run made): what a person sees and retries later.
        // Or the device's process ended under the call (a restart the intensive run
        // made, or the life loop's own churn).
        Err(detail) if detail.contains("network_unavailable") || detail == "bot_exited" => (
            "skipped".to_owned(),
            Some(soft(
                "life_action_offline",
                None,
                None,
                None,
                format!(
                    "{kind} was refused while the device had no network or was restarting: {detail}"
                ),
            )),
        ),
        // A required decision on a friend request that was never sent (the request
        // itself was refused or skipped, and reported where it was): nothing to decide.
        Err(detail) if required && detail == "no pending request" => (
            "skipped".to_owned(),
            Some(soft(
                "life_probe_prerequisite_missing",
                None,
                None,
                None,
                format!("required {kind} had nothing to act on: {detail}"),
            )),
        ),
        Err(detail) if required => (
            "skipped".to_owned(),
            Some(hard(
                "life_probe_not_run",
                None,
                None,
                None,
                format!("required {kind} did not run: {detail}"),
            )),
        ),
        Err(detail) if expected_life_skip(detail) => (
            "skipped".to_owned(),
            Some(soft(
                "life_action_refused",
                None,
                None,
                None,
                format!("{kind} was legitimately refused: {detail}"),
            )),
        ),
        Err(detail) => (
            "failed".to_owned(),
            Some(hard(
                "life_action_failed",
                None,
                None,
                None,
                format!("{kind} failed: {detail}"),
            )),
        ),
    }
}

fn share_message_kind(sent_in_group: bool) -> &'static str {
    if sent_in_group { "group" } else { "dm" }
}

fn group_admin_role() -> &'static str {
    "admin"
}

fn selected_channel(message: &MessageRecord, fallback: &str) -> String {
    message
        .channel
        .clone()
        .unwrap_or_else(|| fallback.to_owned())
}

fn invite_redeemed<T>(result: &Result<T, String>) -> bool {
    // A targeted invite answers with the joined Space, not an `outcome`
    // field; any successful redemption is a join.
    result.is_ok()
}

fn transient(category: &str) -> bool {
    matches!(
        category,
        "life_message_missing"
            | "life_membership_missing"
            | "life_membership"
            | "life_roles"
            | "life_channels"
            | "life_link_not_in_message"
            | "life_link_join"
            | "life_join_history"
    )
}

fn action_nonce(action: &LifeAction) -> String {
    if !action.note.is_empty() && action.note.len() == 12 {
        return action.note.clone();
    }
    if let Some(nonce_value) = nonce::item_of(&action.text) {
        return nonce_value;
    }
    nonce::item_nonce(action.at_ms, &action.id)
}

fn file_args(files: &[PlanFile]) -> Value {
    Value::Array(
        files
            .iter()
            .map(|file| json!({ "name": file.name, "size": file.size, "seed": file.seed }))
            .collect(),
    )
}

/// The first link token in a message body. A trailing `)`, `.`, `,` or
/// quote belongs to the sentence, not the link.
#[must_use]
pub fn link_in_text(text: &str) -> Option<&str> {
    for token in text.split_whitespace() {
        let token = token.trim_matches(|character: char| {
            matches!(
                character,
                '(' | ')' | '[' | ']' | '"' | '\'' | ',' | '.' | ';'
            )
        });
        if token.starts_with(SCOPED_INVITE_LINK_PREFIX)
            || token.starts_with(SCOPED_JOIN_LINK_PREFIX)
            || token.starts_with(FRIEND_INVITE_PREFIX)
        {
            return Some(token);
        }
    }
    None
}

fn local_ms_with(offsets: &BTreeMap<String, i64>, device: Option<&str>, at: u64) -> u64 {
    let offset = device
        .and_then(|device| offsets.get(device).copied())
        .unwrap_or(0);
    let local = i128::from(at) - i128::from(offset);
    u64::try_from(local.max(0)).unwrap_or(u64::MAX)
}

#[cfg(test)]
mod tests {
    use super::{
        MessageRecord, classify_life_result, group_admin_role, invite_redeemed, link_in_text,
        local_ms_with, selected_channel, share_message_kind,
    };
    use std::collections::BTreeMap;

    #[test]
    fn failed_request_transport_never_proves_a_block() {
        for error in [
            "timeout",
            "bot_offline",
            "bot_exited",
            "network_unavailable",
        ] {
            assert!(super::blocked_request_sent(Err(error.to_owned())).is_err());
        }
        assert_eq!(super::blocked_request_sent(Ok(())), Ok(true));
        assert_eq!(
            super::blocked_request_sent(Err("contact_blocked".to_owned())),
            Ok(false)
        );
    }

    #[test]
    fn blocked_request_gets_the_full_observation_window_after_sending() {
        assert_eq!(super::action_budget_s("blocked_friend_request", 60, 90), 90);
        assert_eq!(super::action_budget_s("blocked_friend_request", 60, 12), 72);
        assert_eq!(super::action_budget_s("friend_request", 60, 90), 60);
    }

    #[test]
    fn cross_host_life_timestamp_uses_the_offset() {
        let offsets = BTreeMap::from([("mac-d1".to_owned(), 90_000)]);
        assert_eq!(local_ms_with(&offsets, Some("mac-d1"), 190_000), 100_000);
        assert_eq!(local_ms_with(&offsets, Some("linux-d1"), 100_000), 100_000);
        assert_eq!(local_ms_with(&offsets, None, 100_000), 100_000);
    }

    #[test]
    fn only_a_route_failure_on_the_same_pending_accept_can_retry() {
        let pending = serde_json::json!({"state":"pending","requestId":"one","canAccept":true});
        let retry =
            |error, request, attempt| super::retry_accept(error, Some(&pending), request, attempt);
        assert!(retry("friend_route_unavailable", "one", 0));
        assert!(!retry("friend_route_unavailable", "other", 0));
        assert!(!retry("friend_route_unavailable", "one", 2));
        assert!(!retry("contact_blocked", "one", 0));
        assert!(!retry("timeout", "one", 0));
        assert!(!super::retry_accept(
            "friend_route_unavailable",
            None,
            "one",
            0
        ));
        for state in ["blocked", "accepted"] {
            let contact = serde_json::json!({"state":state,"requestId":"one","canAccept":true});
            assert!(!super::retry_accept(
                "friend_route_unavailable",
                Some(&contact),
                "one",
                0
            ));
        }
    }

    #[test]
    fn a_missing_removal_prerequisite_is_distinct_from_a_lost_friend() {
        let classify =
            |code: &str| classify_life_result("remove_friend", false, &Err(code.to_owned()));
        assert_eq!(classify("not_friends").0, "skipped");
        let (_, failure) = classify("contact_not_friend");
        assert!(
            failure.unwrap().hard,
            "an accepted friend must still be removable"
        );
    }

    #[test]
    fn a_failed_dm_between_accepted_friends_is_a_finding() {
        let result = Err("packet_delivery_failed".to_owned());
        let (outcome, finding) = classify_life_result("dm", false, &result);
        assert_eq!(outcome, "failed");
        let finding = finding.expect("a failed DM must be reported");
        assert_eq!(finding.category, "life_action_failed");
        assert!(finding.hard);
    }

    #[test]
    fn a_refusal_for_no_network_is_soft_even_for_a_required_probe() {
        // 2026-12-05 two-hour run: a16's join during a link flap answered
        // scoped_network_unavailable.
        for required in [false, true] {
            let result = Err("scoped_network_unavailable".to_owned());
            let (outcome, finding) = classify_life_result("join_from_message", required, &result);
            assert_eq!(outcome, "skipped");
            let finding = finding.expect("reported");
            assert_eq!(finding.category, "life_action_offline");
            assert!(!finding.hard);
        }
    }

    #[test]
    fn a_required_probe_that_skips_is_a_finding() {
        let result = Err("packet_delivery_failed".to_owned());
        let (outcome, finding) = classify_life_result("block_probe_dm", true, &result);
        assert_eq!(outcome, "skipped");
        let finding = finding.expect("a missing required probe must be reported");
        assert_eq!(finding.category, "life_probe_not_run");
        assert!(finding.hard);
    }

    #[test]
    fn a_group_link_dm_is_recorded_as_a_dm() {
        assert_eq!(share_message_kind(false), "dm");
        assert_eq!(share_message_kind(true), "group");
    }

    #[test]
    fn a_group_promote_expects_the_admin_role() {
        assert_eq!(group_admin_role(), "admin");
    }

    #[test]
    fn a_post_in_a_second_channel_is_checked_in_that_channel() {
        let message = MessageRecord {
            channel: Some("channel-2".to_owned()),
            ..MessageRecord::default()
        };
        assert_eq!(selected_channel(&message, "general-chat"), "channel-2");
        let no_channel = MessageRecord::default();
        assert_eq!(
            selected_channel(&no_channel, "general-chat"),
            "general-chat"
        );
    }

    #[test]
    fn a_successful_targeted_invite_counts_as_joined() {
        assert!(invite_redeemed::<()>(&Ok(())));
        assert!(!invite_redeemed::<()>(&Err("blocked".to_owned())));
    }

    #[test]
    fn a_link_is_read_from_surrounding_chat_text() {
        assert_eq!(
            link_in_text("join us: yapjoin1:abc?x=1, see you"),
            Some("yapjoin1:abc?x=1")
        );
        assert_eq!(link_in_text("(yapinvite1:xyz)"), Some("yapinvite1:xyz"));
        assert_eq!(
            link_in_text("friend: hubfriend1:abc"),
            Some("hubfriend1:abc")
        );
        assert_eq!(link_in_text("no link here"), None);
    }
}
