//! The faults on the smoke's own devices. Each writes its items into the
//! main ledger (the main verification judges them) and records what only it
//! can see: that the fault took hold, that the device came back, how long.

use std::{collections::BTreeSet, sync::Arc, time::Duration};

use serde_json::{Value, json};
use tokio::time::Instant;

use super::{FaultRecord, Faults, os, plan::MainFault};
use crate::{
    now_ms,
    orch::{
        ledger::{self, ChangeRecord},
        procs::CallError,
    },
};

impl Faults {
    /// An online device of main account `account`, the first one first.
    fn online_device(&self, account: &str) -> Option<String> {
        let ledger = ledger::lock(&self.ledger);
        let mut devices: Vec<String> = ledger
            .devices
            .iter()
            .filter(|(_, record)| record.account == account)
            .map(|(id, _)| id.clone())
            .collect();
        drop(ledger);
        devices.sort();
        devices
            .into_iter()
            .find(|device| self.fleet.slot(device).is_some_and(|slot| slot.is_online()))
    }

    /// The fault's own switches on `device`.
    async fn switches(&self, device: &str, args: Value) -> Result<Value, CallError> {
        self.call(device, "fault_switches", args)
            .await
            .map(|answer| answer.result)
    }

    async fn counters(&self, device: &str) -> Value {
        self.call(device, "fault_counters", json!({}))
            .await
            .map_or(Value::Null, |answer| answer.result["counters"].clone())
    }

    // -- Long offline -----------------------------------------------------------

    /// The account's only device quits for longer than the retry backoff's
    /// cap while its friends write to it; then it starts again.
    pub(super) async fn long_offline(self: &Arc<Self>, fault: &MainFault) -> FaultRecord {
        let mut record = FaultRecord::new(
            "long_offline",
            fault.devices.clone(),
            fault.accounts.clone(),
        );
        let Some(account) = fault.accounts.first().cloned() else {
            record.check("planned", false, "no account");
            return record;
        };
        for device in &fault.devices {
            self.quit(device).await;
        }
        let down_at = now_ms();
        record.data.insert("downAt".to_owned(), json!(down_at));
        // Its friends write while it is away, spread over the first half.
        let friends = self.main_friends(&account);
        let count = self.config.faults.long_offline.dms_to_it;
        let spacing =
            Duration::from_millis((fault.duration_ms / 2 / u64::from(count.max(1))).max(1_000));
        for index in 0..count {
            let Some(friend) = friends.get(index as usize % friends.len().max(1)).cloned() else {
                record
                    .notes
                    .push("the account has no friend to write to it".to_owned());
                break;
            };
            let Some(device) = self.online_device(&friend) else {
                continue;
            };
            let nonce = self
                .main_dm(
                    &format!("fault/long_offline/{index}"),
                    &device,
                    &friend,
                    &account,
                    "while you were away",
                )
                .await;
            record.items.push(nonce);
            tokio::time::sleep(spacing).await;
        }
        let back_at = down_at + fault.duration_ms;
        tokio::time::sleep(Duration::from_millis(back_at.saturating_sub(now_ms()))).await;
        for device in &fault.devices {
            let ready = self.restart(device).await;
            record.check(
                "restarts",
                ready.is_some(),
                ready.map_or_else(
                    || format!("{device} was not ready within the startup timeout"),
                    |ms| format!("{device} ready {ms} ms after its start"),
                ),
            );
        }
        record.data.insert(
            "offlineMs".to_owned(),
            json!(now_ms().saturating_sub(down_at)),
        );
        record
    }

    // -- Freeze -----------------------------------------------------------------

