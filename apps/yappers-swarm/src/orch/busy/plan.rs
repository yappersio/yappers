//! The busy Space's plan (`--busy`, see `docs/operations/bot-swarm.md`,
//! "Busy Space"), generated from the seed and the configuration alone.
//!
//! [`extend_plan`] adds the busy people (`bz00`..), their friendships, the
//! Spaces (`bs1`, `bs2`), the channel conversations and the DMs to the main
//! plan, so the ordinary setup creates, pairs, befriends and joins them and
//! the end verification judges every message like any other. The rest -- the
//! voice lounge, streams, threads, polls, stickers, links, the Yapp,
//! channels and categories, moderation, newcomers' exits, groups, calls, the
//! owner hooks and the census -- is the [`BusyPlan`]'s timeline, which
//! `orch::busy` runs beside the activity window.
//!
//! People have personalities: lurkers mostly read, react and vote; chatty
//! ones talk a lot and reply; mods moderate, pin and run polls; streamers go
//! live and hang out in voice; newcomers arrive through the link, say a few
//! things and some get moderated out.

use std::collections::{BTreeMap, BTreeSet};

use serde::Serialize;

use crate::{
    config::{BusyConfig, Config},
    nonce,
    orch::plan::{
        EMOJIS, Plan, PlanAccount, PlanDevice, PlanDm, PlanEdit, PlanFile, PlanFriendship,
        PlanMember, PlanPerson, PlanPin, PlanReaction, PlanRole, PlanSpace, PlanSpaceMsg,
        ROLE_PERMISSIONS, frac,
    },
    prng::Rng,
};

/// Every busy account's id starts so.
pub const PREFIX: &str = "bz";

#[cfg(test)]
fn is_busy_account(id: &str) -> bool {
    id.starts_with(PREFIX)
}

const NAMES: [&str; 40] = [
    "Ada", "Bora", "Cem", "Deniz", "Ece", "Fatma", "Gizem", "Hakan", "Irmak", "Jale", "Kaan",
    "Leyla", "Mert", "Nil", "Oya", "Pelin", "Rana", "Selin", "Tolga", "Umut", "Vera", "Yigit",
    "Zeynep", "Arda", "Berk", "Cansu", "Duru", "Emre", "Funda", "Gokhan", "Hande", "Ilker",
    "Kerem", "Lale", "Murat", "Nazli", "Onur", "Pinar", "Sinan", "Tugba",
];

const CHATTER: [&str; 48] = [
    "anyone up for a round later?",
    "lol that's exactly what happened to me",
    "wait what",
    "ok that build is cursed",
    "brb grabbing coffee",
    "did you see the patch notes",
    "nah I think it's fine",
    "this channel is on fire today",
    "can someone explain the new map",
    "hahaha",
    "same tbh",
    "who's streaming tonight?",
    "I'll join voice in a sec",
    "that clip was insane",
    "good morning everyone",
    "gn all",
    "is the server lagging for anyone else",
    "pinned it, thanks",
    "100% agree",
    "not sure, let me check",
    "send the link pls",
    "I made a thing, will post in showcase",
    "that's a hot take",
    "the playlist in Music is great",
    "ok who broke the bot",
    "first time here, hi!",
    "welcome!",
    "try restarting it",
    "worked for me",
    "nope, still broken",
    "omg",
    "let's do a poll",
    "what time is the event",
    "8pm my time",
    "sounds good",
    "I'm in",
    "count me out this time",
    "the new emote is perfect",
    "rate my setup",
    "10/10",
    "can we get a music channel bot",
    "it's in the FAQ",
    "thanks, that fixed it",
    "honestly the best community",
    "screenshot or it didn't happen",
    "ok ok fair",
    "gg",
    "see you all in voice",
];

const LINKS: [&str; 4] = [
    "https://example.com/",
    "https://www.rust-lang.org/",
    "https://en.wikipedia.org/wiki/Bird",
    "https://www.iana.org/help/example-domains",
];

/// What a person tends to do.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Personality {
    Lurker,
    Chatty,
    Mod,
    Streamer,
    Newcomer,
}

impl Personality {
    /// How much this person talks, against everyone else.
    #[must_use]
    pub fn talk_weight(self) -> f64 {
        match self {
            Self::Lurker => 0.3,
            Self::Chatty => 5.0,
            Self::Mod => 2.0,
            Self::Streamer => 2.5,
            Self::Newcomer => 1.0,
        }
    }

    /// How likely this person reacts or votes.
    #[must_use]
    pub fn react_weight(self) -> f64 {
        match self {
            Self::Lurker => 2.0,
            Self::Chatty => 1.5,
            Self::Mod | Self::Streamer => 1.0,
            Self::Newcomer => 0.5,
        }
    }
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BusyPerson {
    pub account: String,
    pub display_name: String,
    pub personality: Personality,
    pub devices: Vec<String>,
    /// In the voice lounge's roster.
    pub voice: bool,
    /// Makes DM calls (never in the lounge: an account has one call).
    pub caller: bool,
    /// May befriend the operator (`--friend-code`).
    pub owner_hook: bool,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BusySpace {
    pub id: String,
    pub owner: String,
    pub mods: Vec<String>,
    pub admin: Option<String>,
    /// Text channel names, `general-chat` first (the plan Space's indices).
    pub text_channels: Vec<String>,
    /// Voice channels: the default one, then the extras.
    pub voice_channels: u32,
    pub members: Vec<String>,
    pub newcomers: Vec<String>,
}

/// Where an extra goes: a text channel of the plan Space by index, or a
/// channel the run created (by its tag).
pub type ChannelRef = String;

#[must_use]
pub fn text_channel(index: u32) -> ChannelRef {
    format!("t:{index}")
}

#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(
    tag = "type",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
pub enum BusyKind {
    VoiceJoin {
        space: String,
        channel: u32,
    },
    VoiceLeave,
    Speak {
        on: bool,
    },
    VoiceFlags {
        muted: bool,
        deafened: bool,
    },
    StreamStart {
        space: String,
        channel: u32,
        /// The upload the share takes (kbit/s); 0 keeps the network's.
        upload_kbps: u64,
    },
    /// A relaying viewer of `streamer`'s share leaves; its children must
    /// keep getting frames.
    PartyRelayLeave {
        streamer: String,
    },
    /// Reads `streamer`'s relay tree.
    PartyTree {
        streamer: String,
    },
    /// This device's links turn slow and lossy (`on`) or clean again.
    Impair {
        on: bool,
    },
    StreamStop,
    Watch {
        streamer: String,
    },
    Unwatch,
    ForumSetup {
        space: String,
    },
    ThreadStart {
        space: String,
        tag: String,
        title: String,
        text: String,
    },
    ThreadReply {
        space: String,
        tag: String,
        text: String,
    },
    PollCreate {
        space: String,
        channel: u32,
        tag: String,
        question: String,
        options: Vec<String>,
    },
    PollVote {
        space: String,
        tag: String,
        choices: u64,
    },
    PollEnd {
        space: String,
        tag: String,
    },
    Sticker {
        space: String,
        channel: ChannelRef,
    },
    LinkPost {
        space: String,
        channel: ChannelRef,
        text: String,
    },
    YappPost {
        space: String,
        channel: u32,
    },
    YappControl {
        space: String,
        position: u64,
    },
    YappCheck {
        space: String,
        others: Vec<String>,
    },
    CreateChannel {
        space: String,
        tag: String,
        name: String,
    },
    RenameChannel {
        space: String,
        tag: String,
        name: String,
    },
    CreateCategory {
        space: String,
        tag: String,
        name: String,
    },
    RenameCategory {
        space: String,
        tag: String,
        name: String,
    },
    ArchiveCategory {
        space: String,
        tag: String,
    },
    EnableLinkPreviews,
    SlowMode {
        space: String,
        channel: u32,
        seconds: u32,
    },
    Timeout {
        space: String,
        target: String,
        ms: u64,
    },
    AppointAdmin {
        space: String,
        target: String,
    },
    SpamPost {
        space: String,
        channel: u32,
        tag: String,
    },
    ModDelete {
        space: String,
        tag: String,
    },
    Remove {
        space: String,
        target: String,
        how: String,
    },
    DmCall {
        callee: String,
        talk_ms: u64,
    },
    GroupCreate {
        tag: String,
        name: String,
        members: Vec<String>,
    },
    GroupMessage {
        tag: String,
        text: String,
    },
    ShareInvite {
        space: String,
        to: String,
    },
    OwnerDm {
        slot: u32,
        text: String,
    },
    OwnerCall {
        slot: u32,
        ring_ms: u64,
    },
    Census {
        space: String,
    },
}

#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BusyEvent {
    pub at_ms: u64,
    /// The device that acts; empty for the census and the owner hooks.
    pub device: String,
    #[serde(flatten)]
    pub kind: BusyKind,
}

/// One device's stay in one voice channel.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct VoiceStay {
    pub device: String,
    pub space: String,
    pub channel: u32,
    pub from_ms: u64,
    pub to_ms: u64,
}

#[derive(Clone, Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BusyPlan {
    pub profile: String,
    pub activity_ms: u64,
    pub people: Vec<BusyPerson>,
    pub spaces: Vec<BusySpace>,
    pub stays: Vec<VoiceStay>,
    pub events: Vec<BusyEvent>,
    /// Ledger messages and DMs added to the main plan, for the summary.
    pub messages: usize,
    pub dms: usize,
}

impl BusyPlan {
    #[must_use]
    pub fn owner_hooks(&self) -> Vec<String> {
        self.people
            .iter()
            .filter(|person| person.owner_hook)
            .map(|person| person.account.clone())
            .collect()
    }

    /// How many events of each kind, for the run's summary line.
    #[must_use]
    pub fn counts(&self) -> BTreeMap<String, usize> {
        let mut counts = BTreeMap::new();
        for event in &self.events {
            let name = serde_json::to_value(&event.kind)
                .ok()
                .and_then(|value| value["type"].as_str().map(str::to_owned))
                .unwrap_or_default();
            *counts.entry(name).or_default() += 1;
        }
        counts
    }
}

/// An exponential draw with mean `mean`.
#[allow(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    clippy::cast_precision_loss
)]
fn exp_ms(rng: &mut Rng, mean: f64) -> u64 {
    (-(1.0 - rng.unit()).max(1e-9).ln() * mean) as u64
}

/// Times over `[from, to)` of a Poisson process at `per_hour`.
fn poisson(rng: &mut Rng, per_hour: f64, from: u64, to: u64) -> Vec<u64> {
    let mut times = Vec::new();
    if per_hour <= 0.0 || to <= from {
        return times;
    }
    let mean = 3_600_000.0 / per_hour;
    let mut at = from + exp_ms(rng, mean);
    while at < to {
        times.push(at);
        at += exp_ms(rng, mean).max(1_000);
    }
    times
}

/// A weighted pick.
fn weighted<'a, T>(rng: &mut Rng, items: &'a [(T, f64)]) -> Option<&'a T> {
    let total: f64 = items.iter().map(|(_, weight)| weight.max(0.0)).sum();
    if total <= 0.0 {
        return None;
    }
    let mut draw = rng.unit() * total;
    for (item, weight) in items {
        draw -= weight.max(0.0);
        if draw < 0.0 {
            return Some(item);
        }
    }
    items.last().map(|(item, _)| item)
}

