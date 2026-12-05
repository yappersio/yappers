//! The seeded action plan: who exists, who befriends whom and how, which
//! Spaces exist and who joins them how and when, every DM and channel
//! message with its files, edits, deletes, reactions and pins, and the churn
//! schedule. Generated only from the seed and the configuration, written to
//! `plan.json`; times are offsets into the activity window. Execution
//! follows the plan but records what actually happened (devices used, times,
//! ids, failures) in the ledger, which the verification reads.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

pub use super::moderation::plan::PlanModeration;
use crate::{config::Config, nonce, prng::Rng};

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Plan {
    #[serde(default)]
    pub coverage: Vec<u8>,
    pub seed: u64,
    pub activity_ms: u64,
    pub persons: Vec<PlanPerson>,
    pub accounts: Vec<PlanAccount>,
    pub devices: Vec<PlanDevice>,
    pub friendships: Vec<PlanFriendship>,
    pub declines: Vec<PlanFriendship>,
    pub block: Option<PlanBlock>,
    pub spaces: Vec<PlanSpace>,
    pub dms: Vec<PlanDm>,
    pub space_msgs: Vec<PlanSpaceMsg>,
    pub churn: Vec<PlanChurn>,
    pub voice: Vec<PlanVoice>,
    /// The moderation step's Spaces (`orch::moderation`): moderators, the
    /// word filter and its changes, the probe messages.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub moderation: Vec<PlanModeration>,
    /// Accounts whose devices neither start nor create their account with
    /// the others: the bloat scenario's replacements, which it starts itself
    /// when their turn comes.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub deferred_accounts: Vec<String>,
}