    /// Every thread of the bot suspended past the transport (15 s) and
    /// session timeouts while its peers write to it, then resumed.
    pub(super) async fn freeze(self: &Arc<Self>, fault: &MainFault) -> FaultRecord {
        let mut record = FaultRecord::new("freeze", fault.devices.clone(), fault.accounts.clone());
        let (Some(device), Some(account)) = (fault.devices.first(), fault.accounts.first()) else {
            record.check("planned", false, "no device");
            return record;
        };
        let Some(slot) = self.fleet.slot(device) else {
            record.check("planned", false, "no slot");
            return record;
        };
        let pid = slot.pid();
        match os::suspend(pid) {
            Ok(threads) => record.check(
                "frozen",
                true,
                format!("{threads} threads of process {pid} suspended"),
            ),
            Err(error) => {
                record.check("frozen", false, error);
                return record;
            }
        }
        let frozen_at = now_ms();
        record.data.insert("frozenAt".to_owned(), json!(frozen_at));
        // Its friends and Space write to it meanwhile.
        for (index, friend) in self.main_friends(account).into_iter().take(2).enumerate() {
            if let Some(from) = self.online_device(&friend) {
                let nonce = self
                    .main_dm(
                        &format!("fault/freeze/dm{index}"),
                        &from,
                        &friend,
                        account,
                        "are you there",
                    )
                    .await;
                record.items.push(nonce);
            }
        }
        if let Some(space) = self.main_spaces(account).into_iter().next() {
            let author = {
                let ledger = ledger::lock(&self.ledger);
                ledger
                    .spaces
                    .get(&space.0)
                    .map(|record| record.owner.clone())
            };
            if let Some(author) = author.filter(|author| author != account)
                && let Some(from) = self.online_device(&author)
            {
                let nonce = self
                    .main_space_message(
                        "fault/freeze/space",
                        &from,
                        &author,
                        &space,
                        0,
                        "hello frozen",
                        None,
                    )
                    .await;
                record.items.push(nonce);
            }
        }
        let resume_at = frozen_at + fault.duration_ms;
        tokio::time::sleep(Duration::from_millis(resume_at.saturating_sub(now_ms()))).await;
        let resumed = os::resume(pid);
        let resumed_at = now_ms();
        record.check(
            "resumed",
            resumed.is_ok(),
            match &resumed {
                Ok(threads) => format!(
                    "{threads} threads resumed after {} ms",
                    resumed_at - frozen_at
                ),
                Err(error) => error.clone(),
            },
        );
        // It answers again, and it is the same process.
        let pinged = self
            .call_device(
                device,
                "ping",
                json!({}),
                Duration::from_secs(60),
                Duration::from_secs(5),
            )
            .await;
        let same = slot.pid() == pid;
        record.check(
            "responsive_after_resume",
            pinged.is_ok() && same,
            match &pinged {
                Ok(answer) => format!(
                    "ping answered {} ms after the resume; process {}",
                    answer.finished_ms.saturating_sub(resumed_at),
                    if same { "unchanged" } else { "replaced" }
                ),
                Err(error) => format!("no ping answer: {}", error.code()),
            },
        );
        // And it writes again: a DM to a friend from the thawed device.
        if let Some(friend) = self.main_friends(account).first().cloned() {
            let nonce = self
                .main_dm(
                    "fault/freeze/after",
                    device,
                    account,
                    &friend,
                    "back from a freeze",
                )
                .await;
            record.items.push(nonce);
        }
        record
    }

    // -- Kill mid-write ---------------------------------------------------------

