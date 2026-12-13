//! The busy Space (`--busy`, `docs/operations/bot-swarm.md`, "Busy Space"):
//! runs the [`plan::BusyPlan`]'s timeline beside the activity window -- one
//! lane per device, so a device's voice joins, talk, streams and posts keep
//! their order -- and hunts for trouble while it does:
//!
//! - every bot command it sends that fails, hangs or crawls is a finding
//!   (the device, the command, the code and detail), except refusals the
//!   scenario expects;
//! - the census compares what sampled members show -- the Space's channels,
//!   each voice channel's roster, who is live -- with each other and with
//!   what the run did; a difference that outlives the grace and the next
//!   census is a finding;
//! - every voice stay reads the device's own voice counters: a stay that
//!   heard nothing while others talked, or lost too much, is a finding;
//! - every watch counts the frames, gaps and corrupt payloads it got;
//! - at the end, every crash, panic or hang of a busy device is a finding
//!   with the last lines of its log.
//!
//! The conversations and DMs are the main plan's and the end verification
//! judges them; what this module runs is judged here.

pub mod plan;

use std::{
    collections::{BTreeMap, BTreeSet},
    sync::{Arc, Mutex, MutexGuard, PoisonError},
    time::{Duration, Instant},
};

use serde::Serialize;
use serde_json::{Value, json};

use self::plan::{BusyEvent, BusyKind, BusyPlan};
use super::{
    exec::Exec,
    ledger::{self, CreatedChannel, Ledger},
    procs::CallError,
    verify::Finding,
};
use crate::{config::Config, now_ms};

/// Refusals the scenario runs into on purpose or by the network's timing,
/// recorded without a finding.
const EXPECTED: [&str; 6] = [
    "video_no_stream",
    "scoped_send_paced",
    "scoped_not_member",
    "bot_offline",
    "network_unavailable",
    "scoped_action_changed",
];

// These lookups precede the write. Only the final failure is a finding.
const PENDING_OBJECT: &[&str] = &[
    "scoped_not_found",
    "scoped_message_not_found",
    "scoped_unknown_message",
    "scoped_thread_not_found",
    "webxdc_unknown_instance",
    "scoped_poll_not_found",
];

fn watch_seconds(stats: &Value, elapsed: u64) -> u64 {
    match (stats["startedMs"].as_u64(), stats["endedMs"].as_u64()) {
        (Some(start), Some(end)) if end >= start => (end - start) / 1_000,
        _ => elapsed,
    }
}

fn full_with_room(tree: &Value, device: &str) -> bool {
    tree["refusedWithRoom"][device].as_bool() != Some(false)
}

fn finding(category: &str, hard: bool, device: Option<&str>, detail: String) -> Finding {
    Finding {
        category: category.to_owned(),
        hard,
        device: device.map(str::to_owned),
        account: device.map(|device| device.split('-').next().unwrap_or(device).to_owned()),
        item: None,
        detail,
    }
}

/// One command this module sent.
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CommandRecord {
    pub at: u64,
    pub device: String,
    pub cmd: String,
    pub ms: u64,
    pub ok: bool,
    pub error: Option<String>,
}

/// One voice stay as it ran, with the device's counters over it.
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct StayRecord {
    pub device: String,
    pub channel: u32,
    pub from: u64,
    pub to: u64,
    pub others_talk_ms: u64,
    pub deafened: bool,
    pub sent: u64,
    pub loud: u64,
    pub received: u64,
    pub lost: u64,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WatchRecord {
    pub device: String,
    pub streamer: String,
    pub seconds: u64,
    pub stats: Value,
}

#[derive(Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Records {
    pub commands: Vec<CommandRecord>,
    pub findings: Vec<Finding>,
    pub stays: Vec<StayRecord>,
    pub watches: Vec<WatchRecord>,
    pub streams: Vec<Value>,
    pub census_rounds: u32,
    pub census_checks: u64,
    pub census_mismatches: u64,
    pub done: BTreeMap<String, u64>,
    pub skipped: BTreeMap<String, u64>,
    pub yapp: Option<Value>,
    /// Watch parties: the relay tree as read, and each relay leave with
    /// how soon its children got frames again.
    pub party_trees: Vec<Value>,
    pub party_reparents: Vec<Value>,
}

#[derive(Default)]
struct VoiceNow {
    space: String,
    channel: u32,
    since: u64,
    totals: Value,
    deafened: bool,
}

#[derive(Default)]
struct State {
    ids: BTreeMap<String, (String, String)>,
    forum: BTreeMap<String, String>,
    created: BTreeMap<String, (String, String)>,
    categories: BTreeMap<String, String>,
    threads: BTreeMap<String, (String, String, String)>,
    polls: BTreeMap<String, (String, String, String)>,
    spam: BTreeMap<String, (String, String, String)>,
    yapp: BTreeMap<String, (String, String, String)>,
    groups: BTreeMap<String, (String, String)>,
    stickers: BTreeMap<String, String>,
    voice: BTreeMap<String, VoiceNow>,
    streaming: BTreeMap<String, u64>,
    watching: BTreeMap<String, (String, u64)>,
    /// When each device's voice or stream state last changed (wall ms).
    changed: BTreeMap<String, u64>,
    /// When the Space's channel list last changed.
    channels_changed: BTreeMap<String, u64>,
    /// Census differences seen once, by key: a second sighting is a finding.
    pending: BTreeMap<String, String>,
    incidents_seen: usize,
    /// Devices the chaos restarted, with the voice stay and the watch they lost,
    /// for the run to put back: `(device, (space, channel), streamer)`.
    reissue: Vec<(String, Option<(String, u32)>, Option<String>)>,
    /// `(viewer, streamer)` pairs already reported as missing from a relay tree.
    unplaced_reported: BTreeSet<(String, String)>,
}

impl State {
    fn media_devices(&self) -> BTreeSet<String> {
        self.voice
            .keys()
            .chain(self.streaming.keys())
            .chain(self.watching.keys())
            .cloned()
            .collect()
    }
}

/// What a relay tree looks like.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct TreeShape {
    pub viewers: usize,
    /// Fed by the sharer itself.
    pub direct: usize,
    /// Viewers feeding at least one other.
    pub relays: usize,
    pub depth: u64,
    pub max_children: usize,
}

impl TreeShape {
    #[must_use]
    pub fn of(tree: &Value) -> Self {
        let viewers = tree["viewers"].as_array().cloned().unwrap_or_default();
        let mut children: BTreeMap<String, usize> = BTreeMap::new();
        for viewer in &viewers {
            if let Some(parent) = viewer["parentDeviceId"].as_str() {
                *children.entry(parent.to_owned()).or_default() += 1;
            }
        }
        let relays = viewers
            .iter()
            .filter(|viewer| {
                viewer["deviceId"]
                    .as_str()
                    .is_some_and(|id| children.contains_key(id))
            })
            .count();
        Self {
            viewers: viewers.len(),
            direct: viewers
                .iter()
                .filter(|viewer| viewer["parentDeviceId"].is_null())
                .count(),
            relays,
            depth: viewers
                .iter()
                .filter_map(|viewer| viewer["depth"].as_u64())
                .max()
                .unwrap_or(0),
            max_children: children.values().copied().max().unwrap_or(0),
        }
    }
}

pub struct Busy {
    pub config: Config,
    pub plan: BusyPlan,
    state: Mutex<State>,
    records: Mutex<Records>,
    /// Which machine each device runs on (`--hosts`), for the findings.
    hosts: Mutex<BTreeMap<String, String>>,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// What a lane's command gives back: the answer, or why there is none.
enum Outcome {
    Ok(Value),
    Failed(String),
}

impl Busy {
    #[must_use]
    pub fn new(config: Config, plan: BusyPlan) -> Arc<Self> {
        Arc::new(Self {
            config,
            plan,
            state: Mutex::new(State::default()),
            records: Mutex::new(Records::default()),
            hosts: Mutex::new(BTreeMap::new()),
        })
    }

    pub fn records(&self) -> MutexGuard<'_, Records> {
        lock(&self.records)
    }

    pub(super) fn media_devices(&self) -> BTreeSet<String> {
        lock(&self.state).media_devices()
    }

    fn push(&self, mut found: Finding) {
        // Every device a finding names gets its machine.
        let hosts = lock(&self.hosts).clone();
        if hosts.values().collect::<BTreeSet<_>>().len() > 1 {
            if let Some(device) = &found.device {
                found.detail = format!(
                    "[on {}] {}",
                    hosts.get(device).map_or("?", String::as_str),
                    found.detail
                );
            }
            for (device, host) in &hosts {
                let tagged = format!("{device} (on {host})");
                if found.detail.contains(device.as_str()) && !found.detail.contains(&tagged) {
                    found.detail = found
                        .detail
                        .replace(&format!("{device} "), &format!("{tagged} "));
                }
            }
        }
        println!(
            "[{}] busy: {} {}: {}",
            super::clock(),
            if found.hard { "FINDING" } else { "note" },
            found.category,
            found.detail
        );
        lock(&self.records).findings.push(found);
    }

    fn count(&self, key: &str, done: bool) {
        let mut records = lock(&self.records);
        let map = if done {
            &mut records.done
        } else {
            &mut records.skipped
        };
        *map.entry(key.to_owned()).or_default() += 1;
    }

    /// Sends one command to `device`, waiting up to a minute for it to be
    /// online, and records it; a failure the scenario does not expect, a
    /// hang or a crawl is a finding.
    async fn cmd(&self, exec: &Exec, device: &str, cmd: &str, args: Value) -> Outcome {
        self.cmd_expect(exec, device, cmd, args, &[]).await
    }

