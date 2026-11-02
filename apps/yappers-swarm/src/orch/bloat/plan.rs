//! The bloat schedule (`bloat-plan.json`), from the seed and the
//! configuration alone: the people (the owner, members with one to three
//! devices, and a replacement account for every ban), the friend graph, the
//! one Space, and the hour's timeline -- channel bursts with every message's
//! author, text, reply, mentions and file, the follow-ups (edits, deletes,
//! reactions and their removal), the downloads, the DMs, the offline
//! periods, the flaky links and the bans. Times are offsets into the
//! activity window. It also writes the main [`Plan`] the executor's setup
//! runs (accounts, pairing, friends, the Space and its first members).
//!
//! An action is only planned for someone who is a member then (with a
//! margin around joins and bans) and on a device no offline period holds
//! down, so the run measures the app rather than the plan's mistakes.

use std::collections::{BTreeMap, BTreeSet};

use serde::Serialize;

use crate::{
    config::Config,
    files::kinds,
    nonce,
    orch::plan::{
        EMOJIS, Plan, PlanAccount, PlanDevice, PlanFriendship, PlanMember, PlanPerson, PlanSpace,
    },
    prng::Rng,
};

/// The plan's Space id.
pub const SPACE: &str = "s1";
/// A member is planned to act only this long after its join (link redeem,
/// first sync)...
const JOIN_MARGIN_MS: u64 = 120_000;
/// ...and not in the last this long before its ban.
const BAN_MARGIN_MS: u64 = 20_000;
/// An offline period counts from this long before its start until this long
/// after its end (restart and ready).
const DOWN_BEFORE_MS: u64 = 5_000;
const DOWN_AFTER_MS: u64 = 30_000;
/// Follow-ups come at least this long after their message.
const FOLLOWUP_MIN_MS: u64 = 15_000;
const FOLLOWUP_MAX_MS: u64 = 300_000;
/// The estimate's allowance for logs, events and dumps.
const OVERHEAD_BYTES: f64 = 3e9;

const NAMES: [&str; 24] = [
    "Ada", "Bora", "Cem", "Deniz", "Ece", "Fatma", "Gizem", "Hakan", "Irmak", "Jale", "Kaan",
    "Leyla", "Mert", "Nil", "Oya", "Pelin", "Rana", "Selin", "Tolga", "Umut", "Vera", "Yigit",
    "Zeynep", "Arda",
];