    /// A burst of DMs and a channel message with a file, killed while in
    /// flight; then a restart on the same data directory.
    pub(super) async fn kill_burst(self: &Arc<Self>, fault: &MainFault) -> FaultRecord {
        let mut record =
            FaultRecord::new("kill_burst", fault.devices.clone(), fault.accounts.clone());
        let (Some(device), Some(account)) = (
            fault.devices.first().cloned(),
            fault.accounts.first().cloned(),
        ) else {
            record.check("planned", false, "no device");
            return record;
        };
        let config = self.config.faults.kill_burst.clone();
        let friends = self.main_friends(&account);
        let space = self.main_spaces(&account).into_iter().next();
        if friends.is_empty() && space.is_none() {
            record.check("planned", false, "the account has no friend and no Space");
            return record;
        }
        let started = Instant::now();
        let mut sends = tokio::task::JoinSet::new();
        for index in 0..config.burst {
            let Some(friend) = friends.get(index as usize % friends.len().max(1)).cloned() else {
                break;
            };
            let faults = Arc::clone(self);
            let device = device.clone();
            let account = account.clone();
            sends.spawn(async move {
                faults
                    .main_dm(
                        &format!("fault/kill_burst/dm{index}"),
                        &device,
                        &account,
                        &friend,
                        "burst before the kill",
                    )
                    .await
            });
        }
        // A file upload in flight too: into a Space, or else to a friend.
        {
            let faults = Arc::clone(self);
            let device = device.clone();
            let account = account.clone();
            let size = config.attachment_bytes;
            let friend = friends.first().cloned();
            sends.spawn(async move {
                match (space, friend) {
                    (Some(space), _) => {
                        faults
                            .main_space_message(
                                "fault/kill_burst/file",
                                &device,
                                &account,
                                &space,
                                0,
                                "file in flight at the kill",
                                Some(size),
                            )
                            .await
                    }
                    (None, Some(friend)) => {
                        faults
                            .main_dm_with(
                                "fault/kill_burst/file",
                                &device,
                                &account,
                                &friend,
                                "file in flight at the kill",
                                Some(size),
                            )
                            .await
                    }
                    (None, None) => String::new(),
                }
            });
        }
        // The kill lands once a third of the sends answered, the rest in
        // flight; `kill_after_ms` at the latest.
        let total = sends.len();
        let deadline = started + Duration::from_millis(config.kill_after_ms);
        while record.items.len() * 3 < total {
            tokio::select! {
                joined = sends.join_next() => match joined {
                    Some(Ok(nonce)) => record.items.push(nonce),
                    Some(Err(_)) => {}
                    None => break,
                },
                () = tokio::time::sleep_until(deadline) => break,
            }
        }
        let killed_at = now_ms();
        self.kill(&device).await;
        while let Some(joined) = sends.join_next().await {
            if let Ok(nonce) = joined {
                record.items.push(nonce);
            }
        }
        record.items.retain(|nonce| !nonce.is_empty());
        let (acked, unknown) = {
            let ledger = ledger::lock(&self.ledger);
            record.items.iter().fold((0, 0), |(acked, unknown), nonce| {
                match ledger.items.get(nonce).map(|item| item.outcome.as_str()) {
                    Some("ok") => (acked + 1, unknown),
                    Some("ambiguous") => (acked, unknown + 1),
                    _ => (acked, unknown),
                }
            })
        };
        record.data.insert("killedAt".to_owned(), json!(killed_at));
        record.data.insert("acked".to_owned(), json!(acked));
        record
            .data
            .insert("inFlightAtKill".to_owned(), json!(unknown));
        record.check(
            "kill_mid_write",
            unknown > 0,
            format!("{unknown} sends in flight at the kill, {acked} answered before it"),
        );
        tokio::time::sleep(Duration::from_secs(config.down_s)).await;
        let ready = self.restart(&device).await;
        record.check(
            "restarts",
            ready.is_some(),
            ready.map_or_else(
                || "not ready within the startup timeout".to_owned(),
                |ms| format!("ready {ms} ms after its start"),
            ),
        );
        record
    }

    // -- Partition then merge ---------------------------------------------------