    async fn cmd_expect(
        &self,
        exec: &Exec,
        device: &str,
        cmd: &str,
        args: Value,
        expected: &[&str],
    ) -> Outcome {
        let Some(slot) = exec.fleet.slot(device) else {
            return Outcome::Failed("no_such_bot".to_owned());
        };
        if !exec.fleet.wait_online(&slot, Duration::from_secs(60)).await {
            self.count(&format!("offline:{cmd}"), false);
            return Outcome::Failed("bot_offline".to_owned());
        }
        let started = Instant::now();
        let at = now_ms();
        let result = exec
            .fleet
            .call(&slot, cmd, args, exec.command_timeout())
            .await;
        let ms = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);
        let (ok, error) = match &result {
            Ok(_) => (true, None),
            Err(error) => (false, Some(error.code())),
        };
        lock(&self.records).commands.push(CommandRecord {
            at,
            device: device.to_owned(),
            cmd: cmd.to_owned(),
            ms,
            ok,
            error: error.clone(),
        });
        if ms > self.config.busy.slow_command_s * 1_000 && ok {
            self.push(finding(
                "busy_command_slow",
                false,
                Some(device),
                format!("`{cmd}` took {} s", ms / 1_000),
            ));
        }
        match result {
            Ok(answer) => Outcome::Ok(answer.result),
            Err(error) => {
                let code = error.code();
                let detail = error.detail().unwrap_or_default();
                match error {
                    CallError::Offline | CallError::Exited => {
                        // The process incident is judged at the end.
                    }
                    CallError::Timeout => self.push(finding(
                        "busy_command_hung",
                        true,
                        Some(device),
                        format!(
                            "`{cmd}` gave no answer within {} s; look at the bot log around then",
                            exec.command_timeout().as_secs()
                        ),
                    )),
                    _ if EXPECTED.contains(&code.as_str()) || expected.contains(&code.as_str()) => {
                    }
                    _ => self.push(finding(
                        "busy_command_failed",
                        true,
                        Some(device),
                        format!("`{cmd}` failed: {code} {detail}"),
                    )),
                }
                Outcome::Failed(code)
            }
        }
    }

    /// The real Space id and text channel id of a plan channel reference.
    fn place(&self, exec: &Exec, space: &str, channel: &str) -> Option<(String, String)> {
        let ledger = ledger::lock(&exec.ledger);
        let record = ledger.spaces.get(space)?;
        let space_id = record.space_id.clone()?;
        if let Some(tag) = channel.strip_prefix("c:") {
            drop(ledger);
            return lock(&self.state)
                .created
                .get(tag)
                .map(|(_, id)| (space_id, id.clone()));
        }
        let index: usize = channel.strip_prefix("t:")?.parse().ok()?;
        let channel_id = record.channels.get(index).cloned().flatten()?;
        Some((space_id, channel_id))
    }

    fn space_id(exec: &Exec, space: &str) -> Option<String> {
        exec.space_id(space)
    }

    /// The voice channel ids of `space`, the default one first, then the
    /// configured extras in order.
    fn voice_channel(&self, exec: &Exec, space: &str, index: u32) -> Option<String> {
        let ledger = ledger::lock(&exec.ledger);
        let record = ledger.spaces.get(space)?;
        let extras: Vec<String> = if space == "bs1" {
            self.config
                .busy
                .voice_channels
                .iter()
                .cloned()
                .chain(
                    (self.config.busy.parties > 0).then(|| self.config.busy.party_channel.clone()),
                )
                .collect()
        } else {
            Vec::new()
        };
        let default = record
            .voice_channels
            .iter()
            .find(|(name, _)| !extras.contains(name))
            .map(|(_, id)| id.clone());
        if index == 0 {
            return default;
        }
        let name = extras.get(index as usize - 1)?;
        record.voice_channels.get(name).cloned()
    }

    /// A device's account and device ids, read once.
    async fn ids(&self, exec: &Exec, device: &str) -> Option<(String, String)> {
        if let Some(ids) = lock(&self.state).ids.get(device) {
            return Some(ids.clone());
        }
        let Outcome::Ok(info) = self.cmd(exec, device, "info", json!({})).await else {
            return None;
        };
        let ids = (
            info["accountId"].as_str()?.to_owned(),
            info["deviceId"].as_str()?.to_owned(),
        );
        lock(&self.state).ids.insert(device.to_owned(), ids.clone());
        Some(ids)
    }

    /// Waits until `account` is a member of `space` by the run's own record.
    async fn member(&self, exec: &Exec, space: &str, account: &str, wait: Duration) -> bool {
        let Some(plan_space) = exec.plan.spaces.iter().find(|s| s.id == space) else {
            return false;
        };
        exec.wait_until(wait, || exec.is_member_now(plan_space, account))
            .await
    }

    /// Runs the timeline: a lane per device, the census and the owner hooks;
    /// then everyone in voice leaves, with its last counters read.
    pub async fn run(self: Arc<Self>, exec: Arc<Exec>) {
        let _ = exec.activity_started().await;
        *lock(&self.hosts) = exec
            .fleet
            .slots()
            .map(|slot| (slot.id.clone(), slot.host.name.clone()))
            .collect();
        exec.progress(&format!(
            "busy: profile `{}`, {} people, {} timeline events, {} voice stays",
            self.plan.profile,
            self.plan.people.len(),
            self.plan.events.len(),
            self.plan.stays.len()
        ));
        let mut lanes: BTreeMap<String, Vec<BusyEvent>> = BTreeMap::new();
        for event in &self.plan.events {
            let lane = if event.device.is_empty() {
                match event.kind {
                    BusyKind::Census { .. } => "~census".to_owned(),
                    BusyKind::PartyRelayLeave { .. } | BusyKind::PartyTree { .. } => {
                        "~party".to_owned()
                    }
                    _ => "~owner".to_owned(),
                }
            } else {
                event.device.clone()
            };
            lanes.entry(lane).or_default().push(event.clone());
        }
        let mut tasks = tokio::task::JoinSet::new();
        for (_, events) in lanes {
            let busy = Arc::clone(&self);
            let exec = Arc::clone(&exec);
            tasks.spawn(async move {
                for event in events {
                    exec.at(event.at_ms).await;
                    busy.handle(&exec, &event).await;
                }
            });
        }
        if exec.share_links_enabled() {
            // A person joining through a share link waits for a mod like in a
            // real Space: a busy mod approves what is pending.
            let busy = Arc::clone(&self);
            let exec = Arc::clone(&exec);
            tasks.spawn(async move { busy.approve_outsiders(&exec).await });
        }
        let deadline = Instant::now()
            + Duration::from_millis(self.plan.activity_ms)
            + Duration::from_secs(600);
        loop {
            match tokio::time::timeout_at(deadline.into(), tasks.join_next()).await {
                Ok(Some(_)) => {}
                Ok(None) => break,
                Err(_) => {
                    self.push(finding(
                        "busy_lane_overran",
                        false,
                        None,
                        "a busy lane was still running 10 minutes after the window".to_owned(),
                    ));
                    tasks.abort_all();
                    break;
                }
            }
        }
        // Everyone still in voice leaves, so every link ends with its report.
        let present: Vec<String> = lock(&self.state).voice.keys().cloned().collect();
        let mut leaves = tokio::task::JoinSet::new();
        for device in present {
            let busy = Arc::clone(&self);
            let exec = Arc::clone(&exec);
            leaves.spawn(async move { busy.leave_voice(&exec, &device).await });
        }
        while leaves.join_next().await.is_some() {}
        let records = self.records();
        exec.progress(&format!(
            "busy: done ({} commands, {} findings, {} stays, {} watches, {} census rounds)",
            records.commands.len(),
            records.findings.iter().filter(|found| found.hard).count(),
            records.stays.len(),
            records.watches.len(),
            records.census_rounds
        ));
    }

    #[allow(clippy::too_many_lines)]
    async fn handle(&self, exec: &Exec, event: &BusyEvent) {
        let device = event.device.as_str();
        let account = device.split('-').next().unwrap_or(device).to_owned();
        let kind_name = serde_json::to_value(&event.kind)
            .ok()
            .and_then(|value| value["type"].as_str().map(str::to_owned))
            .unwrap_or_default();
        let done = match &event.kind {
            BusyKind::EnableLinkPreviews => {
                matches!(
                    self.cmd(exec, device, "link_previews_set", json!({"enabled": true}))
                        .await,
                    Outcome::Ok(_)
                )
            }
            BusyKind::VoiceJoin { space, channel } => {
                self.join_voice(exec, device, space, *channel).await
            }
            BusyKind::VoiceLeave => {
                self.leave_voice(exec, device).await;
                true
            }
            BusyKind::Speak { on } => {
                if *on && !lock(&self.state).voice.contains_key(device) {
                    false
                } else {
                    matches!(
                        self.cmd(exec, device, "voice_speaker", json!({"on": on}))
                            .await,
                        Outcome::Ok(_)
                    )
                }
            }
            BusyKind::VoiceFlags { muted, deafened } => {
                if !lock(&self.state).voice.contains_key(device) {
                    false
                } else {
                    let ok = matches!(
                        self.cmd(
                            exec,
                            device,
                            "voice_flags",
                            json!({"muted": muted, "deafened": deafened})
                        )
                        .await,
                        Outcome::Ok(_)
                    );
                    if ok
                        && *deafened
                        && let Some(voice) = lock(&self.state).voice.get_mut(device)
                    {
                        voice.deafened = true;
                    }
                    ok
                }
            }
            BusyKind::StreamStart { upload_kbps, .. } => {
                self.stream_start(exec, device, *upload_kbps).await
            }
            BusyKind::PartyTree { streamer } => self.party_tree(exec, streamer).await,
            BusyKind::PartyRelayLeave { streamer } => self.relay_leave(exec, streamer).await,
            BusyKind::Impair { on } => {
                let args = if *on {
                    json!({"delayMs": 150, "jitterMs": 60, "lossPct": 6.0, "lossBurst": 3})
                } else {
                    json!({})
                };
                matches!(self.cmd(exec, device, "impair", args).await, Outcome::Ok(_))
            }
            BusyKind::StreamStop => self.stream_stop(exec, device).await,
            BusyKind::Watch { streamer } => self.watch(exec, device, streamer).await,
            BusyKind::Unwatch => self.unwatch(exec, device).await,
            BusyKind::ForumSetup { space } => {
                let Some(space_id) = Self::space_id(exec, space) else {
                    return self.count(&kind_name, false);
                };
                match self
                    .cmd(
                        exec,
                        device,
                        "create_forum_channel",
                        json!({"spaceId": space_id, "name": self.config.busy.forum_channel}),
                    )
                    .await
                {
                    Outcome::Ok(answer) => {
                        // The end verification's dumps list text channels only, so
                        // the forum is the census's to check, not the ledger's.
                        if let Some(channel) = answer["channelId"].as_str() {
                            let mut state = lock(&self.state);
                            state.forum.insert(space.clone(), channel.to_owned());
                            state
                                .created
                                .insert("forum".to_owned(), (space.clone(), channel.to_owned()));
                            state.channels_changed.insert(space.clone(), now_ms());
                        }
                        true
                    }
                    Outcome::Failed(_) => false,
                }
            }
            BusyKind::ThreadStart {
                space,
                tag,
                title,
                text,
            } => {
                let forum = self.wait_for(|state| state.forum.get(space).cloned()).await;
                let (Some(forum), Some(space_id)) = (forum, Self::space_id(exec, space)) else {
                    return self.count(&kind_name, false);
                };
                if !self
                    .member(exec, space, &account, Duration::from_secs(30))
                    .await
                {
                    return self.count(&kind_name, false);
                }
                match self
                    .cmd(
                        exec,
                        device,
                        "thread_start",
                        json!({"spaceId": space_id, "channelId": forum, "title": title, "text": text}),
                    )
                    .await
                {
                    Outcome::Ok(answer) => {
                        if let Some(anchor) = answer["anchor"].as_str() {
                            lock(&self.state)
                                .threads
                                .insert(tag.clone(), (space_id, forum, anchor.to_owned()));
                        }
                        true
                    }
                    Outcome::Failed(_) => false,
                }
            }
            BusyKind::ThreadReply { space, tag, text } => {
                if !self
                    .member(exec, space, &account, Duration::from_secs(30))
                    .await
                {
                    return self.count(&kind_name, false);
                }
                let Some((space_id, channel, anchor)) =
                    self.wait_for(|state| state.threads.get(tag).cloned()).await
                else {
                    return self.count(&kind_name, false);
                };
                let args = json!({"spaceId": space_id, "channelId": channel, "anchor": anchor, "text": text});
                self.retry_unknown(exec, device, "thread_send", args).await
            }
            BusyKind::PollCreate {
                space,
                channel,
                tag,
                question,
                options,
            } => {
                let Some((space_id, channel_id)) =
                    self.place(exec, space, &plan::text_channel(*channel))
                else {
                    return self.count(&kind_name, false);
                };
                match self
                    .cmd(
                        exec,
                        device,
                        "poll_create",
                        json!({"spaceId": space_id, "channelId": channel_id, "question": question,
                            "options": options, "multiple": false, "showVoters": true}),
                    )
                    .await
                {
                    Outcome::Ok(answer) => {
                        if let Some(message) = answer["messageId"].as_str() {
                            lock(&self.state)
                                .polls
                                .insert(tag.clone(), (space_id, channel_id, message.to_owned()));
                        }
                        true
                    }
                    Outcome::Failed(_) => false,
                }
            }
            BusyKind::PollVote {
                tag,
                choices,
                space,
            } => {
                let Some((space_id, channel, message)) =
                    self.wait_for(|state| state.polls.get(tag).cloned()).await
                else {
                    return self.count(&kind_name, false);
                };
                if !self
                    .member(exec, space, &account, Duration::from_secs(10))
                    .await
                {
                    return self.count(&kind_name, false);
                }
                let args = json!({"spaceId": space_id, "channelId": channel, "messageId": message, "choices": choices});
                self.retry_unknown(exec, device, "poll_vote_id", args).await
            }
            BusyKind::PollEnd { tag, .. } => {
                let Some((space_id, channel, message)) = lock(&self.state).polls.get(tag).cloned()
                else {
                    return self.count(&kind_name, false);
                };
                matches!(
                    self.cmd(
                        exec,
                        device,
                        "poll_end_id",
                        json!({"spaceId": space_id, "channelId": channel, "messageId": message})
                    )
                    .await,
                    Outcome::Ok(_)
                )
            }
            BusyKind::Sticker { space, channel } => {
                let Some((space_id, channel_id)) = self.place(exec, space, channel) else {
                    return self.count(&kind_name, false);
                };
                if !self
                    .member(exec, space, &account, Duration::from_secs(10))
                    .await
                {
                    return self.count(&kind_name, false);
                }
                let sticker = lock(&self.state).stickers.get(device).cloned();
                let sticker = match sticker {
                    Some(sticker) => sticker,
                    None => match self
                        .cmd(
                            exec,
                            device,
                            "sticker_import",
                            json!({"seed": crate::prng::fnv1a(device.as_bytes())}),
                        )
                        .await
                    {
                        Outcome::Ok(answer) => {
                            let Some(id) = answer["stickerId"].as_str().map(str::to_owned) else {
                                return self.count(&kind_name, false);
                            };
                            lock(&self.state)
                                .stickers
                                .insert(device.to_owned(), id.clone());
                            id
                        }
                        Outcome::Failed(_) => return self.count(&kind_name, false),
                    },
                };
                matches!(
                    self.cmd(
                        exec,
                        device,
                        "space_send_sticker",
                        json!({"spaceId": space_id, "channelId": channel_id,
                            "sticker": {"kind": "personal", "stickerId": sticker, "title": "busy"}})
                    )
                    .await,
                    Outcome::Ok(_)
                )
            }
            BusyKind::LinkPost {
                space,
                channel,
                text,
            } => {
                let Some((space_id, channel_id)) = self.place(exec, space, channel) else {
                    return self.count(&kind_name, false);
                };
                if !self
                    .member(exec, space, &account, Duration::from_secs(10))
                    .await
                {
                    return self.count(&kind_name, false);
                }
                matches!(
                    self.cmd(
                        exec,
                        device,
                        "send_space",
                        json!({"spaceId": space_id, "channelId": channel_id, "text": text})
                    )
                    .await,
                    Outcome::Ok(_)
                )
            }
            BusyKind::YappPost { space, channel } => {
                self.yapp_post(exec, device, space, *channel).await
            }
            BusyKind::YappControl { space, position } => {
                let Some((space_id, channel, operation)) =
                    lock(&self.state).yapp.get(space).cloned()
                else {
                    return self.count(&kind_name, false);
                };
                if !self
                    .member(exec, space, &account, Duration::from_secs(10))
                    .await
                {
                    return self.count(&kind_name, false);
                }
                let payload = json!({
                    "v": 1,
                    "media": {"name": "busy-film.mp4", "bytes": 1_048_576,
                        "hash": "5f1c0ad2b0f7e7a2c1d3e4f5a6b7c8d9e0f1a2b3c4d5e6f7a8b9c0d1e2f3a4b5"},
                    "playing": position % 3 != 0,
                    "position": position,
                    "rate": 1,
                    "at": now_ms(),
                    "dev": device,
                });
                let args = json!({"spaceId": space_id, "channelId": channel,
                    "operationId": operation, "payload": payload.to_string()});
                self.retry_unknown(exec, device, "webxdc_channel_update", args)
                    .await
            }
            BusyKind::YappCheck { space, others } => {
                self.yapp_check(exec, device, space, others).await
            }
            BusyKind::CreateChannel { space, tag, name } => {
                let Some(space_id) = Self::space_id(exec, space) else {
                    return self.count(&kind_name, false);
                };
                match self
                    .cmd(
                        exec,
                        device,
                        "create_channel",
                        json!({"spaceId": space_id, "name": name}),
                    )
                    .await
                {
                    Outcome::Ok(answer) => {
                        if let Some(channel) = answer["channelId"].as_str() {
                            self.record_channel(exec, space, name, channel);
                            lock(&self.state)
                                .created
                                .insert(tag.clone(), (space.clone(), channel.to_owned()));
                        }
                        true
                    }
                    Outcome::Failed(_) => false,
                }
            }
            BusyKind::RenameChannel { space, tag, name } => {
                let (Some((_, channel)), Some(space_id)) = (
                    lock(&self.state).created.get(tag).cloned(),
                    Self::space_id(exec, space),
                ) else {
                    return self.count(&kind_name, false);
                };
                let ok = matches!(
                    self.cmd(
                        exec,
                        device,
                        "update_channel",
                        json!({"spaceId": space_id, "channelId": channel, "name": name})
                    )
                    .await,
                    Outcome::Ok(_)
                );
                lock(&self.state)
                    .channels_changed
                    .insert(space.clone(), now_ms());
                ok
            }
            BusyKind::CreateCategory { space, tag, name } => {
                let Some(space_id) = Self::space_id(exec, space) else {
                    return self.count(&kind_name, false);
                };
                match self
                    .cmd(
                        exec,
                        device,
                        "create_category",
                        json!({"spaceId": space_id, "name": name}),
                    )
                    .await
                {
                    Outcome::Ok(answer) => {
                        if let Some(category) = answer["categoryId"].as_str() {
                            lock(&self.state)
                                .categories
                                .insert(tag.clone(), category.to_owned());
                        }
                        lock(&self.state)
                            .channels_changed
                            .insert(space.clone(), now_ms());
                        true
                    }
                    Outcome::Failed(_) => false,
                }
            }
            BusyKind::RenameCategory { space, tag, name } => {
                let (Some(category), Some(space_id)) = (
                    lock(&self.state).categories.get(tag).cloned(),
                    Self::space_id(exec, space),
                ) else {
                    return self.count(&kind_name, false);
                };
                lock(&self.state)
                    .channels_changed
                    .insert(space.clone(), now_ms());
                matches!(
                    self.cmd(
                        exec,
                        device,
                        "rename_category",
                        json!({"spaceId": space_id, "categoryId": category, "name": name})
                    )
                    .await,
                    Outcome::Ok(_)
                )
            }
            BusyKind::ArchiveCategory { space, tag } => {
                let (Some(category), Some(space_id)) = (
                    lock(&self.state).categories.get(tag).cloned(),
                    Self::space_id(exec, space),
                ) else {
                    return self.count(&kind_name, false);
                };
                lock(&self.state)
                    .channels_changed
                    .insert(space.clone(), now_ms());
                matches!(
                    self.cmd(
                        exec,
                        device,
                        "archive_category",
                        json!({"spaceId": space_id, "categoryId": category})
                    )
                    .await,
                    Outcome::Ok(_)
                )
            }
            BusyKind::SlowMode {
                space,
                channel,
                seconds,
            } => {
                let Some((space_id, channel_id)) =
                    self.place(exec, space, &plan::text_channel(*channel))
                else {
                    return self.count(&kind_name, false);
                };
                matches!(
                    self.cmd(
                        exec,
                        device,
                        "spam_slow_mode",
                        json!({"spaceId": space_id, "channelId": channel_id, "seconds": seconds})
                    )
                    .await,
                    Outcome::Ok(_)
                )
            }
            BusyKind::Timeout { space, target, ms } => {
                let (Some(space_id), Some(target_id)) =
                    (Self::space_id(exec, space), exec.real_account(target))
                else {
                    return self.count(&kind_name, false);
                };
                matches!(
                    self.cmd(
                        exec,
                        device,
                        "timeout",
                        json!({"spaceId": space_id, "accountId": target_id, "durationMs": ms})
                    )
                    .await,
                    Outcome::Ok(_)
                )
            }
            BusyKind::AppointAdmin { space, target } => {
                let (Some(space_id), Some(target_id)) =
                    (Self::space_id(exec, space), exec.real_account(target))
                else {
                    return self.count(&kind_name, false);
                };
                if !self
                    .member(exec, space, target, Duration::from_secs(120))
                    .await
                {
                    return self.count(&kind_name, false);
                }
                matches!(
                    self.cmd(
                        exec,
                        device,
                        "appoint_admin",
                        json!({"spaceId": space_id, "accountId": target_id})
                    )
                    .await,
                    Outcome::Ok(_)
                )
            }
            BusyKind::SpamPost {
                space,
                channel,
                tag,
            } => {
                if !self
                    .member(exec, space, &account, Duration::from_secs(180))
                    .await
                {
                    return self.count(&kind_name, false);
                }
                let Some((space_id, channel_id)) =
                    self.place(exec, space, &plan::text_channel(*channel))
                else {
                    return self.count(&kind_name, false);
                };
                match self
                    .cmd(
                        exec,
                        device,
                        "send_space",
                        json!({"spaceId": space_id, "channelId": channel_id,
                            "text": "FREE GIVEAWAY!!! click http://example.invalid/claim now"}),
                    )
                    .await
                {
                    Outcome::Ok(answer) => {
                        if let Some(operation) = answer["operationId"].as_str() {
                            lock(&self.state)
                                .spam
                                .insert(tag.clone(), (space_id, channel_id, operation.to_owned()));
                        }
                        true
                    }
                    Outcome::Failed(_) => false,
                }
            }
            BusyKind::ModDelete { tag, .. } => {
                let Some((space_id, channel, operation)) =
                    self.wait_for(|state| state.spam.get(tag).cloned()).await
                else {
                    return self.count(&kind_name, false);
                };
                let args =
                    json!({"spaceId": space_id, "channelId": channel, "operationId": operation});
                self.retry_unknown(exec, device, "delete_space_op", args)
                    .await
            }
            BusyKind::Remove { space, target, how } => {
                self.remove(exec, device, space, target, how).await
            }
            BusyKind::DmCall { callee, talk_ms } => {
                self.dm_call(exec, device, callee, *talk_ms).await
            }
            BusyKind::GroupCreate { tag, name, members } => {
                let ids: Vec<String> = members
                    .iter()
                    .filter_map(|m| exec.real_account(m))
                    .collect();
                match self
                    .cmd(
                        exec,
                        device,
                        "group_create",
                        json!({"name": name, "members": ids}),
                    )
                    .await
                {
                    Outcome::Ok(answer) => {
                        let group = &answer["group"];
                        if let (Some(id), Some(channel)) =
                            (group["groupId"].as_str(), group["textChannelId"].as_str())
                        {
                            lock(&self.state)
                                .groups
                                .insert(tag.clone(), (id.to_owned(), channel.to_owned()));
                        }
                        true
                    }
                    Outcome::Failed(_) => false,
                }
            }
            BusyKind::GroupMessage { tag, text } => {
                self.group_message(exec, device, tag, text).await
            }
            BusyKind::ShareInvite { space, to } => self.share_invite(exec, device, space, to).await,
            BusyKind::OwnerDm { slot, text } => self.owner_dm(exec, *slot, text).await,
            BusyKind::OwnerCall { slot, ring_ms } => self.owner_call(exec, *slot, *ring_ms).await,
            BusyKind::Census { space } => {
                self.census(exec, space).await;
                true
            }
        };
        self.count(&kind_name, done);
    }

    /// Waits up to a minute for something another lane makes.
    async fn wait_for<T>(&self, get: impl Fn(&State) -> Option<T>) -> Option<T> {
        let deadline = Instant::now() + Duration::from_secs(60);
        loop {
            if let Some(value) = get(&lock(&self.state)) {
                return Some(value);
            }
            if Instant::now() >= deadline {
                return None;
            }
            tokio::time::sleep(Duration::from_millis(500)).await;
        }
    }

    /// A command on something made on another device: until it arrives the
    /// app does not know it (`*_unknown`, `*_not_found`), so it is retried for
    /// a while, as a person tries again; still unknown then is a finding.
    async fn retry_unknown(&self, exec: &Exec, device: &str, cmd: &str, args: Value) -> bool {
        let deadline = Instant::now() + Duration::from_secs(120);
        loop {
            let unknown = |code: &str| PENDING_OBJECT.contains(&code);
            let outcome = self
                .cmd_expect(exec, device, cmd, args.clone(), PENDING_OBJECT)
                .await;
            match outcome {
                Outcome::Ok(_) => return true,
                Outcome::Failed(code) if unknown(&code) && Instant::now() < deadline => {
                    tokio::time::sleep(Duration::from_secs(5)).await;
                }
                Outcome::Failed(code) => {
                    if unknown(&code) {
                        self.push(finding(
                            "busy_never_arrived",
                            true,
                            Some(device),
                            format!("`{cmd}` still answered {code} after 2 minutes: {args}"),
                        ));
                    }
                    return false;
                }
            }
        }
    }

    fn record_channel(&self, exec: &Exec, space: &str, name: &str, channel: &str) {
        if let Some(record) = ledger::lock(&exec.ledger).spaces.get_mut(space) {
            record.created_channels.push(CreatedChannel {
                name: name.to_owned(),
                channel_id: channel.to_owned(),
                at: now_ms(),
            });
        }
        lock(&self.state)
            .channels_changed
            .insert(space.to_owned(), now_ms());
    }

    async fn totals(&self, exec: &Exec, device: &str) -> Value {
        match self.cmd(exec, device, "voice_totals", json!({})).await {
            Outcome::Ok(value) => value,
            Outcome::Failed(_) => Value::Null,
        }
    }

    async fn join_voice(&self, exec: &Exec, device: &str, space: &str, channel: u32) -> bool {
        let account = device.split('-').next().unwrap_or(device).to_owned();
        if !self
            .member(exec, space, &account, Duration::from_secs(60))
            .await
        {
            return false;
        }
        let (Some(space_id), Some(channel_id)) = (
            Self::space_id(exec, space),
            self.voice_channel(exec, space, channel),
        ) else {
            return false;
        };
        // A hop closes the stay in the old channel.
        if lock(&self.state).voice.contains_key(device) {
            self.close_stay(exec, device).await;
        }
        let ok = matches!(
            self.cmd(
                exec,
                device,
                "voice_join",
                json!({"spaceId": space_id, "channelId": channel_id})
            )
            .await,
            Outcome::Ok(_)
        );
        {
            let mut state = lock(&self.state);
            state.changed.insert(device.to_owned(), now_ms());
            if !ok {
                state.voice.remove(device);
                return false;
            }
            state.voice.insert(
                device.to_owned(),
                VoiceNow {
                    space: space.to_owned(),
                    channel,
                    since: now_ms(),
                    totals: Value::Null,
                    deafened: false,
                },
            );
        }
        let totals = self.totals(exec, device).await;
        if let Some(voice) = lock(&self.state).voice.get_mut(device) {
            voice.totals = totals;
        }
        // The census and the relay tree name it by its ids.
        let _ = self.ids(exec, device).await;
        true
    }

    /// Records the stay that ends now, with the counters over it.
    async fn close_stay(&self, exec: &Exec, device: &str) {
        let totals = self.totals(exec, device).await;
        let Some(now) = lock(&self.state).voice.remove(device) else {
            return;
        };
        let start = ledger::lock(&exec.ledger).activity_start.unwrap_or(0);
        let from = now.since.saturating_sub(start);
        let to = now_ms().saturating_sub(start);
        let others_talk_ms = self.others_talk(device, now.channel, from, to);
        let delta = |key: &str| {
            totals[key]
                .as_u64()
                .unwrap_or(0)
                .saturating_sub(now.totals[key].as_u64().unwrap_or(0))
        };
        let record = StayRecord {
            device: device.to_owned(),
            channel: now.channel,
            from,
            to,
            others_talk_ms,
            deafened: now.deafened,
            sent: delta("sent"),
            loud: delta("loud"),
            received: delta("received"),
            lost: delta("lost"),
        };
        let busy = &self.config.busy;
        if !totals.is_null()
            && !now.totals.is_null()
            && !record.deafened
            && to - from >= busy.heard_min_s * 1_000
            && record.others_talk_ms >= 20_000
            && record.loud == 0
        {
            self.push(finding(
                "busy_voice_unheard",
                true,
                Some(device),
                format!(
                    "{} s in voice channel {} while others talked {} s, and played nothing loud \
                     (received {}, lost {}); look at the bot log's voice links",
                    (to - from) / 1_000,
                    record.channel,
                    record.others_talk_ms / 1_000,
                    record.received,
                    record.lost
                ),
            ));
        }
        #[allow(clippy::cast_precision_loss)]
        let loss = record.lost as f64 * 100.0 / (record.received + record.lost).max(1) as f64;
        if record.received + record.lost > 250 && loss > busy.max_voice_loss_pct {
            self.push(finding(
                "busy_voice_loss",
                false,
                Some(device),
                format!(
                    "lost {loss:.1}% of {} frames in voice channel {}",
                    record.received + record.lost,
                    record.channel
                ),
            ));
        }
        lock(&self.state)
            .changed
            .insert(device.to_owned(), now_ms());
        lock(&self.records).stays.push(record);
    }

    /// How long others in `channel` talked over `[from, to]` (plan offsets).
    fn others_talk(&self, device: &str, channel: u32, from: u64, to: u64) -> u64 {
        let mut on: BTreeMap<&str, u64> = BTreeMap::new();
        let mut total = 0;
        for event in &self.plan.events {
            if event.device == device || event.at_ms > to {
                continue;
            }
            let BusyKind::Speak { on: speaking } = event.kind else {
                continue;
            };
            let in_channel = self.plan.stays.iter().any(|stay| {
                stay.device == event.device
                    && stay.channel == channel
                    && stay.from_ms <= event.at_ms
                    && stay.to_ms >= event.at_ms
            });
            if !in_channel {
                continue;
            }
            if speaking {
                on.insert(event.device.as_str(), event.at_ms);
            } else if let Some(start) = on.remove(event.device.as_str()) {
                let a = start.max(from);
                let b = event.at_ms.min(to);
                total += b.saturating_sub(a);
            }
        }
        total
    }

    async fn leave_voice(&self, exec: &Exec, device: &str) {
        if lock(&self.state).watching.contains_key(device) {
            self.unwatch(exec, device).await;
        }
        if lock(&self.state).streaming.contains_key(device) {
            self.stream_stop(exec, device).await;
        }
        if !lock(&self.state).voice.contains_key(device) {
            return;
        }
        let _ = self
            .cmd(exec, device, "voice_speaker", json!({"on": false}))
            .await;
        self.close_stay(exec, device).await;
        let _ = self.cmd(exec, device, "voice_leave", json!({})).await;
        lock(&self.state)
            .changed
            .insert(device.to_owned(), now_ms());
    }

    async fn stream_start(&self, exec: &Exec, device: &str, upload_kbps: u64) -> bool {
        if !lock(&self.state).voice.contains_key(device) {
            return false;
        }
        let label = device.split('-').next().unwrap_or(device).to_uppercase();
        let ok = matches!(
            self.cmd(
                exec,
                device,
                "video_start",
                if upload_kbps > 0 {
                    json!({"label": label, "fps": self.config.busy.stream_fps,
                        "uploadBps": upload_kbps * 1_000})
                } else {
                    json!({"label": label, "fps": self.config.busy.stream_fps})
                }
            )
            .await,
            Outcome::Ok(_)
        );
        if ok {
            let mut state = lock(&self.state);
            state.streaming.insert(device.to_owned(), now_ms());
            state.changed.insert(device.to_owned(), now_ms());
            drop(state);
            exec.progress(&format!("busy: {device} is live"));
        }
        ok
    }

    async fn stream_stop(&self, exec: &Exec, device: &str) -> bool {
        let Some(since) = lock(&self.state).streaming.remove(device) else {
            return false;
        };
        lock(&self.state)
            .changed
            .insert(device.to_owned(), now_ms());
        match self.cmd(exec, device, "video_stop", json!({})).await {
            Outcome::Ok(answer) => {
                let share = answer["share"].clone();
                if share["accepted"].as_u64().unwrap_or(0) == 0 && now_ms() - since > 30_000 {
                    self.push(finding(
                        "busy_stream_took_nothing",
                        true,
                        Some(device),
                        format!(
                            "the share took no frame in {} s: {share}",
                            (now_ms() - since) / 1_000
                        ),
                    ));
                }
                lock(&self.records)
                    .streams
                    .push(json!({"device": device, "share": share}));
                true
            }
            Outcome::Failed(_) => false,
        }
    }

    async fn watch(&self, exec: &Exec, device: &str, streamer: &str) -> bool {
        let Some((space, channel)) = lock(&self.state)
            .voice
            .get(device)
            .map(|stay| (stay.space.clone(), stay.channel))
        else {
            return false;
        };
        let (Some(space_id), Some(channel_id)) = (
            Self::space_id(exec, &space),
            self.voice_channel(exec, &space, channel),
        ) else {
            return false;
        };
        let Some(live_since) = self
            .wait_for(|state| state.streaming.get(streamer).copied())
            .await
        else {
            return false;
        };
        let Some((sharer, sharer_device)) = self.ids(exec, streamer).await else {
            return false;
        };
        let args = json!({"sharer": sharer, "sharerDevice": sharer_device,
            "spaceId": space_id, "channelId": channel_id});
        let deadline = Instant::now() + Duration::from_secs(exec.config.timeouts.request_arrival_s);
        let mut seen_live = false;
        while lock(&self.state).streaming.get(streamer) == Some(&live_since) {
            match self
                .cmd_expect(
                    exec,
                    device,
                    "video_watch",
                    args.clone(),
                    &["video_link_pending"],
                )
                .await
            {
                Outcome::Ok(_) => {
                    let since = now_ms();
                    seen_live = true;
                    if !self
                        .retry_early_watch(exec, device, streamer, since, deadline)
                        .await
                    {
                        lock(&self.state)
                            .watching
                            .insert(device.to_owned(), (streamer.to_owned(), since));
                        return true;
                    }
                }
                Outcome::Failed(code) if code == "video_link_pending" => seen_live = true,
                Outcome::Failed(code) if code == "video_no_stream" => {}
                Outcome::Failed(_) => return false,
            }
            if Instant::now() >= deadline {
                if lock(&self.state).streaming.get(streamer) == Some(&live_since) {
                    let (category, problem) = if seen_live {
                        (
                            "busy_video_link_unavailable",
                            "no media link reached the live publisher",
                        )
                    } else {
                        (
                            "busy_stream_not_shown",
                            "the channel still shows no LIVE announcement",
                        )
                    };
                    self.push(finding(
                        category,
                        true,
                        Some(device),
                        format!(
                            "{streamer} has been live {} s and {problem}",
                            now_ms().saturating_sub(live_since) / 1_000
                        ),
                    ));
                }
                return false;
            }
            tokio::time::sleep(Duration::from_secs(3)).await;
        }
        false
    }

    // Subscribe can succeed before admission. Retry only an ended attempt
    // with no media. Keep its evidence, and never restart an active watch.
    async fn retry_early_watch(
        &self,
        exec: &Exec,
        device: &str,
        streamer: &str,
        since: u64,
        deadline: Instant,
    ) -> bool {
        let until = deadline.min(Instant::now() + Duration::from_secs(30));
        while Instant::now() < until {
            tokio::time::sleep(Duration::from_secs(3)).await;
            let Outcome::Ok(stats) = self.cmd(exec, device, "video_stats", json!({})).await else {
                return false;
            };
            let watch = &stats["watch"];
            if watch["frames"].as_u64() != Some(0) {
                return false;
            }
            if let Some(reason) = watch["ended"].as_str() {
                if !matches!(reason, "Unavailable" | "LinkLost") || Instant::now() >= until {
                    return false;
                }
                lock(&self.records).watches.push(WatchRecord {
                    device: device.to_owned(),
                    streamer: streamer.to_owned(),
                    seconds: watch_seconds(watch, now_ms().saturating_sub(since) / 1_000),
                    stats: watch.clone(),
                });
                return true;
            }
        }
        false
    }

    async fn unwatch(&self, exec: &Exec, device: &str) -> bool {
        self.reissue_restarted(exec).await;
        let Some((streamer, since)) = lock(&self.state).watching.remove(device) else {
            return false;
        };
        let Outcome::Ok(answer) = self.cmd(exec, device, "video_unwatch", json!({})).await else {
            return false;
        };
        let stats = answer["watch"].clone();
        let seconds = watch_seconds(&stats, now_ms().saturating_sub(since) / 1_000);
        let frames = stats["frames"].as_u64().unwrap_or(0);
        let still_live = lock(&self.state).streaming.contains_key(&streamer);
        let ended = stats["ended"].as_str().map(str::to_owned);
        if ended.as_deref() == Some("Full") && frames == 0 {
            self.check_full(exec, device, &streamer).await;
        } else if seconds < 30
            && frames == 0
            && matches!(ended.as_deref(), Some("Unavailable" | "LinkLost"))
        {
            self.push(finding("busy_video_link_unavailable", true, Some(device),
                format!("the watch of {streamer} ended before the first frame after {seconds} s: {stats}")));
        } else if seconds >= 30 && frames == 0 {
            self.push(finding(
                "busy_video_no_frames",
                true,
                Some(device),
                format!("watched {streamer} for {seconds} s and got no frame: {stats}"),
            ));
        } else if seconds >= 30 && still_live && ended.is_none() {
            let expected = (seconds.saturating_sub(10)) * u64::from(self.config.busy.stream_fps);
            #[allow(clippy::cast_precision_loss)]
            if (frames as f64) < expected as f64 * self.config.busy.min_video_frame_share {
                self.push(finding(
                    "busy_video_low_frames",
                    false,
                    Some(device),
                    format!(
                        "watched {streamer} for {seconds} s: {frames} frames of about {expected}"
                    ),
                ));
            }
        }
        if stats["badPayload"].as_u64().unwrap_or(0) > 0 {
            self.push(finding(
                "busy_video_corrupt",
                true,
                Some(device),
                format!("frames from {streamer} without the sender's frame stamp: {stats}"),
            ));
        }
        if let Some(ended) = ended.filter(|_| still_live) {
            self.push(finding(
                "busy_video_watch_ended",
                false,
                Some(device),
                format!("the watch of {streamer} ended on its own ({ended}) while it was live"),
            ));
        }
        lock(&self.records).watches.push(WatchRecord {
            device: device.to_owned(),
            streamer,
            seconds,
            stats,
        });
        true
    }

    /// Judge a refusal against the capacity the publisher recorded when it
    /// refused this device, even if the scheduled unwatch comes minutes later.
    async fn check_full(&self, exec: &Exec, device: &str, streamer: &str) {
        let tree = match self.cmd(exec, streamer, "video_tree", json!({})).await {
            Outcome::Ok(tree) => tree,
            Outcome::Failed(_) => Value::Null,
        };
        let unexpected = lock(&self.state)
            .ids
            .get(device)
            .is_none_or(|(_, id)| full_with_room(&tree, id));
        self.push(finding(
            "busy_party_full",
            unexpected,
            Some(device),
            format!(
                "{streamer} refused the watch as full, no-capacity confirmed: {}",
                !unexpected
            ),
        ));
    }

    /// The plan device of a tree entry's device id, when known.
    fn device_of(&self, id: &str) -> Option<String> {
        lock(&self.state)
            .ids
            .iter()
            .find(|(_, (_, device))| device == id)
            .map(|(plan, _)| plan.clone())
    }

    async fn party_tree(&self, exec: &Exec, streamer: &str) -> bool {
        if !lock(&self.state).streaming.contains_key(streamer) {
            return false;
        }
        let Outcome::Ok(tree) = self.cmd(exec, streamer, "video_tree", json!({})).await else {
            return false;
        };
        let shape = TreeShape::of(&tree);
        let grace = self.config.busy.reparent_grace_s * 1_000;
        // Every viewer the run started watching a while ago is placed.
        let watching: Vec<String> = lock(&self.state)
            .watching
            .iter()
            .filter(|(_, (of, since))| of == streamer && now_ms() > since + grace * 2)
            .map(|(device, _)| device.clone())
            .collect();
        let placed: BTreeSet<String> = tree["viewers"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|viewer| viewer["deviceId"].as_str())
            .filter_map(|id| self.device_of(id))
            .collect();
        for device in watching.iter().filter(|device| !placed.contains(*device)) {
            // A watch that ended on its own is no viewer to place (the unwatch still
            // judges it); a running one is reported once per streamer.
            if let Outcome::Ok(stats) = self.cmd(exec, device, "video_stats", json!({})).await
                && !stats["watch"]["ended"].is_null()
            {
                continue;
            }
            if !lock(&self.state)
                .unplaced_reported
                .insert((device.clone(), streamer.to_owned()))
            {
                continue;
            }
            self.push(finding(
                "busy_party_viewer_unplaced",
                false,
                Some(device),
                format!("watches {streamer} but its relay tree does not place it"),
            ));
        }
        lock(&self.records).party_trees.push(json!({
            "at": now_ms(),
            "streamer": streamer,
            "viewers": shape.viewers,
            "depth": shape.depth,
            "relays": shape.relays,
            "maxChildren": shape.max_children,
            "fedBySharer": shape.direct,
            "tree": tree["viewers"],
        }));
        true
    }

    /// A relaying viewer leaves; each of its children must get frames again
    /// within the grace (re-parented, or fed by the sharer).
    #[allow(clippy::too_many_lines)]
    async fn relay_leave(&self, exec: &Exec, streamer: &str) -> bool {
        if !lock(&self.state).streaming.contains_key(streamer) {
            return false;
        }
        let Outcome::Ok(tree) = self.cmd(exec, streamer, "video_tree", json!({})).await else {
            return false;
        };
        let shape = TreeShape::of(&tree);
        let viewers = tree["viewers"].as_array().cloned().unwrap_or_default();
        let children_of = |id: &str| -> Vec<String> {
            viewers
                .iter()
                .filter(|viewer| viewer["parentDeviceId"] == id)
                .filter_map(|viewer| viewer["deviceId"].as_str().map(str::to_owned))
                .collect()
        };
        let mut relays: Vec<(String, Vec<String>, u64)> = viewers
            .iter()
            .filter_map(|viewer| {
                let id = viewer["deviceId"].as_str()?;
                let children = children_of(id);
                let device = self.device_of(id)?;
                (!children.is_empty() && lock(&self.state).watching.contains_key(&device))
                    .then(|| (device, children, viewer["depth"].as_u64().unwrap_or(0)))
            })
            .collect();
        relays.sort_by_key(|(_, children, depth)| (*depth, std::cmp::Reverse(children.len())));
        let Some((relay, child_ids, _)) = relays.into_iter().next() else {
            self.push(finding(
                "busy_party_no_relay",
                false,
                None,
                format!(
                    "{streamer}'s tree had no relaying viewer to take away ({} viewers, {} fed by \
                     the sharer, depth {})",
                    shape.viewers, shape.direct, shape.depth
                ),
            ));
            return false;
        };
        let children: Vec<String> = child_ids
            .iter()
            .filter_map(|id| self.device_of(id))
            .collect();
        let mut before = BTreeMap::new();
        for child in &children {
            if let Outcome::Ok(stats) = self.cmd(exec, child, "video_stats", json!({})).await {
                before.insert(
                    child.clone(),
                    stats["watch"]["frames"].as_u64().unwrap_or(0),
                );
            }
        }
        let left_at = now_ms();
        self.leave_voice(exec, &relay).await;
        let grace = Duration::from_secs(self.config.busy.reparent_grace_s);
        let mut resumed: BTreeMap<String, Option<u64>> =
            children.iter().map(|child| (child.clone(), None)).collect();
        let deadline = Instant::now() + grace;
        while Instant::now() < deadline && resumed.values().any(Option::is_none) {
            tokio::time::sleep(Duration::from_secs(1)).await;
            for child in &children {
                if resumed[child].is_some() || !lock(&self.state).watching.contains_key(child) {
                    continue;
                }
                if let Outcome::Ok(stats) = self.cmd(exec, child, "video_stats", json!({})).await {
                    let frames = stats["watch"]["frames"].as_u64().unwrap_or(0);
                    // Frames that were already on their way do not count.
                    if frames > before.get(child).copied().unwrap_or(0) + 3 {
                        resumed.insert(child.clone(), Some(now_ms() - left_at));
                    }
                }
            }
        }
        for (child, after) in &resumed {
            if after.is_none() && lock(&self.state).watching.contains_key(child) {
                self.push(finding(
                    "busy_party_reparent_failed",
                    true,
                    Some(child),
                    format!(
                        "its relay {relay} left {streamer}'s stream and no frame came within {} s \
                         (tree before: {} viewers, depth {})",
                        grace.as_secs(),
                        shape.viewers,
                        shape.depth
                    ),
                ));
            }
        }
        exec.progress(&format!(
            "busy: relay {relay} left {streamer}'s stream; {} children resumed {:?}",
            children.len(),
            resumed
        ));
        lock(&self.records).party_reparents.push(json!({
            "at": left_at,
            "streamer": streamer,
            "relay": relay,
            "children": resumed,
            "treeBefore": {"viewers": shape.viewers, "depth": shape.depth, "relays": shape.relays},
        }));
        true
    }

    async fn yapp_post(&self, exec: &Exec, device: &str, space: &str, channel: u32) -> bool {
        let Some((space_id, channel_id)) = self.place(exec, space, &plan::text_channel(channel))
        else {
            return false;
        };
        let bundle = match std::fs::read(
            std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../desktop/src-tauri/yapps/watch-together.xdc"),
        ) {
            Ok(bundle) => bundle,
            Err(error) => {
                self.push(finding(
                    "busy_yapp_bundle",
                    false,
                    None,
                    format!("watch-together.xdc: {error}"),
                ));
                return false;
            }
        };
        match self
            .cmd(
                exec,
                device,
                "webxdc_send_channel_bundle",
                json!({"spaceId": space_id, "channelId": channel_id, "bundle": bundle}),
            )
            .await
        {
            Outcome::Ok(answer) => {
                if let Some(operation) = answer["operationId"].as_str() {
                    lock(&self.state).yapp.insert(
                        space.to_owned(),
                        (space_id, channel_id, operation.to_owned()),
                    );
                }
                true
            }
            Outcome::Failed(_) => false,
        }
    }

    /// The Yapp's update log is the same on the owner and a few members.
    async fn yapp_check(&self, exec: &Exec, device: &str, space: &str, others: &[String]) -> bool {
        let Some((space_id, channel, operation)) = lock(&self.state).yapp.get(space).cloned()
        else {
            return false;
        };
        let args = json!({"spaceId": space_id, "channelId": channel, "operationId": operation});
        let count = |value: &Value| value["log"]["updates"].as_array().map_or(0, Vec::len);
        let Outcome::Ok(own) = self
            .cmd(exec, device, "webxdc_channel_update_log", args.clone())
            .await
        else {
            return false;
        };
        let wanted = count(&own);
        let mut seen = BTreeMap::new();
        for other in others {
            let deadline = Instant::now() + Duration::from_secs(120);
            loop {
                let got = match self
                    .cmd(exec, other, "webxdc_channel_update_log", args.clone())
                    .await
                {
                    Outcome::Ok(log) => count(&log),
                    Outcome::Failed(_) => 0,
                };
                if got >= wanted || Instant::now() >= deadline {
                    seen.insert(other.clone(), got);
                    if got < wanted {
                        self.push(finding(
                            "busy_yapp_diverged",
                            true,
                            Some(other),
                            format!(
                                "the Watch together Yapp holds {got} updates after 2 minutes; \
                                 its poster holds {wanted}"
                            ),
                        ));
                    }
                    break;
                }
                tokio::time::sleep(Duration::from_secs(10)).await;
            }
        }
        lock(&self.records).yapp = Some(json!({"poster": wanted, "members": seen}));
        true
    }

    async fn remove(
        &self,
        exec: &Exec,
        device: &str,
        space: &str,
        target: &str,
        how: &str,
    ) -> bool {
        if !self
            .member(exec, space, target, Duration::from_secs(120))
            .await
        {
            return false;
        }
        let (Some(space_id), Some(target_id)) =
            (Self::space_id(exec, space), exec.real_account(target))
        else {
            return false;
        };
        let (cmd, args, kind) = match how {
            "kick" => (
                "kick",
                json!({"spaceId": space_id, "accountId": target_id}),
                "kick",
            ),
            "ban" => (
                "spam_ban",
                json!({"spaceId": space_id, "accountId": target_id}),
                "ban",
            ),
            _ => ("leave", json!({"spaceId": space_id}), "leave"),
        };
        let started = now_ms();
        let ok = matches!(self.cmd(exec, device, cmd, args).await, Outcome::Ok(_));
        if ok && let Some(record) = ledger::lock(&exec.ledger).spaces.get_mut(space) {
            record
                .removed
                .insert(target.to_owned(), (kind.to_owned(), started));
        }
        ok
    }

    async fn dm_call(&self, exec: &Exec, device: &str, callee: &str, talk_ms: u64) -> bool {
        let Some((callee_id, _)) = self.ids(exec, callee).await else {
            return false;
        };
        let Outcome::Ok(started) = self
            .cmd(
                exec,
                device,
                "call_start",
                json!({"peer": callee_id, "video": false}),
            )
            .await
        else {
            return false;
        };
        let Some(call_id) = started["initiation"]["callId"].as_str().map(str::to_owned) else {
            return false;
        };
        let rang = self
            .poll_state(exec, callee, &call_id, "ringing", Duration::from_secs(45))
            .await;
        if !rang {
            self.push(finding(
                "busy_call_never_rang",
                true,
                Some(callee),
                format!("{device}'s call {call_id} never rang here within 45 s"),
            ));
            let _ = self
                .cmd(exec, device, "call_hang_up", json!({"callId": call_id}))
                .await;
            return false;
        }
        // A stale accept (the ring's state moved between reading it and
        // answering) is refused `dm_call_state_changed`: answer again while
        // the same call still rings here, as a person taps Answer again.
        for attempt in 0..3 {
            let answered = self
                .cmd_expect(
                    exec,
                    callee,
                    "call_accept",
                    json!({"callId": call_id, "video": false}),
                    &["dm_call_state_changed"],
                )
                .await;
            match answered {
                Outcome::Failed(code) if code == "dm_call_state_changed" => {
                    if attempt == 2
                        || !self
                            .poll_state(exec, callee, &call_id, "ringing", Duration::from_secs(4))
                            .await
                    {
                        self.push(finding(
                            "busy_command_failed",
                            true,
                            Some(callee),
                            format!("`call_accept` of the ringing call {call_id} was refused stale {} times", attempt + 1),
                        ));
                        break;
                    }
                }
                _ => break,
            }
        }
        let connected = self
            .poll_state(exec, device, &call_id, "in_call", Duration::from_secs(30))
            .await;
        if !connected {
            self.push(finding(
                "busy_call_not_connected",
                true,
                Some(device),
                format!("the accepted call {call_id} with {callee} never showed in_call"),
            ));
        }
        tokio::time::sleep(Duration::from_millis(talk_ms)).await;
        // A call that never connected has ended on its own by now: its hang
        // up finds no call, which the finding above already tells.
        let ended: &[&str] = if connected {
            &[]
        } else {
            &["dm_call_state_changed"]
        };
        let _ = self
            .cmd_expect(
                exec,
                device,
                "call_hang_up",
                json!({"callId": call_id}),
                ended,
            )
            .await;
        connected
    }

    async fn poll_state(
        &self,
        exec: &Exec,
        device: &str,
        call: &str,
        phase: &str,
        wait: Duration,
    ) -> bool {
        let deadline = Instant::now() + wait;
        while Instant::now() < deadline {
            if let Outcome::Ok(state) = self.cmd(exec, device, "call_state", json!({})).await
                && state["call"]["callId"] == call
                && state["call"]["phase"] == phase
            {
                return true;
            }
            tokio::time::sleep(Duration::from_secs(2)).await;
        }
        false
    }

    async fn group_message(&self, exec: &Exec, device: &str, tag: &str, text: &str) -> bool {
        let Some((group, channel)) = self.wait_for(|state| state.groups.get(tag).cloned()).await
        else {
            return false;
        };
        // A member sends once its device lists the group, as a person would.
        let deadline = Instant::now() + Duration::from_secs(60);
        loop {
            if let Outcome::Ok(groups) = self.cmd(exec, device, "groups", json!({})).await
                && groups.to_string().contains(&group)
            {
                break;
            }
            if Instant::now() >= deadline {
                return false;
            }
            tokio::time::sleep(Duration::from_secs(5)).await;
        }
        matches!(
            self.cmd_expect(
                exec,
                device,
                "send_space",
                json!({"spaceId": group, "channelId": channel, "text": text}),
                &["scoped_not_member", "scoped_group_pending"],
            )
            .await,
            Outcome::Ok(_)
        )
    }

    /// A mod sends a friend an invite link to the Space, in a DM, as a
    /// person shares one (an invite names its target; join links are the
    /// owner's to make).
    async fn share_invite(&self, exec: &Exec, device: &str, _space: &str, to: &str) -> bool {
        let (Some(space_id), Some(peer)) = (Self::space_id(exec, "bs1"), exec.real_account(to))
        else {
            return false;
        };
        let Outcome::Ok(link) = self
            .cmd(
                exec,
                device,
                "invite_link",
                json!({"spaceId": space_id, "targetAccountId": peer}),
            )
            .await
        else {
            return false;
        };
        let Some(text) = link["linkText"].as_str() else {
            return false;
        };
        matches!(
            self.cmd(
                exec,
                device,
                "send_dm",
                json!({"peer": peer, "text": format!("come hang out with us: {text}")})
            )
            .await,
            Outcome::Ok(_)
        )
    }

    /// The operator: the accepted contact of a friend-code bot that is no
    /// account of the run.
    async fn operator(&self, exec: &Exec, slot: u32) -> Option<(String, String)> {
        let accounts = exec.friend_code_accounts();
        if accounts.is_empty() {
            return None;
        }
        let account = &accounts[slot as usize % accounts.len()];
        let device = format!("{account}-d1");
        let Outcome::Ok(contacts) = self.cmd(exec, &device, "contacts", json!({})).await else {
            return None;
        };
        let ledger = ledger::lock(&exec.ledger);
        contacts["contacts"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|contact| contact["state"] == "accepted")
            .filter_map(|contact| contact["accountId"].as_str())
            .find(|id| !ledger.knows_account(id))
            .map(|id| (device.clone(), id.to_owned()))
    }

    async fn owner_dm(&self, exec: &Exec, slot: u32, text: &str) -> bool {
        let Some((device, peer)) = self.operator(exec, slot).await else {
            return false;
        };
        matches!(
            self.cmd(
                exec,
                &device,
                "send_dm",
                json!({"peer": peer, "text": text})
            )
            .await,
            Outcome::Ok(_)
        )
    }

    async fn owner_call(&self, exec: &Exec, slot: u32, ring_ms: u64) -> bool {
        let Some((device, peer)) = self.operator(exec, slot).await else {
            return false;
        };
        // An account has one call: a friend in a voice channel calls later.
        if lock(&self.state).voice.contains_key(&device) {
            return false;
        }
        let Outcome::Ok(started) = self
            .cmd(
                exec,
                &device,
                "call_start",
                json!({"peer": peer, "video": false}),
            )
            .await
        else {
            return false;
        };
        let Some(call_id) = started["initiation"]["callId"].as_str().map(str::to_owned) else {
            return false;
        };
        // Answered: talk a few minutes; not answered: give up after the ring.
        let answered = self
            .poll_state(
                exec,
                &device,
                &call_id,
                "in_call",
                Duration::from_millis(ring_ms),
            )
            .await;
        if answered {
            exec.progress("busy: the operator took a bot's call");
            let _ = self
                .cmd(exec, &device, "voice_speaker", json!({"on": true}))
                .await;
            tokio::time::sleep(Duration::from_secs(180)).await;
            let _ = self
                .cmd(exec, &device, "voice_speaker", json!({"on": false}))
                .await;
        }
        let _ = self
            .cmd(exec, &device, "call_hang_up", json!({"callId": call_id}))
            .await;
        true
    }

    /// Drops what the run believes of devices whose process crashed or was
    /// restarted since the last look: their calls and streams are gone.
    /// While the activity window runs, every 20 s the owner (or a mod) of each
    /// busy Space approves the join requests waiting for it. Failures are not
    /// findings: the request list only answers on the device that hosts the
    /// link, so the other approvers are tried in turn.
    async fn approve_outsiders(&self, exec: &Exec) {
        let end = Instant::now() + Duration::from_millis(self.plan.activity_ms);
        while Instant::now() < end {
            tokio::time::sleep(Duration::from_secs(20)).await;
            for space in &self.plan.spaces {
                let Some(space_id) = Self::space_id(exec, &space.id) else {
                    continue;
                };
                for account in std::iter::once(&space.owner).chain(&space.mods) {
                    let device = format!("{account}-d1");
                    let Some(slot) = exec.fleet.slot(&device) else {
                        continue;
                    };
                    let Ok(pending) = exec
                        .fleet
                        .call(
                            &slot,
                            "pending_requests",
                            json!({ "spaceId": space_id }),
                            exec.command_timeout(),
                        )
                        .await
                    else {
                        continue;
                    };
                    let requesters: Vec<String> = pending.result["requests"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .filter_map(|request| request["requesterAccountId"].as_str())
                        .map(str::to_owned)
                        .collect();
                    for requester in requesters {
                        let _ = exec
                            .fleet
                            .call(
                                &slot,
                                "approve_request",
                                json!({ "spaceId": space_id, "requester": requester }),
                                exec.command_timeout(),
                            )
                            .await;
                    }
                    break;
                }
            }
        }
    }

    fn forget_restarted(&self, exec: &Exec) {
        let ledger = ledger::lock(&exec.ledger);
        let mut state = lock(&self.state);
        let fresh: Vec<String> = ledger.incidents
            [state.incidents_seen.min(ledger.incidents.len())..]
            .iter()
            .map(|incident| incident.device.clone())
            .collect();
        state.incidents_seen = ledger.incidents.len();
        drop(ledger);
        for device in fresh {
            let voice = state
                .voice
                .remove(&device)
                .map(|voice| (voice.space, voice.channel));
            state.streaming.remove(&device);
            let watch = state.watching.remove(&device).map(|(streamer, _)| streamer);
            if voice.is_some() || watch.is_some() {
                state.reissue.push((device.clone(), voice, watch));
            }
            state.changed.insert(device, now_ms());
        }
    }

    /// Puts back the voice stay and the watch of a device the chaos restarted: the
    /// new process holds neither (2026-12-05 busy run: the planned unwatch found
    /// no watch and read as `no_frames`).
    async fn reissue_restarted(&self, exec: &Exec) {
        self.forget_restarted(exec);
        let lost = std::mem::take(&mut lock(&self.state).reissue);
        for (device, voice, watch) in lost {
            if let Some((space, channel)) = voice {
                self.join_voice(exec, &device, &space, channel).await;
            }
            if let Some(streamer) = watch
                && lock(&self.state).streaming.contains_key(&streamer)
            {
                self.watch(exec, &device, &streamer).await;
            }
        }
    }

    /// One census of `space`: what sampled members show against each other
    /// and against what the run did.
    #[allow(clippy::too_many_lines)]
    async fn census(&self, exec: &Exec, space: &str) {
        self.reissue_restarted(exec).await;
        let Some(busy_space) = self.plan.spaces.iter().find(|s| s.id == space) else {
            return;
        };
        let Some(space_id) = Self::space_id(exec, space) else {
            return;
        };
        let converge = self.config.busy.converge_s * 1_000;
        let now = now_ms();
        // Observers: members the run counts as members now, online.
        let plan_space = exec.plan.spaces.iter().find(|s| s.id == space);
        let mut candidates: Vec<String> = busy_space
            .members
            .iter()
            .filter(|account| plan_space.is_some_and(|ps| exec.is_member_now(ps, account)))
            .map(|account| format!("{account}-d1"))
            .filter(|device| exec.fleet.slot(device).is_some_and(|slot| slot.is_online()))
            .collect();
        let round = lock(&self.records).census_rounds;
        crate::prng::Rng::stream(self.config.seed, &format!("census-{space}-{round}"))
            .shuffle(&mut candidates);
        candidates.truncate(self.config.busy.census_observers.max(2) as usize);
        let mut differences: Vec<(String, String, String)> = Vec::new();
        // Channels: every observer lists the same channel ids; and every
        // channel the run made is there.
        let channels_quiet = lock(&self.state)
            .channels_changed
            .get(space)
            .is_none_or(|at| now > at + converge);
        let made: BTreeSet<String> = lock(&self.state)
            .created
            .values()
            .filter(|(s, _)| s == space)
            .map(|(_, id)| id.clone())
            .collect();
        let mut views: Vec<(String, BTreeSet<String>)> = Vec::new();
        for device in &candidates {
            if let Outcome::Ok(listed) = self
                .cmd(exec, device, "space_channels", json!({"spaceId": space_id}))
                .await
            {
                let ids: BTreeSet<String> = listed["channels"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|channel| channel["channelId"].as_str().map(str::to_owned))
                    .collect();
                views.push((device.clone(), ids));
            }
        }
        if channels_quiet {
            for (device, ids) in &views {
                for missing in made.difference(ids) {
                    differences.push((
                        format!("channel-missing:{device}:{missing}"),
                        device.clone(),
                        format!("does not list channel {missing} the run made"),
                    ));
                }
            }
            if let Some((first, first_ids)) = views.first() {
                for (device, ids) in &views[1..] {
                    if ids != first_ids {
                        differences.push((
                            format!("channels-differ:{device}"),
                            device.clone(),
                            format!(
                                "lists channels {:?} that {first} does not, and misses {:?}",
                                ids.difference(first_ids).collect::<Vec<_>>(),
                                first_ids.difference(ids).collect::<Vec<_>>()
                            ),
                        ));
                    }
                }
            }
        }
        // Voice rosters and streams, channel by channel.
        let mut device_of: BTreeMap<String, String> = BTreeMap::new();
        for person in &self.plan.people {
            for device in &person.devices {
                if let Some((_, id)) = lock(&self.state).ids.get(device) {
                    device_of.insert(id.clone(), device.clone());
                }
            }
        }
        for channel in 0..busy_space.voice_channels {
            let Some(channel_id) = self.voice_channel(exec, space, channel) else {
                continue;
            };
            let (expected, stable, live): (BTreeSet<String>, BTreeSet<String>, BTreeSet<String>) = {
                let state = lock(&self.state);
                let expected = state
                    .voice
                    .iter()
                    .filter(|(_, voice)| voice.space == space && voice.channel == channel)
                    .map(|(device, _)| device.clone())
                    .collect();
                let stable = state
                    .changed
                    .iter()
                    .filter(|(_, at)| now > **at + converge)
                    .map(|(device, _)| device.clone())
                    .chain(
                        self.plan
                            .people
                            .iter()
                            .flat_map(|person| person.devices.iter())
                            .filter(|device| !state.changed.contains_key(*device))
                            .cloned(),
                    )
                    .collect();
                let live = state
                    .streaming
                    .keys()
                    .filter(|device| {
                        state
                            .voice
                            .get(*device)
                            .is_some_and(|voice| voice.space == space && voice.channel == channel)
                    })
                    .cloned()
                    .collect();
                (expected, stable, live)
            };
            for device in &candidates {
                if let Outcome::Ok(listed) = self
                    .cmd(
                        exec,
                        device,
                        "voice_participants",
                        json!({"spaceId": space_id, "channelId": channel_id}),
                    )
                    .await
                {
                    let shown: BTreeSet<String> = listed["participants"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .filter_map(|p| p["deviceId"].as_str())
                        .filter_map(|id| device_of.get(id).cloned())
                        .collect();
                    for extra in shown.difference(&expected).filter(|d| stable.contains(*d)) {
                        differences.push((
                            format!("voice-extra:{device}:{channel}:{extra}"),
                            device.clone(),
                            format!(
                                "shows {extra} in voice channel {channel}; it left or is elsewhere"
                            ),
                        ));
                    }
                    for missing in expected
                        .difference(&shown)
                        .filter(|d| stable.contains(*d) && lock(&self.state).ids.contains_key(*d))
                    {
                        differences.push((
                            format!("voice-missing:{device}:{channel}:{missing}"),
                            device.clone(),
                            format!("does not show {missing} in voice channel {channel}"),
                        ));
                    }
                }
                if let Outcome::Ok(listed) = self
                    .cmd(
                        exec,
                        device,
                        "video_streamers",
                        json!({"spaceId": space_id, "channelId": channel_id}),
                    )
                    .await
                {
                    let shown: BTreeSet<String> = listed["streamers"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .filter_map(|p| p["deviceId"].as_str())
                        .filter_map(|id| device_of.get(id).cloned())
                        .collect();
                    for extra in shown.difference(&live).filter(|d| stable.contains(*d)) {
                        differences.push((
                            format!("live-extra:{device}:{channel}:{extra}"),
                            device.clone(),
                            format!("shows {extra} LIVE in voice channel {channel}; it stopped"),
                        ));
                    }
                    for missing in live
                        .difference(&shown)
                        .filter(|d| stable.contains(*d) && lock(&self.state).ids.contains_key(*d))
                    {
                        differences.push((
                            format!("live-missing:{device}:{channel}:{missing}"),
                            device.clone(),
                            format!("does not show {missing} LIVE in voice channel {channel}"),
                        ));
                    }
                }
            }
        }
        // A difference counts when the next census sees it again.
        let keys: BTreeSet<String> = differences.iter().map(|(key, _, _)| key.clone()).collect();
        let mut confirmed = Vec::new();
        {
            let mut state = lock(&self.state);
            for (key, device, detail) in &differences {
                if state.pending.contains_key(key) {
                    confirmed.push((device.clone(), detail.clone(), key.clone()));
                }
            }
            state.pending = differences
                .into_iter()
                .map(|(key, _, detail)| (key, detail))
                .collect();
        }
        {
            let mut records = lock(&self.records);
            records.census_rounds += 1;
            records.census_checks += candidates.len() as u64;
            records.census_mismatches += keys.len() as u64;
        }
        for (device, detail, key) in confirmed {
            let category = if key.starts_with("channel") {
                "busy_census_channels"
            } else if key.starts_with("voice") {
                "busy_census_voice"
            } else {
                "busy_census_live"
            };
            self.push(finding(
                category,
                true,
                Some(&device),
                format!(
                    "{space}: {detail} (two censuses in a row, after the {} s grace)",
                    converge / 1_000
                ),
            ));
        }
        // The devices the census will name next time.
        for device in &candidates {
            let _ = self.ids(exec, device).await;
        }
        let in_voice: Vec<String> = lock(&self.state).voice.keys().cloned().collect();
        for device in in_voice {
            let _ = self.ids(exec, &device).await;
        }
    }

    /// The end: crashes, panics and hangs of busy devices with their logs'
    /// last lines, and the summary.
    #[must_use]
    pub fn analyze(
        &self,
        ledger: &Ledger,
        logs: &BTreeMap<String, String>,
    ) -> (Value, Vec<Finding>) {
        let mut findings: Vec<Finding> = lock(&self.records).findings.clone();
        let busy_devices: BTreeSet<&String> = self
            .plan
            .people
            .iter()
            .flat_map(|person| person.devices.iter())
            .collect();
        for incident in &ledger.incidents {
            if !busy_devices.contains(&incident.device) {
                continue;
            }
            let tail: Vec<&str> = logs
                .get(&incident.device)
                .map(|text| text.lines().rev().take(15).collect::<Vec<_>>())
                .unwrap_or_default()
                .into_iter()
                .rev()
                .collect();
            findings.push(finding(
                &format!("busy_process_{}", incident.kind),
                true,
                Some(&incident.device),
                format!("{}; last log lines:\n{}", incident.detail, tail.join("\n")),
            ));
        }
        let records = lock(&self.records);
        let mut by_cmd: BTreeMap<&str, (u64, u64, u64)> = BTreeMap::new();
        for command in &records.commands {
            let entry = by_cmd.entry(command.cmd.as_str()).or_default();
            entry.0 += 1;
            if !command.ok {
                entry.1 += 1;
            }
            entry.2 = entry.2.max(command.ms);
        }
        let heard: u64 = records.stays.iter().map(|stay| stay.loud).sum();
        let frames: u64 = records
            .watches
            .iter()
            .map(|watch| watch.stats["frames"].as_u64().unwrap_or(0))
            .sum();
        let report = json!({
            "profile": self.plan.profile,
            "people": self.plan.people.len(),
            "messages": self.plan.messages,
            "dms": self.plan.dms,
            "events": self.plan.counts(),
            "done": records.done,
            "skipped": records.skipped,
            "commands": by_cmd.iter().map(|(cmd, (n, failed, max))| json!({"cmd": cmd, "count": n, "failed": failed, "maxMs": max})).collect::<Vec<_>>(),
            "stays": records.stays.len(),
            "loudFramesHeard": heard,
            "watches": records.watches.len(),
            "framesWatched": frames,
            "streams": records.streams,
            "censusRounds": records.census_rounds,
            "censusChecks": records.census_checks,
            "censusDifferences": records.census_mismatches,
            "yapp": records.yapp,
            "partyTrees": records.party_trees,
            "partyReparents": records.party_reparents,
            "viewers": records.watches.iter().map(|watch| {
                let bytes = watch.stats["bytes"].as_u64().unwrap_or(0);
                json!({
                    "device": watch.device,
                    "host": lock(&self.hosts).get(&watch.device).cloned(),
                    "streamer": watch.streamer,
                    "streamerHost": lock(&self.hosts).get(&watch.streamer).cloned(),
                    "seconds": watch.seconds,
                    "frames": watch.stats["frames"],
                    "kbps": bytes * 8 / 1_000 / watch.seconds.max(1),
                    "stalls": watch.stats["stalls"],
                    "maxGapMs": watch.stats["maxGapMs"],
                    "latencyP95Ms": watch.stats["latencyP95Ms"],
                    "serving": watch.stats["serving"],
                    "ended": watch.stats["ended"],
                })
            }).collect::<Vec<_>>(),
            "findings": findings.len(),
        });
        (report, findings)
    }

    /// The report's "Busy Space" section.
    #[must_use]
    pub fn markdown(report: &Value, findings: &[Finding]) -> String {
        let mut out = String::from("\n## Busy Space\n\n");
        out.push_str(&format!(
            "Profile `{}`: {} people, {} channel messages and {} DMs in the main plan (judged by the \
             verification above).\n\n",
            report["profile"].as_str().unwrap_or_default(),
            report["people"],
            report["messages"],
            report["dms"]
        ));
        out.push_str("| event | planned | done | skipped |\n|---|---|---|---|\n");
        if let Some(events) = report["events"].as_object() {
            for (kind, planned) in events {
                out.push_str(&format!(
                    "| {kind} | {planned} | {} | {} |\n",
                    report["done"][kind].as_u64().unwrap_or(0),
                    report["skipped"][kind].as_u64().unwrap_or(0)
                ));
            }
        }
        out.push_str(&format!(
            "\nVoice: {} stays, {} loud frames heard. Video: {} watches, {} frames. Census: {} \
             rounds, {} member views, {} first-sighting differences. Yapp: {}.\n\n",
            report["stays"],
            report["loudFramesHeard"],
            report["watches"],
            report["framesWatched"],
            report["censusRounds"],
            report["censusChecks"],
            report["censusDifferences"],
            report["yapp"]
        ));
        let trees = report["partyTrees"].as_array().cloned().unwrap_or_default();
        if !trees.is_empty() {
            let widest = trees
                .iter()
                .filter_map(|tree| tree["viewers"].as_u64())
                .max();
            let deepest = trees.iter().filter_map(|tree| tree["depth"].as_u64()).max();
            let relays = trees
                .iter()
                .filter_map(|tree| tree["relays"].as_u64())
                .max();
            out.push_str(&format!(
                "Watch parties: {} tree reads, up to {} viewers in one tree, depth up to {}, up to \
                 {} relaying viewers.\n\n",
                trees.len(),
                widest.unwrap_or(0),
                deepest.unwrap_or(0),
                relays.unwrap_or(0)
            ));
        }
        for reparent in report["partyReparents"].as_array().into_iter().flatten() {
            out.push_str(&format!(
                "- relay {} left {}'s stream: children resumed after (ms) {}\n",
                reparent["relay"].as_str().unwrap_or_default(),
                reparent["streamer"].as_str().unwrap_or_default(),
                reparent["children"]
            ));
        }
        let viewers = report["viewers"].as_array().cloned().unwrap_or_default();
        if !viewers.is_empty() {
            out.push_str(
                "\n| viewer | host | streamer | host | s | frames | kbit/s | stalls | max gap ms | p95 ms | served | ended |\n|---|---|---|---|---|---|---|---|---|---|---|---|\n",
            );
            for viewer in &viewers {
                out.push_str(&format!(
                    "| {} | {} | {} | {} | {} | {} | {} | {} | {} | {} | {} | {} |\n",
                    viewer["device"].as_str().unwrap_or_default(),
                    viewer["host"].as_str().unwrap_or("-"),
                    viewer["streamer"].as_str().unwrap_or_default(),
                    viewer["streamerHost"].as_str().unwrap_or("-"),
                    viewer["seconds"],
                    viewer["frames"],
                    viewer["kbps"],
                    viewer["stalls"],
                    viewer["maxGapMs"],
                    viewer["latencyP95Ms"],
                    viewer["serving"].as_str().unwrap_or("-"),
                    viewer["ended"].as_str().unwrap_or("-"),
                ));
            }
            out.push('\n');
        }
        out.push_str("| command | sent | failed | slowest ms |\n|---|---|---|---|\n");
        for command in report["commands"].as_array().into_iter().flatten() {
            out.push_str(&format!(
                "| {} | {} | {} | {} |\n",
                command["cmd"].as_str().unwrap_or_default(),
                command["count"],
                command["failed"],
                command["maxMs"]
            ));
        }
        if !findings.is_empty() {
            out.push_str("\nFindings:\n\n");
            for found in findings {
                out.push_str(&format!(
                    "- {} `{}` {}: {}\n",
                    if found.hard { "FAIL" } else { "WARN" },
                    found.category,
                    found.device.as_deref().unwrap_or("-"),
                    found.detail.replace('\n', "\n  ")
                ));
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_early_refusal_does_not_count_as_minutes_of_silent_video() {
        let full = json!({"startedMs": 1000,"endedMs": 16000,"ended":"Full","frames":0});
        assert_eq!(watch_seconds(&full, 200), 15);
        assert_eq!(watch_seconds(&json!({"frames":0}), 200), 200);
        assert!(!full_with_room(
            &json!({"refusedWithRoom":{"abc":false}}),
            "abc"
        ));
        assert!(full_with_room(
            &json!({"refusedWithRoom":{"abc":true}}),
            "abc"
        ));
        assert!(
            full_with_room(&json!({}), "abc"),
            "missing evidence cannot excuse a refusal"
        );
    }

    #[test]
    fn missing_thread_is_retryable_but_a_denial_is_not() {
        assert!(PENDING_OBJECT.contains(&"scoped_not_found"));
        assert!(PENDING_OBJECT.contains(&"scoped_thread_not_found"));
        assert!(!PENDING_OBJECT.contains(&"scoped_no_channel_access"));
        assert!(!PENDING_OBJECT.contains(&"scoped_rejected"));
    }

    #[test]
    fn planned_restarts_spare_busy_calls_shares_and_watches() {
        let mut state = State::default();
        state.streaming.insert("bz04".into(), 1);
        state.voice.insert("bz10".into(), VoiceNow::default());
        state.watching.insert("bz20".into(), ("bz04".into(), 1));
        assert_eq!(
            state.media_devices(),
            BTreeSet::from(["bz04".into(), "bz10".into(), "bz20".into()])
        );
        state.streaming.clear();
        assert!(!state.media_devices().contains("bz04"));
    }

    #[test]
    fn a_tree_shape_counts_relays_and_depth() {
        let tree = json!({"viewers": [
            {"deviceId": "a", "parentDeviceId": null, "depth": 1},
            {"deviceId": "b", "parentDeviceId": null, "depth": 1},
            {"deviceId": "c", "parentDeviceId": "a", "depth": 2},
            {"deviceId": "d", "parentDeviceId": "a", "depth": 2},
            {"deviceId": "e", "parentDeviceId": "c", "depth": 3},
        ]});
        assert_eq!(
            TreeShape::of(&tree),
            TreeShape {
                viewers: 5,
                direct: 2,
                relays: 2,
                depth: 3,
                max_children: 2,
            }
        );
        assert_eq!(TreeShape::of(&json!({})), TreeShape::default());
    }

    #[test]
    fn the_section_lists_viewers_and_reparents() {
        let report = json!({
            "profile": "busy-smoke", "people": 28, "messages": 1, "dms": 1,
            "events": {"watch": 2}, "done": {"watch": 2}, "skipped": {},
            "partyTrees": [{"viewers": 12, "depth": 2, "relays": 3}],
            "partyReparents": [{"relay": "bz05-d1", "streamer": "bz04-d1", "children": {"bz09-d1": 2100}}],
            "viewers": [{"device": "bz09-d1", "host": "mac", "streamer": "bz04-d1", "streamerHost": "linux",
                "seconds": 60, "frames": 590, "kbps": 400, "stalls": 1, "maxGapMs": 1800,
                "latencyP95Ms": 90, "serving": null, "ended": null}],
            "commands": [],
        });
        let text = Busy::markdown(&report, &[]);
        assert!(text.contains("up to 12 viewers in one tree"));
        assert!(text.contains("relay bz05-d1 left bz04-d1's stream"));
        assert!(text.contains("| bz09-d1 | mac | bz04-d1 | linux | 60 | 590 | 400 | 1 | 1800 |"));
    }
}