/// Voice in one Space (see `config::VoiceConfig`): the voice channels in use
/// (`general-voice`, then `voice-2` when listeners switch), one speaker
/// device per channel for the whole window, and the listener sessions.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PlanVoice {
    pub space: String,
    pub channels: Vec<String>,
    pub start_ms: u64,
    pub end_ms: u64,
    /// The speaker device of each channel, by channel index.
    pub speakers: Vec<PlanVoiceSpeaker>,
    pub sessions: Vec<PlanVoiceSession>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PlanVoiceSpeaker {
    pub channel: u32,
    pub account: String,
    pub device: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PlanVoiceSession {
    pub id: String,
    pub account: String,
    pub device: String,
    pub channel: u32,
    pub join_ms: u64,
    pub leave_ms: u64,
    /// Moves to channel `to` at `at_ms`, keeping its media (a join while in
    /// a channel).
    pub switch: Option<PlanVoiceSwitch>,
    /// `(at, muted)` flag changes.
    pub mutes: Vec<(u64, bool)>,
    pub quick: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PlanVoiceSwitch {
    pub at_ms: u64,
    pub to: u32,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PlanPerson {
    pub id: String,
    /// `multi_device`, `two_accounts` or `single`.
    pub kind: String,
    pub accounts: Vec<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PlanAccount {
    pub id: String,
    pub person: String,
    pub display_name: String,
    /// The first creates the account; the others pair to it.
    pub devices: Vec<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PlanDevice {
    pub id: String,
    pub account: String,
    pub index: u32,
    /// The transport its app runs (`public`, `relay_only` or `local_only`)
    /// when the scenario chooses per device (`--chaos`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub endpoint_mode: Option<String>,
}

/// A friend request: `method` is `short`, `permanent` or `invite`; `at_ms`
/// `None` means before the activity window.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PlanFriendship {
    pub id: String,
    pub requester: String,
    pub target: String,
    pub method: String,
    pub at_ms: Option<u64>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PlanBlock {
    pub blocker: String,
    pub blocked: String,
    pub at_ms: u64,
    /// After the block, the blocked one tries a DM (`probe`), then the blocker
    /// unblocks and both befriend again through `refriend_method`.
    pub unblock_after_ms: u64,
    pub refriend_method: String,
    pub probe_key: String,
    pub probe_nonce: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PlanSpace {
    pub id: String,
    pub owner: String,
    pub name: String,
    /// `all_retained` or `from_grant`.
    pub history: String,
    /// `open` when anyone joins through a join link (a link needs a policy
    /// other than `invite_only`), else `invite_only`, the default.
    pub join_policy: String,
    pub extra_channels: Vec<String>,
    /// Voice channels beyond the default `general-voice`.
    pub extra_voice_channels: Vec<String>,
    pub members: Vec<PlanMember>,
    pub roles: Vec<PlanRole>,
    pub kick: Option<PlanRemoval>,
    pub leave: Option<PlanRemoval>,
    pub pins: Vec<PlanPin>,
    /// Text channels the owner creates during the activity window
    /// (`--chaos`); nothing is posted to them, their listing is checked.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub new_channels: Vec<PlanChannel>,
}

/// A text channel created during the activity window.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PlanChannel {
    pub name: String,
    pub at_ms: u64,
}

impl PlanSpace {
    /// Text channels: the default `general-chat` first, then the extras.
    #[must_use]
    pub fn text_channel_count(&self) -> usize {
        1 + self.extra_channels.len()
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PlanMember {
    pub account: String,
    /// `invite` (a targeted invite from `inviter`), `link` or
    /// `approval_link` (a join link the owner made; the latter asks for
    /// approval).
    pub via: String,
    pub inviter: String,
    pub at_ms: Option<u64>,
    /// `all`, `last_30_days` or `last_7_days`.
    pub join_history: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PlanRole {
    pub name: String,
    pub permissions: Vec<String>,
    pub target: String,
    pub at_ms: u64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PlanRemoval {
    pub account: String,
    pub at_ms: u64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PlanPin {
    pub message: String,
    pub at_ms: u64,
    /// The owner's device that pins (first online from it); the first device
    /// when not set.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub device_pref: Option<u32>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PlanFile {
    pub name: String,
    pub size: u64,
    pub seed: u64,
    /// A typed payload (`jpg`, `txt`, `json`; `files::kinds`); random bytes
    /// when not set.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PlanEdit {
    pub at_ms: u64,
    pub device_pref: u32,
    pub nonce: String,
    pub text: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PlanReaction {
    pub by: String,
    pub device_pref: u32,
    pub emoji: String,
    pub at_ms: u64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PlanDm {
    pub key: String,
    pub nonce: String,
    pub from: String,
    pub to: String,
    pub device_pref: u32,
    pub at_ms: u64,
    pub text: String,
    pub files: Vec<PlanFile>,
    pub edit: Option<PlanEdit>,
    pub delete_at_ms: Option<u64>,
    /// The sender's device that deletes; the sending one when not set.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub delete_device_pref: Option<u32>,
    pub reactions: Vec<PlanReaction>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PlanSpaceMsg {
    pub key: String,
    pub nonce: String,
    pub space: String,
    /// Index into the Space's text channels ([`PlanSpace::text_channel_count`]).
    pub channel: u32,
    pub author: String,
    pub device_pref: u32,
    pub at_ms: u64,
    pub text: String,
    pub files: Vec<PlanFile>,
    pub edit: Option<PlanEdit>,
    pub delete_at_ms: Option<u64>,
    /// The author's device that deletes; the sending one when not set.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub delete_device_pref: Option<u32>,
    pub reactions: Vec<PlanReaction>,
    /// The key of the message this one replies to (the busy Space's
    /// conversations); sent as a plain message when the author's device does
    /// not show the target yet.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reply_to: Option<String>,
    /// Plan accounts the text mentions as `@<display name>`; sent as the
    /// composer sends a picked mention (the account list and a reference).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub mentions: Vec<String>,
    /// How long the author shows "typing" before the send.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub typing_ms: u64,
}

#[allow(clippy::trivially_copy_pass_by_ref)]
fn is_zero(value: &u64) -> bool {
    *value == 0
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PlanChurn {
    pub device: String,
    pub at_ms: u64,
    pub down_ms: u64,
    /// `kill` (hard, TerminateProcess / kill -9) or `quit` (graceful).
    pub mode: String,
}

const NAMES: [&str; 40] = [
    "Ada", "Bora", "Cem", "Deniz", "Ece", "Fatma", "Gizem", "Hakan", "Irmak", "Jale", "Kaan",
    "Leyla", "Mert", "Nil", "Oya", "Pelin", "Rana", "Selin", "Tolga", "Umut", "Vera", "Yigit",
    "Zeynep", "Arda", "Berk", "Cansu", "Duru", "Emre", "Funda", "Gokhan", "Hande", "Ilker",
    "Kerem", "Lale", "Murat", "Nazli", "Onur", "Pinar", "Sinan", "Tugba",
];

const WORDS: [&str; 32] = [
    "hello",
    "swarm",
    "relay",
    "mailbox",
    "offline",
    "online",
    "sync",
    "device",
    "space",
    "channel",
    "friend",
    "pairing",
    "packet",
    "gossip",
    "latency",
    "message",
    "photo",
    "file",
    "later",
    "today",
    "check",
    "this",
    "out",
    "again",
    "nice",
    "ok",
    "sure",
    "maybe",
    "test",
    "convergence",
    "edit",
    "reply",
];

pub const EMOJIS: [&str; 6] = ["👍", "😂", "🎉", "🔥", "👀", "🙏"];

pub const ROLE_PERMISSIONS: [&str; 3] = ["delete_others_messages", "invite", "kick"];

pub fn words(rng: &mut Rng, count: u64) -> String {
    (0..count)
        .map(|_| *rng.pick(&WORDS).unwrap_or(&"x"))
        .collect::<Vec<_>>()
        .join(" ")
}

#[allow(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    clippy::cast_precision_loss
)]
pub fn frac(total: u64, share: f64) -> u64 {
    (total as f64 * share) as u64
}

fn pick_method(rng: &mut Rng, config: &Config) -> String {
    if config.local_only() {
        return "invite".to_owned();
    }
    let friends = &config.friends;
    let total = (friends.short_code_share + friends.permanent_code_share + friends.invite_share)
        .max(f64::EPSILON);
    let draw = rng.unit() * total;
    if draw < friends.short_code_share {
        "short".to_owned()
    } else if draw < friends.short_code_share + friends.permanent_code_share {
        "permanent".to_owned()
    } else {
        "invite".to_owned()
    }
}

pub fn files(rng: &mut Rng, config: &Config, nonce: &str, probability: f64) -> Vec<PlanFile> {
    if !rng.chance(probability) {
        return Vec::new();
    }
    let count = if rng.chance(config.dms.second_file_prob) {
        2
    } else {
        1
    };
    (0..count)
        .map(|index| PlanFile {
            name: format!("{nonce}-{index}.bin"),
            size: rng.skewed_size(
                config.dms.attachment_min_bytes,
                config.dms.attachment_max_bytes,
                config.dms.attachment_size_skew,
            ),
            seed: rng.next_u64(),
            kind: None,
        })
        .collect()
}

/// Generates the plan for `config`.
#[must_use]
#[allow(clippy::too_many_lines)]
pub fn generate(config: &Config) -> Plan {
    let seed = config.seed;
    let activity_ms = config.activity.duration_s * 1_000;
    let window = |share: f64| frac(activity_ms, share);

    // People, accounts, devices.
    let mut persons = Vec::new();
    let mut accounts = Vec::new();
    let mut devices = Vec::new();
    let mut add_account = |person: &str, device_count: u32, accounts: &mut Vec<PlanAccount>| {
        let id = format!("a{:02}", accounts.len());
        let display_name = format!("{}-{id}", NAMES[accounts.len() % NAMES.len()]);
        let ids: Vec<String> = (1..=device_count)
            .map(|index| format!("{id}-d{index}"))
            .collect();
        for (index, device) in ids.iter().enumerate() {
            devices.push(PlanDevice {
                id: device.clone(),
                account: id.clone(),
                index: u32::try_from(index).unwrap_or(0),
                endpoint_mode: None,
            });
        }
        accounts.push(PlanAccount {
            id: id.clone(),
            person: person.to_owned(),
            display_name,
            devices: ids,
        });
        id
    };
    let mut person_index = 0;
    let mut next_person = || {
        person_index += 1;
        format!("p{person_index:02}")
    };
    for _ in 0..config.people.multi_device {
        let person = next_person();
        let account = add_account(
            &person,
            config.people.devices_per_multi.clamp(1, 5),
            &mut accounts,
        );
        persons.push(PlanPerson {
            id: person,
            kind: "multi_device".to_owned(),
            accounts: vec![account],
        });
    }
    for _ in 0..config.people.two_accounts {
        let person = next_person();
        let first = add_account(&person, 1, &mut accounts);
        let second = add_account(&person, 1, &mut accounts);
        persons.push(PlanPerson {
            id: person,
            kind: "two_accounts".to_owned(),
            accounts: vec![first, second],
        });
    }
    for _ in 0..config.people.single {
        let person = next_person();
        let account = add_account(&person, 1, &mut accounts);
        persons.push(PlanPerson {
            id: person,
            kind: "single".to_owned(),
            accounts: vec![account],
        });
    }
    let account_ids: Vec<String> = accounts.iter().map(|account| account.id.clone()).collect();
    let person_of: BTreeMap<String, String> = accounts
        .iter()
        .map(|account| (account.id.clone(), account.person.clone()))
        .collect();
    let device_count: BTreeMap<String, u32> = accounts
        .iter()
        .map(|account| {
            (
                account.id.clone(),
                u32::try_from(account.devices.len()).unwrap_or(1),
            )
        })
        .collect();

    // Friend graph.
    let mut rng = Rng::stream(seed, "friends");
    let mut friendships = Vec::new();
    let mut pairs = BTreeSet::new();
    let pair_key = |a: &str, b: &str| {
        if a < b {
            (a.to_owned(), b.to_owned())
        } else {
            (b.to_owned(), a.to_owned())
        }
    };
    let add_friendship =
        |rng: &mut Rng, a: &str, b: &str, late: bool, friendships: &mut Vec<PlanFriendship>| {
            let (requester, target) = if rng.chance(0.5) { (a, b) } else { (b, a) };
            friendships.push(PlanFriendship {
                id: format!("f{:03}", friendships.len()),
                requester: requester.to_owned(),
                target: target.to_owned(),
                method: pick_method(rng, config),
                at_ms: late.then(|| rng.range(window(0.05), window(0.45))),
            });
        };
    for person in &persons {
        if person.kind == "two_accounts" && rng.chance(config.friends.alt_pair_prob) {
            pairs.insert(pair_key(&person.accounts[0], &person.accounts[1]));
            add_friendship(
                &mut rng,
                &person.accounts[0],
                &person.accounts[1],
                false,
                &mut friendships,
            );
        }
    }
    #[allow(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        clippy::cast_precision_loss
    )]
    let wanted = ((config.friends.per_account * account_ids.len() as f64) / 2.0).round() as usize;
    let mut tries = 0;
    while pairs.len() < wanted && tries < wanted * 50 + 100 {
        tries += 1;
        let a = account_ids[rng.index(account_ids.len())].clone();
        let b = account_ids[rng.index(account_ids.len())].clone();
        if a == b || person_of[&a] == person_of[&b] || !pairs.insert(pair_key(&a, &b)) {
            continue;
        }
        let late = rng.chance(config.friends.late_share);
        add_friendship(&mut rng, &a, &b, late, &mut friendships);
    }
    let mut declines = Vec::new();
    let mut tries = 0;
    while declines.len() < config.friends.declines as usize && tries < 1_000 {
        tries += 1;
        let a = account_ids[rng.index(account_ids.len())].clone();
        let b = account_ids[rng.index(account_ids.len())].clone();
        if a == b || person_of[&a] == person_of[&b] || pairs.contains(&pair_key(&a, &b)) {
            continue;
        }
        pairs.insert(pair_key(&a, &b));
        declines.push(PlanFriendship {
            id: format!("x{:03}", declines.len()),
            requester: a,
            target: b,
            method: pick_method(&mut rng, config),
            at_ms: None,
        });
    }
    let block = if config.friends.block_unblock {
        let candidates: Vec<&PlanFriendship> = friendships
            .iter()
            .filter(|friendship| {
                friendship.at_ms.is_none()
                    && person_of[&friendship.requester] != person_of[&friendship.target]
            })
            .collect();
        rng.pick(&candidates).map(|friendship| {
            let (blocker, blocked) = if rng.chance(0.5) {
                (friendship.requester.clone(), friendship.target.clone())
            } else {
                (friendship.target.clone(), friendship.requester.clone())
            };
            let probe_key = "probe0".to_owned();
            PlanBlock {
                blocker,
                blocked,
                at_ms: window(0.4),
                unblock_after_ms: 30_000.min(window(0.1)),
                refriend_method: if config.local_only() {
                    "invite".to_owned()
                } else {
                    "permanent".to_owned()
                },
                probe_nonce: nonce::item_nonce(seed, &probe_key),
                probe_key,
            }
        })
    } else {
        None
    };
    // When each friendship can carry DMs, and the block's quiet window.
    let friend_edges: Vec<(String, String, u64)> = friendships
        .iter()
        .map(|friendship| {
            (
                friendship.requester.clone(),
                friendship.target.clone(),
                friendship.at_ms.map_or(0, |at| at + 60_000),
            )
        })
        .collect();
    let block_window = block.as_ref().map(|block| {
        (
            pair_key(&block.blocker, &block.blocked),
            block.at_ms.saturating_sub(10_000),
            block.at_ms + block.unblock_after_ms + 120_000,
        )
    });

    // Spaces.
    let mut rng = Rng::stream(seed, "spaces");
    let friends_of = |account: &str| -> BTreeSet<String> {
        friendships
            .iter()
            .filter(|friendship| friendship.at_ms.is_none())
            .filter_map(|friendship| {
                if friendship.requester == account {
                    Some(friendship.target.clone())
                } else if friendship.target == account {
                    Some(friendship.requester.clone())
                } else {
                    None
                }
            })
            .collect()
    };
    let mut spaces = Vec::new();
    let mut owners: Vec<String> = account_ids.clone();
    rng.shuffle(&mut owners);
    for index in 0..config.spaces.count as usize {
        let owner = owners[index % owners.len()].clone();
        let id = format!("s{}", index + 1);
        let history = if rng.chance(config.spaces.from_grant_share) {
            "from_grant"
        } else {
            "all_retained"
        };
        let extra = rng.range(
            u64::from(config.spaces.extra_channels_min),
            u64::from(config.spaces.extra_channels_max),
        );
        let extra_channels = (0..extra)
            .map(|channel| format!("chat-{}", channel + 2))
            .collect();
        let mut candidates: Vec<String> = account_ids
            .iter()
            .filter(|account| **account != owner)
            .cloned()
            .collect();
        rng.shuffle(&mut candidates);
        let mut members: Vec<PlanMember> = Vec::new();
        for account in candidates {
            if !rng.chance(config.spaces.member_share) {
                continue;
            }
            let late = rng.chance(config.spaces.late_join_share);
            let via = if rng.chance(config.spaces.link_join_share) {
                if rng.chance(config.spaces.approval_link_share) {
                    "approval_link"
                } else {
                    "link"
                }
            } else {
                "invite"
            };
            let friends = friends_of(&account);
            let inviter = std::iter::once(owner.clone())
                .chain(
                    members
                        .iter()
                        .filter(|member| member.at_ms.is_none())
                        .map(|member| member.account.clone()),
                )
                .find(|candidate| friends.contains(candidate))
                .unwrap_or_else(|| owner.clone());
            let join_history = ["all", "last_30_days", "last_7_days"][rng.index(3)].to_owned();
            members.push(PlanMember {
                account,
                via: via.to_owned(),
                inviter,
                at_ms: late.then(|| rng.range(window(0.1), window(0.55))),
                join_history,
            });
        }
        // At least two members from the start, so channels talk early, and
        // (when late joins are wanted) one late joiner, so the history rule
        // of the Space is exercised.
        let early = members
            .iter()
            .filter(|member| member.at_ms.is_none())
            .count();
        for member in members.iter_mut().take(2usize.saturating_sub(early)) {
            member.at_ms = None;
        }
        if config.spaces.late_join_share > 0.0
            && members.len() >= 3
            && members.iter().all(|member| member.at_ms.is_none())
            && let Some(last) = members.last_mut()
        {
            last.at_ms = Some(rng.range(window(0.1), window(0.55)));
        }
        let join_policy = if members.iter().any(|member| member.via != "invite") {
            "open"
        } else {
            "invite_only"
        };
        spaces.push(PlanSpace {
            id,
            owner: owner.clone(),
            name: format!("Swarm {} {}", index + 1, words(&mut rng, 1)),
            history: history.to_owned(),
            join_policy: join_policy.to_owned(),
            extra_channels,
            extra_voice_channels: Vec::new(),
            members,
            roles: Vec::new(),
            kick: None,
            leave: None,
            pins: Vec::new(),
            new_channels: Vec::new(),
        });
    }
    let setup_members = |space: &PlanSpace| -> Vec<String> {
        space
            .members
            .iter()
            .filter(|member| member.at_ms.is_none())
            .map(|member| member.account.clone())
            .collect()
    };
    let space_count = spaces.len();
    for index in 0..(config.spaces.role_changes as usize).min(space_count) {
        let candidates = setup_members(&spaces[index]);
        if let Some(target) = rng.pick(&candidates).cloned() {
            spaces[index].roles.push(PlanRole {
                name: "moderators".to_owned(),
                permissions: ROLE_PERMISSIONS
                    .iter()
                    .map(|name| (*name).to_owned())
                    .collect(),
                target,
                at_ms: window(0.3),
            });
        }
    }
    for index in 0..(config.spaces.kicks as usize).min(space_count) {
        let space = &spaces[index];
        let role_targets: BTreeSet<&String> = space.roles.iter().map(|role| &role.target).collect();
        let candidates: Vec<String> = setup_members(space)
            .into_iter()
            .filter(|account| !role_targets.contains(account))
            .collect();
        if candidates.len() >= 2
            && let Some(account) = rng.pick(&candidates).cloned()
        {
            spaces[index].kick = Some(PlanRemoval {
                account,
                at_ms: window(0.65),
            });
        }
    }
    for offset in 0..(config.spaces.leaves as usize).min(space_count) {
        let index = space_count - 1 - offset;
        let space = &spaces[index];
        let taken: BTreeSet<&String> = space
            .roles
            .iter()
            .map(|role| &role.target)
            .chain(space.kick.iter().map(|kick| &kick.account))
            .collect();
        let candidates: Vec<String> = setup_members(space)
            .into_iter()
            .filter(|account| !taken.contains(account))
            .collect();
        if candidates.len() >= 2
            && let Some(account) = rng.pick(&candidates).cloned()
        {
            spaces[index].leave = Some(PlanRemoval {
                account,
                at_ms: window(0.7),
            });
        }
    }

    // DMs.
    let mut rng = Rng::stream(seed, "dms");
    let mut dms = Vec::new();
    if !friend_edges.is_empty() {
        for index in 0..config.dms.messages {
            let key = format!("dm{index:04}");
            let mut chosen = None;
            for _ in 0..20 {
                let (a, b, from_ms) = &friend_edges[rng.index(friend_edges.len())];
                let at = rng.range((*from_ms).max(window(0.02)), window(0.9));
                let pair = pair_key(a, b);
                if block_window.as_ref().is_some_and(|(blocked, start, end)| {
                    *blocked == pair && at >= *start && at <= *end
                }) {
                    continue;
                }
                if at > window(0.9) {
                    continue;
                }
                let (from, to) = if rng.chance(0.5) { (a, b) } else { (b, a) };
                chosen = Some((from.clone(), to.clone(), at));
                break;
            }
            let Some((from, to, at)) = chosen else {
                continue;
            };
            let nonce_value = nonce::item_nonce(seed, &key);
            let word_count = rng.range(2, 12);
            let text = format!(
                "{} {}",
                nonce::item_marker(&nonce_value),
                words(&mut rng, word_count)
            );
            let devices = device_count[&from];
            let device_pref = u32::try_from(rng.below(u64::from(devices))).unwrap_or(0);
            let files = files(&mut rng, config, &nonce_value, config.dms.attachment_prob);
            let edit = rng.chance(config.dms.edit_prob).then(|| {
                let edit_nonce = nonce::edit_nonce(seed, &key);
                let edit_device = if devices > 1 && rng.chance(config.dms.cross_device_edit_prob) {
                    (device_pref
                        + 1
                        + u32::try_from(rng.below(u64::from(devices - 1))).unwrap_or(0))
                        % devices
                } else {
                    device_pref
                };
                PlanEdit {
                    at_ms: (at + rng.range(5_000, 30_000)).min(window(0.97)),
                    device_pref: edit_device,
                    text: format!("{} {} edited", text, nonce::edit_marker(&edit_nonce)),
                    nonce: edit_nonce,
                }
            });
            let delete_at_ms = rng
                .chance(config.dms.delete_prob)
                .then(|| (at + rng.range(35_000, 60_000)).min(window(0.98)));
            let mut reactions = Vec::new();
            if rng.chance(config.dms.react_prob) {
                let by = if rng.chance(0.8) {
                    to.clone()
                } else {
                    from.clone()
                };
                reactions.push(PlanReaction {
                    device_pref: u32::try_from(rng.below(u64::from(device_count[&by])))
                        .unwrap_or(0),
                    by,
                    emoji: (*rng.pick(&EMOJIS).unwrap_or(&"👍")).to_owned(),
                    at_ms: (at + rng.range(3_000, 30_000)).min(window(0.97)),
                });
            }
            dms.push(PlanDm {
                key,
                nonce: nonce_value,
                from,
                to,
                device_pref,
                at_ms: at,
                text,
                files,
                edit,
                delete_at_ms,
                delete_device_pref: None,
                reactions,
            });
        }
    }

    // Channel messages.
    let mut rng = Rng::stream(seed, "space-messages");
    let mut space_msgs: Vec<PlanSpaceMsg> = Vec::new();
    let member_window = |space: &PlanSpace, account: &str| -> Option<(u64, u64)> {
        let end = space
            .kick
            .iter()
            .chain(space.leave.iter())
            .find(|removal| removal.account == account)
            .map_or(u64::MAX, |removal| removal.at_ms.saturating_sub(20_000));
        if space.owner == account {
            return Some((0, end));
        }
        space
            .members
            .iter()
            .find(|member| member.account == account)
            .map(|member| (member.at_ms.map_or(0, |at| at + 45_000), end))
    };
    if !spaces.is_empty() {
        for index in 0..config.spaces.messages {
            let key = format!("sm{index:04}");
            let space = &spaces[rng.index(spaces.len())];
            let at = rng.range(window(0.02), window(0.9));
            let eligible: Vec<String> = std::iter::once(space.owner.clone())
                .chain(space.members.iter().map(|member| member.account.clone()))
                .filter(|account| {
                    member_window(space, account)
                        .is_some_and(|(start, end)| at >= start && at <= end)
                })
                .collect();
            let Some(author) = rng.pick(&eligible).cloned() else {
                continue;
            };
            let nonce_value = nonce::item_nonce(seed, &key);
            let word_count = rng.range(2, 14);
            let text = format!(
                "{} {}",
                nonce::item_marker(&nonce_value),
                words(&mut rng, word_count)
            );
            let channel = u32::try_from(rng.index(space.text_channel_count())).unwrap_or(0);
            let devices = device_count[&author];
            let device_pref = u32::try_from(rng.below(u64::from(devices))).unwrap_or(0);
            let files = files(
                &mut rng,
                config,
                &nonce_value,
                config.spaces.attachment_prob,
            );
            let edit = rng.chance(config.spaces.edit_prob).then(|| {
                let edit_nonce = nonce::edit_nonce(seed, &key);
                PlanEdit {
                    at_ms: (at + rng.range(5_000, 30_000)).min(window(0.97)),
                    device_pref: u32::try_from(rng.below(u64::from(devices))).unwrap_or(0),
                    text: format!("{} {} edited", text, nonce::edit_marker(&edit_nonce)),
                    nonce: edit_nonce,
                }
            });
            let delete_at_ms = rng
                .chance(config.spaces.delete_prob)
                .then(|| (at + rng.range(35_000, 60_000)).min(window(0.98)));
            let mut reactions = Vec::new();
            if rng.chance(config.spaces.react_prob) {
                let react_at = (at + rng.range(3_000, 40_000)).min(window(0.97));
                let reactors: Vec<String> = std::iter::once(space.owner.clone())
                    .chain(space.members.iter().map(|member| member.account.clone()))
                    .filter(|account| {
                        member_window(space, account)
                            .is_some_and(|(start, end)| react_at >= start && react_at <= end)
                    })
                    .collect();
                let count = rng.range(1, 3);
                let mut used = BTreeSet::new();
                for _ in 0..count {
                    if let Some(by) = rng.pick(&reactors).cloned()
                        && used.insert(by.clone())
                    {
                        reactions.push(PlanReaction {
                            device_pref: u32::try_from(rng.below(u64::from(device_count[&by])))
                                .unwrap_or(0),
                            by,
                            emoji: (*rng.pick(&EMOJIS).unwrap_or(&"👍")).to_owned(),
                            at_ms: react_at + rng.range(0, 5_000),
                        });
                    }
                }
            }
            space_msgs.push(PlanSpaceMsg {
                key,
                nonce: nonce_value,
                space: space.id.clone(),
                channel,
                author,
                device_pref,
                at_ms: at,
                text,
                files,
                edit,
                delete_at_ms,
                delete_device_pref: None,
                reactions,
                reply_to: None,
                mentions: Vec::new(),
                typing_ms: 0,
            });
        }
    }
    for space in &mut spaces {
        let mut candidates: Vec<&PlanSpaceMsg> = space_msgs
            .iter()
            .filter(|message| message.space == space.id && message.delete_at_ms.is_none())
            .collect();
        candidates.sort_by_key(|message| message.at_ms);
        for _ in 0..config.spaces.pins_per_space {
            if candidates.is_empty() {
                break;
            }
            let message = candidates.remove(rng.index(candidates.len()));
            space.pins.push(PlanPin {
                message: message.key.clone(),
                at_ms: (message.at_ms + 20_000).min(window(0.97)),
                device_pref: None,
            });
        }
    }

    // Voice, one device in voice per account at a time (the app's one
    // voice session per account; `voice_policy`).
    let mut voice = plan_voice(
        config,
        &mut spaces,
        &accounts,
        window(config.voice.start_share),
        window(config.voice.end_share),
    );
    super::voice_policy::one_session_per_account(&mut voice, &spaces, &accounts);
    let voice_devices: BTreeSet<String> = voice
        .iter()
        .flat_map(|space| {
            space
                .speakers
                .iter()
                .map(|speaker| speaker.device.clone())
                .chain(space.sessions.iter().map(|session| session.device.clone()))
                .collect::<Vec<_>>()
        })
        .collect();

    // Churn (never a device in voice: a voice window measures the network,
    // not a crash).
    let mut rng = Rng::stream(seed, "churn");
    let mut churn = Vec::new();
    if config.churn.enabled {
        let mut pool: Vec<String> = devices
            .iter()
            .map(|device| device.id.clone())
            .filter(|device| !voice_devices.contains(device))
            .collect();
        rng.shuffle(&mut pool);
        #[allow(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            clippy::cast_precision_loss
        )]
        let count = ((pool.len() as f64) * config.churn.device_share)
            .round()
            .max(1.0) as usize;
        for device in pool.into_iter().take(count) {
            let mut next_free = window(0.05);
            for _ in 0..config.churn.cycles.max(1) {
                let down_ms =
                    rng.range(config.churn.min_offline_s, config.churn.max_offline_s) * 1_000;
                let latest = window(0.85).saturating_sub(down_ms);
                if next_free > latest {
                    break;
                }
                let at = rng.range(next_free, latest);
                churn.push(PlanChurn {
                    device: device.clone(),
                    at_ms: at,
                    down_ms,
                    mode: if rng.chance(config.churn.kill_share) {
                        "kill".to_owned()
                    } else {
                        "quit".to_owned()
                    },
                });
                next_free = at + down_ms + 30_000;
            }
        }
        churn.sort_by_key(|event| event.at_ms);
    }

    let mut plan = Plan {
        coverage: config.coverage.clone(),
        seed,
        activity_ms,
        persons,
        accounts,
        devices,
        friendships,
        declines,
        block,
        spaces,
        dms,
        space_msgs,
        churn,
        voice,
        moderation: Vec::new(),
        deferred_accounts: Vec::new(),
    };
    plan.moderation = super::moderation::plan::generate(config, &plan);
    plan
}

/// The voice plan: the Spaces with the most members that stay throughout,
/// a speaker device per channel, and listener sessions that never overlap
/// on one device.
fn plan_voice(
    config: &Config,
    spaces: &mut [PlanSpace],
    accounts: &[PlanAccount],
    start_ms: u64,
    end_ms: u64,
) -> Vec<PlanVoice> {
    let voice = &config.voice;
    if !voice.enabled || voice.spaces == 0 || end_ms <= start_ms + 10_000 {
        return Vec::new();
    }
    let mut rng = Rng::stream(config.seed, "voice");
    let devices_of = |account: &str| -> Vec<String> {
        accounts
            .iter()
            .find(|candidate| candidate.id == account)
            .map(|candidate| candidate.devices.clone())
            .unwrap_or_default()
    };
    // Accounts in the Space from the start to the end.
    let steady = |space: &PlanSpace| -> Vec<String> {
        let removed: BTreeSet<&String> = space
            .kick
            .iter()
            .chain(space.leave.iter())
            .map(|removal| &removal.account)
            .collect();
        std::iter::once(space.owner.clone())
            .chain(
                space
                    .members
                    .iter()
                    .filter(|member| member.at_ms.is_none())
                    .map(|member| member.account.clone()),
            )
            .filter(|account| !removed.contains(account))
            .collect()
    };
    let mut order: Vec<usize> = (0..spaces.len()).collect();
    order.sort_by_key(|index| std::cmp::Reverse(steady(&spaces[*index]).len()));
    let mut planned = Vec::new();
    for index in order.into_iter().take(voice.spaces as usize) {
        let accounts_in = steady(&spaces[index]);
        let mut pool: Vec<(String, String)> = accounts_in
            .iter()
            .flat_map(|account| {
                devices_of(account)
                    .into_iter()
                    .map(move |device| (account.clone(), device))
            })
            .collect();
        if pool.len() < 2 {
            continue;
        }
        rng.shuffle(&mut pool);
        let channel_count = if voice.second_channel && pool.len() >= 4 {
            2
        } else {
            1
        };
        let mut channels = vec!["general-voice".to_owned()];
        if channel_count == 2 {
            channels.push("voice-2".to_owned());
            spaces[index]
                .extra_voice_channels
                .push("voice-2".to_owned());
        }
        // Speakers are first devices (an account's creating device, or its
        // only one), which never wait on a sibling's catch-up.
        let mut speakers = Vec::new();
        for channel in 0..channel_count {
            let position = pool
                .iter()
                .position(|(account, device)| devices_of(account).first() == Some(device))
                .unwrap_or(0);
            let (account, device) = pool.remove(position);
            speakers.push(PlanVoiceSpeaker {
                channel: u32::try_from(channel).unwrap_or(0),
                account,
                device,
            });
        }
        let mut busy: BTreeMap<String, Vec<(u64, u64)>> = BTreeMap::new();
        let mut sessions = Vec::new();
        for channel in 0..channel_count {
            for _ in 0..voice.sessions_per_channel {
                let quick = rng.chance(voice.quick_share);
                let stay_ms = if quick {
                    rng.range(3_000, 10_000)
                } else {
                    rng.range(voice.stay_min_s, voice.stay_max_s) * 1_000
                };
                let latest = end_ms.saturating_sub(stay_ms + 5_000);
                if latest <= start_ms + 2_000 {
                    continue;
                }
                let join_ms = rng.range(start_ms + 2_000, latest);
                let leave_ms = join_ms + stay_ms;
                let Some((account, device)) = (0..20).find_map(|_| {
                    let candidate = rng.pick(&pool)?.clone();
                    let free = busy.get(&candidate.1).is_none_or(|spans| {
                        spans
                            .iter()
                            .all(|(from, to)| leave_ms + 3_000 < *from || join_ms > *to + 3_000)
                    });
                    free.then_some(candidate)
                }) else {
                    continue;
                };
                busy.entry(device.clone())
                    .or_default()
                    .push((join_ms, leave_ms));
                let switch =
                    (!quick && channel_count == 2 && rng.chance(voice.switch_share)).then(|| {
                        PlanVoiceSwitch {
                            at_ms: join_ms + stay_ms / 2,
                            to: u32::try_from(1 - channel).unwrap_or(0),
                        }
                    });
                let mut mutes = Vec::new();
                if !quick && rng.chance(voice.mute_share) {
                    let muted_at = join_ms + rng.range(stay_ms / 5, stay_ms / 2);
                    let unmuted_at = muted_at + rng.range(3_000, (stay_ms / 3).max(4_000));
                    if unmuted_at + 2_000 < leave_ms {
                        mutes.push((muted_at, true));
                        mutes.push((unmuted_at, false));
                    }
                }
                sessions.push(PlanVoiceSession {
                    id: format!("v{}-{}", spaces[index].id, sessions.len()),
                    account,
                    device,
                    channel: u32::try_from(channel).unwrap_or(0),
                    join_ms,
                    leave_ms,
                    switch,
                    mutes,
                    quick,
                });
            }
        }
        sessions.sort_by_key(|session| session.join_ms);
        planned.push(PlanVoice {
            space: spaces[index].id.clone(),
            channels,
            start_ms,
            end_ms,
            speakers,
            sessions,
        });
    }
    planned
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn same_seed_same_plan() {
        let config = Config::smoke();
        let first = serde_json::to_string(&generate(&config)).unwrap();
        let second = serde_json::to_string(&generate(&config)).unwrap();
        assert_eq!(first, second);
        let mut other = config;
        other.seed += 1;
        assert_ne!(first, serde_json::to_string(&generate(&other)).unwrap());
    }

    #[test]
    fn default_plan_has_the_requested_population() {
        let plan = generate(&Config::default());
        assert_eq!(plan.persons.len(), 34);
        assert_eq!(plan.accounts.len(), 40);
        assert_eq!(plan.devices.len(), 56);
        assert!(!plan.friendships.is_empty());
        assert_eq!(plan.spaces.len(), 6);
        assert!(plan.dms.len() > 500);
        assert!(plan.space_msgs.len() > 500);
        let smoke = generate(&Config::smoke());
        assert_eq!(smoke.devices.len(), 8);
        assert_eq!(smoke.persons.len(), 5);
    }
}