    /// The cut-off accounts' devices refuse every connection with the rest
    /// and the rest with them, both sides write to a shared Space and to
    /// each other, one side edits a message the other reacts to; then the
    /// partition heals.
    #[allow(clippy::too_many_lines)]
    pub(super) async fn partition(self: &Arc<Self>, fault: &MainFault) -> FaultRecord {
        let mut record =
            FaultRecord::new("partition", fault.devices.clone(), fault.accounts.clone());
        let side_a: BTreeSet<String> = fault.devices.iter().cloned().collect();
        let all: Vec<String> = ledger::lock(&self.ledger).devices.keys().cloned().collect();
        let side_b: Vec<String> = all
            .iter()
            .filter(|device| !side_a.contains(*device))
            .filter(|device| self.fleet.slot(device).is_some_and(|slot| slot.is_online()))
            .cloned()
            .collect();
        let side_a: Vec<String> = side_a
            .into_iter()
            .filter(|device| self.fleet.slot(device).is_some_and(|slot| slot.is_online()))
            .collect();
        let mut endpoints = std::collections::BTreeMap::new();
        for device in side_a.iter().chain(side_b.iter()) {
            if let Ok(answer) = self.call(device, "fault_endpoint_id", json!({})).await
                && let Some(endpoint) = answer.result["endpointId"].as_str()
            {
                endpoints.insert(device.clone(), endpoint.to_owned());
            }
        }
        let ids = |devices: &[String]| -> Vec<String> {
            devices
                .iter()
                .filter_map(|device| endpoints.get(device).cloned())
                .collect()
        };
        let (a_ids, b_ids) = (ids(&side_a), ids(&side_b));
        if a_ids.is_empty() || b_ids.is_empty() {
            record.check(
                "planned",
                false,
                format!("sides {side_a:?} / {side_b:?} without endpoints"),
            );
            return record;
        }
        let mut cut = 0;
        for device in &side_a {
            cut += usize::from(
                self.switches(device, json!({ "deny": b_ids }))
                    .await
                    .is_ok(),
            );
        }
        for device in &side_b {
            cut += usize::from(
                self.switches(device, json!({ "deny": a_ids }))
                    .await
                    .is_ok(),
            );
        }
        let split_at = now_ms();
        record.data.insert("splitAt".to_owned(), json!(split_at));
        record.data.insert("sideA".to_owned(), json!(side_a));
        record.data.insert("sideB".to_owned(), json!(side_b));
        record.check(
            "split",
            cut == side_a.len() + side_b.len(),
            format!(
                "{cut} of {} devices refuse the other side",
                side_a.len() + side_b.len()
            ),
        );
        // A Space with members on both sides.
        let a_accounts: BTreeSet<String> = fault.accounts.iter().cloned().collect();
        let shared = fault.accounts.iter().find_map(|account| {
            self.main_spaces(account).into_iter().find_map(|space| {
                let ledger = ledger::lock(&self.ledger);
                let record = ledger.spaces.get(&space.0)?;
                let members: Vec<String> = std::iter::once(record.owner.clone())
                    .chain(
                        record
                            .members
                            .iter()
                            .filter(|(_, member)| member.joined_at.is_some())
                            .map(|(account, _)| account.clone()),
                    )
                    .filter(|account| !record.removed.contains_key(account))
                    .collect();
                let a = members
                    .iter()
                    .find(|member| a_accounts.contains(*member))?
                    .clone();
                let b = members
                    .iter()
                    .find(|member| !a_accounts.contains(*member))?
                    .clone();
                Some((space, a, b))
            })
        });
        let writes = self.config.faults.partition.writes_per_side;
        if let Some((space, a, b)) = &shared {
            record.data.insert("space".to_owned(), json!(space.0));
            // A message both sides saw before the split, the target of an
            // edit (side A, its author) and a reaction (side B) made during it.
            let target = {
                let ledger = ledger::lock(&self.ledger);
                ledger
                    .items
                    .values()
                    .filter(|item| {
                        item.kind == "space"
                            && item.space.as_deref() == Some(space.0.as_str())
                            && item.from == *a
                            && item.outcome == "ok"
                            && item.sent_at.is_some_and(|at| at + 20_000 < split_at)
                            && item.changes.iter().all(|change| change.kind != "delete")
                    })
                    .max_by_key(|item| item.sent_at)
                    .map(|item| (item.nonce.clone(), item.channel.clone(), item.text.clone()))
            };
            for index in 0..writes {
                for (side, author) in [("a", a), ("b", b)] {
                    if let Some(device) = self.online_device(author) {
                        let nonce = self
                            .main_space_message(
                                &format!("fault/partition/{side}{index}"),
                                &device,
                                author,
                                space,
                                0,
                                &format!("written on side {side} during the split"),
                                None,
                            )
                            .await;
                        record.items.push(nonce);
                    }
                }
            }
            if let Some((nonce, channel, text)) = target {
                record.items.push(nonce.clone());
                let edit_nonce = crate::nonce::edit_nonce(
                    self.config.seed,
                    &format!("fault/partition/edit/{nonce}"),
                );
                let edited = format!(
                    "{text} {} edited during the split",
                    crate::nonce::edit_marker(&edit_nonce)
                );
                if let (Some(device), Some(channel)) = (self.online_device(a), channel.clone()) {
                    let started = now_ms();
                    let result = self
                        .call(
                            &device,
                            "edit_space",
                            json!({ "spaceId": space.1, "channelId": channel, "nonce": nonce, "text": edited }),
                        )
                        .await;
                    self.record_change(
                        &nonce,
                        change(
                            "edit",
                            a,
                            &device,
                            started,
                            result,
                            None,
                            Some(edit_nonce),
                            Some(edited),
                        ),
                    );
                }
                if let (Some(device), Some(channel)) = (self.online_device(b), channel) {
                    let started = now_ms();
                    let result = self
                        .call(
                            &device,
                            "react_space",
                            json!({ "spaceId": space.1, "channelId": channel, "nonce": nonce, "emoji": "🧱", "present": true }),
                        )
                        .await;
                    self.record_change(
                        &nonce,
                        change(
                            "react",
                            b,
                            &device,
                            started,
                            result,
                            Some("🧱".to_owned()),
                            None,
                            None,
                        ),
                    );
                }
            } else {
                record
                    .notes
                    .push("no message of side A in the shared Space to edit".to_owned());
            }
        } else {
            record.check("planned", false, "no Space has members on both sides");
        }
        // DMs across the split.
        for account in &fault.accounts {
            for (index, friend) in self
                .main_friends(account)
                .into_iter()
                .filter(|friend| !a_accounts.contains(friend))
                .take(2)
                .enumerate()
            {
                for (from, to) in [
                    (account.clone(), friend.clone()),
                    (friend.clone(), account.clone()),
                ] {
                    if let Some(device) = self.online_device(&from) {
                        let nonce = self
                            .main_dm(
                                &format!("fault/partition/dm/{from}/{to}/{index}"),
                                &device,
                                &from,
                                &to,
                                "across the split",
                            )
                            .await;
                        record.items.push(nonce);
                    }
                }
            }
        }
        let heal_at = split_at + fault.duration_ms;
        tokio::time::sleep(Duration::from_millis(heal_at.saturating_sub(now_ms()))).await;
        let mut refused = 0;
        for device in side_a.iter().chain(side_b.iter()) {
            let counters = self.counters(device).await;
            refused += counters["refusedDials"].as_u64().unwrap_or(0)
                + counters["refusedAccepts"].as_u64().unwrap_or(0);
            let _ = self.switches(device, json!({ "deny": [] })).await;
        }
        let healed_at = now_ms();
        record.data.insert("healedAt".to_owned(), json!(healed_at));
        record.check(
            "split_refused_connections",
            refused > 0,
            format!("{refused} dials and connections refused across the split"),
        );
        record
    }