fn chatter(rng: &mut Rng) -> &'static str {
    rng.pick(&CHATTER).copied().unwrap_or("hi")
}

/// When a member may post: from `from` to `to`, outside `blocked`.
#[derive(Clone, Debug)]
pub struct Window {
    pub from: u64,
    pub to: u64,
    pub blocked: Vec<(u64, u64)>,
}

impl Window {
    #[must_use]
    pub fn open_at(&self, at: u64) -> bool {
        at >= self.from && at <= self.to && !self.blocked.iter().any(|(a, b)| at >= *a && at <= *b)
    }
}

/// A slow-mode window on one channel: no author twice within `seconds`
/// (and a margin) between `from` and `to`.
#[derive(Clone, Debug)]
pub struct Slow {
    pub channel: u32,
    pub from: u64,
    pub to: u64,
    pub seconds: u32,
}

/// What the conversation planner needs of a Space.
pub struct ConversationSpace<'a> {
    pub id: &'a str,
    /// The text channels' activity shares, by plan index.
    pub channels: Vec<(u32, f64)>,
    pub windows: BTreeMap<String, Window>,
    pub personality: BTreeMap<String, Personality>,
    pub names: BTreeMap<String, String>,
    pub device_count: BTreeMap<String, u32>,
    pub slow: Vec<Slow>,
}

/// The Space's conversations: bursts of messages several members trade
/// within seconds -- replies, mentions, typing first -- with quiet between,
/// reaction storms on the popular ones, edits, deletes, files and photos.
/// `target` is about how many messages over `[start, end)`.
#[allow(clippy::too_many_lines, clippy::too_many_arguments)]
pub fn conversations(
    rng: &mut Rng,
    config: &BusyConfig,
    seed: u64,
    space: &ConversationSpace<'_>,
    start: u64,
    end: u64,
    target: f64,
    key_prefix: &str,
    first_index: usize,
) -> Vec<PlanSpaceMsg> {
    let mut out: Vec<PlanSpaceMsg> = Vec::new();
    let share_total: f64 = space.channels.iter().map(|(_, share)| share).sum();
    let mean_burst = f64::from(config.burst_min + config.burst_max) / 2.0;
    let mean_gap = (config.gap_min_ms + config.gap_max_ms) as f64 / 2.0;
    // Who posted last in a slow-mode channel, and when.
    let mut last_post: BTreeMap<(u32, String), u64> = BTreeMap::new();
    for &(channel, share) in &space.channels {
        let messages = target * share / share_total.max(f64::EPSILON);
        let bursts = (messages / mean_burst).max(1.0);
        let cycle = (end.saturating_sub(start)) as f64 / bursts;
        let quiet_mean = (cycle - mean_burst * mean_gap).max(config.quiet_min_s as f64 * 1_000.0);
        let mut at = start + rng.range(0, (quiet_mean as u64).min(60_000));
        while at < end {
            let members: Vec<(String, f64)> = space
                .windows
                .iter()
                .filter(|(_, window)| window.open_at(at))
                .map(|(account, _)| (account.clone(), space.personality[account].talk_weight()))
                .collect();
            if members.len() >= 2 {
                let wanted = rng.range(2, 6).min(members.len() as u64);
                let mut talkers: Vec<String> = Vec::new();
                for _ in 0..wanted * 3 {
                    if talkers.len() as u64 >= wanted {
                        break;
                    }
                    if let Some(account) = weighted(rng, &members)
                        && !talkers.contains(account)
                    {
                        talkers.push(account.clone());
                    }
                }
                let count = rng.range(u64::from(config.burst_min), u64::from(config.burst_max));
                let burst_first = out.len();
                let mut last_author: Option<String> = None;
                let mut t = at;
                for _ in 0..count {
                    let gap = rng.range(config.gap_min_ms, config.gap_max_ms);
                    t += gap;
                    if t >= end {
                        break;
                    }
                    let candidates: Vec<&String> = talkers
                        .iter()
                        .filter(|account| last_author.as_ref() != Some(*account) || rng.chance(0.2))
                        .filter(|account| space.windows[*account].open_at(t))
                        .filter(|account| {
                            space.slow.iter().all(|slow| {
                                slow.channel != channel
                                    || t + 30_000 < slow.from
                                    || t > slow.to + 30_000
                                    || last_post.get(&(channel, (*account).clone())).is_none_or(
                                        |last| t >= last + u64::from(slow.seconds) * 1_000 + 10_000,
                                    )
                            })
                        })
                        .collect();
                    let Some(author) = rng.pick(&candidates).map(|account| (*account).clone())
                    else {
                        continue;
                    };
                    last_post.insert((channel, author.clone()), t);
                    let index = first_index + out.len();
                    let key = format!("{key_prefix}{index:05}");
                    let nonce_value = nonce::item_nonce(seed, &key);
                    let mut body = chatter(rng).to_owned();
                    let mut mentions = Vec::new();
                    if rng.chance(config.mention_prob) {
                        let others: Vec<&String> =
                            talkers.iter().filter(|other| **other != author).collect();
                        if let Some(other) = rng.pick(&others) {
                            body = format!("@{} {body}", space.names[*other]);
                            mentions.push((*other).clone());
                        }
                    }
                    let text = format!("{body} {}", nonce::item_marker(&nonce_value));
                    let devices = space.device_count[&author].max(1);
                    let device_pref = u32::try_from(rng.below(u64::from(devices))).unwrap_or(0);
                    let reply_to = if out.len() > burst_first && rng.chance(config.reply_prob) {
                        let recent: Vec<&PlanSpaceMsg> = out[burst_first..]
                            .iter()
                            .rev()
                            .take(4)
                            .filter(|message| message.delete_at_ms.is_none())
                            .collect();
                        rng.pick(&recent).map(|message| message.key.clone())
                    } else {
                        None
                    };
                    let typing_ms = if rng.chance(config.typing_prob) {
                        (text.len() as u64 * 120)
                            .clamp(800, 6_000)
                            .min(gap.saturating_sub(300))
                    } else {
                        0
                    };
                    let files = if rng.chance(config.file_prob) {
                        let photo = rng.chance(config.photo_share);
                        vec![PlanFile {
                            name: format!("{nonce_value}-0.{}", if photo { "jpg" } else { "txt" }),
                            size: if photo {
                                rng.range(40 * 1024, 600 * 1024)
                            } else {
                                rng.range(2 * 1024, 64 * 1024)
                            },
                            seed: rng.next_u64(),
                            kind: Some(if photo { "jpg" } else { "txt" }.to_owned()),
                        }]
                    } else {
                        Vec::new()
                    };
                    let edit = rng.chance(config.edit_prob).then(|| {
                        let edit_nonce = nonce::edit_nonce(seed, &key);
                        PlanEdit {
                            at_ms: (t + rng.range(5_000, 30_000)).min(end),
                            device_pref,
                            text: format!("{text} {} (edited)", nonce::edit_marker(&edit_nonce)),
                            nonce: edit_nonce,
                        }
                    });
                    let delete_at_ms = (edit.is_none() && rng.chance(config.delete_prob))
                        .then(|| (t + rng.range(20_000, 60_000)).min(end));
                    let mut reactions = Vec::new();
                    if rng.chance(config.react_prob) {
                        let react_at = (t + rng.range(2_000, 30_000)).min(end);
                        let pool = reactors(space, react_at, &author);
                        for _ in 0..rng.range(1, 3) {
                            if let Some(by) = weighted(rng, &pool).cloned()
                                && !reactions
                                    .iter()
                                    .any(|reaction: &PlanReaction| reaction.by == by)
                            {
                                reactions.push(PlanReaction {
                                    device_pref: u32::try_from(
                                        rng.below(u64::from(space.device_count[&by])),
                                    )
                                    .unwrap_or(0),
                                    by,
                                    emoji: (*rng.pick(&EMOJIS).unwrap_or(&"👍")).to_owned(),
                                    at_ms: react_at + rng.range(0, 4_000),
                                });
                            }
                        }
                    }
                    out.push(PlanSpaceMsg {
                        key,
                        nonce: nonce_value,
                        space: space.id.to_owned(),
                        channel,
                        author: author.clone(),
                        device_pref,
                        at_ms: t,
                        text,
                        files,
                        edit,
                        delete_at_ms,
                        delete_device_pref: None,
                        reactions,
                        reply_to,
                        mentions,
                        typing_ms,
                    });
                    last_author = Some(author);
                }
                // The burst's popular message: a reaction storm.
                if out.len() > burst_first && rng.chance(config.storm_prob) {
                    let candidates: Vec<usize> = (burst_first..out.len())
                        .filter(|index| out[*index].delete_at_ms.is_none())
                        .collect();
                    if let Some(&index) = rng.pick(&candidates) {
                        let base = out[index].at_ms + rng.range(1_500, 6_000);
                        let author = out[index].author.clone();
                        let pool = reactors(space, base + 30_000, &author);
                        let wanted =
                            rng.range(u64::from(config.storm_min), u64::from(config.storm_max));
                        let main = *rng.pick(&["👍", "😂", "🔥", "🎉"]).unwrap_or(&"👍");
                        let mut storm: Vec<PlanReaction> = out[index].reactions.clone();
                        for _ in 0..wanted * 3 {
                            if storm.len() as u64 >= wanted {
                                break;
                            }
                            let Some(by) = weighted(rng, &pool).cloned() else {
                                break;
                            };
                            if storm.iter().any(|reaction| reaction.by == by) {
                                continue;
                            }
                            let at_ms = (base + rng.range(0, 25_000)).min(end);
                            if !space.windows[&by].open_at(at_ms) {
                                continue;
                            }
                            storm.push(PlanReaction {
                                device_pref: u32::try_from(
                                    rng.below(u64::from(space.device_count[&by])),
                                )
                                .unwrap_or(0),
                                by,
                                emoji: if rng.chance(0.7) {
                                    main.to_owned()
                                } else {
                                    (*rng.pick(&EMOJIS).unwrap_or(&"👍")).to_owned()
                                },
                                at_ms,
                            });
                        }
                        storm.sort_by_key(|reaction| reaction.at_ms);
                        out[index].reactions = storm;
                    }
                }
                at = t;
            }
            let quiet = if rng.chance(config.lull_share) {
                rng.range(
                    config.quiet_max_s,
                    config.lull_max_s.max(config.quiet_max_s),
                ) * 1_000
            } else {
                exp_ms(rng, quiet_mean).clamp(config.quiet_min_s * 1_000, (quiet_mean * 3.0) as u64)
            };
            at += quiet;
        }
    }
    out.sort_by_key(|message| message.at_ms);
    out
}

/// Who may react at `at` (members whose window is open), weighted.
fn reactors(space: &ConversationSpace<'_>, at: u64, author: &str) -> Vec<(String, f64)> {
    space
        .windows
        .iter()
        .filter(|(account, window)| account.as_str() != author && window.open_at(at))
        .map(|(account, _)| (account.clone(), space.personality[account].react_weight()))
        .collect()
}