const FILLER: [&str; 24] = [
    "selam",
    "bugün",
    "toplantı",
    "dosya",
    "bakar mısın",
    "tamam",
    "olur",
    "sonra",
    "şimdi",
    "hello",
    "sync",
    "check",
    "this",
    "later",
    "photo",
    "güzel",
    "çok",
    "iyi",
    "ne zaman",
    "yarın",
    "ok",
    "thanks",
    "why",
    "maybe",
];

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BloatFile {
    pub name: String,
    pub kind: String,
    pub size: u64,
    pub seed: u64,
    /// Draws that place the size: below `large_share` it is a large file;
    /// the other places it log-uniform in its band.
    #[serde(skip)]
    band_draw: f64,
    #[serde(skip)]
    size_draw: f64,
    #[serde(skip)]
    forced_large: bool,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BloatMessage {
    pub key: String,
    pub nonce: String,
    pub at_ms: u64,
    pub channel: usize,
    pub author: String,
    /// The author's device that sends (by its index in the account).
    pub device: String,
    pub text: String,
    /// The item nonce this replies to.
    pub reply_to: Option<String>,
    /// The plan accounts mentioned.
    pub mentions: Vec<String>,
    pub file: Option<BloatFile>,
    /// Which burst of its channel it belongs to.
    pub burst: u32,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BloatFollowup {
    pub at_ms: u64,
    /// `edit`, `delete`, `react` or `unreact`.
    pub kind: String,
    pub message: String,
    pub channel: usize,
    pub by: String,
    pub device: String,
    pub emoji: Option<String>,
    pub text: Option<String>,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BloatDownload {
    pub at_ms: u64,
    pub message: String,
    pub channel: usize,
    pub file: String,
    pub size: u64,
    pub account: String,
    pub device: String,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BloatDm {
    pub key: String,
    pub nonce: String,
    pub at_ms: u64,
    pub from: String,
    pub device: String,
    pub to: String,
    pub text: String,
    pub files: Vec<BloatFile>,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BloatOffline {
    pub device: String,
    pub at_ms: u64,
    pub down_ms: u64,
    /// `kill` or `quit`.
    pub mode: String,
    /// `short`, `long` or `sibling`.
    pub class: String,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BloatFlaky {
    pub device: String,
    pub at_ms: u64,
    pub down_ms: u64,
    /// A relay outage and network restart instead of refused peers.
    pub rebind: bool,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BloatBan {
    pub index: u32,
    pub at_ms: u64,
    pub target: String,
    pub replacement: String,
    /// `link` (the owner's join link) or `invite` (a targeted invite).
    pub via: String,
}

#[derive(Clone, Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DiskEstimate {
    pub files: u64,
    pub large_files: u64,
    pub unique_attachment_bytes: u64,
    /// Every copy: the sender's and each downloader's.
    pub stored_attachment_bytes: u64,
    pub dm_file_bytes: u64,
    pub store_bytes: u64,
    pub total_bytes: u64,
    pub budget_bytes: u64,
    pub large_share: f64,
    pub file_max_bytes: u64,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BloatPlan {
    pub admin: String,
    pub admin_device: String,
    pub space: String,
    pub channels: usize,
    pub members: Vec<String>,
    pub multi_device: Vec<String>,
    pub replacements: Vec<String>,
    /// Devices sampled before every ban: the owner's and members never
    /// banned.
    pub sentinels: Vec<String>,
    pub relay_only: Vec<String>,
    pub messages: Vec<BloatMessage>,
    pub followups: Vec<BloatFollowup>,
    pub downloads: Vec<BloatDownload>,
    pub dms: Vec<BloatDm>,
    pub offline: Vec<BloatOffline>,
    pub flaky: Vec<BloatFlaky>,
    pub bans: Vec<BloatBan>,
    /// Friendships of the replacements, formed after their joins.
    pub late_friendships: Vec<PlanFriendship>,
    pub estimate: DiskEstimate,
    /// What the plan changed to fit the budget, and what it could not plan.
    pub notes: Vec<String>,
}

impl BloatPlan {
    /// The plan account of `device`.
    #[must_use]
    pub fn account_of(device: &str) -> &str {
        device.split('-').next().unwrap_or(device)
    }

    #[cfg(test)]
    #[must_use]
    pub fn message(&self, nonce: &str) -> Option<&BloatMessage> {
        self.messages.iter().find(|message| message.nonce == nonce)
    }
}

/// When each account is a member: from (its join) until (its ban), in ms of
/// the window.
#[derive(Default)]
struct Membership {
    spans: BTreeMap<String, (u64, Option<u64>)>,
    devices: BTreeMap<String, Vec<String>>,
    down: BTreeMap<String, Vec<(u64, u64)>>,
}

impl Membership {
    fn member_at(&self, account: &str, at: u64) -> bool {
        self.spans.get(account).is_some_and(|(from, until)| {
            // The first members joined before the window.
            let joined = if *from == 0 { 0 } else { from + JOIN_MARGIN_MS };
            at >= joined && until.is_none_or(|until| at + BAN_MARGIN_MS <= until)
        })
    }

    fn up(&self, device: &str, at: u64) -> bool {
        self.down.get(device).is_none_or(|spans| {
            spans
                .iter()
                .all(|(from, to)| at + DOWN_BEFORE_MS < *from || at > to + DOWN_AFTER_MS)
        })
    }

    fn free(&self, device: &str, from: u64, to: u64) -> bool {
        self.down.get(device).is_none_or(|spans| {
            spans.iter().all(|(start, end)| {
                to + DOWN_AFTER_MS + 30_000 < *start || from > end + DOWN_AFTER_MS + 30_000
            })
        })
    }

    /// The account's devices up at `at`.
    fn up_devices(&self, account: &str, at: u64) -> Vec<String> {
        self.devices
            .get(account)
            .into_iter()
            .flatten()
            .filter(|device| self.up(device, at))
            .cloned()
            .collect()
    }

    fn members_at(&self, at: u64) -> Vec<String> {
        self.spans
            .keys()
            .filter(|account| self.member_at(account, at))
            .cloned()
            .collect()
    }
}

#[allow(clippy::cast_precision_loss)]
fn exponential(rng: &mut Rng, mean_ms: f64) -> u64 {
    let draw = rng.unit().min(0.999_999);
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let value = (-mean_ms * (1.0 - draw).ln()) as u64;
    value.max(1)
}

#[allow(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    clippy::cast_precision_loss
)]
fn log_uniform(draw: f64, min: u64, max: u64) -> u64 {
    if max <= min {
        return min;
    }
    let ratio = max as f64 / min.max(1) as f64;
    ((min.max(1) as f64) * ratio.powf(draw))
        .round()
        .clamp(min as f64, max as f64) as u64
}

/// A message text of about `length` characters carrying `marker`.
fn text(rng: &mut Rng, marker: &str, length: u64) -> String {
    let mut out = marker.to_owned();
    let target = usize::try_from(length).unwrap_or(usize::MAX);
    while out.chars().count() < target {
        out.push(' ');
        out.push_str(FILLER[rng.index(FILLER.len())]);
    }
    let cut: String = out
        .chars()
        .take(target.max(marker.chars().count()))
        .collect();
    cut.trim_end().to_owned()
}

fn account_name(index: usize, id: &str) -> String {
    format!("{}-{id}", NAMES[index % NAMES.len()])
}

/// The population, the friends and the Space as the main plan's setup runs
/// them; answers the plan and the accounts by kind.
struct People {
    admin: String,
    members: Vec<String>,
    multi: Vec<String>,
    replacements: Vec<String>,
}

fn people(config: &Config, bans: usize, plan: &mut Plan) -> People {
    let bloat = &config.bloat;
    let add = |plan: &mut Plan, id: String, devices: u32, kind: &str| {
        let ids: Vec<String> = (1..=devices)
            .map(|index| format!("{id}-d{index}"))
            .collect();
        for (index, device) in ids.iter().enumerate() {
            plan.devices.push(PlanDevice {
                id: device.clone(),
                account: id.clone(),
                index: u32::try_from(index).unwrap_or(0),
                endpoint_mode: None,
            });
        }
        let person = format!("p-{id}");
        plan.accounts.push(PlanAccount {
            id: id.clone(),
            person: person.clone(),
            display_name: account_name(plan.accounts.len(), &id),
            devices: ids,
        });
        plan.persons.push(PlanPerson {
            id: person,
            kind: kind.to_owned(),
            accounts: vec![id],
        });
    };
    add(plan, "a00".to_owned(), 1, "single");
    let mut members = Vec::new();
    let mut multi = Vec::new();
    for index in 1..=bloat.members as usize {
        let id = format!("a{index:02}");
        let multi_index = index - 1;
        if multi_index < bloat.multi_device as usize {
            // Half the multi-device people have three devices.
            let devices = if multi_index < (bloat.multi_device as usize).div_ceil(2) {
                3
            } else {
                2
            };
            add(plan, id.clone(), devices, "multi_device");
            multi.push(id.clone());
        } else {
            add(plan, id.clone(), 1, "single");
        }
        members.push(id);
    }
    let mut replacements = Vec::new();
    for index in 1..=bans {
        let id = format!("r{index:02}");
        add(plan, id.clone(), 1, "single");
        replacements.push(id);
    }
    People {
        admin: "a00".to_owned(),
        members,
        multi,
        replacements,
    }
}

fn method(rng: &mut Rng, config: &Config) -> String {
    if config.local_only() || rng.chance(0.5) {
        "invite".to_owned()
    } else {
        "permanent".to_owned()
    }
}

/// The bloat plan and the main plan its setup runs.
#[allow(
    clippy::too_many_lines,
    clippy::cast_precision_loss,
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss
)]
pub fn generate(config: &Config) -> (Plan, BloatPlan) {
    let bloat = &config.bloat;
    let seed = config.seed;
    let duration = bloat.duration_s * 1_000;
    let channels = bloat.channels.max(1) as usize;
    let mut notes = Vec::new();

    // Ban times first: they size the replacement pool.
    let ban_times: Vec<u64> = if bloat.ban_every_s == 0 {
        Vec::new()
    } else {
        (0..)
            .map(|index: u64| (bloat.ban_start_s + index * bloat.ban_every_s) * 1_000)
            .take_while(|at| *at + BAN_MARGIN_MS < duration)
            .collect()
    };
    let mut plan = Plan {
        coverage: config.coverage.clone(),
        seed,
        activity_ms: duration,
        persons: Vec::new(),
        accounts: Vec::new(),
        devices: Vec::new(),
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
    let people = people(config, ban_times.len(), &mut plan);
    plan.deferred_accounts.clone_from(&people.replacements);
    let devices_of: BTreeMap<String, Vec<String>> = plan
        .accounts
        .iter()
        .map(|account| (account.id.clone(), account.devices.clone()))
        .collect();
    let admin_device = devices_of[&people.admin][0].clone();

    // Sentinels: the owner, a multi-device member's first device, and the
    // last single-device member; none of them is banned.
    let mut sentinels = vec![admin_device.clone()];
    if let Some(multi) = people.multi.first() {
        sentinels.push(devices_of[multi][0].clone());
    }
    if let Some(single) = people
        .members
        .iter()
        .rev()
        .find(|member| !people.multi.contains(member))
    {
        sentinels.push(devices_of[single][0].clone());
    }
    sentinels.truncate(bloat.sentinels.max(1) as usize);
    let protected: BTreeSet<String> = sentinels
        .iter()
        .map(|device| BloatPlan::account_of(device).to_owned())
        .collect();

    // Relay-only devices: members' devices that are not sentinels.
    let mut rng = Rng::stream(seed, "bloat.relay_only");
    let mut candidates: Vec<String> = plan
        .devices
        .iter()
        .filter(|device| {
            device.account != people.admin
                && !people.replacements.contains(&device.account)
                && !sentinels.contains(&device.id)
        })
        .map(|device| device.id.clone())
        .collect();
    rng.shuffle(&mut candidates);
    let relay_count = crate::orch::plan::frac(candidates.len() as u64, bloat.relay_only_share);
    let relay_only: Vec<String> = candidates
        .into_iter()
        .take(usize::try_from(relay_count).unwrap_or(0))
        .collect();
    for device in &mut plan.devices {
        if relay_only.contains(&device.id) && !config.local_only() {
            device.endpoint_mode = Some("relay_only".to_owned());
        }
    }

    // Bans and their replacements.
    let mut membership = Membership {
        devices: devices_of.clone(),
        ..Membership::default()
    };
    membership.spans.insert(people.admin.clone(), (0, None));
    for member in &people.members {
        membership.spans.insert(member.clone(), (0, None));
    }
    let mut rng = Rng::stream(seed, "bloat.bans");
    let mut bans = Vec::new();
    for (index, at) in ban_times.iter().enumerate() {
        let pool: Vec<String> = membership
            .spans
            .iter()
            .filter(|(account, (from, until))| {
                **account != people.admin
                    && !protected.contains(*account)
                    && until.is_none()
                    && (bloat.ban_multi_device || !people.multi.contains(account))
                    && *from + bloat.min_tenure_s * 1_000 <= *at
            })
            .map(|(account, _)| account.clone())
            .collect();
        let Some(target) = rng.pick(&pool).cloned() else {
            notes.push(format!("ban {index} at {} s: nobody to ban", at / 1_000));
            continue;
        };
        let replacement = people.replacements[index].clone();
        if let Some(span) = membership.spans.get_mut(&target) {
            span.1 = Some(*at);
        }
        membership.spans.insert(replacement.clone(), (*at, None));
        bans.push(BloatBan {
            index: u32::try_from(index).unwrap_or(0),
            at_ms: *at,
            target,
            replacement,
            via: if rng.chance(bloat.join_link_share) {
                "link"
            } else {
                "invite"
            }
            .to_owned(),
        });
    }
    let used: BTreeSet<String> = bans.iter().map(|ban| ban.replacement.clone()).collect();
    let unused: Vec<String> = people
        .replacements
        .iter()
        .filter(|replacement| !used.contains(*replacement))
        .cloned()
        .collect();
    // Unused replacement slots leave the plan.
    plan.accounts
        .retain(|account| !unused.contains(&account.id));
    plan.devices
        .retain(|device| !unused.contains(&device.account));
    plan.persons.retain(|person| {
        !person
            .accounts
            .iter()
            .any(|account| unused.contains(account))
    });
    plan.deferred_accounts
        .retain(|account| !unused.contains(account));
    let replacements: Vec<String> = people
        .replacements
        .iter()
        .filter(|replacement| used.contains(*replacement))
        .cloned()
        .collect();

    // Friends: a random graph over the first population, and each
    // replacement's few after its join.
    let mut rng = Rng::stream(seed, "bloat.friends");
    let first: Vec<String> = std::iter::once(people.admin.clone())
        .chain(people.members.iter().cloned())
        .collect();
    #[allow(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        clippy::cast_precision_loss
    )]
    let wanted = ((bloat.friends_per_account * first.len() as f64) / 2.0).round() as usize;
    let mut pairs = BTreeSet::new();
    let mut tries = 0;
    while pairs.len() < wanted && tries < wanted * 50 + 100 {
        tries += 1;
        let a = first[rng.index(first.len())].clone();
        let b = first[rng.index(first.len())].clone();
        if a == b {
            continue;
        }
        let key = if a < b {
            (a.clone(), b.clone())
        } else {
            (b.clone(), a.clone())
        };
        if !pairs.insert(key) {
            continue;
        }
        plan.friendships.push(PlanFriendship {
            id: format!("f{:03}", plan.friendships.len()),
            requester: a,
            target: b,
            method: method(&mut rng, config),
            at_ms: None,
        });
    }
    let mut late_friendships = Vec::new();
    for ban in &bans {
        let at = ban.at_ms + JOIN_MARGIN_MS;
        let mut others = membership.members_at(at);
        others.retain(|other| *other != ban.replacement);
        rng.shuffle(&mut others);
        for other in others.into_iter().take(bloat.replacement_friends as usize) {
            if at + 30_000 >= duration {
                break;
            }
            late_friendships.push(PlanFriendship {
                id: format!("lf{:03}", late_friendships.len()),
                requester: ban.replacement.clone(),
                target: other,
                method: method(&mut rng, config),
                at_ms: Some(at + rng.range(0, 30_000)),
            });
        }
    }

    // The Space: every first member joins before the window; replacements
    // join after their ban (the runner does).
    let mut rng = Rng::stream(seed, "bloat.space");
    let members: Vec<PlanMember> = people
        .members
        .iter()
        .map(|account| PlanMember {
            account: account.clone(),
            via: if rng.chance(bloat.join_link_share) {
                "link"
            } else {
                "invite"
            }
            .to_owned(),
            inviter: people.admin.clone(),
            at_ms: None,
            join_history: bloat.join_history.clone(),
        })
        .chain(bans.iter().map(|ban| PlanMember {
            account: ban.replacement.clone(),
            via: ban.via.clone(),
            inviter: people.admin.clone(),
            at_ms: Some(ban.at_ms),
            join_history: bloat.join_history.clone(),
        }))
        .collect();
    plan.spaces.push(PlanSpace {
        id: SPACE.to_owned(),
        owner: people.admin.clone(),
        name: "Bloat".to_owned(),
        history: bloat.history.clone(),
        join_policy: "open".to_owned(),
        extra_channels: (2..=channels)
            .map(|index| format!("chat-{index}"))
            .collect(),
        extra_voice_channels: Vec::new(),
        members,
        roles: Vec::new(),
        kick: None,
        leave: None,
        pins: Vec::new(),
        new_channels: Vec::new(),
    });

    // Offline periods: short ones over the eligible devices to the average
    // share, a few long ones; never the sentinels, the owner or the
    // replacements (whose catch-up is measured on its own).
    let mut rng = Rng::stream(seed, "bloat.offline");
    let eligible: Vec<String> = plan
        .devices
        .iter()
        .filter(|device| {
            device.account != people.admin
                && !people.replacements.contains(&device.account)
                && !sentinels.contains(&device.id)
        })
        .map(|device| device.id.clone())
        .collect();
    let mut offline = Vec::new();
    let place = |rng: &mut Rng,
                 membership: &mut Membership,
                 offline: &mut Vec<BloatOffline>,
                 min_s: u64,
                 max_s: u64,
                 class: &str|
     -> bool {
        if eligible.is_empty() || duration < 120_000 {
            return false;
        }
        for _ in 0..40 {
            let device = eligible[rng.index(eligible.len())].clone();
            let down_ms = rng.range(min_s, max_s) * 1_000;
            if down_ms + 60_000 >= duration {
                continue;
            }
            let at = rng.range(30_000, duration - down_ms - 30_000);
            if !membership.free(&device, at, at + down_ms) {
                continue;
            }
            membership
                .down
                .entry(device.clone())
                .or_default()
                .push((at, at + down_ms));
            offline.push(BloatOffline {
                device,
                at_ms: at,
                down_ms,
                mode: if rng.chance(bloat.kill_share) {
                    "kill"
                } else {
                    "quit"
                }
                .to_owned(),
                class: class.to_owned(),
            });
            return true;
        }
        false
    };
    for _ in 0..bloat.long_offline {
        place(
            &mut rng,
            &mut membership,
            &mut offline,
            bloat.long_offline_min_s,
            bloat.long_offline_max_s,
            "long",
        );
    }
    let mean_short = (bloat.short_offline_min_s + bloat.short_offline_max_s) as f64 / 2.0;
    #[allow(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        clippy::cast_precision_loss
    )]
    let short_count = ((bloat.offline_share * eligible.len() as f64 * bloat.duration_s as f64)
        / mean_short.max(1.0))
    .round() as u32;
    for _ in 0..short_count.max(bloat.min_short_offline) {
        place(
            &mut rng,
            &mut membership,
            &mut offline,
            bloat.short_offline_min_s,
            bloat.short_offline_max_s,
            "short",
        );
    }
    // Siblings: one device of each multi-device person away for a while,
    // the others posting.
    for account in &people.multi {
        let devices = &devices_of[account];
        if devices.len() < 2 || duration < 600_000 {
            continue;
        }
        let device = devices[1 + rng.index(devices.len() - 1)].clone();
        let down_ms = rng.range(300, 600) * 1_000;
        if down_ms + 180_000 > duration {
            continue;
        }
        let at = rng.range(60_000, duration - down_ms - 60_000);
        if sentinels.contains(&device) || !membership.free(&device, at, at + down_ms) {
            continue;
        }
        membership
            .down
            .entry(device.clone())
            .or_default()
            .push((at, at + down_ms));
        offline.push(BloatOffline {
            device,
            at_ms: at,
            down_ms,
            mode: "quit".to_owned(),
            class: "sibling".to_owned(),
        });
    }
    offline.sort_by_key(|period| period.at_ms);

    // Flaky links.
    let mut rng = Rng::stream(seed, "bloat.flaky");
    let mut flaky_devices: Vec<String> = eligible.clone();
    rng.shuffle(&mut flaky_devices);
    let flaky_count = crate::orch::plan::frac(eligible.len() as u64, bloat.flaky_share)
        .max(u64::from(bloat.min_flaky_devices))
        .min(eligible.len() as u64);
    let mut flaky = Vec::new();
    for device in flaky_devices
        .into_iter()
        .take(usize::try_from(flaky_count).unwrap_or(0))
    {
        let mut at = rng.range(bloat.flaky_every_min_s, bloat.flaky_every_max_s) * 1_000;
        while at + 60_000 < duration {
            let down_ms = rng.range(bloat.flaky_drop_min_s, bloat.flaky_drop_max_s) * 1_000;
            if membership.up(&device, at) && membership.up(&device, at + down_ms) {
                flaky.push(BloatFlaky {
                    device: device.clone(),
                    at_ms: at,
                    down_ms,
                    rebind: rng.chance(bloat.flaky_rebind_share),
                });
            }
            at += rng.range(bloat.flaky_every_min_s, bloat.flaky_every_max_s.max(1)) * 1_000;
        }
    }
    flaky.sort_by_key(|drop| drop.at_ms);

    // Channel bursts and their messages.
    let mut rng = Rng::stream(seed, "bloat.bursts");
    let mut periods: Vec<(usize, u64, u64)> = Vec::new();
    for channel in 0..channels {
        // A random phase: some channels start active.
        let mut at = if rng.chance(0.4) {
            0
        } else {
            exponential(&mut rng, (bloat.quiet_mean_s * 1_000) as f64)
        };
        while at < duration {
            let length = exponential(&mut rng, (bloat.burst_mean_s * 1_000) as f64).max(5_000);
            let end = (at + length).min(duration);
            periods.push((channel, at, end));
            at = end + exponential(&mut rng, (bloat.quiet_mean_s * 1_000) as f64);
        }
    }
    let active_ms: u64 = periods.iter().map(|(_, from, to)| to - from).sum();
    #[allow(clippy::cast_precision_loss)]
    let per_active_ms = if active_ms == 0 {
        0.0
    } else {
        bloat.rate_per_s * bloat.duration_s as f64 / active_ms as f64
    };
    let mut messages: Vec<BloatMessage> = Vec::new();
    let mut by_channel: Vec<Vec<usize>> = vec![Vec::new(); channels];
    let mut rng_text = Rng::stream(seed, "bloat.text");
    let mut rng_files = Rng::stream(seed, "bloat.files");
    let kinds: Vec<String> = if bloat.kinds.is_empty() {
        vec!["bin".to_owned()]
    } else {
        bloat.kinds.clone()
    };
    let mut skipped = 0_u64;
    for (burst, (channel, from, to)) in periods.iter().enumerate() {
        let members = membership.members_at(*from);
        if members.is_empty() {
            continue;
        }
        let mut pool = members.clone();
        rng.shuffle(&mut pool);
        let count = rng.range(
            u64::from(bloat.burst_participants_min),
            u64::from(
                bloat
                    .burst_participants_max
                    .max(bloat.burst_participants_min),
            ),
        );
        pool.truncate(usize::try_from(count).unwrap_or(2).max(1));
        let mut at = *from;
        loop {
            #[allow(clippy::cast_precision_loss)]
            let gap = exponential(&mut rng, 1.0 / per_active_ms.max(1e-9));
            at += gap;
            if at >= *to {
                break;
            }
            // The author: a participant mostly, else anyone who is a member;
            // on a device that is up.
            let mut author = None;
            for _ in 0..6 {
                let candidate = if rng.chance(bloat.participant_share) {
                    pool[rng.index(pool.len())].clone()
                } else {
                    members[rng.index(members.len())].clone()
                };
                if !membership.member_at(&candidate, at) {
                    continue;
                }
                let up = membership.up_devices(&candidate, at);
                if let Some(device) = rng.pick(&up).cloned() {
                    author = Some((candidate, device));
                    break;
                }
            }
            let Some((author, device)) = author else {
                skipped += 1;
                continue;
            };
            let key = format!("m{:05}", messages.len());
            let item = nonce::item_nonce(seed, &key);
            let length = log_uniform(rng_text.unit(), bloat.text_min, bloat.text_max);
            let body = text(&mut rng_text, &nonce::item_marker(&item), length);
            let reply_to = (rng.chance(bloat.reply_share) && !by_channel[*channel].is_empty())
                .then(|| {
                    let recent = &by_channel[*channel];
                    let start = recent.len().saturating_sub(20);
                    messages[recent[start + rng.index(recent.len() - start)]]
                        .nonce
                        .clone()
                });
            let mentions = if rng.chance(bloat.mention_share) {
                let mut others = membership.members_at(at);
                others.retain(|other| *other != author);
                rng.shuffle(&mut others);
                others.truncate(usize::try_from(rng.range(1, 3)).unwrap_or(1));
                others
            } else {
                Vec::new()
            };
            let file = rng_files.chance(bloat.attach_share).then(|| {
                let kind = kinds[rng_files.index(kinds.len())].clone();
                BloatFile {
                    name: format!("{key}.{}", kinds::extension(&kind)),
                    kind,
                    size: 0,
                    seed: rng_files.next_u64(),
                    band_draw: rng_files.unit(),
                    size_draw: rng_files.unit(),
                    forced_large: false,
                }
            });
            by_channel[*channel].push(messages.len());
            messages.push(BloatMessage {
                key,
                nonce: item,
                at_ms: at,
                channel: *channel,
                author,
                device,
                text: body,
                reply_to,
                mentions,
                file,
                burst: u32::try_from(burst).unwrap_or(0),
            });
        }
    }
    messages.sort_by_key(|message| message.at_ms);
    if skipped > 0 {
        notes.push(format!(
            "{skipped} drawn messages had no member with a device up and were left out"
        ));
    }
    // The forced large files (the quick check's) go on the first file
    // messages of each kind.
    for kind in &bloat.forced_large {
        if let Some(file) = messages
            .iter_mut()
            .filter_map(|message| message.file.as_mut())
            .find(|file| file.kind == *kind && !file.forced_large)
        {
            file.forced_large = true;
        }
    }

    // DM files' sizes are fixed now; the channel files' come with the
    // budget below.
    let mut rng = Rng::stream(seed, "bloat.dms");
    let mut dms = Vec::new();
    let mut friend_edges: Vec<(String, String, u64)> = plan
        .friendships
        .iter()
        .map(|friendship| (friendship.requester.clone(), friendship.target.clone(), 0))
        .chain(late_friendships.iter().map(|friendship| {
            (
                friendship.requester.clone(),
                friendship.target.clone(),
                friendship.at_ms.unwrap_or(0) + 60_000,
            )
        }))
        .collect();
    friend_edges.sort();
    if bloat.dm_rate_per_s > 0.0 && !friend_edges.is_empty() {
        let mut at = 0;
        loop {
            at += exponential(&mut rng, 1_000.0 / bloat.dm_rate_per_s);
            if at >= duration {
                break;
            }
            let (a, b, from) = friend_edges[rng.index(friend_edges.len())].clone();
            if at < from || !membership.member_at(&a, at) || !membership.member_at(&b, at) {
                continue;
            }
            let (sender, recipient) = if rng.chance(0.5) { (a, b) } else { (b, a) };
            let up = membership.up_devices(&sender, at);
            let Some(device) = rng.pick(&up).cloned() else {
                continue;
            };
            let key = format!("d{:05}", dms.len());
            let item = nonce::item_nonce(seed, &key);
            let length = log_uniform(rng.unit(), bloat.text_min, bloat.text_max.min(800));
            let body = text(&mut rng, &nonce::item_marker(&item), length);
            let files = if rng.chance(bloat.dm_file_share) {
                (0..rng.range(1, 2))
                    .map(|index| {
                        let kind = kinds[rng.index(kinds.len())].clone();
                        BloatFile {
                            name: format!("{key}-{index}.{}", kinds::extension(&kind)),
                            size: log_uniform(
                                rng.unit(),
                                bloat.file_min_bytes,
                                bloat.dm_file_max_bytes,
                            ),
                            kind,
                            seed: rng.next_u64(),
                            band_draw: 1.0,
                            size_draw: 0.0,
                            forced_large: false,
                        }
                    })
                    .collect()
            } else {
                Vec::new()
            };
            dms.push(BloatDm {
                key,
                nonce: item,
                at_ms: at,
                from: sender,
                device,
                to: recipient,
                text: body,
                files,
            });
        }
    }

    // Sizes within the budget: the large share first, then the largest size.
    let mut large_share = bloat.large_share.clamp(0.0, 1.0);
    let mut file_max = bloat.file_max_bytes.max(bloat.file_body_max_bytes);
    let mean_downloads =
        f64::from(bloat.downloaders_min + bloat.downloaders_max.max(bloat.downloaders_min)) / 2.0;
    #[allow(
        clippy::cast_precision_loss,
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss
    )]
    let budget = (bloat.disk_budget_gb * 1e9) as u64;
    let live_devices = plan
        .devices
        .iter()
        .filter(|device| !people.replacements.contains(&device.account))
        .count();
    let estimate = loop {
        for message in &mut messages {
            if let Some(file) = message.file.as_mut() {
                file.size = if file.forced_large {
                    file_max
                } else if file.band_draw < large_share {
                    log_uniform(file.size_draw, bloat.file_body_max_bytes, file_max)
                } else {
                    log_uniform(
                        file.size_draw,
                        bloat.file_min_bytes,
                        bloat.file_body_max_bytes,
                    )
                };
            }
        }
        let sizes: Vec<u64> = messages
            .iter()
            .filter_map(|message| message.file.as_ref().map(|file| file.size))
            .collect();
        let unique: u64 = sizes.iter().sum();
        #[allow(
            clippy::cast_precision_loss,
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss
        )]
        let stored = (unique as f64 * (1.0 + mean_downloads)) as u64;
        let dm_files: u64 = dms
            .iter()
            .flat_map(|dm| dm.files.iter().map(|file| file.size * 3))
            .sum();
        let full_history = live_devices as u64 + bans.len() as u64 / 2;
        let store = messages.len() as u64 * bloat.store_bytes_per_message * full_history;
        #[allow(
            clippy::cast_precision_loss,
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss
        )]
        let total = ((stored + dm_files + store) as f64 * 1.1 + OVERHEAD_BYTES) as u64;
        let estimate = DiskEstimate {
            files: sizes.len() as u64,
            large_files: sizes
                .iter()
                .filter(|size| **size > bloat.file_body_max_bytes)
                .count() as u64,
            unique_attachment_bytes: unique,
            stored_attachment_bytes: stored,
            dm_file_bytes: dm_files,
            store_bytes: store,
            total_bytes: total,
            budget_bytes: budget,
            large_share,
            file_max_bytes: file_max,
        };
        #[allow(clippy::cast_precision_loss)]
        let over = total as f64 > budget as f64 * 0.8;
        if !over {
            break estimate;
        }
        if large_share > 0.0 {
            large_share = (large_share - 0.01).max(0.0);
            notes.push(format!(
                "disk estimate {:.1} GB over 80% of the {:.0} GB budget: large share lowered to {large_share:.2}",
                total as f64 / 1e9,
                bloat.disk_budget_gb
            ));
        } else if file_max > bloat.file_body_max_bytes {
            file_max = (file_max * 9 / 10).max(bloat.file_body_max_bytes);
            notes.push(format!(
                "disk estimate {:.1} GB still over: largest file lowered to {} bytes",
                total as f64 / 1e9,
                file_max
            ));
        } else {
            notes.push(format!(
                "disk estimate {:.1} GB over 80% of the budget with no large files left; the runtime guard decides",
                total as f64 / 1e9
            ));
            break estimate;
        }
    };

    // Downloads: 1-2 members other than the author's account, on a device
    // that is up, relay-only devices only for small files.
    let mut rng = Rng::stream(seed, "bloat.downloads");
    let mut downloads = Vec::new();
    for message in &messages {
        let Some(file) = &message.file else { continue };
        let count = rng.range(
            u64::from(bloat.downloaders_min),
            u64::from(bloat.downloaders_max.max(bloat.downloaders_min)),
        );
        let at = message.at_ms
            + rng.range(bloat.download_delay_min_s, bloat.download_delay_max_s) * 1_000;
        if at + 10_000 >= duration {
            continue;
        }
        let mut candidates = membership.members_at(at);
        candidates.retain(|candidate| *candidate != message.author);
        rng.shuffle(&mut candidates);
        let mut chosen = 0;
        for account in candidates {
            if chosen >= count {
                break;
            }
            let mut up = membership.up_devices(&account, at);
            if file.size > bloat.relay_download_max_bytes {
                up.retain(|device| !relay_only.contains(device));
            }
            let Some(device) = rng.pick(&up).cloned() else {
                continue;
            };
            downloads.push(BloatDownload {
                at_ms: at,
                message: message.nonce.clone(),
                channel: message.channel,
                file: file.name.clone(),
                size: file.size,
                account,
                device,
            });
            chosen += 1;
        }
    }
    downloads.sort_by_key(|download| download.at_ms);

    // Follow-ups: the author edits and deletes; members react, and some
    // take the reaction back.
    let mut rng = Rng::stream(seed, "bloat.followups");
    let mut followups = Vec::new();
    for message in &messages {
        let mut deleted_at = None;
        if rng.chance(bloat.delete_share) {
            let at = message.at_ms + rng.range(FOLLOWUP_MIN_MS * 2, FOLLOWUP_MAX_MS);
            if at < duration && membership.member_at(&message.author, at) {
                let up = membership.up_devices(&message.author, at);
                if let Some(device) = rng.pick(&up).cloned() {
                    deleted_at = Some(at);
                    followups.push(BloatFollowup {
                        at_ms: at,
                        kind: "delete".to_owned(),
                        message: message.nonce.clone(),
                        channel: message.channel,
                        by: message.author.clone(),
                        device,
                        emoji: None,
                        text: None,
                    });
                }
            }
        }
        let before_delete = |at: u64| deleted_at.is_none_or(|deleted| at + 5_000 < deleted);
        if rng.chance(bloat.edit_share) {
            let at = message.at_ms + rng.range(FOLLOWUP_MIN_MS, FOLLOWUP_MAX_MS);
            if at < duration && before_delete(at) && membership.member_at(&message.author, at) {
                let up = membership.up_devices(&message.author, at);
                if let Some(device) = rng.pick(&up).cloned() {
                    let edit = nonce::edit_nonce(seed, &message.key);
                    followups.push(BloatFollowup {
                        at_ms: at,
                        kind: "edit".to_owned(),
                        message: message.nonce.clone(),
                        channel: message.channel,
                        by: message.author.clone(),
                        device,
                        emoji: None,
                        text: Some(format!(
                            "{} {} (düzenlendi)",
                            message.text,
                            nonce::edit_marker(&edit)
                        )),
                    });
                }
            }
        }
        if rng.chance(bloat.react_share) {
            let at = message.at_ms + rng.range(FOLLOWUP_MIN_MS, FOLLOWUP_MAX_MS);
            let members = membership.members_at(at);
            if let Some(by) = rng.pick(&members).cloned()
                && at < duration
                && before_delete(at)
            {
                let up = membership.up_devices(&by, at);
                if let Some(device) = rng.pick(&up).cloned() {
                    let emoji = (*rng.pick(&EMOJIS).unwrap_or(&"👍")).to_owned();
                    followups.push(BloatFollowup {
                        at_ms: at,
                        kind: "react".to_owned(),
                        message: message.nonce.clone(),
                        channel: message.channel,
                        by: by.clone(),
                        device: device.clone(),
                        emoji: Some(emoji.clone()),
                        text: None,
                    });
                    let back = at + rng.range(FOLLOWUP_MIN_MS, FOLLOWUP_MAX_MS);
                    if rng.chance(bloat.unreact_share)
                        && back < duration
                        && before_delete(back)
                        && membership.member_at(&by, back)
                        && membership.up(&device, back)
                    {
                        followups.push(BloatFollowup {
                            at_ms: back,
                            kind: "unreact".to_owned(),
                            message: message.nonce.clone(),
                            channel: message.channel,
                            by,
                            device,
                            emoji: Some(emoji),
                            text: None,
                        });
                    }
                }
            }
        }
    }
    followups.sort_by_key(|followup| followup.at_ms);

    let bloat_plan = BloatPlan {
        admin: people.admin.clone(),
        admin_device,
        space: SPACE.to_owned(),
        channels,
        members: people.members.clone(),
        multi_device: people.multi.clone(),
        replacements,
        sentinels,
        relay_only,
        messages,
        followups,
        downloads,
        dms,
        offline,
        flaky,
        bans,
        late_friendships,
        estimate,
        notes,
    };
    (plan, bloat_plan)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{BloatConfig, Config};

    fn heavy() -> Config {
        Config::bloat(BloatConfig::heavy())
    }

    #[test]
    fn the_same_seed_gives_the_same_plan() {
        let config = Config::bloat(BloatConfig::quick());
        let (main_a, bloat_a) = generate(&config);
        let (main_b, bloat_b) = generate(&config);
        assert_eq!(
            serde_json::to_string(&main_a).unwrap(),
            serde_json::to_string(&main_b).unwrap()
        );
        assert_eq!(
            serde_json::to_string(&bloat_a).unwrap(),
            serde_json::to_string(&bloat_b).unwrap()
        );
    }

    #[test]
    fn heavy_hits_its_rate_population_and_budget() {
        let config = heavy();
        let (main, plan) = generate(&config);
        // About 5 msg/s over the hour.
        let count = plan.messages.len();
        assert!((15_000..=21_000).contains(&count), "{count} messages");
        // 40 members and the owner on 53 devices, plus one device per ban.
        let first: Vec<_> = main
            .devices
            .iter()
            .filter(|device| !main.deferred_accounts.contains(&device.account))
            .collect();
        assert_eq!(first.len(), 1 + 32 + 4 * 3 + 4 * 2);
        assert!(plan.bans.len() >= 55, "{} bans", plan.bans.len());
        assert_eq!(plan.replacements.len(), plan.bans.len());
        // Files: about 30%, sizes in range, the estimate under the budget.
        let files = plan
            .messages
            .iter()
            .filter(|message| message.file.is_some())
            .count();
        assert!(files * 100 / count >= 25 && files * 100 / count <= 35);
        assert!(plan.estimate.total_bytes <= plan.estimate.budget_bytes);
        assert!(plan.estimate.large_files > 3);
        for message in &plan.messages {
            if let Some(file) = &message.file {
                assert!((1_024..=50_000_000).contains(&file.size));
            }
        }
        // Never more than two downloads of one file, never the author.
        let mut per_file: BTreeMap<&str, usize> = BTreeMap::new();
        for download in &plan.downloads {
            *per_file.entry(download.message.as_str()).or_default() += 1;
            let author = &plan.message(&download.message).unwrap().author;
            assert_ne!(&download.account, author);
        }
        assert!(per_file.values().all(|count| *count <= 2));
        // Sentinels and multi-device people are never banned.
        for ban in &plan.bans {
            assert!(!plan.multi_device.contains(&ban.target));
            assert!(
                !plan
                    .sentinels
                    .iter()
                    .any(|sentinel| BloatPlan::account_of(sentinel) == ban.target)
            );
        }
    }

    #[test]
    fn authors_are_members_with_a_device_up() {
        let config = heavy();
        let (_, plan) = generate(&config);
        let banned_at: BTreeMap<&str, u64> = plan
            .bans
            .iter()
            .map(|ban| (ban.target.as_str(), ban.at_ms))
            .collect();
        let joined_at: BTreeMap<&str, u64> = plan
            .bans
            .iter()
            .map(|ban| (ban.replacement.as_str(), ban.at_ms))
            .collect();
        for message in &plan.messages {
            if let Some(ban) = banned_at.get(message.author.as_str()) {
                assert!(message.at_ms + BAN_MARGIN_MS <= *ban);
            }
            if let Some(join) = joined_at.get(message.author.as_str()) {
                assert!(message.at_ms >= join + JOIN_MARGIN_MS);
            }
            assert_eq!(BloatPlan::account_of(&message.device), message.author);
            for period in plan
                .offline
                .iter()
                .filter(|period| period.device == message.device)
            {
                assert!(
                    message.at_ms + DOWN_BEFORE_MS < period.at_ms
                        || message.at_ms > period.at_ms + period.down_ms + DOWN_AFTER_MS
                );
            }
        }
    }

    #[test]
    fn a_small_budget_lowers_the_large_share_first() {
        let mut bloat = BloatConfig::heavy();
        bloat.disk_budget_gb = 60.0;
        let (_, plan) = generate(&Config::bloat(bloat));
        assert!(plan.estimate.large_share < 0.05);
        assert!(!plan.notes.is_empty());
    }

    #[test]
    fn light_and_quick_are_small() {
        let (_, light) = generate(&Config::bloat(BloatConfig::light()));
        assert!((2_800..=4_400).contains(&light.messages.len()));
        let (main, quick) = generate(&Config::bloat(BloatConfig::quick()));
        assert!(quick.messages.len() >= 300, "{}", quick.messages.len());
        assert!(quick.bans.len() >= 3);
        assert!(quick.estimate.unique_attachment_bytes < 1_000_000_000);
        assert_eq!(quick.offline.len(), 1);
        assert!(!quick.flaky.is_empty());
        assert_eq!(main.devices.len(), 1 + 3 + 5 + quick.bans.len());
        let forced = quick
            .messages
            .iter()
            .filter_map(|message| message.file.as_ref())
            .filter(|file| file.size == 8_000_000)
            .count();
        assert_eq!(forced, 2);
    }
}