    fn record_change(&self, nonce: &str, change: ChangeRecord) {
        if let Some(item) = ledger::lock(&self.ledger).items.get_mut(nonce) {
            item.changes.push(change);
        }
    }

    // -- Duplicates and delay ---------------------------------------------------

    /// Every friend packet and ops frame the device sends goes out twice,
    /// each after a delay, while it writes DMs and channel messages.
    pub(super) async fn dup_delay(self: &Arc<Self>, fault: &MainFault) -> FaultRecord {
        let mut record =
            FaultRecord::new("dup_delay", fault.devices.clone(), fault.accounts.clone());
        let (Some(device), Some(account)) = (
            fault.devices.first().cloned(),
            fault.accounts.first().cloned(),
        ) else {
            record.check("planned", false, "no device");
            return record;
        };
        let config = self.config.faults.dup_delay.clone();
        let on = self
            .switches(
                &device,
                json!({ "duplicate": true, "delayMs": config.delay_ms }),
            )
            .await;
        record.check(
            "switched_on",
            on.is_ok(),
            on.as_ref()
                .map_or_else(CallError::code, |_| "on".to_owned()),
        );
        let started = now_ms();
        let friends = self.main_friends(&account);
        let spaces = self.main_spaces(&account);
        for index in 0..config.writes {
            if index % 2 == 0 && !friends.is_empty() {
                let friend = &friends[index as usize / 2 % friends.len()];
                let nonce = self
                    .main_dm(
                        &format!("fault/dup_delay/dm{index}"),
                        &device,
                        &account,
                        friend,
                        "said twice, slowly",
                    )
                    .await;
                record.items.push(nonce);
            } else if let Some(space) = spaces.get(index as usize % spaces.len().max(1)) {
                let nonce = self
                    .main_space_message(
                        &format!("fault/dup_delay/space{index}"),
                        &device,
                        &account,
                        space,
                        0,
                        "posted twice, slowly",
                        None,
                    )
                    .await;
                record.items.push(nonce);
            }
        }
        let end = started + config.duration_s * 1_000;
        tokio::time::sleep(Duration::from_millis(end.saturating_sub(now_ms()))).await;
        let counters = self.counters(&device).await;
        let _ = self.switches(&device, json!({})).await;
        let duplicated = counters["duplicatedSends"].as_u64().unwrap_or(0);
        let delayed = counters["delayedSends"].as_u64().unwrap_or(0);
        record.data.insert("counters".to_owned(), counters);
        record.check(
            "duplicates_sent",
            duplicated > 0,
            format!(
                "{duplicated} packets and frames sent twice, {delayed} delayed by {} ms",
                config.delay_ms
            ),
        );
        record
    }