/// The voice lounge: who is in which channel when. Occupancy follows a
/// random walk between `min` and `max`; people go where people are, hop now
/// and then, and stay at least `min_stay`; `pinned` devices (streamers and
/// their viewers) may not leave or hop within their windows.
#[allow(clippy::too_many_arguments)]
pub fn lounge(
    rng: &mut Rng,
    config: &BusyConfig,
    space: &str,
    roster: &[String],
    channels: u32,
    start: u64,
    end: u64,
    reserved: &[(String, u64, u64)],
) -> Vec<VoiceStay> {
    const STEP: u64 = 5_000;
    let reserved_in = |device: &str, from: u64, to: u64| {
        reserved
            .iter()
            .any(|(other, a, b)| other == device && from <= *b && to >= *a)
    };
    let min = config.voice_min.min(roster.len() as u32) as usize;
    let max = (config.voice_max as usize).max(min).min(roster.len());
    let mut present: BTreeMap<String, (u32, u64)> = BTreeMap::new();
    let mut away_since: BTreeMap<String, u64> = roster.iter().map(|d| (d.clone(), 0)).collect();
    let mut stays = Vec::new();
    let mut desired = (min + max) / 2;
    let mut t = start;
    let close = |stays: &mut Vec<VoiceStay>, device: &str, (channel, from): (u32, u64), to: u64| {
        if to > from {
            stays.push(VoiceStay {
                device: device.to_owned(),
                space: space.to_owned(),
                channel,
                from_ms: from,
                to_ms: to,
            });
        }
    };
    while t + STEP < end {
        if rng.chance(0.15) {
            desired = rng.range(min as u64, max as u64) as usize;
        }
        let pick_channel = |rng: &mut Rng, present: &BTreeMap<String, (u32, u64)>| {
            let weights: Vec<(u32, f64)> = (0..channels)
                .map(|channel| {
                    let here = present.values().filter(|(c, _)| *c == channel).count();
                    // The main room draws people; AFK (the last) rarely.
                    let base = if channel == 0 {
                        3.0
                    } else if channel + 1 == channels && channels > 2 {
                        0.3
                    } else {
                        1.0
                    };
                    (channel, base + 2.0 * here as f64)
                })
                .collect();
            *weighted(rng, &weights).unwrap_or(&0)
        };
        // Who a watch party needs next leaves the lounge first.
        let called: Vec<String> = present
            .keys()
            .filter(|device| reserved_in(device, t, t + STEP + 10_000))
            .cloned()
            .collect();
        for device in called {
            let stay = present.remove(&device).unwrap_or((0, t));
            close(&mut stays, &device, stay, t);
            away_since.insert(device, t);
        }
        if present.len() < desired.max(min) {
            let absent: Vec<String> = roster
                .iter()
                .filter(|device| !present.contains_key(*device))
                .filter(|device| {
                    !reserved_in(device, t, t + config.voice_min_stay_s * 1_000 + 10_000)
                })
                .filter(|device| {
                    t == start || t >= away_since[*device] + config.voice_min_away_s * 1_000
                })
                .cloned()
                .collect();
            if let Some(device) = rng.pick(&absent).cloned() {
                let channel = pick_channel(rng, &present);
                present.insert(device, (channel, t));
            }
        } else if present.len() > desired {
            let leaving: Vec<String> = present
                .iter()
                .filter(|(_, (_, since))| t >= since + config.voice_min_stay_s * 1_000)
                .map(|(device, _)| device.clone())
                .collect();
            if present.len() > min
                && let Some(device) = rng.pick(&leaving).cloned()
            {
                let stay = present.remove(&device).unwrap_or((0, t));
                close(&mut stays, &device, stay, t);
                away_since.insert(device, t);
            }
        }
        if channels > 1 && rng.chance(config.voice_hop_prob) {
            let movers: Vec<String> = present
                .iter()
                .filter(|(_, (_, since))| t >= since + 30_000)
                .map(|(device, _)| device.clone())
                .collect();
            if let Some(device) = rng.pick(&movers).cloned() {
                let (channel, since) = present[&device];
                let to =
                    (channel + 1 + u32::try_from(rng.below(u64::from(channels - 1))).unwrap_or(0))
                        % channels;
                close(&mut stays, &device, (channel, since), t);
                present.insert(device, (to, t));
            }
        }
        t += STEP;
    }
    for (device, stay) in present {
        close(&mut stays, &device, stay, end);
    }
    stays.sort_by(|a, b| (a.from_ms, &a.device).cmp(&(b.from_ms, &b.device)));
    stays
}

/// The watch parties: for each, the streamer and a crowd in the party
/// channel, late joiners and early leavers among them, relay leaves, tree
/// reads and impaired viewers; answers the events and who is taken when.
#[allow(clippy::too_many_arguments)]
fn parties(
    rng: &mut Rng,
    config: &BusyConfig,
    streamers: &[String],
    candidates: &[String],
    channel: u32,
    activity_ms: u64,
) -> (Vec<BusyEvent>, Vec<(String, u64, u64)>) {
    let mut events = Vec::new();
    let mut reserved = Vec::new();
    let length = config.party_s * 1_000;
    let count = u64::from(config.parties);
    for index in 0..count {
        let middle = activity_ms * (index + 1) / (count + 1);
        let from = middle.saturating_sub(length / 2).max(activity_ms / 20);
        let to = (from + length).min(activity_ms * 93 / 100);
        if to < from + 90_000 {
            continue;
        }
        let Some(streamer) = streamers
            .get(index as usize % streamers.len().max(1))
            .cloned()
        else {
            continue;
        };
        let mut crowd: Vec<String> = candidates
            .iter()
            .filter(|device| **device != streamer)
            .cloned()
            .collect();
        rng.shuffle(&mut crowd);
        let wanted = rng.range(
            u64::from(config.party_viewers_min),
            u64::from(config.party_viewers_max),
        ) as usize;
        crowd.truncate(wanted);
        reserved.push((streamer.clone(), from.saturating_sub(10_000), to + 10_000));
        let push = |events: &mut Vec<BusyEvent>, at: u64, device: &str, kind: BusyKind| {
            events.push(BusyEvent {
                at_ms: at,
                device: device.to_owned(),
                kind,
            });
        };
        push(
            &mut events,
            from,
            &streamer,
            BusyKind::VoiceJoin {
                space: "bs1".to_owned(),
                channel,
            },
        );
        push(
            &mut events,
            from + 8_000,
            &streamer,
            BusyKind::StreamStart {
                space: "bs1".to_owned(),
                channel,
                upload_kbps: config.party_upload_kbps,
            },
        );
        push(&mut events, to - 3_000, &streamer, BusyKind::StreamStop);
        push(&mut events, to, &streamer, BusyKind::VoiceLeave);
        let span = to - from;
        for (position, device) in crowd.iter().enumerate() {
            reserved.push((device.clone(), from.saturating_sub(10_000), to + 10_000));
            // Most arrive at the start; a quarter come in mid-stream.
            let join = if position % 4 == 3 {
                from + rng.range(span / 4, span / 2)
            } else {
                from + rng.range(10_000, 40_000)
            };
            // A fifth leave early; the rest stay to the end.
            let leave = if position % 5 == 4 {
                join + rng.range(span / 5, span / 3)
            } else {
                to - 4_000
            }
            .min(to - 4_000);
            if leave < join + 30_000 {
                continue;
            }
            push(
                &mut events,
                join,
                device,
                BusyKind::VoiceJoin {
                    space: "bs1".to_owned(),
                    channel,
                },
            );
            push(
                &mut events,
                join + rng.range(4_000, 10_000),
                device,
                BusyKind::Watch {
                    streamer: streamer.clone(),
                },
            );
            if rng.chance(config.party_impair_share) {
                let on = join + rng.range(20_000, span / 3);
                let off = (on + rng.range(45_000, 120_000)).min(leave.saturating_sub(5_000));
                if off > on + 20_000 {
                    push(&mut events, on, device, BusyKind::Impair { on: true });
                    push(&mut events, off, device, BusyKind::Impair { on: false });
                }
            }
            push(
                &mut events,
                leave.saturating_sub(2_000),
                device,
                BusyKind::Unwatch,
            );
            push(&mut events, leave, device, BusyKind::VoiceLeave);
        }
        for leave in 0..u64::from(config.party_relay_leaves) {
            push(
                &mut events,
                from + span * (leave + 2) / (u64::from(config.party_relay_leaves) + 3),
                "",
                BusyKind::PartyRelayLeave {
                    streamer: streamer.clone(),
                },
            );
        }
        let mut at = from + 30_000;
        while at < to - 10_000 {
            push(
                &mut events,
                at,
                "",
                BusyKind::PartyTree {
                    streamer: streamer.clone(),
                },
            );
            at += config.party_tree_every_s.max(5) * 1_000;
        }
    }
    (events, reserved)
}

#[cfg(test)]
/// The device in voice the whole of `[from, to]`, in one channel.
fn stay_covering<'a>(
    stays: &'a [VoiceStay],
    device: &str,
    from: u64,
    to: u64,
) -> Option<&'a VoiceStay> {
    stays
        .iter()
        .find(|stay| stay.device == device && stay.from_ms <= from && stay.to_ms >= to)
}

/// Talk spurts in each channel: one speaker at a time (now and then a
/// short overlap), 1.5-9 s each, a breath between, sometimes a silence;
/// chatty people and streamers talk more, muted ones not at all.
fn spurts(
    rng: &mut Rng,
    stays: &[VoiceStay],
    muted: &[(String, u64, u64)],
    weight_of: &dyn Fn(&str) -> f64,
    channels: u32,
    start: u64,
    end: u64,
) -> Vec<BusyEvent> {
    let mut events = Vec::new();
    for channel in 0..channels {
        let mut t = start + rng.range(2_000, 10_000);
        let mut last: Option<String> = None;
        while t < end {
            let length = rng.range(1_500, 9_000);
            let speakers: Vec<(String, f64)> = stays
                .iter()
                .filter(|stay| {
                    stay.channel == channel
                        && stay.from_ms + 3_000 <= t
                        && stay.to_ms >= t + length + 1_000
                })
                .filter(|stay| {
                    !muted.iter().any(|(device, from, to)| {
                        *device == stay.device && t + length >= *from && t <= *to
                    })
                })
                .filter(|stay| last.as_deref() != Some(stay.device.as_str()))
                .map(|stay| (stay.device.clone(), weight_of(&stay.device)))
                .collect();
            if let Some(device) = weighted(rng, &speakers).cloned() {
                events.push(BusyEvent {
                    at_ms: t,
                    device: device.clone(),
                    kind: BusyKind::Speak { on: true },
                });
                events.push(BusyEvent {
                    at_ms: t + length,
                    device: device.clone(),
                    kind: BusyKind::Speak { on: false },
                });
                last = Some(device);
                t += length;
                t = if rng.chance(0.1) {
                    t.saturating_sub(500)
                } else if rng.chance(0.1) {
                    t + rng.range(3_000, 10_000)
                } else {
                    t + rng.range(200, 1_500)
                };
            } else {
                last = None;
                t += 3_000;
            }
        }
    }
    events
}

