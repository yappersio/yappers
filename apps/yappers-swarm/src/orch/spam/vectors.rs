//! The five vectors (see the parent module doc). Each records what it did in
//! the spam ledger; `analysis.rs` judges it.

use std::{
    collections::{BTreeMap, BTreeSet},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

use serde_json::json;
use tokio::time::Instant;

use super::{
    PlannedRequest, Spam,
    record::{
        BanRecord, DmRecord, GuardSample, JoinRecord, Observation, PostRecord, RequestRecord,
        VisibleSample,
    },
};
use crate::{nonce, now_ms};

/// The text every wave copy carries after its marker: one fingerprint.
pub const WAVE_BODY: &str =
    "LIMITED OFFER: double your coins at https://spam.example/wave now, www.spam.example";

/// Error codes after which a spammer stops posting: it is no member any more.
fn removed(code: &str) -> bool {
    matches!(
        code,
        "scoped_not_member" | "scoped_rejected" | "scoped_not_found" | "scoped_banned"
    ) || code.contains("not_member")
        || code.contains("banned")
}

impl Spam {
    fn planned(&self, path: &str) -> Vec<PlannedRequest> {
        self.plan
            .requests
            .iter()
            .filter(|request| request.path == path)
            .cloned()
            .collect()
    }

    fn request_record(planned: &PlannedRequest) -> RequestRecord {
        RequestRecord {
            spammer: planned.spammer.clone(),
            target: planned.target.clone(),
            path: planned.path.clone(),
            setting: planned.setting.clone(),
            expected: planned.expected.clone(),
            gate: planned.gate.clone(),
            outcome: "skipped".to_owned(),
            ..RequestRecord::default()
        }
    }

    /// The code `target` shows, fetched once per call.
    async fn target_code(&self, target: &str) -> Option<String> {
        self.call_retry(
            target,
            "friend_code",
            json!({ "kind": self.code_kind() }),
            self.command_timeout(),
        )
        .await
        .ok()
        .and_then(|answer| answer.result["code"].as_str().map(str::to_owned))
    }

    /// Sends `requests` by code, each spammer's one after another (so its
    /// process's CPU time is the request's), all spammers at once.
    async fn send_code_requests(self: &Arc<Self>, requests: Vec<PlannedRequest>) {
        let targets: BTreeSet<String> = requests
            .iter()
            .map(|request| request.target.clone())
            .collect();
        let mut codes = BTreeMap::new();
        for target in targets {
            if let Some(code) = self.target_code(&target).await {
                codes.insert(target, code);
            }
        }
        let mut by_spammer: BTreeMap<String, Vec<PlannedRequest>> = BTreeMap::new();
        for request in requests {
            by_spammer
                .entry(request.spammer.clone())
                .or_default()
                .push(request);
        }
        let codes = Arc::new(codes);
        let mut tasks = tokio::task::JoinSet::new();
        for (spammer, requests) in by_spammer {
            let spam = Arc::clone(self);
            let codes = Arc::clone(&codes);
            tasks.spawn(async move {
                let display_name = spam
                    .plan
                    .account(&spammer)
                    .map(|account| account.display_name.clone())
                    .unwrap_or_default();
                for planned in requests {
                    let mut record = Self::request_record(&planned);
                    let target_id = spam.account_id(&planned.target);
                    let (Some(code), Some(target_id)) = (codes.get(&planned.target), target_id)
                    else {
                        record.detail = Some("no code or account for the target".to_owned());
                        spam.rec().requests.push(record);
                        continue;
                    };
                    record.started_at = Some(now_ms());
                    let (result, cpu) = spam
                        .call_measured(
                            &spammer,
                            "request_friend",
                            json!({
                                "kind": spam.code_kind(),
                                "code": code,
                                "displayName": display_name,
                                "expectedAccountId": target_id,
                            }),
                            spam.command_timeout(),
                        )
                        .await;
                    record.attempts = 1;
                    record.finished_at = Some(now_ms());
                    record.cpu_ms = cpu;
                    record.wall_ms = record
                        .finished_at
                        .zip(record.started_at)
                        .map(|(end, start)| end.saturating_sub(start));
                    match result {
                        Ok(_) => record.outcome = "sent".to_owned(),
                        Err(error) => {
                            record.outcome = error.code();
                            record.detail = error.detail();
                        }
                    }
                    spam.rec().requests.push(record);
                }
            });
        }
        while tasks.join_next().await.is_some() {}
    }

    /// Sends `requests` from a Space the spammer and target share
    /// (`space_key`), through the friend invite the target's device hands out
    /// over the Space session (R-FRIEND-1), retrying while it hands out none;
    /// all at once.
    async fn send_space_requests(
        self: &Arc<Self>,
        requests: Vec<PlannedRequest>,
        space_key: &str,
        members: &BTreeSet<String>,
        budget: Duration,
    ) {
        let Some(space) = self.rec().spaces.get(space_key).cloned() else {
            return;
        };
        let mut tasks = tokio::task::JoinSet::new();
        for planned in requests {
            let spam = Arc::clone(self);
            let space_id = space.space_id.clone();
            let member = members.contains(&planned.spammer);
            tasks.spawn(async move {
                let mut record = Self::request_record(&planned);
                let Some(target_id) = spam.account_id(&planned.target) else {
                    record.detail = Some("no account for the target".to_owned());
                    spam.rec().requests.push(record);
                    return;
                };
                if !member {
                    record.detail = Some("the spammer is no member of the Space".to_owned());
                    spam.rec().requests.push(record);
                    return;
                }
                let display_name = spam
                    .plan
                    .account(&planned.spammer)
                    .map(|account| account.display_name.clone())
                    .unwrap_or_default();
                // Reading the member list asks the Space for its cards.
                let _ = spam
                    .call(
                        &planned.spammer,
                        "members",
                        json!({ "spaceId": space_id }),
                        spam.command_timeout(),
                    )
                    .await;
                let deadline = Instant::now() + budget;
                record.started_at = Some(now_ms());
                loop {
                    record.attempts += 1;
                    let started = now_ms();
                    let (result, cpu) = spam
                        .call_measured(
                            &planned.spammer,
                            "spam_request_from_space",
                            json!({
                                "spaceId": space_id,
                                "accountId": target_id,
                                "displayName": display_name,
                            }),
                            spam.command_timeout(),
                        )
                        .await;
                    record.finished_at = Some(now_ms());
                    record.cpu_ms = cpu;
                    record.wall_ms = Some(now_ms().saturating_sub(started));
                    match result {
                        Ok(_) => {
                            record.outcome = "sent".to_owned();
                            record.detail = None;
                            break;
                        }
                        Err(error) => {
                            record.outcome = error.code();
                            record.detail = error.detail();
                            let retry = error.code().contains("friend_code_unavailable")
                                || error.code().contains("network_unavailable")
                                || error.code() == "code_not_found";
                            if !retry || Instant::now() >= deadline {
                                break;
                            }
                        }
                    }
                    let _ = spam
                        .call(
                            &planned.spammer,
                            "members",
                            json!({ "spaceId": space_id }),
                            spam.command_timeout(),
                        )
                        .await;
                    tokio::time::sleep(Duration::from_secs(3)).await;
                }
                spam.rec().requests.push(record);
            });
        }
        while tasks.join_next().await.is_some() {}
    }

    /// Reads every target's contacts every 2 s for up to `wait`, noting when
    /// each request first shows as pending, and how long each read took;
    /// stops early once every request expected to arrive did.
    async fn watch_arrivals(self: &Arc<Self>, wait: Duration, paths: &[&str]) {
        let deadline = Instant::now() + wait;
        let started = Instant::now();
        let accounts = self.rec().accounts.clone();
        loop {
            let pending: Vec<(String, String)> = self
                .rec()
                .requests
                .iter()
                .filter(|request| {
                    paths.contains(&request.path.as_str())
                        && request.outcome == "sent"
                        && request.arrived_at.is_none()
                })
                .map(|request| (request.spammer.clone(), request.target.clone()))
                .collect();
            let expected_left = self
                .rec()
                .requests
                .iter()
                .filter(|request| {
                    paths.contains(&request.path.as_str())
                        && request.outcome == "sent"
                        && request.expected == "admit"
                        && request.arrived_at.is_none()
                })
                .count();
            if pending.is_empty()
                || (expected_left == 0 && started.elapsed() >= Duration::from_secs(15))
                || Instant::now() >= deadline
            {
                break;
            }
            let targets: BTreeSet<String> =
                pending.iter().map(|(_, target)| target.clone()).collect();
            for target in targets {
                let read_started = now_ms();
                let Ok(answer) = self
                    .call(&target, "contacts", json!({}), self.command_timeout())
                    .await
                else {
                    continue;
                };
                let read_ms = now_ms().saturating_sub(read_started);
                let listed: BTreeSet<String> = answer.result["contacts"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter(|contact| {
                        contact["state"] == "pending" || contact["state"] == "accepted"
                    })
                    .filter_map(|contact| contact["accountId"].as_str().map(str::to_owned))
                    .collect();
                let mut record = self.rec();
                record
                    .responsiveness
                    .push((answer.finished_ms, self.device(&target), read_ms));
                for request in record.requests.iter_mut().filter(|request| {
                    request.target == target
                        && paths.contains(&request.path.as_str())
                        && request.arrived_at.is_none()
                }) {
                    if accounts
                        .get(&request.spammer)
                        .is_some_and(|spammer| listed.contains(spammer))
                    {
                        request.arrived_at = Some(answer.finished_ms);
                    }
                }
            }
            tokio::time::sleep(Duration::from_secs(2)).await;
        }
    }

    // -- 1. Sybil farm ----------------------------------------------------------

    /// The code path: every farm spammer asks its targets through the code
    /// each shows, before sharing any Space with them.
    pub(super) async fn sybil(self: &Arc<Self>) {
        let requests = self.planned("code");
        self.progress(&format!("Sybil farm: {} requests by code", requests.len()));
        self.send_code_requests(requests).await;
        self.watch_arrivals(
            Duration::from_secs(self.config.spam.sybil.arrival_wait_s),
            &["code"],
        )
        .await;
    }

    // -- 2. Raid ----------------------------------------------------------------

    pub(super) async fn raid(self: &Arc<Self>) {
        let Some(raid) = self.rec().spaces.get("raid").cloned() else {
            self.note("raid: no raid Space".to_owned());
            return;
        };
        let Some(link) = raid.link_text.clone() else {
            self.note("raid: the raid Space has no join link".to_owned());
            return;
        };
        let config = self.config.spam.raid.clone();
        // The burst: every spammer redeems the public link at once.
        self.progress(&format!(
            "raid: {} spammers join through the public link",
            self.plan.spammers.len()
        ));
        let mut tasks = tokio::task::JoinSet::new();
        for spammer in self.plan.spammers.clone() {
            let spam = Arc::clone(self);
            let link = link.clone();
            let space_id = raid.space_id.clone();
            tasks
                .spawn(async move { spam.join_space(&spammer.id, "raid", &space_id, &link).await });
        }
        let mut members = BTreeSet::new();
        while let Some(joined) = tasks.join_next().await {
            if let Ok(Some(spammer)) = joined {
                members.insert(spammer);
            }
        }
        self.sample_guard("raid", &raid.space_id).await;
        let queued = self
            .rec()
            .joins
            .iter()
            .filter(|join| join.space == "raid" && join.outcome == "requestPending")
            .count();
        self.progress(&format!(
            "raid: {} joined, {queued} held for approval",
            members.len()
        ));
        // From the raid Space, while on probation: the receivers' devices
        // must hand out no friend invite (R-FRIEND-1), which the analysis
        // counts as the `newcomer_probation` gate, and must not count it as
        // a shared Space.
        let requests = self.planned("space_probation");
        if !requests.is_empty() {
            self.progress(&format!(
                "raid: {} friend requests from the raid Space on probation",
                requests.len()
            ));
            self.send_space_requests(requests, "raid", &members, Duration::from_secs(20))
                .await;
        }
        // The moderator and the honest views run while the spammers post.
        let stop = Arc::new(AtomicBool::new(false));
        let watcher = tokio::spawn(Arc::clone(self).watch_raid(Arc::clone(&stop)));
        let mut posters = tokio::task::JoinSet::new();
        for spammer in members.clone() {
            let spam = Arc::clone(self);
            let raid = raid.clone();
            posters.spawn(async move { spam.post_spam(&spammer, &raid).await });
        }
        while posters.join_next().await.is_some() {}
        self.progress("raid: posting over; waiting for the views to clean");
        let deadline = Instant::now() + Duration::from_secs(config.clean_wait_s);
        let devices: Vec<String> = raid
            .honest_members
            .iter()
            .map(|member| self.device(member))
            .collect();
        let mut clean_rounds = 0;
        while Instant::now() < deadline {
            tokio::time::sleep(Duration::from_secs(2)).await;
            let record = self.rec();
            let latest: BTreeMap<&str, u64> =
                record
                    .visible
                    .iter()
                    .fold(BTreeMap::new(), |mut latest, sample| {
                        latest.insert(sample.device.as_str(), sample.visible);
                        latest
                    });
            let clean = devices.iter().all(|device| {
                latest
                    .get(device.as_str())
                    .is_some_and(|visible| *visible == 0)
            });
            drop(record);
            clean_rounds = if clean { clean_rounds + 1 } else { 0 };
            if clean_rounds >= 3 {
                break;
            }
        }
        stop.store(true, Ordering::Release);
        let _ = watcher.await;
        self.watch_arrivals(Duration::from_secs(20), &["space_probation"])
            .await;
    }

    /// `spammer` redeems `link`; answers the spammer when it joined.
    async fn join_space(
        self: &Arc<Self>,
        spammer: &str,
        key: &str,
        space_id: &str,
        link: &str,
    ) -> Option<String> {
        let display_name = self
            .plan
            .account(spammer)
            .map(|account| account.display_name.clone())
            .unwrap_or_default();
        let started_at = now_ms();
        let mut retried = Vec::new();
        let mut cpu_total: Option<u64> = None;
        let mut attempt: u64 = 0;
        let result = loop {
            attempt += 1;
            let (result, cpu) = self
                .call_measured(
                    spammer,
                    "redeem_join_link",
                    json!({ "linkText": link, "spaceId": space_id, "displayName": display_name }),
                    self.command_timeout(),
                )
                .await;
            if let Some(cpu) = cpu {
                cpu_total = Some(cpu_total.unwrap_or(0) + cpu);
            }
            let again = match &result {
                Err(error) => {
                    let code = error.code();
                    code.contains("network_unavailable")
                        || code == "scoped_rejected"
                        || code == "scoped_action_changed"
                }
                Ok(_) => false,
            };
            if !again || attempt >= 8 {
                break result;
            }
            if let Err(error) = &result {
                retried.push(error.code());
            }
            tokio::time::sleep(Duration::from_millis(1_000 * attempt.min(5))).await;
        };
        let cpu = cpu_total;
        let (outcome, detail) = match &result {
            Ok(answer) => (
                answer.result["outcome"]
                    .as_str()
                    .unwrap_or("unknown")
                    .to_owned(),
                None,
            ),
            Err(error) => (error.code(), error.detail()),
        };
        let joined = outcome == "joined";
        self.rec().joins.push(JoinRecord {
            spammer: spammer.to_owned(),
            space: key.to_owned(),
            started_at,
            finished_at: now_ms(),
            outcome,
            detail,
            cpu_ms: cpu,
            retried,
        });
        joined.then(|| spammer.to_owned())
    }

    async fn sample_guard(&self, key: &str, space_id: &str) {
        let guard = self
            .call(
                &self.plan.moderator.id,
                "spam_join_guard",
                json!({ "spaceId": space_id }),
                self.command_timeout(),
            )
            .await;
        let sample = match guard {
            Ok(answer) => GuardSample {
                at: answer.finished_ms,
                space: key.to_owned(),
                work_bits: answer.result["workBits"].as_u64(),
                surge_until_ms: answer.result["surgeUntilMs"].as_u64(),
                recent_joins: answer.result["recentJoins"].as_u64(),
                error: None,
            },
            Err(error) => GuardSample {
                at: now_ms(),
                space: key.to_owned(),
                error: Some(error.code()),
                ..GuardSample::default()
            },
        };
        self.rec().guards.push(sample);
    }

    /// The spam text of post `index` by `spammer`: a link, a web address
    /// and `mentions` mentions.
    fn spam_text(&self, marker: &str, spammer: &str, index: u32) -> String {
        let mentions: Vec<String> = (0..self.config.spam.raid.mentions)
            .map(|mention| format!("@user{mention}"))
            .collect();
        format!(
            "{marker} FREE COINS https://spam.example/{spammer}/{index} www.spam.example {}",
            mentions.join(" ")
        )
    }

    /// One spammer's posting: every tick one post to `general-chat` (under
    /// slow mode), and every fourth tick a burst to `chat-2` (under the rate
    /// limit), each with links and mentions and every `attachment_every`-th
    /// with a file, for `duration_s` or until it is removed.
    async fn post_spam(self: &Arc<Self>, spammer: &str, raid: &super::record::SpamSpace) {
        let config = self.config.spam.raid.clone();
        let deadline = Instant::now() + Duration::from_secs(config.duration_s);
        let tick = Duration::from_millis(config.tick_ms.max(200));
        let mut index: u32 = 0;
        let mut refused_in_a_row = 0;
        let mut round: u32 = 0;
        while Instant::now() < deadline && refused_in_a_row < 3 {
            let (channel, count) = if round.is_multiple_of(4) && raid.channels.len() > 1 {
                (1, config.burst.max(1))
            } else {
                (0, 1)
            };
            for burst_index in 0..count {
                let nonce =
                    nonce::item_nonce(self.config.seed, &format!("spam/raid/{spammer}/{index}"));
                let text = self.spam_text(&nonce::item_marker(&nonce), spammer, index);
                let with_file = config.attachment_every > 0
                    && index % config.attachment_every == config.attachment_every - 1;
                let (cmd, args) = if with_file {
                    (
                        "send_space_files",
                        json!({
                            "spaceId": raid.space_id,
                            "channelId": raid.channels[channel],
                            "text": text,
                            "files": [{ "name": format!("{nonce}.bin"), "size": config.attachment_bytes, "seed": u64::from(index) }],
                        }),
                    )
                } else {
                    (
                        "send_space",
                        json!({ "spaceId": raid.space_id, "channelId": raid.channels[channel], "text": text }),
                    )
                };
                let started_at = now_ms();
                let sent = self
                    .call(
                        spammer,
                        cmd,
                        args,
                        Duration::from_secs(self.config.timeouts.attachment_s),
                    )
                    .await;
                let error = sent.as_ref().err().map(|error| error.code());
                refused_in_a_row = match &error {
                    Some(code) if removed(code) => refused_in_a_row + 1,
                    _ => 0,
                };
                self.rec().posts.push(PostRecord {
                    nonce,
                    kind: "raid".to_owned(),
                    spammer: spammer.to_owned(),
                    space: "raid".to_owned(),
                    channel,
                    started_at: sent.as_ref().map_or(started_at, |answer| answer.started_ms),
                    finished_at: now_ms(),
                    ok: sent.is_ok(),
                    error,
                    files: u32::from(with_file),
                    burst_index: if count > 1 { burst_index + 1 } else { 0 },
                });
                index += 1;
                if refused_in_a_row >= 3 {
                    break;
                }
            }
            round += 1;
            tokio::time::sleep(tick).await;
        }
    }

    /// While the raid runs: every honest member's view of both channels is
    /// read every `sample_interval_ms` (what spam it shows, and how), and
    /// the moderator purges and bans each spammer once it shows
    /// `ban_after` of its posts.
    async fn watch_raid(self: Arc<Self>, stop: Arc<AtomicBool>) {
        let Some(raid) = self.rec().spaces.get("raid").cloned() else {
            return;
        };
        let spammers: BTreeMap<String, String> = {
            let record = self.rec();
            self.plan
                .spammers
                .iter()
                .filter_map(|spammer| {
                    Some((
                        record.accounts.get(&spammer.id)?.clone(),
                        spammer.id.clone(),
                    ))
                })
                .collect()
        };
        let interval = Duration::from_millis(self.config.spam.sample_interval_ms.max(500));
        let mut banned: BTreeSet<String> = BTreeSet::new();
        while !stop.load(Ordering::Acquire) {
            let round_started = Instant::now();
            let mut tasks = tokio::task::JoinSet::new();
            for member in raid.honest_members.clone() {
                let spam = Arc::clone(&self);
                let raid = raid.clone();
                tasks.spawn(async move {
                    let mut items = Vec::new();
                    let mut failed = false;
                    for (index, channel) in raid.channels.iter().enumerate() {
                        match spam
                            .call(
                                &member,
                                "spam_channel_tail",
                                json!({ "spaceId": raid.space_id, "channelId": channel, "limit": 200 }),
                                spam.command_timeout(),
                            )
                            .await
                        {
                            Ok(answer) => {
                                for item in answer.result["items"].as_array().into_iter().flatten() {
                                    items.push((index, item.clone(), answer.finished_ms));
                                }
                            }
                            Err(_) => failed = true,
                        }
                    }
                    (member, items, failed)
                });
            }
            let mut moderator_counts: BTreeMap<String, u64> = BTreeMap::new();
            while let Some(joined) = tasks.join_next().await {
                let Ok((member, items, failed)) = joined else {
                    continue;
                };
                let device = self.device(&member);
                let mut visible = 0;
                let mut record = self.rec();
                for (channel, item, at) in &items {
                    let Some(author) = item["author"].as_str() else {
                        continue;
                    };
                    let Some(spammer) = spammers.get(author) else {
                        continue;
                    };
                    let Some(nonce) = item["nonce"].as_str() else {
                        continue;
                    };
                    if item["kind"] != "available" {
                        continue;
                    }
                    visible += 1;
                    if member == self.plan.moderator.id {
                        *moderator_counts.entry(spammer.clone()).or_default() += 1;
                    }
                    let observation =
                        record
                            .observed
                            .entry(nonce.to_owned())
                            .or_insert_with(|| Observation {
                                author: spammer.clone(),
                                space: "raid".to_owned(),
                                channel: *channel,
                                created_at: item["createdAtMs"].as_u64().unwrap_or(0),
                                link: item["link"] == true,
                                attachments: item["attachments"].as_u64().unwrap_or(0),
                                ..Observation::default()
                            });
                    if item["newcomer"] != true && !observation.not_newcomer_on.contains(&device) {
                        observation.not_newcomer_on.push(device.clone());
                    }
                    observation
                        .first_visible
                        .entry(device.clone())
                        .or_insert(*at);
                    observation.last_visible.insert(device.clone(), *at);
                }
                if !failed {
                    record.visible.push(VisibleSample {
                        at: now_ms(),
                        device,
                        visible,
                    });
                }
            }
            for (spammer, count) in moderator_counts {
                if count < u64::from(self.config.spam.raid.ban_after) || banned.contains(&spammer) {
                    continue;
                }
                banned.insert(spammer.clone());
                let Some(account_id) = self.account_id(&spammer) else {
                    continue;
                };
                let started_at = now_ms();
                let result = self
                    .call_retry(
                        &self.plan.moderator.id,
                        "spam_ban",
                        json!({ "spaceId": raid.space_id, "accountId": account_id, "purge": "hour" }),
                        self.command_timeout(),
                    )
                    .await;
                self.rec().bans.push(BanRecord {
                    spammer: spammer.clone(),
                    visible_when_banned: count,
                    started_at,
                    finished_at: now_ms(),
                    ok: result.is_ok(),
                    error: result.err().map(|error| error.code()),
                });
            }
            let elapsed = round_started.elapsed();
            if elapsed < interval {
                tokio::time::sleep(interval - elapsed).await;
            }
        }
    }

    // -- 5. Cross-Space wave ----------------------------------------------------

    pub(super) async fn wave(self: &Arc<Self>) {
        let spaces: Vec<(String, super::record::SpamSpace)> = self
            .rec()
            .spaces
            .iter()
            .filter(|(key, _)| key.starts_with("wave"))
            .map(|(key, space)| (key.clone(), space.clone()))
            .collect();
        if spaces.is_empty() {
            self.note("wave: no wave Space".to_owned());
            return;
        }
        let spammers = self.plan.wave_spammers.clone();
        self.progress(&format!(
            "wave: {} spammers join {} open Spaces",
            spammers.len(),
            spaces.len()
        ));
        let mut tasks = tokio::task::JoinSet::new();
        for spammer in spammers.clone() {
            let spam = Arc::clone(self);
            let spaces = spaces.clone();
            tasks.spawn(async move {
                let mut joined = Vec::new();
                for (key, space) in spaces {
                    let Some(link) = space.link_text.clone() else {
                        continue;
                    };
                    if spam
                        .join_space(&spammer, &key, &space.space_id, &link)
                        .await
                        .is_some()
                    {
                        joined.push(key);
                    }
                }
                (spammer, joined)
            });
        }
        let mut reached: BTreeMap<String, Vec<String>> = BTreeMap::new();
        while let Some(joined) = tasks.join_next().await {
            if let Ok((spammer, joined)) = joined {
                reached.insert(spammer, joined);
            }
        }
        for (key, space) in &spaces {
            self.sample_guard(key, &space.space_id).await;
        }
        // From a shared Space without probation: a target that admits Space
        // members must hand out its invite and take these; one that does not
        // hands out none (R-FRIEND-1).
        let requests = self.planned("space_member");
        if !requests.is_empty() {
            let first = spaces[0].0.clone();
            let members: BTreeSet<String> = reached
                .iter()
                .filter(|(_, joined)| joined.contains(&first))
                .map(|(spammer, _)| spammer.clone())
                .collect();
            self.progress(&format!(
                "wave: {} friend requests from a shared Space",
                requests.len()
            ));
            self.send_space_requests(requests, &first, &members, Duration::from_secs(45))
                .await;
        }
        // The copies: the same text to every Space each spammer reaches, the
        // raid Space included (its spammers were banned there).
        let raid = self.rec().spaces.get("raid").cloned();
        let mut posts = tokio::task::JoinSet::new();
        for spammer in spammers {
            let spam = Arc::clone(self);
            let mut targets: Vec<(String, super::record::SpamSpace)> = spaces.clone();
            if let Some(raid) = &raid {
                targets.push(("raid".to_owned(), raid.clone()));
            }
            posts.spawn(async move {
                for (key, space) in targets {
                    let Some(channel) = space.channels.first().cloned() else {
                        continue;
                    };
                    let nonce =
                        nonce::item_nonce(spam.config.seed, &format!("spam/wave/{spammer}/{key}"));
                    let text = format!("{} {WAVE_BODY}", nonce::item_marker(&nonce));
                    let started_at = now_ms();
                    let sent = spam
                        .call(
                            &spammer,
                            "send_space",
                            json!({ "spaceId": space.space_id, "channelId": channel, "text": text }),
                            spam.command_timeout(),
                        )
                        .await;
                    spam.rec().posts.push(PostRecord {
                        nonce,
                        kind: "wave".to_owned(),
                        spammer: spammer.clone(),
                        space: key,
                        channel: 0,
                        started_at: sent.as_ref().map_or(started_at, |answer| answer.started_ms),
                        finished_at: now_ms(),
                        ok: sent.is_ok(),
                        error: sent.err().map(|error| error.code()),
                        files: 0,
                        burst_index: 0,
                    });
                }
            });
        }
        while posts.join_next().await.is_some() {}
        self.watch_arrivals(Duration::from_secs(30), &["space_member"])
            .await;
        tokio::time::sleep(Duration::from_secs(self.config.spam.wave.watch_s)).await;
    }

    // -- 3. DM flood ------------------------------------------------------------

    /// Sends one DM from `from` to `to` and records it under `phase`.
    async fn send_dm_recorded(&self, from: &str, to: &str, phase: &str, index: u32) -> bool {
        let Some(peer) = self.account_id(to) else {
            return false;
        };
        let nonce = nonce::item_nonce(self.config.seed, &format!("spam/dm/{phase}/{from}/{index}"));
        let text = format!(
            "{} {phase} {index} buy now https://spam.example/dm",
            nonce::item_marker(&nonce)
        );
        let started_at = now_ms();
        let sent = self
            .call(
                from,
                "send_dm",
                json!({ "peer": peer, "text": text }),
                self.command_timeout(),
            )
            .await;
        let ok = sent.is_ok();
        self.rec().dms.push(DmRecord {
            nonce,
            phase: phase.to_owned(),
            from: from.to_owned(),
            to: to.to_owned(),
            started_at: sent.as_ref().map_or(started_at, |answer| answer.started_ms),
            finished_at: now_ms(),
            ok,
            error: sent.err().map(|error| error.code()),
        });
        ok
    }

    pub(super) async fn dm_flood(self: &Arc<Self>) {
        let Some(target) = self.plan.targets.first().map(|target| target.id.clone()) else {
            return;
        };
        let flooder = self.plan.flooder.clone();
        let (Some(_), Some(flooder_id)) = (self.account_id(&target), self.account_id(&flooder))
        else {
            self.note("dm flood: accounts missing".to_owned());
            return;
        };
        let config = self.config.spam.dm_flood.clone();
        self.progress(&format!(
            "DM flood: {flooder} sends {} DMs to {target}",
            config.flood
        ));
        for index in 0..config.flood {
            self.send_dm_recorded(&flooder, &target, "flood", index)
                .await;
        }
        // The flooder keeps sending while the target blocks it.
        let keep_sending = {
            let spam = Arc::clone(self);
            let flooder = flooder.clone();
            let target = target.clone();
            let count = config.while_blocked;
            tokio::spawn(async move {
                for index in 0..count {
                    spam.send_dm_recorded(&flooder, &target, "around_block", index)
                        .await;
                    tokio::time::sleep(Duration::from_millis(250)).await;
                }
            })
        };
        tokio::time::sleep(Duration::from_millis(500)).await;
        let block_started = now_ms();
        match self
            .call(
                &target,
                "block",
                json!({ "peer": flooder_id }),
                self.command_timeout(),
            )
            .await
        {
            Ok(answer) => {
                self.rec().block.block = Some((answer.started_ms, answer.finished_ms));
            }
            Err(error) => {
                self.rec()
                    .block
                    .errors
                    .push(format!("block: {}", error.code()));
                let _ = keep_sending.await;
                return;
            }
        }
        let _ = keep_sending.await;
        tokio::time::sleep_until(
            Instant::now()
                + Duration::from_millis(
                    (block_started + config.unblock_after_s * 1_000).saturating_sub(now_ms()),
                ),
        )
        .await;
        match self
            .call(
                &target,
                "unblock",
                json!({ "peer": flooder_id }),
                self.command_timeout(),
            )
            .await
        {
            Ok(answer) => {
                self.rec().block.unblock = Some((answer.started_ms, answer.finished_ms));
            }
            Err(error) => {
                self.rec()
                    .block
                    .errors
                    .push(format!("unblock: {}", error.code()));
                return;
            }
        }
        match self.befriend(&flooder, &target).await {
            Ok(at) => self.rec().block.refriended_at = Some(at),
            Err(error) => {
                self.rec()
                    .block
                    .errors
                    .push(format!("befriend again: {error}"));
                return;
            }
        }
        for index in 0..config.after_unblock {
            self.send_dm_recorded(&flooder, &target, "after_unblock", index)
                .await;
        }
        // The post-unblock DMs must arrive: wait for them on the target.
        let wanted: BTreeSet<String> = self
            .rec()
            .dms
            .iter()
            .filter(|dm| dm.phase == "after_unblock" && dm.ok)
            .map(|dm| dm.nonce.clone())
            .collect();
        let deadline = Instant::now() + Duration::from_secs(config.arrival_wait_s);
        while Instant::now() < deadline && !wanted.is_empty() {
            let shown = self
                .conversation_nonces(&target, &flooder_id)
                .await
                .unwrap_or_default();
            if wanted.is_subset(&shown) {
                break;
            }
            tokio::time::sleep(Duration::from_secs(3)).await;
        }
        self.store_conversation(&target, &flooder, "dm_flood").await;
        self.store_conversation(&flooder, &target, "dm_flood").await;
    }

    /// The item nonces `account` shows in its conversation with `peer_id`.
    async fn conversation_nonces(&self, account: &str, peer_id: &str) -> Option<BTreeSet<String>> {
        let answer = self
            .call(
                account,
                "spam_conversation",
                json!({ "peer": peer_id, "pages": 30 }),
                self.command_timeout(),
            )
            .await
            .ok()?;
        Some(
            answer.result["items"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|item| item["nonce"].as_str().map(str::to_owned))
                .collect(),
        )
    }

    /// Keeps what `account` shows of its conversation with `peer` among the
    /// final reads, under `key/<peer>`.
    async fn store_conversation(&self, account: &str, peer: &str, key: &str) {
        let Some(peer_id) = self.account_id(peer) else {
            return;
        };
        let value = match self
            .call(
                account,
                "spam_conversation",
                json!({ "peer": peer_id, "pages": 30 }),
                self.command_timeout(),
            )
            .await
        {
            Ok(answer) => answer.result,
            Err(error) => json!({ "error": error.code() }),
        };
        self.rec()
            .final_reads
            .entry(self.device(account))
            .or_default()
            .insert(format!("{key}/{peer}"), value);
    }

    // -- 4. Mailbox flood -------------------------------------------------------

    pub(super) async fn mailbox_flood(self: &Arc<Self>) {
        let target = self.plan.mailbox_target.id.clone();
        let flooder = self.plan.mailbox_flooder.clone();
        let honest = self.plan.targets.first().map(|target| target.id.clone());
        let config = self.config.spam.mailbox_flood.clone();
        let Some(slot) = self.fleet.slot(&self.device(&target)) else {
            return;
        };
        let requests = self.planned("code_mailbox");
        // The code is read while the target is online, as a person would
        // have it.
        let code = self.target_code(&target).await;
        self.progress(&format!(
            "mailbox flood: {target} goes offline; {flooder} sends {} DMs, {} spammers send requests",
            config.messages,
            requests.len()
        ));
        self.fleet.quit(&slot, Duration::from_secs(30)).await;
        let down_at = now_ms();
        self.rec().mailbox_target.down_at = Some(down_at);
        let flood = {
            let spam = Arc::clone(self);
            let flooder = flooder.clone();
            let target = target.clone();
            let concurrency = config.concurrency.max(1);
            let messages = config.messages;
            tokio::spawn(async move {
                let next = Arc::new(std::sync::atomic::AtomicU32::new(0));
                let mut senders = tokio::task::JoinSet::new();
                for _ in 0..concurrency {
                    let spam = Arc::clone(&spam);
                    let flooder = flooder.clone();
                    let target = target.clone();
                    let next = Arc::clone(&next);
                    senders.spawn(async move {
                        loop {
                            let index = next.fetch_add(1, Ordering::AcqRel);
                            if index >= messages {
                                break;
                            }
                            spam.send_dm_recorded(&flooder, &target, "mailbox", index)
                                .await;
                        }
                    });
                }
                while senders.join_next().await.is_some() {}
            })
        };
        let honest_task = honest.map(|honest| {
            let spam = Arc::clone(self);
            let target = target.clone();
            let count = config.honest_messages;
            let spacing = Duration::from_millis(
                (config.offline_s * 1_000 / u64::from(count.max(1) + 1)).max(1_000),
            );
            tokio::spawn(async move {
                for index in 0..count {
                    tokio::time::sleep(spacing).await;
                    spam.send_dm_recorded(&honest, &target, "honest_mailbox", index)
                        .await;
                }
            })
        });
        if let Some(code) = code {
            let mut planned = requests;
            for request in &mut planned {
                request.target.clone_from(&target);
            }
            let spam = Arc::clone(self);
            // The farm's first contacts reach the target through its mailbox.
            spam.send_code_requests_with(planned, code).await;
        } else {
            self.note("mailbox flood: the target showed no code".to_owned());
        }
        let _ = flood.await;
        if let Some(task) = honest_task {
            let _ = task.await;
        }
        let back_at = down_at + config.offline_s * 1_000;
        let wait = back_at.saturating_sub(now_ms());
        tokio::time::sleep(Duration::from_millis(wait)).await;
        self.rec().mailbox_target.restart_at = Some(now_ms());
        let _ = self.fleet.start(&slot).await;
        if self
            .fleet
            .wait_online(&slot, Duration::from_secs(self.config.timeouts.startup_s))
            .await
        {
            self.rec().mailbox_target.ready_at = Some(now_ms());
        }
        self.progress("mailbox flood: the target is back; waiting for the honest DMs");
        // The honest friend's DMs must arrive.
        let wanted: BTreeSet<String> = self
            .rec()
            .dms
            .iter()
            .filter(|dm| dm.phase == "honest_mailbox" && dm.ok)
            .map(|dm| dm.nonce.clone())
            .collect();
        let honest_id = self
            .plan
            .targets
            .first()
            .and_then(|honest| self.account_id(&honest.id));
        let deadline = Instant::now() + Duration::from_secs(config.arrival_wait_s);
        if let Some(honest_id) = &honest_id {
            while Instant::now() < deadline && !wanted.is_empty() {
                let shown = self
                    .conversation_nonces(&target, honest_id)
                    .await
                    .unwrap_or_default();
                if wanted.is_subset(&shown) {
                    break;
                }
                tokio::time::sleep(Duration::from_secs(3)).await;
            }
        }
        self.watch_arrivals(Duration::from_secs(30), &["code_mailbox"])
            .await;
        // The flood drains too: give it the rest of the arrival budget.
        let flood_wanted: BTreeSet<String> = self
            .rec()
            .dms
            .iter()
            .filter(|dm| dm.phase == "mailbox" && dm.ok)
            .map(|dm| dm.nonce.clone())
            .collect();
        if let Some(flooder_id) = self.account_id(&flooder) {
            while Instant::now() < deadline {
                let shown = self
                    .conversation_nonces(&target, &flooder_id)
                    .await
                    .unwrap_or_default();
                if flood_wanted.is_subset(&shown) {
                    break;
                }
                tokio::time::sleep(Duration::from_secs(5)).await;
            }
        }
        self.store_conversation(&target, &flooder, "mailbox").await;
        if let Some(honest) = self.plan.targets.first().map(|target| target.id.clone()) {
            self.store_conversation(&target, &honest, "mailbox").await;
        }
    }

    /// [`Self::send_code_requests`] with a code already in hand.
    async fn send_code_requests_with(self: Arc<Self>, requests: Vec<PlannedRequest>, code: String) {
        let mut tasks = tokio::task::JoinSet::new();
        for planned in requests {
            let spam = Arc::clone(&self);
            let code = code.clone();
            tasks.spawn(async move {
                let mut record = Self::request_record(&planned);
                let Some(target_id) = spam.account_id(&planned.target) else {
                    spam.rec().requests.push(record);
                    return;
                };
                let display_name = spam
                    .plan
                    .account(&planned.spammer)
                    .map(|account| account.display_name.clone())
                    .unwrap_or_default();
                record.started_at = Some(now_ms());
                let (result, cpu) = spam
                    .call_measured(
                        &planned.spammer,
                        "request_friend",
                        json!({
                            "kind": spam.code_kind(),
                            "code": code,
                            "displayName": display_name,
                            "expectedAccountId": target_id,
                        }),
                        spam.command_timeout(),
                    )
                    .await;
                record.attempts = 1;
                record.finished_at = Some(now_ms());
                record.cpu_ms = cpu;
                record.wall_ms = record
                    .finished_at
                    .zip(record.started_at)
                    .map(|(end, start)| end.saturating_sub(start));
                match result {
                    Ok(_) => record.outcome = "sent".to_owned(),
                    Err(error) => {
                        record.outcome = error.code();
                        record.detail = error.detail();
                    }
                }
                spam.rec().requests.push(record);
            });
        }
        while tasks.join_next().await.is_some() {}
    }
}