    // -- Network change ---------------------------------------------------------

    /// The relay choice moves to a relay that does not answer (a network
    /// restart on a new endpoint, with the default relays as the fallback),
    /// then back (another restart); DMs to and from the device follow each.
    pub(super) async fn network_change(self: &Arc<Self>, fault: &MainFault) -> FaultRecord {
        let mut record = FaultRecord::new(
            "network_change",
            fault.devices.clone(),
            fault.accounts.clone(),
        );
        let (Some(device), Some(account)) = (
            fault.devices.first().cloned(),
            fault.accounts.first().cloned(),
        ) else {
            record.check("planned", false, "no device");
            return record;
        };
        let writes = self.config.faults.network_change.writes;
        let friends = self.main_friends(&account);
        for (step, setting) in [
            (
                "outage",
                json!({ "choice": "custom", "urls": ["http://127.0.0.1:9/"] }),
            ),
            ("restored", json!({ "choice": "default" })),
        ] {
            let before = self
                .call(&device, "fault_endpoint_id", json!({}))
                .await
                .ok();
            let started = now_ms();
            record.data.insert(format!("{step}At"), json!(started));
            let changed = self.call(&device, "fault_relays", setting).await;
            record.check(
                &format!("restart_{step}"),
                changed.is_ok(),
                match &changed {
                    Ok(answer) => format!(
                        "network restarted in {} ms",
                        answer.finished_ms.saturating_sub(started)
                    ),
                    Err(error) => {
                        format!("{} {}", error.code(), error.detail().unwrap_or_default())
                    }
                },
            );
            if before.is_none() {
                record
                    .notes
                    .push("the endpoint id was not read before the change".to_owned());
            }
            for index in 0..writes {
                let Some(friend) = friends.get(index as usize % friends.len().max(1)).cloned()
                else {
                    break;
                };
                let (from, to, from_device) = if index % 2 == 0 {
                    (account.clone(), friend.clone(), Some(device.clone()))
                } else {
                    let other = self.online_device(&friend);
                    (friend.clone(), account.clone(), other)
                };
                let Some(from_device) = from_device else {
                    continue;
                };
                let nonce = self
                    .main_dm(
                        &format!("fault/network_change/{step}/{index}"),
                        &from_device,
                        &from,
                        &to,
                        &format!("after the network change ({step})"),
                    )
                    .await;
                record.items.push(nonce);
                // Spread over the relay fallback's 20 s grace, so the
                // record shows when sends work again.
                tokio::time::sleep(Duration::from_secs(8)).await;
            }
            tokio::time::sleep(Duration::from_secs(20)).await;
        }
        record
    }
}

#[allow(clippy::too_many_arguments)]
fn change(
    kind: &str,
    by: &str,
    device: &str,
    started: u64,
    result: Result<crate::orch::procs::Answer, CallError>,
    emoji: Option<String>,
    nonce: Option<String>,
    text: Option<String>,
) -> ChangeRecord {
    let mut change = ChangeRecord {
        kind: kind.to_owned(),
        by: by.to_owned(),
        device: Some(device.to_owned()),
        at: Some(started),
        emoji,
        nonce,
        text,
        ..ChangeRecord::default()
    };
    match result {
        Ok(answer) => {
            change.at = Some(answer.started_ms);
            change.done_at = Some(answer.finished_ms);
            change.outcome = "ok".to_owned();
        }
        Err(error) => {
            change.outcome = if matches!(error, CallError::Timeout | CallError::Exited) {
                "ambiguous"
            } else {
                "failed"
            }
            .to_owned();
            change.error = Some(error.code());
        }
    }
    change
}