/// A newcomer's join, and its exit (when and how) unless it stays.
type NewcomerTimes = (u64, Option<(u64, &'static str)>);

/// Adds the busy people, friendships, Spaces, conversations and DMs to
/// `plan` and answers the timeline.
#[must_use]
#[allow(clippy::too_many_lines)]
pub fn extend_plan(config: &Config, plan: &mut Plan) -> BusyPlan {
    let busy = &config.busy;
    let seed = config.seed;
    let activity_ms = plan.activity_ms;
    let window = |share: f64| frac(activity_ms, share);

    // People and personalities.
    let total = busy.accounts.max(12) as usize;
    let newcomers = (busy.newcomers as usize).min(total / 4);
    let regulars = total - newcomers;
    let mut people = Vec::new();
    for index in 0..total {
        let account = format!("{PREFIX}{index:02}");
        let personality = if index >= regulars {
            Personality::Newcomer
        } else if index < 4 {
            Personality::Mod
        } else if index < 8 {
            Personality::Streamer
        } else if index % 3 == 0 || (index % 3 == 1 && index % 2 == 0) {
            Personality::Chatty
        } else {
            Personality::Lurker
        };
        let device_count = if personality != Personality::Newcomer
            && personality != Personality::Lurker
            && index >= 1
            && people
                .iter()
                .filter(|person: &&BusyPerson| person.devices.len() > 1)
                .count()
                < busy.multi_device as usize
        {
            2
        } else {
            1
        };
        let devices: Vec<String> = (1..=device_count)
            .map(|d| format!("{account}-d{d}"))
            .collect();
        people.push(BusyPerson {
            display_name: format!("{} {account}", NAMES[index % NAMES.len()]),
            account,
            personality,
            devices,
            voice: false,
            caller: false,
            owner_hook: false,
        });
    }
    // The lounge roster: mods, streamers, chatty ones and a few lurkers;
    // the other lurkers make the DM calls and befriend the operator.
    let mut lurkers = 0;
    for person in &mut people {
        match person.personality {
            Personality::Mod | Personality::Streamer | Personality::Chatty => person.voice = true,
            Personality::Lurker => {
                lurkers += 1;
                if lurkers % 3 == 0 {
                    person.voice = true;
                } else {
                    person.caller = true;
                }
            }
            Personality::Newcomer => {}
        }
    }
    for person in people.iter_mut().filter(|person| person.caller).take(3) {
        person.owner_hook = true;
    }
    for person in &people {
        plan.persons.push(PlanPerson {
            id: format!("p-{}", person.account),
            kind: if person.devices.len() > 1 {
                "multi_device"
            } else {
                "single"
            }
            .to_owned(),
            accounts: vec![person.account.clone()],
        });
        for (index, device) in person.devices.iter().enumerate() {
            plan.devices.push(PlanDevice {
                id: device.clone(),
                account: person.account.clone(),
                index: u32::try_from(index).unwrap_or(0),
                endpoint_mode: None,
            });
        }
        plan.accounts.push(PlanAccount {
            id: person.account.clone(),
            person: format!("p-{}", person.account),
            display_name: person.display_name.clone(),
            devices: person.devices.clone(),
        });
    }
    let regular_ids: Vec<String> = people[..regulars]
        .iter()
        .map(|p| p.account.clone())
        .collect();
    let newcomer_ids: Vec<String> = people[regulars..]
        .iter()
        .map(|p| p.account.clone())
        .collect();
    let personality: BTreeMap<String, Personality> = people
        .iter()
        .map(|p| (p.account.clone(), p.personality))
        .collect();
    let names: BTreeMap<String, String> = people
        .iter()
        .map(|p| (p.account.clone(), p.display_name.clone()))
        .collect();
    let device_count: BTreeMap<String, u32> = people
        .iter()
        .map(|p| {
            (
                p.account.clone(),
                u32::try_from(p.devices.len()).unwrap_or(1),
            )
        })
        .collect();
    let first_device = |account: &str| format!("{account}-d1");

    // Friendships: a ring over the regulars and a few random ones more.
    let mut rng = Rng::stream(seed, "busy-friends");
    let mut pairs: BTreeSet<(String, String)> = BTreeSet::new();
    let methods = ["short", "permanent", "invite"];
    let mut add_pair = |a: &str, b: &str, pairs: &mut BTreeSet<(String, String)>, rng: &mut Rng| {
        let key = if a < b {
            (a.to_owned(), b.to_owned())
        } else {
            (b.to_owned(), a.to_owned())
        };
        if a == b || !pairs.insert(key) {
            return;
        }
        let method = if config.local_only() {
            "invite"
        } else {
            methods[rng.index(methods.len())]
        };
        plan.friendships.push(PlanFriendship {
            id: format!("fbz{:03}", pairs.len()),
            requester: a.to_owned(),
            target: b.to_owned(),
            method: method.to_owned(),
            at_ms: None,
        });
    };
    for index in 0..regular_ids.len() {
        let next = &regular_ids[(index + 1) % regular_ids.len()];
        add_pair(&regular_ids[index], next, &mut pairs, &mut rng);
    }
    for _ in 0..regular_ids.len() / 2 {
        let a = regular_ids[rng.index(regular_ids.len())].clone();
        let b = regular_ids[rng.index(regular_ids.len())].clone();
        add_pair(&a, &b, &mut pairs, &mut rng);
    }
    let friend_pairs: Vec<(String, String)> = pairs.into_iter().collect();
    let friends_of = |account: &str| -> Vec<String> {
        friend_pairs
            .iter()
            .filter_map(|(a, b)| {
                if a == account {
                    Some(b.clone())
                } else if b == account {
                    Some(a.clone())
                } else {
                    None
                }
            })
            .collect()
    };

    // The Spaces.
    let mut rng = Rng::stream(seed, "busy-spaces");
    let mut events: Vec<BusyEvent> = Vec::new();
    let owner = regular_ids[0].clone();
    let mods: Vec<String> = regular_ids[1..4.min(regular_ids.len())].to_vec();
    let admin = mods.first().cloned();
    let text_names: Vec<String> = std::iter::once("general-chat".to_owned())
        .chain(busy.text_channels.iter().cloned())
        .collect();
    // The lounge's channels; a watch party has its own after them.
    let voice_channels = 1 + u32::try_from(busy.voice_channels.len()).unwrap_or(0);
    let party_channel = (busy.parties > 0).then_some(voice_channels);
    let mut busy_spaces = Vec::new();
    let mut plan_spaces = Vec::new();
    // Newcomers arrive over the first two thirds; each leaves its own way.
    let mut newcomer_times: BTreeMap<String, NewcomerTimes> = BTreeMap::new();
    let exits = ["kick", "ban", "leave", "stay", "kick", "stay"];
    for (index, account) in newcomer_ids.iter().enumerate() {
        let join = rng.range(window(0.08), window(0.6));
        let exit = exits[index % exits.len()];
        let removal =
            (exit != "stay").then(|| ((join + rng.range(150_000, 300_000)).min(window(0.9)), exit));
        newcomer_times.insert(account.clone(), (join, removal));
    }
    let space_specs: Vec<(String, String, Vec<String>, bool)> = {
        let mut specs = vec![(
            "bs1".to_owned(),
            owner.clone(),
            regular_ids[1..].to_vec(),
            true,
        )];
        if busy.second_space_share > 0.0 {
            let second_owner = regular_ids[4.min(regular_ids.len() - 1)].clone();
            let mut members: Vec<String> = regular_ids
                .iter()
                .filter(|account| **account != second_owner)
                .filter(|_| rng.chance(busy.second_space_share))
                .cloned()
                .collect();
            if !members.contains(&owner) {
                members.push(owner.clone());
            }
            specs.push(("bs2".to_owned(), second_owner, members, false));
        }
        specs
    };
    for (id, space_owner, members, main) in space_specs {
        let mut plan_members: Vec<PlanMember> = members
            .iter()
            .enumerate()
            .map(|(index, account)| PlanMember {
                account: account.clone(),
                via: if index % 2 == 0 { "link" } else { "invite" }.to_owned(),
                inviter: space_owner.clone(),
                at_ms: None,
                join_history: "all".to_owned(),
            })
            .collect();
        if main {
            for (account, (join, _)) in &newcomer_times {
                plan_members.push(PlanMember {
                    account: account.clone(),
                    via: "link".to_owned(),
                    inviter: space_owner.clone(),
                    at_ms: Some(*join),
                    join_history: "all".to_owned(),
                });
            }
        }
        let roles = if main {
            mods.iter()
                .enumerate()
                .map(|(index, target)| PlanRole {
                    name: "Moderators".to_owned(),
                    permissions: ROLE_PERMISSIONS.iter().map(|p| (*p).to_owned()).collect(),
                    target: target.clone(),
                    at_ms: 5_000 + 4_000 * index as u64,
                })
                .collect()
        } else {
            Vec::new()
        };
        plan_spaces.push(PlanSpace {
            id: id.clone(),
            owner: space_owner.clone(),
            name: if main {
                "Busy Lounge".to_owned()
            } else {
                "Busy Side Room".to_owned()
            },
            history: if main { "all_retained" } else { "from_grant" }.to_owned(),
            join_policy: "open".to_owned(),
            extra_channels: if main {
                busy.text_channels.clone()
            } else {
                vec!["random".to_owned()]
            },
            extra_voice_channels: if main {
                busy.voice_channels
                    .iter()
                    .cloned()
                    .chain(party_channel.map(|_| busy.party_channel.clone()))
                    .collect()
            } else {
                Vec::new()
            },
            members: plan_members,
            roles,
            kick: None,
            leave: None,
            pins: Vec::new(),
            new_channels: Vec::new(),
        });
        busy_spaces.push(BusySpace {
            id: id.clone(),
            owner: space_owner.clone(),
            mods: if main { mods.clone() } else { Vec::new() },
            admin: if main { admin.clone() } else { None },
            text_channels: if main {
                text_names.clone()
            } else {
                vec!["general-chat".to_owned(), "random".to_owned()]
            },
            voice_channels: if main {
                voice_channels + u32::from(party_channel.is_some())
            } else {
                1
            },
            members: std::iter::once(space_owner).chain(members).collect(),
            newcomers: if main {
                newcomer_ids.clone()
            } else {
                Vec::new()
            },
        });
    }

    // Moderation windows: timeouts of regulars and slow mode on `help`.
    let main_space = busy_spaces[0].clone();
    let help = u32::try_from(
        text_names
            .iter()
            .position(|name| name == "help")
            .unwrap_or(0),
    )
    .unwrap_or(0);
    let mut blocked: BTreeMap<String, Vec<(u64, u64)>> = BTreeMap::new();
    let mut slow = Vec::new();
    let moderators: Vec<String> = std::iter::once(owner.clone())
        .chain(mods.iter().cloned())
        .collect();
    if let Some(admin) = &admin {
        events.push(BusyEvent {
            at_ms: 20_000,
            device: first_device(&owner),
            kind: BusyKind::AppointAdmin {
                space: "bs1".to_owned(),
                target: admin.clone(),
            },
        });
    }
    for index in 0..busy.slow_modes {
        let from = rng.range(window(0.15), window(0.75));
        let to = (from + rng.range(180_000, 420_000)).min(window(0.9));
        let actor = first_device(&moderators[(index as usize) % moderators.len()]);
        events.push(BusyEvent {
            at_ms: from,
            device: actor.clone(),
            kind: BusyKind::SlowMode {
                space: "bs1".to_owned(),
                channel: help,
                seconds: busy.slow_mode_s,
            },
        });
        events.push(BusyEvent {
            at_ms: to,
            device: actor,
            kind: BusyKind::SlowMode {
                space: "bs1".to_owned(),
                channel: help,
                seconds: 0,
            },
        });
        slow.push(Slow {
            channel: help,
            from,
            to,
            seconds: busy.slow_mode_s,
        });
    }
    let timeout_targets: Vec<String> = regular_ids
        .iter()
        .filter(|account| !moderators.contains(account))
        .filter(|account| personality[*account] == Personality::Chatty)
        .cloned()
        .collect();
    for index in 0..busy.timeouts as usize {
        let Some(target) = rng.pick(&timeout_targets).cloned() else {
            break;
        };
        let at = rng.range(window(0.2), window(0.8));
        // The product's timeout presets: a minute or five.
        let ms = if rng.chance(0.7) { 60_000 } else { 300_000 };
        events.push(BusyEvent {
            at_ms: at,
            device: first_device(&owner),
            kind: BusyKind::Timeout {
                space: "bs1".to_owned(),
                target: target.clone(),
                ms,
            },
        });
        let _ = index;
        blocked
            .entry(target)
            .or_default()
            .push((at.saturating_sub(15_000), at + ms + 20_000));
    }

    // Conversations, judged by the end verification.
    let mut rng = Rng::stream(seed, "busy-messages");
    let start = window(0.01);
    let end = window(0.93);
    let mut messages: Vec<PlanSpaceMsg> = Vec::new();
    let hours = activity_ms as f64 / 3_600_000.0;
    for space in &busy_spaces {
        let main = space.id == "bs1";
        let mut windows: BTreeMap<String, Window> = BTreeMap::new();
        for account in &space.members {
            windows.insert(
                account.clone(),
                Window {
                    from: start,
                    to: end,
                    blocked: if main {
                        blocked.get(account).cloned().unwrap_or_default()
                    } else {
                        Vec::new()
                    },
                },
            );
        }
        for account in &space.newcomers {
            let (join, removal) = newcomer_times[account];
            windows.insert(
                account.clone(),
                Window {
                    from: join + 60_000,
                    to: removal.map_or(end, |(at, _)| at.saturating_sub(25_000)),
                    blocked: Vec::new(),
                },
            );
        }
        let channels: Vec<(u32, f64)> = space
            .text_channels
            .iter()
            .enumerate()
            .map(|(index, name)| {
                let share = match name.as_str() {
                    "general-chat" => 5.0,
                    "memes" => 2.0,
                    "help" => 1.5,
                    "watch-party" => 0.7,
                    _ => 1.2,
                };
                (u32::try_from(index).unwrap_or(0), share)
            })
            .collect();
        let target = busy.messages_per_hour * hours * if main { 0.75 } else { 0.25 };
        let conversation = ConversationSpace {
            id: &space.id,
            channels,
            windows,
            personality: personality.clone(),
            names: names.clone(),
            device_count: device_count.clone(),
            slow: if main { slow.clone() } else { Vec::new() },
        };
        let first = messages.len();
        messages.extend(conversations(
            &mut rng,
            busy,
            seed,
            &conversation,
            start,
            end,
            target,
            "bm",
            first,
        ));
    }
    // Re-key in order, so keys stay unique across the Spaces.
    let mut renamed: BTreeMap<String, String> = BTreeMap::new();
    for (index, message) in messages.iter_mut().enumerate() {
        let key = format!("bm{index:05}");
        renamed.insert(message.key.clone(), key.clone());
        let nonce_value = nonce::item_nonce(seed, &key);
        message.text = message.text.replace(&message.nonce, &nonce_value);
        for file in &mut message.files {
            file.name = file.name.replace(&message.nonce, &nonce_value);
        }
        if let Some(edit) = &mut message.edit {
            let edit_nonce = nonce::edit_nonce(seed, &key);
            edit.text = edit
                .text
                .replace(&message.nonce, &nonce_value)
                .replace(&edit.nonce, &edit_nonce);
            edit.nonce = edit_nonce;
        }
        message.nonce = nonce_value;
        message.key = key;
    }
    // Two Spaces may have used one key: replies name their own Space's message.
    for message in &mut messages {
        if let Some(parent) = &message.reply_to {
            message.reply_to = renamed.get(parent).cloned();
        }
    }
    let replies_ok: BTreeSet<String> = messages.iter().map(|m| m.key.clone()).collect();
    for message in &mut messages {
        if message
            .reply_to
            .as_ref()
            .is_some_and(|parent| !replies_ok.contains(parent))
        {
            message.reply_to = None;
        }
    }
    // Pins: the stormed messages, by the owner.
    for space in &mut plan_spaces {
        let mut stormed: Vec<&PlanSpaceMsg> = messages
            .iter()
            .filter(|message| message.space == space.id && message.delete_at_ms.is_none())
            .filter(|message| message.reactions.len() >= 5)
            .collect();
        stormed.sort_by_key(|message| std::cmp::Reverse(message.reactions.len()));
        for message in stormed.into_iter().take(busy.pins_per_space as usize) {
            space.pins.push(PlanPin {
                message: message.key.clone(),
                at_ms: (message.at_ms + 40_000).min(window(0.95)),
                device_pref: None,
            });
        }
    }
    let message_count = messages.len();
    plan.space_msgs.extend(messages);
    plan.space_msgs.sort_by_key(|message| message.at_ms);
    plan.spaces.extend(plan_spaces);

    // DMs between friends, in little back-and-forths.
    let mut rng = Rng::stream(seed, "busy-dms");
    let mut dm_count = 0;
    let dm_pairs: Vec<&(String, String)> = friend_pairs.iter().collect();
    for at in poisson(&mut rng, busy.dms_per_hour / 3.5, start, end) {
        let Some((a, b)) = rng
            .pick(&dm_pairs)
            .map(|pair| (pair.0.clone(), pair.1.clone()))
        else {
            break;
        };
        let mut t = at;
        for turn in 0..rng.range(2, 5) {
            let (from, to) = if turn % 2 == 0 { (&a, &b) } else { (&b, &a) };
            let key = format!("bd{dm_count:05}");
            let nonce_value = nonce::item_nonce(seed, &key);
            let text = format!("{} {}", chatter(&mut rng), nonce::item_marker(&nonce_value));
            let reactions = if rng.chance(0.2) {
                vec![PlanReaction {
                    by: to.clone(),
                    device_pref: 0,
                    emoji: (*rng.pick(&EMOJIS).unwrap_or(&"👍")).to_owned(),
                    at_ms: (t + rng.range(2_000, 20_000)).min(end),
                }]
            } else {
                Vec::new()
            };
            plan.dms.push(PlanDm {
                key,
                nonce: nonce_value,
                from: from.clone(),
                to: to.clone(),
                device_pref: 0,
                at_ms: t,
                text,
                files: Vec::new(),
                edit: None,
                delete_at_ms: None,
                delete_device_pref: None,
                reactions,
            });
            dm_count += 1;
            t += rng.range(3_000, 40_000);
            if t >= end {
                break;
            }
        }
    }
    plan.dms.sort_by_key(|dm| dm.at_ms);

    // The voice lounge, its talk, mutes, and streams.
    let mut rng = Rng::stream(seed, "busy-voice");
    let roster: Vec<String> = people
        .iter()
        .filter(|person| person.voice && main_space.members.contains(&person.account))
        .map(|person| first_device(&person.account))
        .collect();
    let voice_start = window(0.02);
    let voice_end = window(0.95);
    // Watch parties first: their crowd leaves the lounge for them.
    let (party_events, reserved) = match party_channel {
        Some(channel) => {
            let streamers: Vec<String> = people
                .iter()
                .filter(|person| person.personality == Personality::Streamer)
                .map(|person| first_device(&person.account))
                .collect();
            // The crowd: people who make calls first (they are free; the
            // operator's friends among them skip a call while in voice),
            // then the lounge's, keeping enough of the lounge for its minimum.
            let mut candidates: Vec<String> = people
                .iter()
                .filter(|person| person.caller)
                .filter(|person| main_space.members.contains(&person.account))
                .map(|person| first_device(&person.account))
                .collect();
            let lounge_free: Vec<String> = roster
                .iter()
                .filter(|device| !streamers.contains(device))
                .cloned()
                .collect();
            let spare = lounge_free.len().saturating_sub(busy.voice_min as usize);
            candidates.extend(lounge_free.into_iter().take(spare));
            parties(
                &mut rng,
                busy,
                &streamers,
                &candidates,
                channel,
                activity_ms,
            )
        }
        None => (Vec::new(), Vec::new()),
    };
    events.extend(party_events);
    let stays = lounge(
        &mut rng,
        busy,
        "bs1",
        &roster,
        voice_channels,
        voice_start,
        voice_end,
        &reserved,
    );
    let mut muted: Vec<(String, u64, u64)> = Vec::new();
    for (index, stay) in stays.iter().enumerate() {
        // A stay continues the previous one when the device hopped.
        let hopped = stays[..index]
            .iter()
            .any(|other| other.device == stay.device && other.to_ms == stay.from_ms);
        events.push(BusyEvent {
            at_ms: stay.from_ms,
            device: stay.device.clone(),
            kind: BusyKind::VoiceJoin {
                space: stay.space.clone(),
                channel: stay.channel,
            },
        });
        let continues = stays
            .iter()
            .any(|other| other.device == stay.device && other.from_ms == stay.to_ms);
        if !continues {
            events.push(BusyEvent {
                at_ms: stay.to_ms,
                device: stay.device.clone(),
                kind: BusyKind::VoiceLeave,
            });
        }
        let _ = hopped;
        let length = stay.to_ms.saturating_sub(stay.from_ms);
        if length > 60_000 && rng.chance(busy.mute_share) {
            let from = stay.from_ms + rng.range(10_000, length / 2);
            let to = (from + rng.range(20_000, 90_000)).min(stay.to_ms.saturating_sub(2_000));
            let deafened = rng.chance(busy.deafen_share);
            events.push(BusyEvent {
                at_ms: from,
                device: stay.device.clone(),
                kind: BusyKind::VoiceFlags {
                    muted: true,
                    deafened,
                },
            });
            events.push(BusyEvent {
                at_ms: to,
                device: stay.device.clone(),
                kind: BusyKind::VoiceFlags {
                    muted: false,
                    deafened: false,
                },
            });
            muted.push((stay.device.clone(), from, to));
        }
    }
    let weight_of = |device: &str| {
        let account = device.split('-').next().unwrap_or_default();
        personality
            .get(account)
            .map_or(1.0, |personality| personality.talk_weight().max(0.5))
    };
    events.extend(spurts(
        &mut rng,
        &stays,
        &muted,
        &weight_of,
        voice_channels,
        voice_start,
        voice_end,
    ));
    // Streams: a streamer in the lounge goes live in its channel; viewers
    // there watch. Streamers and viewers stay put meanwhile (their stays
    // already cover the window), so a stream starts only where one covers.
    let mut t = voice_start + 60_000;
    let mut stream_index = 0;
    let streamer_devices: Vec<String> = people
        .iter()
        .filter(|person| person.voice && person.personality == Personality::Streamer)
        .map(|person| first_device(&person.account))
        .collect();
    let mut busy_until: BTreeMap<String, u64> = BTreeMap::new();
    while t + busy.stream_min_s * 1_000 < voice_end {
        let length = rng.range(busy.stream_min_s, busy.stream_max_s) * 1_000;
        let concurrent = if rng.chance(busy.second_stream_prob) {
            2
        } else {
            1
        };
        let mut started = 0;
        for _ in 0..concurrent {
            let mut candidates: Vec<&VoiceStay> = stays
                .iter()
                .filter(|stay| stay.from_ms + 5_000 <= t && stay.to_ms >= t + 60_000)
                .filter(|stay| busy_until.get(&stay.device).is_none_or(|until| *until < t))
                .collect();
            candidates.sort_by_key(|stay| !streamer_devices.contains(&stay.device));
            let preferred: Vec<&VoiceStay> = candidates
                .iter()
                .filter(|stay| streamer_devices.contains(&stay.device))
                .copied()
                .collect();
            let pool = if preferred.is_empty() {
                candidates
            } else {
                preferred
            };
            let Some(stay) = rng.pick(&pool).copied() else {
                continue;
            };
            let stop = (t + length).min(stay.to_ms.saturating_sub(3_000));
            if stop < t + 45_000 {
                continue;
            }
            busy_until.insert(stay.device.clone(), stop + 5_000);
            events.push(BusyEvent {
                at_ms: t,
                device: stay.device.clone(),
                kind: BusyKind::StreamStart {
                    space: stay.space.clone(),
                    channel: stay.channel,
                    upload_kbps: 0,
                },
            });
            events.push(BusyEvent {
                at_ms: stop,
                device: stay.device.clone(),
                kind: BusyKind::StreamStop,
            });
            let viewers: Vec<&VoiceStay> = stays
                .iter()
                .filter(|other| {
                    other.channel == stay.channel
                        && other.device != stay.device
                        && other.from_ms + 5_000 <= t + 10_000
                        && other.to_ms >= t + 40_000
                        && busy_until.get(&other.device).is_none_or(|until| *until < t)
                })
                .collect();
            let wanted = rng.range(u64::from(busy.viewers_min), u64::from(busy.viewers_max));
            let mut chosen = viewers;
            rng.shuffle(&mut chosen);
            for viewer in chosen.into_iter().take(wanted as usize) {
                let from = t + rng.range(8_000, 20_000);
                let until = stop.min(viewer.to_ms).saturating_sub(3_000);
                if until < from + 20_000 {
                    continue;
                }
                busy_until.insert(viewer.device.clone(), until + 2_000);
                events.push(BusyEvent {
                    at_ms: from,
                    device: viewer.device.clone(),
                    kind: BusyKind::Watch {
                        streamer: stay.device.clone(),
                    },
                });
                events.push(BusyEvent {
                    at_ms: until,
                    device: viewer.device.clone(),
                    kind: BusyKind::Unwatch,
                });
            }
            started += 1;
            stream_index += 1;
        }
        t += if started > 0 { length } else { 20_000 }
            + rng.range(busy.stream_gap_min_s, busy.stream_gap_max_s) * 1_000;
    }
    let _ = stream_index;

    // Extras.
    let mut rng = Rng::stream(seed, "busy-extras");
    let extras_start = window(0.03);
    let extras_end = window(0.92);
    let main_members: Vec<(String, f64)> = main_space
        .members
        .iter()
        .map(|account| (account.clone(), personality[account].talk_weight()))
        .collect();
    // Extra Space writes obey the same moderation windows as chat.
    let can_post = |account: &str, at: u64| {
        blocked
            .get(account)
            .is_none_or(|windows| !windows.iter().any(|(from, to)| (*from..=*to).contains(&at)))
    };
    let writer = |rng: &mut Rng, at| {
        let eligible: Vec<_> = main_members
            .iter()
            .filter(|(account, _)| can_post(account, at))
            .map(|(account, weight)| (account, *weight))
            .collect();
        weighted(rng, &eligible).copied().cloned()
    };
    let any_device = |rng: &mut Rng, account: &str| {
        let count = device_count[account];
        format!("{account}-d{}", 1 + rng.below(u64::from(count)))
    };
    // Setup: previews on everywhere, the forum, the Yapp.
    for person in &people {
        for device in &person.devices {
            events.push(BusyEvent {
                at_ms: 0,
                device: device.clone(),
                kind: BusyKind::EnableLinkPreviews,
            });
        }
    }
    events.push(BusyEvent {
        at_ms: 1_000,
        device: first_device(&owner),
        kind: BusyKind::ForumSetup {
            space: "bs1".to_owned(),
        },
    });
    let watch_party = u32::try_from(
        text_names
            .iter()
            .position(|name| name == "watch-party")
            .unwrap_or(0),
    )
    .unwrap_or(0);
    events.push(BusyEvent {
        at_ms: window(0.04),
        device: first_device(&owner),
        kind: BusyKind::YappPost {
            space: "bs1".to_owned(),
            channel: watch_party,
        },
    });
    for (index, at) in poisson(
        &mut rng,
        busy.yapp_controls_per_hour,
        window(0.06),
        extras_end,
    )
    .into_iter()
    .enumerate()
    {
        if let Some(account) = writer(&mut rng, at) {
            events.push(BusyEvent {
                at_ms: at,
                device: first_device(&account),
                kind: BusyKind::YappControl {
                    space: "bs1".to_owned(),
                    position: index as u64 * 37,
                },
            });
        }
    }
    let checkers: Vec<String> = main_space
        .members
        .iter()
        .take(4)
        .map(|account| first_device(account))
        .collect();
    events.push(BusyEvent {
        at_ms: window(0.94),
        device: first_device(&owner),
        kind: BusyKind::YappCheck {
            space: "bs1".to_owned(),
            others: checkers[1..].to_vec(),
        },
    });
    // Threads in the forum.
    for (index, at) in poisson(&mut rng, busy.threads_per_hour, window(0.05), extras_end)
        .into_iter()
        .enumerate()
    {
        let Some(author) = writer(&mut rng, at) else {
            continue;
        };
        let tag = format!("th{index:03}");
        events.push(BusyEvent {
            at_ms: at,
            device: any_device(&mut rng, &author),
            kind: BusyKind::ThreadStart {
                space: "bs1".to_owned(),
                tag: tag.clone(),
                title: format!("{} #{index}", chatter(&mut rng)),
                text: chatter(&mut rng).to_owned(),
            },
        });
        let mut reply_at = at + rng.range(15_000, 60_000);
        for _ in 0..rng.range(2, 8) {
            if reply_at >= extras_end {
                break;
            }
            if let Some(replier) = writer(&mut rng, reply_at) {
                events.push(BusyEvent {
                    at_ms: reply_at,
                    device: first_device(&replier),
                    kind: BusyKind::ThreadReply {
                        space: "bs1".to_owned(),
                        tag: tag.clone(),
                        text: chatter(&mut rng).to_owned(),
                    },
                });
            }
            reply_at += rng.range(5_000, 90_000);
        }
    }
    // Polls with many voters.
    let voters: Vec<String> = main_space.members.clone();
    for (index, at) in poisson(&mut rng, busy.polls_per_hour, window(0.05), window(0.85))
        .into_iter()
        .enumerate()
    {
        let author = moderators[rng.index(moderators.len())].clone();
        let tag = format!("po{index:03}");
        let options: Vec<String> = ["tonight", "tomorrow", "weekend", "never"]
            [..rng.range(2, 4) as usize]
            .iter()
            .map(|option| (*option).to_owned())
            .collect();
        let channel = u32::try_from(rng.index(text_names.len())).unwrap_or(0);
        events.push(BusyEvent {
            at_ms: at,
            device: first_device(&author),
            kind: BusyKind::PollCreate {
                space: "bs1".to_owned(),
                channel,
                tag: tag.clone(),
                question: format!("When should we do the next event? (poll {index})"),
                options: options.clone(),
            },
        });
        let share = 0.5 + rng.unit() * 0.4;
        for voter in &voters {
            if !rng.chance(share * personality[voter].react_weight().min(1.5) / 1.5) {
                continue;
            }
            let choices = 1_u64 << rng.below(options.len() as u64);
            let vote_at = at + rng.range(10_000, 180_000);
            if !can_post(voter, vote_at) {
                continue;
            }
            events.push(BusyEvent {
                at_ms: vote_at,
                device: first_device(voter),
                kind: BusyKind::PollVote {
                    space: "bs1".to_owned(),
                    tag: tag.clone(),
                    choices,
                },
            });
        }
        let end_at = at + rng.range(240_000, 480_000);
        if end_at < extras_end {
            events.push(BusyEvent {
                at_ms: end_at,
                device: first_device(&author),
                kind: BusyKind::PollEnd {
                    space: "bs1".to_owned(),
                    tag,
                },
            });
        }
    }
    // Channels and categories the mods make, rename and archive.
    // Only the owner and the admin manage channels: the busy mod role has no
    // `manage_channels` (2026-12-05 busy run: mods got `ChannelCreatePermissionDenied`).
    let channel_makers: Vec<String> = std::iter::once(owner.clone())
        .chain(admin.iter().cloned())
        .collect();
    let mut created: Vec<String> = Vec::new();
    for index in 0..busy.channel_creates {
        let at = rng.range(window(0.1), window(0.7));
        let tag = format!("ch{index}");
        let actor = first_device(&channel_makers[index as usize % channel_makers.len()]);
        events.push(BusyEvent {
            at_ms: at,
            device: actor.clone(),
            kind: BusyKind::CreateChannel {
                space: "bs1".to_owned(),
                tag: tag.clone(),
                name: format!("event-{index}"),
            },
        });
        if index % 2 == 0 {
            events.push(BusyEvent {
                at_ms: (at + rng.range(120_000, 400_000)).min(extras_end),
                device: actor,
                kind: BusyKind::RenameChannel {
                    space: "bs1".to_owned(),
                    tag: tag.clone(),
                    name: format!("event-{index}-archive"),
                },
            });
        }
        created.push(tag);
    }
    for index in 0..busy.category_creates {
        let at = rng.range(window(0.1), window(0.6));
        let tag = format!("cat{index}");
        let actor = first_device(&owner);
        events.push(BusyEvent {
            at_ms: at,
            device: actor.clone(),
            kind: BusyKind::CreateCategory {
                space: "bs1".to_owned(),
                tag: tag.clone(),
                name: format!("Season {}", index + 1),
            },
        });
        events.push(BusyEvent {
            at_ms: (at + rng.range(60_000, 240_000)).min(extras_end),
            device: actor.clone(),
            kind: BusyKind::RenameCategory {
                space: "bs1".to_owned(),
                tag: tag.clone(),
                name: format!("Season {} (old)", index + 1),
            },
        });
        events.push(BusyEvent {
            at_ms: (at + rng.range(300_000, 500_000)).min(window(0.93)),
            device: actor,
            kind: BusyKind::ArchiveCategory {
                space: "bs1".to_owned(),
                tag,
            },
        });
    }
    // Stickers and link previews, in random channels (created ones too,
    // once they exist).
    let channel_for = |rng: &mut Rng, at: u64, created: &[String], events: &[BusyEvent]| {
        let made: Vec<String> = created
            .iter()
            .filter(|tag| {
                events.iter().any(|event| {
                    event.at_ms + 60_000 < at
                        && matches!(&event.kind, BusyKind::CreateChannel { tag: made, .. } if made == *tag)
                })
            })
            .map(|tag| format!("c:{tag}"))
            .collect();
        if !made.is_empty() && rng.chance(0.25) {
            rng.pick(&made).cloned().unwrap_or_else(|| text_channel(0))
        } else {
            text_channel(u32::try_from(rng.index(text_names.len())).unwrap_or(0))
        }
    };
    for at in poisson(&mut rng, busy.stickers_per_hour, extras_start, extras_end) {
        if let Some(author) = writer(&mut rng, at) {
            let channel = channel_for(&mut rng, at, &created, &events);
            events.push(BusyEvent {
                at_ms: at,
                device: first_device(&author),
                kind: BusyKind::Sticker {
                    space: "bs1".to_owned(),
                    channel,
                },
            });
        }
    }
    for at in poisson(&mut rng, busy.links_per_hour, extras_start, extras_end) {
        if let Some(author) = writer(&mut rng, at) {
            let channel = channel_for(&mut rng, at, &created, &events);
            let url = rng.pick(&LINKS).copied().unwrap_or(LINKS[0]);
            events.push(BusyEvent {
                at_ms: at,
                device: first_device(&author),
                kind: BusyKind::LinkPost {
                    space: "bs1".to_owned(),
                    channel,
                    text: format!("check this out {url}"),
                },
            });
        }
    }
    // Newcomers: one posts spam a mod deletes; each leaves its own way.
    for (index, (account, (join, removal))) in newcomer_times.iter().enumerate() {
        if index % 2 == 0 {
            let at = join + rng.range(70_000, 110_000);
            let tag = format!("sp{index}");
            let moderator = mods
                .get(index % mods.len().max(1))
                .unwrap_or(&owner)
                .clone();
            events.push(BusyEvent {
                at_ms: at,
                device: first_device(account),
                kind: BusyKind::SpamPost {
                    space: "bs1".to_owned(),
                    channel: 0,
                    tag: tag.clone(),
                },
            });
            events.push(BusyEvent {
                at_ms: at + rng.range(8_000, 30_000),
                device: first_device(&moderator),
                kind: BusyKind::ModDelete {
                    space: "bs1".to_owned(),
                    tag,
                },
            });
        }
        if let Some((at, how)) = removal {
            let actor = match *how {
                "kick" => mods
                    .get(index % mods.len().max(1))
                    .unwrap_or(&owner)
                    .clone(),
                "ban" => owner.clone(),
                _ => account.clone(),
            };
            events.push(BusyEvent {
                at_ms: *at,
                device: first_device(&actor),
                kind: BusyKind::Remove {
                    space: "bs1".to_owned(),
                    target: account.clone(),
                    how: (*how).to_owned(),
                },
            });
        }
    }
    // DM calls between friends who are not in the lounge.
    let callers: Vec<String> = people
        .iter()
        .filter(|person| person.caller && !person.owner_hook)
        .map(|person| person.account.clone())
        .collect();
    let mut call_busy: BTreeMap<String, u64> = BTreeMap::new();
    for at in poisson(&mut rng, busy.dm_calls_per_hour, window(0.05), window(0.88)) {
        let Some(caller) = rng.pick(&callers).cloned() else {
            break;
        };
        let callees: Vec<String> = friends_of(&caller)
            .into_iter()
            .filter(|friend| callers.contains(friend))
            .collect();
        let Some(callee) = rng.pick(&callees).cloned() else {
            continue;
        };
        let talk_ms = rng.range(30_000, 120_000);
        let in_party = |account: &str| {
            let device = first_device(account);
            reserved
                .iter()
                .any(|(other, a, b)| *other == device && at <= *b && at + talk_ms + 30_000 >= *a)
        };
        if call_busy.get(&caller).is_some_and(|until| *until > at)
            || call_busy.get(&callee).is_some_and(|until| *until > at)
            || in_party(&caller)
            || in_party(&callee)
        {
            continue;
        }
        call_busy.insert(caller.clone(), at + talk_ms + 30_000);
        call_busy.insert(callee.clone(), at + talk_ms + 30_000);
        events.push(BusyEvent {
            at_ms: at,
            device: first_device(&caller),
            kind: BusyKind::DmCall {
                callee: first_device(&callee),
                talk_ms,
            },
        });
    }
    // Group chats among friends.
    let group_count = (activity_ms / 1_200_000).clamp(1, 4);
    let group_owners: Vec<String> = regular_ids
        .iter()
        .filter(|account| friends_of(account).len() >= 2)
        .cloned()
        .collect();
    for index in 0..group_count {
        let Some(group_owner) = rng.pick(&group_owners).cloned() else {
            break;
        };
        let tag = format!("gr{index}");
        let members = friends_of(&group_owner);
        let at = rng.range(window(0.04), window(0.4));
        events.push(BusyEvent {
            at_ms: at,
            device: first_device(&group_owner),
            kind: BusyKind::GroupCreate {
                tag: tag.clone(),
                name: format!("squad {}", index + 1),
                members: members.clone(),
            },
        });
        let talkers: Vec<String> = std::iter::once(group_owner.clone())
            .chain(members)
            .collect();
        let per_group = busy.group_messages_per_hour / group_count as f64;
        for message_at in poisson(&mut rng, per_group, at + 30_000, extras_end) {
            if let Some(author) = rng.pick(&talkers).cloned() {
                events.push(BusyEvent {
                    at_ms: message_at,
                    device: first_device(&author),
                    kind: BusyKind::GroupMessage {
                        tag: tag.clone(),
                        text: chatter(&mut rng).to_owned(),
                    },
                });
            }
        }
    }
    // Invites shared in DMs.
    for at in poisson(&mut rng, busy.invites_per_hour, window(0.05), extras_end) {
        let from = moderators[rng.index(moderators.len())].clone();
        let friends = friends_of(&from);
        if let Some(to) = rng.pick(&friends).cloned() {
            let space = if busy_spaces.len() > 1 && rng.chance(0.5) {
                "bs2"
            } else {
                "bs1"
            };
            events.push(BusyEvent {
                at_ms: at,
                device: first_device(&from),
                kind: BusyKind::ShareInvite {
                    space: space.to_owned(),
                    to,
                },
            });
        }
    }
    // Owner hooks: they run only with --friend-code (the run decides).
    let mut at = window(0.05);
    let mut slot = 0;
    while at < extras_end {
        events.push(BusyEvent {
            at_ms: at,
            device: String::new(),
            kind: BusyKind::OwnerDm {
                slot,
                text: format!(
                    "hey! the Busy Lounge is packed right now, come say hi ({})",
                    chatter(&mut rng)
                ),
            },
        });
        slot = (slot + 1) % 3;
        at += busy.owner_dm_every_s.max(30) * 1_000;
    }
    let mut at = window(0.12);
    while at < extras_end {
        events.push(BusyEvent {
            at_ms: at,
            device: String::new(),
            kind: BusyKind::OwnerCall {
                slot,
                ring_ms: 30_000,
            },
        });
        slot = (slot + 1) % 3;
        at += busy.owner_call_every_s.max(60) * 1_000;
    }
    // The census.
    let mut at = window(0.02) + 30_000;
    while at < window(0.97) {
        for space in &busy_spaces {
            events.push(BusyEvent {
                at_ms: at,
                device: String::new(),
                kind: BusyKind::Census {
                    space: space.id.clone(),
                },
            });
        }
        at += busy.census_every_s.max(10) * 1_000;
    }
    events.sort_by(|a, b| a.at_ms.cmp(&b.at_ms).then_with(|| a.device.cmp(&b.device)));

    BusyPlan {
        profile: busy.profile.clone(),
        activity_ms,
        people,
        spaces: busy_spaces,
        stays,
        events,
        messages: message_count,
        dms: dm_count,
    }
}

/// Host pins for the busy devices over `hosts` (`--hosts`): person by
/// person round the machines, an account's second device on the next one,
/// so every Space, voice channel, stream and DM mixes machines.
#[must_use]
pub fn spread_hosts(people: &[BusyPerson], hosts: &[String]) -> BTreeMap<String, String> {
    let mut pins = BTreeMap::new();
    if hosts.is_empty() {
        return pins;
    }
    for (index, person) in people.iter().enumerate() {
        for (offset, device) in person.devices.iter().enumerate() {
            pins.insert(
                device.clone(),
                hosts[(index + offset) % hosts.len()].clone(),
            );
        }
    }
    pins
}

#[cfg(test)]
mod tests {
    use super::*;

    fn busy_plan(duration_s: u64, seed: u64) -> (Plan, BusyPlan) {
        let mut config = Config::busy(duration_s);
        config.seed = seed;
        let mut plan = crate::orch::plan::generate(&config);
        let busy = extend_plan(&config, &mut plan);
        (plan, busy)
    }

    #[test]
    fn the_same_seed_gives_the_same_plan() {
        let (plan_a, busy_a) = busy_plan(600, 7);
        let (plan_b, busy_b) = busy_plan(600, 7);
        assert_eq!(busy_a.events, busy_b.events);
        assert_eq!(plan_a.space_msgs.len(), plan_b.space_msgs.len());
        let (_, busy_c) = busy_plan(600, 8);
        assert_ne!(busy_a.events, busy_c.events);
    }

    #[test]
    fn the_crowd_is_big_and_has_personalities() {
        let (plan, busy) = busy_plan(7_200, 3);
        let main = &plan.spaces.iter().find(|space| space.id == "bs1").unwrap();
        let members = 1 + main.members.len();
        assert!((25..=40).contains(&members), "{members} members");
        assert!(plan.devices.len() > plan.accounts.len());
        for kind in [
            Personality::Lurker,
            Personality::Chatty,
            Personality::Mod,
            Personality::Streamer,
            Personality::Newcomer,
        ] {
            assert!(
                busy.people.iter().any(|person| person.personality == kind),
                "{kind:?}"
            );
        }
        assert_eq!(busy.owner_hooks().len(), 3);
        // Owner hooks and callers are never in the lounge.
        assert!(
            busy.people
                .iter()
                .all(|person| !(person.voice && (person.caller || person.owner_hook)))
        );
    }

    #[test]
    fn conversations_come_in_bursts_with_replies_and_storms() {
        let (plan, _) = busy_plan(7_200, 5);
        let messages: Vec<&PlanSpaceMsg> = plan
            .space_msgs
            .iter()
            .filter(|message| is_busy_account(&message.author))
            .collect();
        assert!(messages.len() > 800, "{} messages", messages.len());
        let gaps: Vec<u64> = messages
            .windows(2)
            .filter(|pair| pair[0].space == pair[1].space && pair[0].channel == pair[1].channel)
            .map(|pair| pair[1].at_ms - pair[0].at_ms)
            .collect();
        // Bursts: many gaps of seconds; quiet: some of a minute or more.
        assert!(gaps.iter().filter(|gap| **gap <= 10_000).count() * 3 > gaps.len());
        assert!(gaps.iter().any(|gap| *gap >= 60_000));
        assert!(messages.iter().any(|message| message.reply_to.is_some()));
        assert!(messages.iter().any(|message| !message.mentions.is_empty()));
        assert!(messages.iter().any(|message| message.typing_ms > 0));
        assert!(messages.iter().any(|message| message.reactions.len() >= 8));
        assert!(messages.iter().any(|message| {
            message
                .files
                .iter()
                .any(|file| file.kind.as_deref() == Some("jpg"))
        }));
        // Every key is unique and every reply names an earlier message.
        let keys: BTreeSet<&String> = messages.iter().map(|message| &message.key).collect();
        assert_eq!(keys.len(), messages.len());
        for message in &messages {
            if let Some(parent) = &message.reply_to {
                let parent = messages.iter().find(|other| other.key == *parent).unwrap();
                assert!(parent.at_ms < message.at_ms);
                assert_eq!(parent.space, message.space);
                assert_eq!(parent.channel, message.channel);
            }
            assert!(message.text.contains(&nonce::item_marker(&message.nonce)));
            for account in &message.mentions {
                let name = &plan
                    .accounts
                    .iter()
                    .find(|a| a.id == *account)
                    .unwrap()
                    .display_name;
                assert!(message.text.contains(&format!("@{name}")));
            }
        }
    }

    #[test]
    fn smoke_timeout_excludes_yapp_and_forum_writers_and_voters() {
        let (_, busy) = busy_plan(300, 32);
        assert!(
            busy.events
                .iter()
                .any(|e| matches!(e.kind, BusyKind::Timeout { .. }))
        );
        for timeout in &busy.events {
            let BusyKind::Timeout { target, ms, .. } = &timeout.kind else {
                continue;
            };
            for event in &busy.events {
                if matches!(
                    event.kind,
                    BusyKind::YappControl { .. }
                        | BusyKind::ThreadStart { .. }
                        | BusyKind::ThreadReply { .. }
                        | BusyKind::Sticker { .. }
                        | BusyKind::LinkPost { .. }
                        | BusyKind::PollVote { .. }
                ) && (timeout.at_ms..=timeout.at_ms + ms).contains(&event.at_ms)
                {
                    assert_ne!(
                        event.device.split('-').next(),
                        Some(target.as_str()),
                        "{event:?}"
                    );
                }
            }
        }
    }

    #[test]
    fn nobody_posts_while_timed_out_or_outside_membership() {
        let (plan, busy) = busy_plan(7_200, 11);
        for event in &busy.events {
            if let BusyKind::Timeout { target, ms, .. } = &event.kind {
                assert!(
                    !plan
                        .space_msgs
                        .iter()
                        .any(|message| message.author == *target
                            && message.space == "bs1"
                            && message.at_ms >= event.at_ms
                            && message.at_ms <= event.at_ms + ms)
                );
            }
            if let BusyKind::Remove { target, .. } = &event.kind {
                assert!(
                    !plan
                        .space_msgs
                        .iter()
                        .any(|message| message.author == *target
                            && message.at_ms >= event.at_ms.saturating_sub(20_000))
                );
            }
        }
        let main = plan.spaces.iter().find(|space| space.id == "bs1").unwrap();
        for member in main.members.iter().filter(|member| member.at_ms.is_some()) {
            let joined = member.at_ms.unwrap();
            assert!(
                !plan
                    .space_msgs
                    .iter()
                    .any(|message| message.author == member.account
                        && message.at_ms < joined + 45_000)
            );
        }
    }

    #[test]
    fn the_lounge_stays_full_and_people_move() {
        let (_, busy) = busy_plan(7_200, 2);
        let config = Config::busy(7_200).busy;
        let mut low = 0;
        let mut samples = 0;
        let mut t = busy.activity_ms / 10;
        while t < busy.activity_ms * 9 / 10 {
            let here = busy
                .stays
                .iter()
                .filter(|stay| stay.from_ms <= t && stay.to_ms > t)
                .count();
            assert!(here <= config.voice_max as usize, "{here} at {t}");
            if here < config.voice_min as usize {
                low += 1;
            }
            samples += 1;
            t += 10_000;
        }
        assert!(
            low * 20 < samples,
            "{low}/{samples} samples under the minimum"
        );
        // People hop between channels, and nobody is in two at once.
        let channels: BTreeSet<u32> = busy.stays.iter().map(|stay| stay.channel).collect();
        assert!(channels.len() >= 2);
        for a in &busy.stays {
            for b in &busy.stays {
                if a != b && a.device == b.device {
                    assert!(a.to_ms <= b.from_ms || b.to_ms <= a.from_ms);
                }
            }
        }
        // Talk turns: someone speaks, and a speaker is in voice meanwhile.
        let speaks: Vec<&BusyEvent> = busy
            .events
            .iter()
            .filter(|event| matches!(event.kind, BusyKind::Speak { on: true }))
            .collect();
        assert!(speaks.len() > 500);
        for event in speaks {
            assert!(stay_covering(&busy.stays, &event.device, event.at_ms, event.at_ms).is_some());
        }
    }

    #[test]
    fn streams_rotate_and_viewers_share_the_streamers_channel() {
        let (_, busy) = busy_plan(7_200, 4);
        let starts: Vec<&BusyEvent> = busy
            .events
            .iter()
            .filter(|event| matches!(event.kind, BusyKind::StreamStart { .. }))
            .collect();
        assert!(starts.len() >= 3, "{} streams", starts.len());
        let streamers: BTreeSet<&String> = starts.iter().map(|event| &event.device).collect();
        assert!(streamers.len() >= 2, "streamers rotate");
        for event in &busy.events {
            if let BusyKind::Watch { streamer } = &event.kind {
                // Watch parties have their own channel, outside the lounge.
                if stay_covering(&busy.stays, streamer, event.at_ms, event.at_ms).is_none() {
                    continue;
                }
                let streamer_stay =
                    stay_covering(&busy.stays, streamer, event.at_ms, event.at_ms).unwrap();
                let viewer_stay =
                    stay_covering(&busy.stays, &event.device, event.at_ms, event.at_ms).unwrap();
                assert_eq!(streamer_stay.channel, viewer_stay.channel);
            }
        }
    }

    #[test]
    fn a_watch_party_gathers_a_crowd_that_comes_and_goes() {
        for duration in [600, 7_200] {
            let (_, busy) = busy_plan(duration, 12);
            let config = Config::busy(duration).busy;
            let party_channel = 1 + config.voice_channels.len() as u32;
            let starts: Vec<&BusyEvent> = busy
                .events
                .iter()
                .filter(|event| {
                    matches!(event.kind, BusyKind::StreamStart { channel, upload_kbps, .. }
                        if channel == party_channel && upload_kbps > 0)
                })
                .collect();
            assert_eq!(starts.len() as u32, config.parties, "{duration}");
            for start in starts {
                let streamer = &start.device;
                let watches: Vec<&BusyEvent> = busy
                    .events
                    .iter()
                    .filter(|event| {
                        matches!(&event.kind, BusyKind::Watch { streamer: of } if of == streamer)
                    })
                    .filter(|event| event.at_ms > start.at_ms)
                    .collect();
                assert!(
                    watches.len() >= 10 && watches.len() <= 20,
                    "{} watchers",
                    watches.len()
                );
                // Some come late and some leave early.
                let first = watches.iter().map(|event| event.at_ms).min().unwrap();
                assert!(watches.iter().any(|event| event.at_ms > first + 60_000));
                let viewers: BTreeSet<&String> =
                    watches.iter().map(|event| &event.device).collect();
                let early = busy
                    .events
                    .iter()
                    .filter(|event| {
                        matches!(event.kind, BusyKind::VoiceLeave)
                            && viewers.contains(&event.device)
                    })
                    .map(|event| event.at_ms)
                    .collect::<BTreeSet<_>>();
                assert!(early.len() >= 2, "viewers leave at different times");
                // Nobody in the crowd is in the lounge meanwhile.
                for viewer in &viewers {
                    assert!(!busy.stays.iter().any(|stay| stay.device == **viewer
                        && stay.from_ms < start.at_ms + 60_000
                        && stay.to_ms > start.at_ms + 60_000));
                }
            }
            let counts = busy.counts();
            assert!(counts["party_relay_leave"] >= 1);
            assert!(counts["party_tree"] >= 5);
            assert!(counts.get("impair").copied().unwrap_or(0) >= 2);
        }
    }

    #[test]
    fn every_room_mixes_the_machines() {
        let (_, busy) = busy_plan(7_200, 6);
        let hosts = ["pc", "linux", "mac"].map(str::to_owned).to_vec();
        let pins = spread_hosts(&busy.people, &hosts);
        for space in &busy.spaces {
            let machines: BTreeSet<&String> = space
                .members
                .iter()
                .map(|account| &pins[&format!("{account}-d1")])
                .collect();
            assert_eq!(machines.len(), 3, "{}", space.id);
        }
        let lounge: BTreeSet<&String> = busy.stays.iter().map(|stay| &pins[&stay.device]).collect();
        assert_eq!(lounge.len(), 3);
        // A second device sits on another machine than the first.
        for person in busy.people.iter().filter(|person| person.devices.len() > 1) {
            assert_ne!(pins[&person.devices[0]], pins[&person.devices[1]]);
        }
        // At a busy moment the lounge's main room holds people from more than one machine.
        let t = busy.activity_ms / 2;
        let here: BTreeSet<&String> = busy
            .stays
            .iter()
            .filter(|stay| stay.from_ms <= t && stay.to_ms > t)
            .map(|stay| &pins[&stay.device])
            .collect();
        assert!(here.len() >= 2);
    }

    #[test]
    fn the_smoke_profile_has_everything_in_ten_minutes() {
        let (plan, busy) = busy_plan(600, 9);
        let counts = busy.counts();
        for kind in [
            "voice_join",
            "speak",
            "stream_start",
            "watch",
            "thread_start",
            "poll_create",
            "poll_vote",
            "sticker",
            "link_post",
            "yapp_post",
            "create_channel",
            "create_category",
            "slow_mode",
            "timeout",
            "remove",
            "group_create",
            "census",
            "owner_dm",
        ] {
            assert!(
                counts.get(kind).copied().unwrap_or(0) > 0,
                "no {kind}: {counts:?}"
            );
        }
        assert!(busy.messages > 100, "{} messages", busy.messages);
        assert!(plan.dms.iter().any(|dm| is_busy_account(&dm.from)));
    }
}
