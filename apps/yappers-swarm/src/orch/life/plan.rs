//! The life schedule (`life-plan.json`): a seeded action per person at a
//! realistic pace, with long quiet periods. Unlike the fixed plan, the
//! sequence is a stream of decisions -- friend requests through codes or a
//! link found in a chat, Space links shared inside messages, groups, blocks,
//! moderation, polls, voice and device churn -- and every follow-up (a
//! friend decision, an unblock, an unban, a rejoin, a voice leave) is
//! scheduled by the action that starts it. The world here is the planner's
//! expected one; [`super::ledger`] records what actually happened.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

use crate::{
    config::Config,
    nonce,
    orch::plan::{self, Plan, PlanDevice, PlanFile},
    prng::Rng,
};

/// The actions the weighted loop may draw. Follow-ups use their own names.
pub const ACTION_KINDS: [&str; 28] = [
    "dm",
    "group_message",
    "friend_request",
    "share_space_invite",
    "create_group",
    "leave_group",
    "block",
    "remove_friend",
    "create_space",
    "join_space",
    "post",
    "reply",
    "react",
    "edit",
    "send_file",
    "create_poll",
    "vote",
    "voice_join",
    "leave_space",
    "rejoin_space",
    "promote",
    "demote",
    "kick",
    "ban",
    "device_offline",
    "device_restart",
    "pair_device",
    "remove_device",
];

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LifePlan {
    pub seed: u64,
    pub activity_ms: u64,
    pub actions: Vec<LifeAction>,
    /// Checkpoint times (offsets into the activity window).
    pub checkpoints: Vec<u64>,
    /// Devices started unpaired, for a later `pair_device`.
    pub spares: Vec<SpareDevice>,
    pub notes: Vec<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SpareDevice {
    pub account: String,
    pub device: String,
}

/// One planned decision or follow-up. `space` names a life Space or group
/// (`group` says which); `item` is the item nonce a reply, edit, reaction,
/// vote or join refers to.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LifeAction {
    pub id: String,
    pub at_ms: u64,
    pub kind: String,
    pub actor: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub device: Option<String>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub peer: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub space: String,
    #[serde(default, skip_serializing_if = "is_false")]
    pub group: bool,
    #[serde(default, skip_serializing_if = "is_zero")]
    pub channel: u32,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub item: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub text: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub files: Vec<PlanFile>,
    /// `short`, `permanent`, `invite`, `join_link` or `invite_link`.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub method: String,
    #[serde(default, skip_serializing_if = "is_false")]
    pub approval: bool,
    #[serde(default, skip_serializing_if = "is_false")]
    pub approve: bool,
    /// `accept`, `decline` or `ignore`.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub decision: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub role: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub history: String,
    #[serde(default, skip_serializing_if = "is_zero_u64")]
    pub down_ms: u64,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub options: Vec<String>,
    #[serde(default, skip_serializing_if = "is_zero_u64")]
    pub choice: u64,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub note: String,
    /// A required oracle probe: a skip or failure is a hard coverage
    /// finding, never a silent pass.
    #[serde(default, skip_serializing_if = "is_false")]
    pub required: bool,
    /// Extra text channels the Space must create (`general-chat` is always
    /// first and is not repeated here).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub extra_channels: Vec<String>,
}

fn is_false(value: &bool) -> bool {
    !*value
}
fn is_zero(value: &u32) -> bool {
    *value == 0
}
fn is_zero_u64(value: &u64) -> bool {
    *value == 0
}

/// The planner's expected world; it only decides which actions make sense.
#[derive(Clone, Debug, Default)]
struct World {
    accounts: Vec<String>,
    person_of: BTreeMap<String, String>,
    devices: BTreeMap<String, Vec<String>>,
    spares: BTreeMap<String, Vec<String>>,
    friends: BTreeSet<(String, String)>,
    /// Pairs a later scripted flow needs to stay friends (a kick or ban
    /// target, or a leave/rejoin). Random blocks and removals skip them.
    reserved: BTreeSet<(String, String)>,
    /// Canonical pairs that already had a friend request, accepted or not.
    /// Asking again in either direction can leave two crossed outgoing
    /// requests that neither side can accept.
    requested: BTreeSet<(String, String)>,
    /// Message nonces a random edit already changed. A second edit of the
    /// same message fails because the product keys the edit by its original
    /// nonce.
    edited: BTreeSet<String>,
    pending: BTreeMap<(String, String), String>,
    blocked: BTreeSet<(String, String)>,
    spaces: BTreeMap<String, WSpace>,
    groups: BTreeMap<String, WGroup>,
    posts: BTreeMap<String, Vec<WPost>>,
    /// Last space message the plan puts in each Space or group. A leave is
    /// kept clear of it so a member does not lose a message it was eligible
    /// for at send time.
    last_message: BTreeMap<String, u64>,
    polls: Vec<WPoll>,
    roles: BTreeMap<String, BTreeMap<String, String>>,
    down: BTreeMap<String, Vec<(u64, u64)>>,
    next_space: u32,
    next_group: u32,
}

#[derive(Clone, Debug)]
struct WSpace {
    owner: String,
    history: String,
    join_policy: String,
    members: BTreeSet<String>,
    channels: Vec<String>,
}

#[derive(Clone, Debug)]
struct WGroup {
    owner: String,
    members: BTreeSet<String>,
}

#[derive(Clone, Debug)]
struct WPost {
    nonce: String,
    author: String,
    channel: u32,
}

#[derive(Clone, Debug)]
struct WPoll {
    nonce: String,
    space: String,
    channel: u32,
    options: Vec<String>,
    voters: BTreeSet<String>,
}

fn pair(a: &str, b: &str) -> (String, String) {
    if a < b {
        (a.to_owned(), b.to_owned())
    } else {
        (b.to_owned(), a.to_owned())
    }
}

fn planned_join(approval: bool, approve: bool) -> bool {
    !approval || approve
}

fn add_planned_member(
    world: &mut World,
    space: &str,
    group: bool,
    peer: &str,
    approval: bool,
    approve: bool,
) {
    if !planned_join(approval, approve) {
        return;
    }
    if group {
        if let Some(state) = world.groups.get_mut(space) {
            state.members.insert(peer.to_owned());
        }
    } else if let Some(state) = world.spaces.get_mut(space) {
        state.members.insert(peer.to_owned());
    }
}

fn is_friend(world: &World, a: &str, b: &str) -> bool {
    world.friends.contains(&pair(a, b))
}

fn is_blocked(world: &World, a: &str, b: &str) -> bool {
    world.blocked.contains(&pair(a, b))
}

/// A block pair where the blocker has one device. A two-device blocker's
/// sibling view can reject the owed removal and make the product refuse an
/// otherwise valid block.
fn choose_block_pair(world: &World, rng: &mut Rng, actor: &str) -> Option<(String, String)> {
    let mut candidates: Vec<(String, String)> = world
        .friends
        .iter()
        .filter(|(a, b)| a == actor || b == actor)
        .filter(|(a, b)| !world.reserved.contains(&pair(a, b)))
        .filter_map(|(a, b)| {
            let peer = if a == actor { b } else { a };
            if world
                .devices
                .get(peer)
                .is_none_or(|devices| devices.len() == 1)
            {
                Some((peer.clone(), actor.to_owned()))
            } else if world
                .devices
                .get(actor)
                .is_none_or(|devices| devices.len() == 1)
            {
                Some((actor.to_owned(), peer.clone()))
            } else {
                None
            }
        })
        .collect();
    rng.shuffle(&mut candidates);
    candidates.into_iter().next()
}

fn choose_unreserved_friend(world: &World, rng: &mut Rng, actor: &str) -> Option<String> {
    let mut candidates: Vec<String> = world
        .friends
        .iter()
        .filter(|(a, b)| a == actor || b == actor)
        .filter(|(a, b)| !world.reserved.contains(&pair(a, b)))
        .map(|(a, b)| if a == actor { b.clone() } else { a.clone() })
        .collect();
    rng.shuffle(&mut candidates);
    candidates.into_iter().next()
}

fn method_for(config: &Config, rng: &mut Rng) -> &'static str {
    // Short codes are published through pkarr and are not used on a
    // loopback run; the other two flows still exercise a code and a link.
    if config.local_only() {
        return if rng.chance(0.5) {
            "permanent"
        } else {
            "invite"
        };
    }
    let friends = &config.friends;
    let total = (friends.short_code_share + friends.permanent_code_share).max(f64::EPSILON);
    let draw = rng.unit() * total;
    if draw < friends.short_code_share {
        "short"
    } else {
        "permanent"
    }
}

fn history_for(config: &Config, rng: &mut Rng) -> String {
    if rng.chance(config.life.from_grant_share) {
        "from_grant".to_owned()
    } else {
        "all_retained".to_owned()
    }
}

fn word_text(rng: &mut Rng, label: &str, nonce_value: &str) -> String {
    let count = rng.range(2, 10);
    format!(
        "{} {} {label}",
        nonce::item_marker(nonce_value),
        plan::words(rng, count)
    )
}

fn actor_devices(world: &World, account: &str, at: u64) -> Vec<String> {
    world
        .devices
        .get(account)
        .cloned()
        .unwrap_or_default()
        .into_iter()
        .filter(|device| {
            world
                .down
                .get(device)
                .is_none_or(|spans| spans.iter().all(|(from, to)| at < *from || at > *to))
        })
        .collect()
}

fn pick_device(world: &World, rng: &mut Rng, account: &str, at: u64) -> Option<String> {
    rng.pick(&actor_devices(world, account, at)).cloned()
}

fn is_member(world: &World, space: &str, account: &str) -> bool {
    world
        .spaces
        .get(space)
        .is_some_and(|space| space.members.contains(account))
        || world
            .groups
            .get(space)
            .is_some_and(|group| group.members.contains(account))
}

fn members_of(world: &World, space: &str) -> BTreeSet<String> {
    world
        .spaces
        .get(space)
        .map(|space| space.members.clone())
        .or_else(|| world.groups.get(space).map(|group| group.members.clone()))
        .unwrap_or_default()
}

fn channel_count(world: &World, space: &str) -> u32 {
    if let Some(space) = world.spaces.get(space) {
        u32::try_from(space.channels.len()).unwrap_or(1).max(1)
    } else {
        1
    }
}

fn latest_post(world: &World, space: &str, author: Option<&str>) -> Option<WPost> {
    world.posts.get(space).and_then(|posts| {
        posts
            .iter()
            .rev()
            .find(|post| author.is_none_or(|author| post.author == author))
            .cloned()
    })
}

fn any_post(world: &World, space: &str) -> Option<WPost> {
    world
        .posts
        .get(space)
        .and_then(|posts| posts.last().cloned())
}

fn followed(world: &World, actor: &str, peer: &str) -> bool {
    // Same person's second account is not a social target in this planner.
    world.person_of.get(actor) != world.person_of.get(peer)
}

fn choose_friend(world: &World, rng: &mut Rng, actor: &str) -> Option<String> {
    let candidates: Vec<String> = world
        .friends
        .iter()
        .filter_map(|(a, b)| {
            if a == actor {
                Some(b.clone())
            } else if b == actor {
                Some(a.clone())
            } else {
                None
            }
        })
        .collect();
    rng.pick(&candidates).cloned()
}

fn choose_stranger(world: &World, rng: &mut Rng, actor: &str) -> Option<String> {
    let candidates: Vec<String> = world
        .accounts
        .iter()
        .filter(|other| *other != actor)
        .filter(|other| followed(world, actor, other))
        .filter(|other| !is_friend(world, actor, other))
        .filter(|other| {
            !world
                .pending
                .contains_key(&(actor.to_owned(), (*other).clone()))
        })
        .filter(|other| !is_blocked(world, actor, other))
        .cloned()
        .collect();
    rng.pick(&candidates).cloned()
}

fn choose_nonmember_friend(
    world: &World,
    rng: &mut Rng,
    actor: &str,
    space: &str,
) -> Option<String> {
    let members = members_of(world, space);
    let candidates: Vec<String> = world
        .friends
        .iter()
        .filter_map(|(a, b)| {
            if a == actor {
                Some(b.clone())
            } else if b == actor {
                Some(a.clone())
            } else {
                None
            }
        })
        .filter(|peer| !members.contains(peer))
        .filter(|peer| !is_blocked(world, actor, peer))
        .collect();
    rng.pick(&candidates).cloned()
}

fn choose_space(world: &World, rng: &mut Rng, actor: &str, group: bool) -> Option<String> {
    let candidates: Vec<String> = if group {
        world
            .groups
            .iter()
            .filter(|(_, group)| group.members.contains(actor))
            .map(|(id, _)| id.clone())
            .collect()
    } else {
        world
            .spaces
            .iter()
            .filter(|(_, space)| space.members.contains(actor))
            .map(|(id, _)| id.clone())
            .collect()
    };
    rng.pick(&candidates).cloned()
}

/// Generates the life schedule over `plan`, adding the unpaired spares the
/// life loop may pair.
#[must_use]
#[allow(clippy::too_many_lines)]
pub fn generate(config: &Config, plan: &mut Plan) -> LifePlan {
    let mut world = World {
        accounts: plan
            .accounts
            .iter()
            .map(|account| account.id.clone())
            .collect(),
        person_of: plan
            .accounts
            .iter()
            .map(|account| (account.id.clone(), account.person.clone()))
            .collect(),
        devices: plan
            .accounts
            .iter()
            .map(|account| (account.id.clone(), account.devices.clone()))
            .collect(),
        ..World::default()
    };
    for friendship in &plan.friendships {
        world
            .friends
            .insert(pair(&friendship.requester, &friendship.target));
    }
    for space in &plan.spaces {
        let id = space.id.clone();
        world.spaces.insert(
            id.clone(),
            WSpace {
                owner: space.owner.clone(),
                history: space.history.clone(),
                join_policy: space.join_policy.clone(),
                members: std::iter::once(space.owner.clone())
                    .chain(
                        space
                            .members
                            .iter()
                            .filter(|member| member.at_ms.is_none())
                            .map(|member| member.account.clone()),
                    )
                    .collect(),
                channels: std::iter::once("general-chat".to_owned())
                    .chain(space.extra_channels.iter().cloned())
                    .collect(),
            },
        );
    }
    let mut actions = Vec::new();
    let mut rng = Rng::stream(config.seed, "life-plan");
    let spares = add_spares(config, plan, &mut world, &mut rng);
    let mut notes = Vec::new();
    prologue(config, &mut world, &mut actions, &mut rng, &mut notes);
    random_loop(config, &mut world, &mut actions, &mut rng);
    actions.sort_by_key(|action| (action.at_ms, action.id.clone()));
    end_main_dms_of_broken_friendships(plan, &actions);
    let checkpoints = checkpoints(config);
    LifePlan {
        seed: config.seed,
        activity_ms: plan.activity_ms,
        actions,
        checkpoints,
        spares,
        notes,
    }
}

/// A block or a removal ends the friendship for good: an unblock restores no contact
/// (ADR 0009), and the planner never asks the pair again. The main plan's DMs of that pair
/// are written without knowing this, so from the break on they are cut -- a DM, an edit, a
/// delete or a reaction sent after it is refused with `ContactNotAccepted` by design (the
/// 2026-12-06 intensive run s14: 144 `send_dm` and 29 `send_dm_files` failures, all between
/// pairs the life plan had blocked or removed).
fn end_main_dms_of_broken_friendships(plan: &mut Plan, actions: &[LifeAction]) {
    let mut broken: BTreeMap<(String, String), u64> = BTreeMap::new();
    for action in actions {
        if matches!(action.kind.as_str(), "block" | "remove_friend") {
            let at = broken
                .entry(pair(&action.actor, &action.peer))
                .or_insert(action.at_ms);
            *at = (*at).min(action.at_ms);
        }
    }
    plan.dms.retain_mut(|dm| {
        let Some(at) = broken.get(&pair(&dm.from, &dm.to)) else {
            return true;
        };
        if dm.at_ms >= *at {
            return false;
        }
        dm.reactions.retain(|reaction| reaction.at_ms < *at);
        if dm.edit.as_ref().is_some_and(|edit| edit.at_ms >= *at) {
            dm.edit = None;
        }
        if dm.delete_at_ms.is_some_and(|delete| delete >= *at) {
            dm.delete_at_ms = None;
            dm.delete_device_pref = None;
        }
        true
    });
}

fn add_spares(
    config: &Config,
    plan: &mut Plan,
    world: &mut World,
    rng: &mut Rng,
) -> Vec<SpareDevice> {
    let mut spares = Vec::new();
    if config.life.spare_devices == 0 {
        return spares;
    }
    let mut candidates: Vec<String> = plan
        .accounts
        .iter()
        .filter(|account| account.devices.len() == 1)
        .map(|account| account.id.clone())
        .collect();
    rng.shuffle(&mut candidates);
    for (used, account) in candidates.into_iter().enumerate() {
        if used >= config.life.spare_devices as usize {
            break;
        }
        let device = format!("{account}-s1");
        plan.devices.push(PlanDevice {
            id: device.clone(),
            account: account.clone(),
            index: 1,
            endpoint_mode: None,
        });
        world
            .spares
            .entry(account.clone())
            .or_default()
            .push(device.clone());
        spares.push(SpareDevice { account, device });
    }
    spares
}

fn checkpoints(config: &Config) -> Vec<u64> {
    let window = config.activity.duration_s * 1_000;
    let interval = config.life.checkpoint_every_s.max(10) * 1_000;
    let mut at = (window / 5).max(interval);
    let end = window.saturating_sub(window / 10);
    let mut checkpoints = Vec::new();
    while at < end {
        checkpoints.push(at);
        at += interval;
    }
    checkpoints
}

/// The scripted first act: every core flow happens once even in a five
/// minute run, with the seed choosing the people and a little of the order.
#[allow(clippy::too_many_lines)]
fn prologue(
    config: &Config,
    world: &mut World,
    actions: &mut Vec<LifeAction>,
    rng: &mut Rng,
    notes: &mut Vec<String>,
) {
    let window = config.activity.duration_s * 1_000;
    let mut people = world.accounts.clone();
    rng.shuffle(&mut people);
    if people.len() < 4 {
        notes.push("life prologue needs at least four accounts".to_owned());
        return;
    }
    let at = |share: f64| plan::frac(window, share);
    fn delay(rng: &mut Rng, low: u64, high: u64) -> u64 {
        rng.range(low * 1_000, high * 1_000)
    }

    // 1. A friend request through a permanent code and one through a link
    // carried in a DM; both accepted. A short code when the network has
    // pkarr.
    let pairs = [
        (people[0].clone(), people[1].clone(), "permanent"),
        (people[2].clone(), people[3].clone(), "invite"),
    ];
    let mut extra = if config.local_only() {
        None
    } else {
        people
            .get(4..6)
            .map(|slice| (slice[0].clone(), slice[1].clone(), "short"))
    };
    for (index, (requester, target, method)) in pairs.into_iter().chain(extra.take()).enumerate() {
        let at_ms = at(0.02) + index as u64 * 3_000;
        let decision_delay = delay(
            rng,
            config.life.friend_decision_min_s,
            config.life.friend_decision_max_s,
        );
        friend_request(
            actions,
            world,
            rng,
            &requester,
            &target,
            method,
            at_ms,
            decision_delay,
            "accept",
        );
    }

    // A spare pairs while the account has little history to catch up; the
    // same pairing late in the run has to copy a busy catalog and the
    // product gives up before the device is ready.
    if let Some((account, device)) = world
        .spares
        .iter()
        .find(|(_, devices)| !devices.is_empty())
        .map(|(account, devices)| (account.clone(), devices[0].clone()))
    {
        pair_device(actions, world, rng, &account, &device, at(0.03));
    }

    // 2. One Space, with an open link and an approval link shared in DMs.
    let owner = people[0].clone();
    let space = create_space(config, world, rng, &owner, at(0.06));
    let (space_history, space_policy) = world.spaces.get(&space).map_or_else(
        || ("all_retained".to_owned(), "open".to_owned()),
        |space| (space.history.clone(), space.join_policy.clone()),
    );
    actions.push(LifeAction {
        id: next_id(actions),
        at_ms: at(0.06),
        kind: "create_space".to_owned(),
        actor: owner.clone(),
        device: pick_device(world, rng, &owner, at(0.06)),
        space: space.clone(),
        history: space_history,
        method: space_policy,
        extra_channels: world
            .spaces
            .get(&space)
            .map(|space| space.channels.iter().skip(1).cloned().collect())
            .unwrap_or_default(),
        ..LifeAction::default()
    });
    // A Space owner can send a link to anyone; four members guarantee the
    // kick, ban, promote and rejoin steps even in the eight-person run.
    let mut space_friends: Vec<String> = people.iter().skip(1).take(4).cloned().collect();
    rng.shuffle(&mut space_friends);
    for (index, friend) in space_friends.iter().take(3).enumerate() {
        if !is_friend(world, &owner, friend)
            && !world.pending.contains_key(&(owner.clone(), friend.clone()))
        {
            friend_request(
                actions,
                world,
                rng,
                &owner,
                friend,
                "permanent",
                at(0.01) + index as u64 * 1_000,
                3_000,
                "accept",
            );
        }
        let approval = index == 1;
        let approve = index != 2;
        let join_after = delay(rng, config.life.join_min_s, config.life.join_max_s);
        share_and_join(
            actions,
            world,
            rng,
            &owner,
            friend,
            &space,
            false,
            approval,
            approve,
            at(0.08) + index as u64 * 4_000,
            join_after,
            config,
        );
    }
    // A pre-join message for the history-window check.
    post(
        actions,
        world,
        rng,
        &owner,
        &space,
        false,
        0,
        at(0.07),
        config,
        false,
        true,
    );
    // A poll and votes after the first join.
    poll(actions, world, rng, &owner, &space, false, at(0.16));
    for voter in space_friends.iter().take(2) {
        vote(actions, world, rng, voter, &space, false, at(0.19));
    }

    // 3. A group with a link shared in a DM and one message.
    let group_owner = people[4 % people.len()].clone();
    let group = create_group(world, rng, &group_owner);
    actions.push(LifeAction {
        id: next_id(actions),
        at_ms: at(0.22),
        kind: "create_group".to_owned(),
        actor: group_owner.clone(),
        device: pick_device(world, rng, &group_owner, at(0.22)),
        space: group.clone(),
        ..LifeAction::default()
    });
    let group_peer = choose_friend(world, rng, &group_owner).or_else(|| {
        people
            .iter()
            .find(|candidate| **candidate != group_owner)
            .cloned()
    });
    if let Some(peer) = group_peer {
        let join_after = delay(rng, config.life.join_min_s, config.life.join_max_s);
        share_and_join(
            actions,
            world,
            rng,
            &group_owner,
            &peer,
            &group,
            true,
            false,
            true,
            at(0.24),
            join_after,
            config,
        );
        post(
            actions,
            world,
            rng,
            &group_owner,
            &group,
            true,
            0,
            at(0.30),
            config,
            false,
            false,
        );
        if let Some(member) = world.groups.get(&group).and_then(|state| {
            state
                .members
                .iter()
                .find(|member| **member != group_owner)
                .cloned()
        }) {
            leave_space(actions, world, &member, &group, true, at(0.36));
        }
    }

    // 4. A voice room and a file in the Space.
    if let Some(member) = world.spaces.get(&space).and_then(|space| {
        space
            .members
            .iter()
            .find(|account| **account != owner)
            .cloned()
    }) {
        voice(
            actions,
            world,
            rng,
            &member,
            &space,
            false,
            at(0.32),
            config,
        );
        post(
            actions,
            world,
            rng,
            &member,
            &space,
            false,
            0,
            at(0.36),
            config,
            false,
            true,
        );
    }

    // 5. A block, a probe, a blocked friend request and an unblock.
    if let Some((blocker, blocked)) = choose_block_pair(world, rng, &owner) {
        let unblock_after = delay(rng, config.life.unblock_min_s, config.life.unblock_max_s);
        block_flow(
            actions,
            world,
            rng,
            &blocker,
            &blocked,
            at(0.40),
            unblock_after,
        );
    }

    // 6. A kick, a sentence posted after it, and a rejoin with a new link.
    if let Some(target) = member_other_than(world, &space, &owner) {
        let rejoin_after = delay(rng, config.life.rejoin_min_s, config.life.rejoin_max_s);
        kick_flow(
            actions,
            world,
            rng,
            &owner,
            &target,
            &space,
            false,
            "kick",
            at(0.46),
            rejoin_after,
            config,
        );
    }
    // 7. A ban: the old link fails, the unban and a new link work.
    if let Some(target) = member_other_than(world, &space, &owner) {
        let unban_after = delay(rng, config.life.unban_min_s, config.life.unban_max_s);
        let rejoin_after = delay(rng, config.life.rejoin_min_s, config.life.rejoin_max_s);
        ban_flow(
            actions,
            world,
            rng,
            &owner,
            &target,
            &space,
            at(0.54),
            unban_after,
            rejoin_after,
            config,
        );
    }

    // 8. Promote and demote, leave and rejoin.
    if let Some(target) = member_other_than(world, &space, &owner) {
        promote(
            actions,
            world,
            rng,
            &owner,
            &target,
            &space,
            false,
            at(0.62),
        );
        demote(actions, world, &owner, &target, &space, false, at(0.68));
    }
    if let Some(target) = member_other_than(world, &space, &owner) {
        leave_space(actions, world, &target, &space, false, at(0.70));
        let rejoin_after = delay(rng, config.life.rejoin_min_s, config.life.rejoin_max_s);
        rejoin_space(
            actions,
            world,
            rng,
            &owner,
            &target,
            &space,
            false,
            at(0.74),
            rejoin_after,
            config,
        );
    }

    // 9. Device churn and one device removed.
    if let Some(account) = world
        .devices
        .iter()
        .find(|(_, devices)| devices.len() > 1)
        .map(|(account, _)| account.clone())
    {
        device_churn(actions, world, rng, &account, at(0.78), config, false);
    }
    if let Some(account) = world
        .devices
        .iter()
        .find(|(_, devices)| devices.len() > 1)
        .map(|(account, _)| account.clone())
    {
        remove_device(actions, world, rng, &account, at(0.86));
    }
}

/// A friend request, its arrival and the target's decision.
#[allow(clippy::too_many_arguments)]
fn friend_request(
    actions: &mut Vec<LifeAction>,
    world: &mut World,
    rng: &mut Rng,
    requester: &str,
    target: &str,
    method: &str,
    at: u64,
    decide_after_ms: u64,
    decision: &str,
) {
    let method = if method == "invite" && !is_friend(world, requester, target) {
        "permanent"
    } else {
        method
    };
    if world.friends.contains(&pair(requester, target))
        || world.requested.contains(&pair(requester, target))
    {
        return;
    }
    world.requested.insert(pair(requester, target));
    let id = next_id(actions);
    let key = format!("{id}-friend");
    let nonce_value = nonce::item_nonce(at ^ action_seed(&id), &key);
    let text = if method == "invite" {
        format!(
            "{} friend invite for {target}",
            nonce::item_marker(&nonce_value)
        )
    } else {
        String::new()
    };
    actions.push(LifeAction {
        id,
        at_ms: at,
        kind: "friend_request".to_owned(),
        actor: requester.to_owned(),
        device: pick_device(world, rng, requester, at),
        peer: target.to_owned(),
        method: method.to_owned(),
        text,
        note: nonce_value.clone(),
        required: true,
        ..LifeAction::default()
    });
    world
        .pending
        .insert((requester.to_owned(), target.to_owned()), method.to_owned());
    let decision_at = at + decide_after_ms;
    actions.push(LifeAction {
        id: next_id(actions),
        at_ms: decision_at,
        kind: "friend_decision".to_owned(),
        actor: target.to_owned(),
        device: None,
        peer: requester.to_owned(),
        decision: decision.to_owned(),
        method: method.to_owned(),
        required: decision == "accept",
        ..LifeAction::default()
    });
    if decision == "accept" {
        world.friends.insert(pair(requester, target));
    }
    world
        .pending
        .remove(&(requester.to_owned(), target.to_owned()));
}

fn create_space(
    config: &Config,
    world: &mut World,
    rng: &mut Rng,
    owner: &str,
    _at: u64,
) -> String {
    world.next_space += 1;
    let id = format!("s{}", world.next_space);
    let extra = rng.range(0, 2);
    let mut channels = vec!["general-chat".to_owned()];
    for index in 0..extra {
        channels.push(format!("chat-{}", index + 2));
    }
    let history = history_for(config, rng);
    let join_policy = if rng.chance(0.7) {
        "open"
    } else {
        "invite_only"
    };
    world.spaces.insert(
        id.clone(),
        WSpace {
            owner: owner.to_owned(),
            history,
            join_policy: join_policy.to_owned(),
            members: BTreeSet::from([owner.to_owned()]),
            channels,
        },
    );
    id
}

fn create_group(world: &mut World, _rng: &mut Rng, owner: &str) -> String {
    world.next_group += 1;
    let id = format!("g{}", world.next_group);
    world.groups.insert(
        id.clone(),
        WGroup {
            owner: owner.to_owned(),
            members: BTreeSet::from([owner.to_owned()]),
        },
    );
    id
}

#[allow(clippy::too_many_arguments)]
fn share_and_join(
    actions: &mut Vec<LifeAction>,
    world: &mut World,
    rng: &mut Rng,
    owner: &str,
    peer: &str,
    space: &str,
    group: bool,
    approval: bool,
    approve: bool,
    at: u64,
    join_after_ms: u64,
    config: &Config,
) {
    // A link travels in a DM, and the product only sends DMs between
    // accepted contacts. Planning a join from a link that cannot be
    // delivered would invent a member that then posts and votes without
    // access.
    if !is_friend(world, owner, peer) {
        return;
    }
    let method = if group {
        "invite_link"
    } else if world
        .spaces
        .get(space)
        .is_some_and(|space| space.join_policy == "open")
    {
        "join_link"
    } else {
        "invite_link"
    };
    // Only a join link into an approval-gated Space waits for an admin: a targeted
    // invite joins at once (2026-12-05 busy run: `life_link_join` expected a wait).
    let (approval, approve) = if method == "join_link" {
        (approval, approve)
    } else {
        (false, false)
    };
    let id = next_id(actions);
    let nonce_value = nonce::item_nonce(at ^ action_seed(&id), &format!("{id}-link"));
    actions.push(LifeAction {
        id,
        at_ms: at,
        kind: "share_space_invite".to_owned(),
        actor: owner.to_owned(),
        device: pick_device(world, rng, owner, at),
        peer: peer.to_owned(),
        space: space.to_owned(),
        group,
        channel: 0,
        text: format!("{} join us: ", nonce::item_marker(&nonce_value)),
        method: method.to_owned(),
        approval,
        approve,
        required: approval,
        note: nonce_value.clone(),
        ..LifeAction::default()
    });
    let join_at = at + join_after_ms;
    let history = if group {
        "all_retained".to_owned()
    } else {
        world
            .spaces
            .get(space)
            .map_or_else(|| "all_retained".to_owned(), |space| space.history.clone())
    };
    actions.push(LifeAction {
        id: next_id(actions),
        at_ms: join_at,
        kind: "join_from_message".to_owned(),
        actor: peer.to_owned(),
        device: None,
        peer: owner.to_owned(),
        space: space.to_owned(),
        group,
        item: nonce_value,
        method: method.to_owned(),
        approval,
        approve,
        history,
        required: approval,
        ..LifeAction::default()
    });
    add_planned_member(world, space, group, peer, approval, approve);
    let _ = config;
}

#[allow(clippy::too_many_arguments)]
fn post(
    actions: &mut Vec<LifeAction>,
    world: &mut World,
    rng: &mut Rng,
    actor: &str,
    space: &str,
    group: bool,
    channel: u32,
    at: u64,
    config: &Config,
    reply_to_previous: bool,
    with_file: bool,
) {
    if !is_member(world, space, actor) {
        return;
    }
    let id = next_id(actions);
    let nonce_value = nonce::item_nonce(at ^ action_seed(&id), &format!("{id}-post"));
    let text = word_text(
        rng,
        if reply_to_previous { "reply" } else { "hello" },
        &nonce_value,
    );
    let reply = reply_to_previous
        .then(|| any_post(world, space).map(|post| post.nonce))
        .flatten()
        .unwrap_or_default();
    let files = if with_file {
        plan::files(rng, config, &nonce_value, 1.0)
    } else {
        Vec::new()
    };
    actions.push(LifeAction {
        id,
        at_ms: at,
        kind: if reply_to_previous {
            "reply"
        } else if with_file {
            "send_file"
        } else {
            "post"
        }
        .to_owned(),
        actor: actor.to_owned(),
        device: pick_device(world, rng, actor, at),
        space: space.to_owned(),
        group,
        channel: channel % channel_count(world, space),
        item: reply,
        text,
        files,
        ..LifeAction::default()
    });
    world
        .posts
        .entry(space.to_owned())
        .or_default()
        .push(WPost {
            nonce: nonce_value,
            author: actor.to_owned(),
            channel,
        });
    world.last_message.insert(space.to_owned(), at);
}

fn poll(
    actions: &mut Vec<LifeAction>,
    world: &mut World,
    rng: &mut Rng,
    actor: &str,
    space: &str,
    group: bool,
    at: u64,
) {
    if !is_member(world, space, actor) || group {
        return;
    }
    let id = next_id(actions);
    let nonce_value = nonce::item_nonce(at ^ action_seed(&id), &format!("{id}-poll"));
    let options = vec!["yes".to_owned(), "no".to_owned(), "maybe".to_owned()];
    actions.push(LifeAction {
        id,
        at_ms: at,
        kind: "create_poll".to_owned(),
        actor: actor.to_owned(),
        device: pick_device(world, rng, actor, at),
        space: space.to_owned(),
        channel: 0,
        item: nonce_value.clone(),
        text: format!(
            "{} {}",
            nonce::item_marker(&nonce_value),
            plan::words(rng, 4)
        ),
        options: options.clone(),
        ..LifeAction::default()
    });
    world.polls.push(WPoll {
        nonce: nonce_value,
        space: space.to_owned(),
        channel: 0,
        options,
        voters: BTreeSet::new(),
    });
    world.last_message.insert(space.to_owned(), at);
}

fn vote(
    actions: &mut Vec<LifeAction>,
    world: &mut World,
    rng: &mut Rng,
    actor: &str,
    space: &str,
    group: bool,
    at: u64,
) {
    let Some(index) = world.polls.iter().position(|poll| {
        poll.space == space && !poll.voters.contains(actor) && is_member(world, space, actor)
    }) else {
        return;
    };
    let poll = world.polls[index].clone();
    let choice = rng.below(u64::try_from(poll.options.len()).unwrap_or(1));
    actions.push(LifeAction {
        id: next_id(actions),
        at_ms: at,
        kind: "vote".to_owned(),
        actor: actor.to_owned(),
        device: pick_device(world, rng, actor, at),
        space: space.to_owned(),
        group,
        channel: poll.channel,
        item: poll.nonce,
        choice,
        ..LifeAction::default()
    });
    world.polls[index].voters.insert(actor.to_owned());
    world.last_message.insert(space.to_owned(), at);
}

#[allow(clippy::too_many_arguments)]
fn voice(
    actions: &mut Vec<LifeAction>,
    world: &mut World,
    rng: &mut Rng,
    actor: &str,
    space: &str,
    group: bool,
    at: u64,
    config: &Config,
) {
    if !is_member(world, space, actor) || group {
        return;
    }
    let id = next_id(actions);
    let stay = rng.range(
        config.life.voice_min_s.max(1) * 1_000,
        config.life.voice_max_s.max(1) * 1_000,
    );
    actions.push(LifeAction {
        id: id.clone(),
        at_ms: at,
        kind: "voice_join".to_owned(),
        actor: actor.to_owned(),
        device: pick_device(world, rng, actor, at),
        space: space.to_owned(),
        ..LifeAction::default()
    });
    actions.push(LifeAction {
        id: next_id(actions),
        at_ms: at + stay,
        kind: "voice_leave".to_owned(),
        actor: actor.to_owned(),
        space: space.to_owned(),
        item: id,
        ..LifeAction::default()
    });
}

#[allow(clippy::too_many_arguments)]
fn block_flow(
    actions: &mut Vec<LifeAction>,
    world: &mut World,
    rng: &mut Rng,
    blocker: &str,
    blocked: &str,
    at: u64,
    unblock_after_ms: u64,
) {
    let id = next_id(actions);
    let probe_nonce = nonce::item_nonce(at ^ action_seed(&id), &format!("{id}-probe"));
    actions.push(LifeAction {
        id: id.clone(),
        at_ms: at,
        kind: "block".to_owned(),
        actor: blocker.to_owned(),
        device: pick_device(world, rng, blocker, at),
        peer: blocked.to_owned(),
        note: probe_nonce.clone(),
        required: true,
        ..LifeAction::default()
    });
    actions.push(LifeAction {
        id: next_id(actions),
        at_ms: at + 5_000,
        kind: "block_probe_dm".to_owned(),
        actor: blocked.to_owned(),
        peer: blocker.to_owned(),
        text: format!("{} probe while blocked", nonce::item_marker(&probe_nonce)),
        note: probe_nonce,
        required: true,
        ..LifeAction::default()
    });
    actions.push(LifeAction {
        id: next_id(actions),
        at_ms: at + 8_000,
        kind: "blocked_friend_request".to_owned(),
        actor: blocked.to_owned(),
        peer: blocker.to_owned(),
        required: true,
        ..LifeAction::default()
    });
    world.requested.insert(pair(blocker, blocked));
    // A request already planned for this pair after the block would cross
    // the blocked request still pending on the other side.
    actions.retain(|action| {
        !(matches!(action.kind.as_str(), "friend_request" | "friend_decision")
            && pair(&action.actor, &action.peer) == pair(blocker, blocked)
            && action.at_ms >= at)
    });
    let unblock_at = at + unblock_after_ms;
    actions.push(LifeAction {
        id: next_id(actions),
        at_ms: unblock_at,
        kind: "unblock".to_owned(),
        actor: blocker.to_owned(),
        peer: blocked.to_owned(),
        required: true,
        ..LifeAction::default()
    });
    world.friends.remove(&pair(blocker, blocked));
    world.blocked.insert(pair(blocker, blocked));
    world
        .pending
        .remove(&(blocked.to_owned(), blocker.to_owned()));
}

fn member_other_than(world: &World, space: &str, owner: &str) -> Option<String> {
    let members = world.spaces.get(space)?.members.iter();
    members
        .clone()
        .find(|member| *member != owner && is_friend(world, owner, member))
        .or_else(|| members.into_iter().find(|member| *member != owner))
        .cloned()
}

#[allow(clippy::too_many_arguments)]
fn kick_flow(
    actions: &mut Vec<LifeAction>,
    world: &mut World,
    rng: &mut Rng,
    owner: &str,
    target: &str,
    space: &str,
    group: bool,
    kind: &str,
    at: u64,
    rejoin_after_ms: u64,
    _config: &Config,
) {
    world.reserved.insert(pair(owner, target));
    actions.push(LifeAction {
        id: next_id(actions),
        at_ms: at,
        kind: kind.to_owned(),
        actor: owner.to_owned(),
        device: pick_device(world, rng, owner, at),
        peer: target.to_owned(),
        space: space.to_owned(),
        group,
        required: true,
        ..LifeAction::default()
    });
    actions.push(LifeAction {
        id: next_id(actions),
        at_ms: at + 8_000,
        kind: "removal_sentinel".to_owned(),
        actor: owner.to_owned(),
        space: space.to_owned(),
        group,
        text: format!(
            "{} after the {kind}",
            nonce::item_marker(&nonce::item_nonce(at, &format!("{space}-{kind}-sentinel")))
        ),
        required: true,
        ..LifeAction::default()
    });
    let rejoin_at = at + rejoin_after_ms;
    actions.push(LifeAction {
        id: next_id(actions),
        at_ms: rejoin_at,
        kind: "rejoin_after_removal".to_owned(),
        actor: owner.to_owned(),
        peer: target.to_owned(),
        space: space.to_owned(),
        group,
        history: if group {
            "all_retained".to_owned()
        } else {
            world
                .spaces
                .get(space)
                .map_or_else(|| "all_retained".to_owned(), |space| space.history.clone())
        },
        required: true,
        ..LifeAction::default()
    });
    if let Some(state) = world.spaces.get_mut(space) {
        state.members.remove(target);
    }
}

#[allow(clippy::too_many_arguments)]
fn ban_flow(
    actions: &mut Vec<LifeAction>,
    world: &mut World,
    rng: &mut Rng,
    owner: &str,
    target: &str,
    space: &str,
    at: u64,
    unban_after_ms: u64,
    rejoin_after_ms: u64,
    _config: &Config,
) {
    world.reserved.insert(pair(owner, target));
    // A link made before the ban, so the old-link probe has one even for a
    // member who joined another way.
    let share_id = next_id(actions);
    let share_nonce =
        nonce::item_nonce(at ^ action_seed(&share_id), &format!("{share_id}-ban-link"));
    actions.push(LifeAction {
        id: share_id,
        at_ms: at.saturating_sub(5_000),
        kind: "share_space_invite".to_owned(),
        actor: owner.to_owned(),
        device: pick_device(world, rng, owner, at),
        peer: target.to_owned(),
        space: space.to_owned(),
        text: format!("{} pre-ban link: ", nonce::item_marker(&share_nonce)),
        method: "invite_link".to_owned(),
        note: share_nonce,
        ..LifeAction::default()
    });
    actions.push(LifeAction {
        id: next_id(actions),
        at_ms: at,
        kind: "ban".to_owned(),
        actor: owner.to_owned(),
        device: pick_device(world, rng, owner, at),
        peer: target.to_owned(),
        space: space.to_owned(),
        required: true,
        ..LifeAction::default()
    });
    actions.push(LifeAction {
        id: next_id(actions),
        at_ms: at + 8_000,
        kind: "removal_sentinel".to_owned(),
        actor: owner.to_owned(),
        space: space.to_owned(),
        text: format!(
            "{} after the ban",
            nonce::item_marker(&nonce::item_nonce(at, &format!("{space}-ban-sentinel")))
        ),
        required: true,
        ..LifeAction::default()
    });
    // The old-link attempt lands right after the ban and must fail.
    actions.push(LifeAction {
        id: next_id(actions),
        at_ms: at + 6_000,
        kind: "banned_old_link".to_owned(),
        actor: target.to_owned(),
        peer: owner.to_owned(),
        space: space.to_owned(),
        required: true,
        ..LifeAction::default()
    });
    let unban_at = at + unban_after_ms;
    actions.push(LifeAction {
        id: next_id(actions),
        at_ms: unban_at,
        kind: "unban".to_owned(),
        actor: owner.to_owned(),
        peer: target.to_owned(),
        space: space.to_owned(),
        required: true,
        ..LifeAction::default()
    });
    actions.push(LifeAction {
        id: next_id(actions),
        at_ms: unban_at + rejoin_after_ms,
        kind: "rejoin_after_removal".to_owned(),
        actor: owner.to_owned(),
        peer: target.to_owned(),
        space: space.to_owned(),
        history: world
            .spaces
            .get(space)
            .map_or_else(|| "all_retained".to_owned(), |space| space.history.clone()),
        note: "after unban".to_owned(),
        required: true,
        ..LifeAction::default()
    });
    if let Some(state) = world.spaces.get_mut(space) {
        state.members.remove(target);
    }
}

#[allow(clippy::too_many_arguments)]
fn promote(
    actions: &mut Vec<LifeAction>,
    world: &mut World,
    rng: &mut Rng,
    owner: &str,
    target: &str,
    space: &str,
    group: bool,
    at: u64,
) {
    actions.push(LifeAction {
        id: next_id(actions),
        at_ms: at,
        kind: "promote".to_owned(),
        actor: owner.to_owned(),
        device: pick_device(world, rng, owner, at),
        peer: target.to_owned(),
        space: space.to_owned(),
        group,
        role: "life-moderator".to_owned(),
        ..LifeAction::default()
    });
    world
        .roles
        .entry(space.to_owned())
        .or_default()
        .insert(target.to_owned(), "life-moderator".to_owned());
}

fn demote(
    actions: &mut Vec<LifeAction>,
    world: &mut World,
    owner: &str,
    target: &str,
    space: &str,
    group: bool,
    at: u64,
) {
    actions.push(LifeAction {
        id: next_id(actions),
        at_ms: at,
        kind: "demote".to_owned(),
        actor: owner.to_owned(),
        peer: target.to_owned(),
        space: space.to_owned(),
        group,
        role: "life-moderator".to_owned(),
        ..LifeAction::default()
    });
    if let Some(roles) = world.roles.get_mut(space) {
        roles.remove(target);
    }
}

fn leave_space(
    actions: &mut Vec<LifeAction>,
    world: &mut World,
    actor: &str,
    space: &str,
    group: bool,
    at: u64,
) {
    let at = world
        .last_message
        .get(space)
        .map_or(at, |last| at.max(last.saturating_add(5_000)));
    actions.push(LifeAction {
        id: next_id(actions),
        at_ms: at,
        kind: "leave_space".to_owned(),
        actor: actor.to_owned(),
        space: space.to_owned(),
        group,
        ..LifeAction::default()
    });
    if let Some(state) = world.spaces.get_mut(space) {
        state.members.remove(actor);
    } else if let Some(state) = world.groups.get_mut(space) {
        state.members.remove(actor);
    }
}

#[allow(clippy::too_many_arguments)]
fn rejoin_space(
    actions: &mut Vec<LifeAction>,
    world: &mut World,
    rng: &mut Rng,
    owner: &str,
    actor: &str,
    space: &str,
    group: bool,
    at: u64,
    join_after_ms: u64,
    config: &Config,
) {
    world.reserved.insert(pair(owner, actor));
    share_and_join(
        actions,
        world,
        rng,
        owner,
        actor,
        space,
        group,
        false,
        true,
        at,
        join_after_ms,
        config,
    );
}

fn device_churn(
    actions: &mut Vec<LifeAction>,
    world: &mut World,
    rng: &mut Rng,
    account: &str,
    at: u64,
    config: &Config,
    restart: bool,
) {
    let Some(device) = rng.pick(&actor_devices(world, account, at)).cloned() else {
        return;
    };
    let down_ms = if restart {
        rng.range(5_000, 15_000)
    } else {
        rng.range(
            config.life.device_offline_min_s.max(1) * 1_000,
            config.life.device_offline_max_s.max(1) * 1_000,
        )
    };
    actions.push(LifeAction {
        id: next_id(actions),
        at_ms: at,
        kind: if restart {
            "device_restart"
        } else {
            "device_offline"
        }
        .to_owned(),
        actor: account.to_owned(),
        device: Some(device.clone()),
        down_ms,
        ..LifeAction::default()
    });
    world
        .down
        .entry(device)
        .or_default()
        .push((at, at + down_ms));
}

fn pair_device(
    actions: &mut Vec<LifeAction>,
    world: &mut World,
    _rng: &mut Rng,
    account: &str,
    device: &str,
    at: u64,
) {
    actions.push(LifeAction {
        id: next_id(actions),
        at_ms: at,
        kind: "pair_device".to_owned(),
        actor: account.to_owned(),
        device: Some(device.to_owned()),
        ..LifeAction::default()
    });
    if let Some(spares) = world.spares.get_mut(account) {
        spares.retain(|spare| spare != device);
    }
    world
        .devices
        .entry(account.to_owned())
        .or_default()
        .push(device.to_owned());
}

fn remove_device(
    actions: &mut Vec<LifeAction>,
    world: &mut World,
    rng: &mut Rng,
    account: &str,
    at: u64,
) {
    let Some(devices) = world.devices.get(account) else {
        return;
    };
    let candidates: Vec<String> = devices.iter().skip(1).cloned().collect();
    let Some(device) = rng.pick(&candidates).cloned() else {
        return;
    };
    actions.push(LifeAction {
        id: next_id(actions),
        at_ms: at,
        kind: "remove_device".to_owned(),
        actor: account.to_owned(),
        device: Some(device.clone()),
        ..LifeAction::default()
    });
    if let Some(devices) = world.devices.get_mut(account) {
        devices.retain(|candidate| candidate != &device);
    }
}

fn next_id(actions: &[LifeAction]) -> String {
    // Length alone collides after an action is removed from the plan (a
    // crossed friend request, for instance), and two actions with one id
    // share a ledger record.
    let next = actions
        .iter()
        .filter_map(|action| action.id.strip_prefix('l'))
        .filter_map(|id| id.parse::<u32>().ok())
        .max()
        .unwrap_or(0)
        + 1;
    format!("l{next:04}")
}

fn weighted(config: &Config, world: &World, actor: &str) -> Vec<(&'static str, f64)> {
    let weights = &config.life.weights;
    let mut choices = Vec::new();
    let friend = choose_friend_available(world, actor);
    let stranger = has_stranger(world, actor);
    let space = choose_space(world, &mut Rng::new(1), actor, false);
    let group = choose_space(world, &mut Rng::new(2), actor, true);
    let own_space = world
        .spaces
        .values()
        .any(|candidate| candidate.owner == actor);
    let owner_space = world
        .spaces
        .iter()
        .find(|(_, candidate)| candidate.owner == actor)
        .map(|(id, _)| id.clone());
    let owns_group = world
        .groups
        .values()
        .any(|candidate| candidate.owner == actor);
    let can_leave_space = space.as_ref().is_some_and(|id| {
        world
            .spaces
            .get(id)
            .is_some_and(|state| state.owner != actor && state.members.len() > 1)
    });
    let can_leave_group = group.as_ref().is_some_and(|id| {
        world
            .groups
            .get(id)
            .is_some_and(|state| state.owner != actor && state.members.len() > 1)
    });
    let has_poll = world.polls.iter().any(|poll| {
        !poll.voters.contains(actor)
            && poll.space.starts_with('s')
            && is_member(world, &poll.space, actor)
    });
    let has_post = space
        .as_ref()
        .is_some_and(|id| any_post(world, id).is_some());
    if friend.is_some() {
        choices.push(("dm", weights.dm));
        choices.push(("block", weights.block));
        choices.push(("remove_friend", weights.remove_friend));
    }
    if stranger {
        choices.push(("friend_request", weights.friend_request));
    }
    if let (Some(space_id), Some(_)) = (&space, friend.as_ref())
        && choose_nonmember_friend(world, &mut Rng::new(3), actor, space_id).is_some()
    {
        choices.push(("share_space_invite", weights.share_space_invite));
    }
    if friend.is_some() && world.groups.len() < config.life.group_count as usize * 2 {
        choices.push(("create_group", weights.create_group));
    }
    if group.is_some() && can_leave_group {
        choices.push(("leave_group", weights.leave_group));
        choices.push(("group_message", weights.group_message));
        choices.push(("post", weights.post));
        choices.push(("reply", weights.reply));
        choices.push(("react", weights.react));
        choices.push(("edit", weights.edit));
        choices.push(("send_file", weights.send_file));
    }
    if space.is_some() {
        choices.push(("post", weights.post));
        choices.push(("reply", weights.reply));
        choices.push(("react", weights.react));
        choices.push(("edit", weights.edit));
        choices.push(("send_file", weights.send_file));
        choices.push(("create_poll", weights.create_poll));
        choices.push(("voice_join", weights.voice_join));
    }
    if has_post {
        choices.retain(|(kind, _)| *kind != "reply" || has_post);
    }
    if has_poll {
        choices.push(("vote", weights.vote));
    }
    if can_leave_space {
        choices.push(("leave_space", weights.leave_space));
        choices.push(("rejoin_space", weights.rejoin_space));
    }
    if !own_space && world.spaces.len() < config.life.space_count as usize * 2 {
        choices.push(("create_space", weights.create_space));
    }
    if space.is_none()
        && world.spaces.iter().any(|(_, candidate)| {
            candidate.owner != actor && is_friend(world, actor, &candidate.owner)
        })
    {
        choices.push(("join_space", weights.join_space));
    }
    if let Some(id) = &owner_space {
        let members = members_of(world, id);
        if members.len() > 1 {
            choices.push(("promote", weights.promote));
            choices.push(("demote", weights.demote));
        }
        if members.len() > 2 {
            choices.push(("kick", weights.kick));
            choices.push(("ban", weights.ban));
        }
    }
    if owns_group
        && group
            .as_ref()
            .is_some_and(|id| members_of(world, id).len() > 1)
    {
        choices.push(("promote", weights.promote));
        choices.push(("demote", weights.demote));
    }
    if world
        .devices
        .get(actor)
        .is_some_and(|devices| !devices.is_empty())
    {
        choices.push(("device_offline", weights.device_offline));
        choices.push(("device_restart", weights.device_restart));
    }
    if world
        .spares
        .get(actor)
        .is_some_and(|devices| !devices.is_empty())
    {
        choices.push(("pair_device", weights.pair_device));
    }
    if world
        .devices
        .get(actor)
        .is_some_and(|devices| devices.len() > 1)
    {
        choices.push(("remove_device", weights.remove_device));
    }
    if choices.is_empty() {
        choices.push(("friend_request", 1.0));
    }
    choices
}

fn choose_friend_available(world: &World, actor: &str) -> Option<String> {
    world.friends.iter().find_map(|(a, b)| {
        if a == actor {
            Some(b.clone())
        } else if b == actor {
            Some(a.clone())
        } else {
            None
        }
    })
}

fn has_stranger(world: &World, actor: &str) -> bool {
    world.accounts.iter().any(|other| {
        other != actor && followed(world, actor, other) && !is_friend(world, actor, other)
    })
}

fn weighted_pick<'a>(rng: &mut Rng, choices: &'a [(&'static str, f64)]) -> &'a str {
    let total: f64 = choices.iter().map(|(_, weight)| weight.max(0.0)).sum();
    if total <= f64::EPSILON {
        return choices[0].0;
    }
    let mut draw = rng.unit() * total;
    for (kind, weight) in choices {
        draw -= weight.max(0.0);
        if draw <= 0.0 {
            return kind;
        }
    }
    choices[choices.len() - 1].0
}

#[allow(clippy::too_many_lines)]
/// Every person's random actions, drawn in time order across people: each
/// draw sees the world as the actions planned before it in time left it, so
/// no one posts in a Space, votes on a poll or reacts to a message that
/// another person only creates later in the window (2026-12-05: drawing one
/// person's whole timeline after another's planned exactly that).
fn random_loop(config: &Config, world: &mut World, actions: &mut Vec<LifeAction>, rng: &mut Rng) {
    let window = config.activity.duration_s * 1_000;
    let start = plan::frac(window, 0.12);
    let end = plan::frac(window, 0.88);
    let mean_gap = (3_600_000.0 / config.life.actions_per_person_hour.max(0.1)) as u64;
    let accounts = world.accounts.clone();
    let mut queue: BTreeSet<(u64, usize)> = accounts
        .iter()
        .enumerate()
        .map(|(index, _)| (start + rng.range(0, mean_gap.max(1)), index))
        .collect();
    // The prologue's Spaces and groups are in the world from the start but
    // created at their own time; until then no draw may use them.
    let created: BTreeMap<String, u64> = actions
        .iter()
        .filter(|action| matches!(action.kind.as_str(), "create_space" | "create_group"))
        .map(|action| (action.space.clone(), action.at_ms))
        .collect();
    while let Some((at, index)) = queue.pop_first() {
        if at >= end {
            continue;
        }
        let account = &accounts[index];
        let later = |id: &String| created.get(id).is_some_and(|created| *created > at);
        let hidden_spaces: Vec<(String, WSpace)> = world
            .spaces
            .keys()
            .filter(|id| later(id))
            .cloned()
            .collect::<Vec<_>>()
            .into_iter()
            .filter_map(|id| world.spaces.remove(&id).map(|space| (id, space)))
            .collect();
        let hidden_groups: Vec<(String, WGroup)> = world
            .groups
            .keys()
            .filter(|id| later(id))
            .cloned()
            .collect::<Vec<_>>()
            .into_iter()
            .filter_map(|id| world.groups.remove(&id).map(|group| (id, group)))
            .collect();
        let choices = weighted(config, world, account);
        let kind = weighted_pick(rng, &choices).to_owned();
        let performed = perform(
            config, world, actions, rng, account, &kind, at, window, &end,
        );
        world.spaces.extend(hidden_spaces);
        world.groups.extend(hidden_groups);
        let next_at = if let Some(next) = performed {
            if rng.chance(config.life.quiet_share) {
                at + rng.range(
                    config.life.quiet_min_s.max(1) * 1_000,
                    config.life.quiet_max_s.max(config.life.quiet_min_s + 1) * 1_000,
                )
            } else {
                at + rng.range(2_000, (mean_gap * 2).max(3_000)) + next
            }
        } else {
            at + rng.range(2_000, mean_gap.max(3_000))
        };
        queue.insert((next_at, index));
    }
}

#[allow(clippy::too_many_lines)]
#[allow(clippy::too_many_arguments)]
fn perform(
    config: &Config,
    world: &mut World,
    actions: &mut Vec<LifeAction>,
    rng: &mut Rng,
    actor: &str,
    kind: &str,
    at: u64,
    _window: u64,
    end: &u64,
) -> Option<u64> {
    let remaining = end.saturating_sub(at);
    match kind {
        "dm" => {
            let peer = choose_friend(world, rng, actor)?;
            let id = next_id(actions);
            let nonce_value = nonce::item_nonce(at ^ action_seed(&id), &format!("{id}-dm"));
            let files = if rng.chance(config.dms.attachment_prob) {
                plan::files(rng, config, &nonce_value, 1.0)
            } else {
                Vec::new()
            };
            actions.push(LifeAction {
                id,
                at_ms: at,
                kind: if files.is_empty() { "dm" } else { "send_file" }.to_owned(),
                actor: actor.to_owned(),
                device: pick_device(world, rng, actor, at),
                peer,
                text: word_text(rng, "dm", &nonce_value),
                files,
                note: nonce_value,
                ..LifeAction::default()
            });
            Some(0)
        }
        "group_message" => {
            let group = choose_space(world, rng, actor, true)?;
            let with_file = rng.chance(config.dms.attachment_prob);
            post(
                actions, world, rng, actor, &group, true, 0, at, config, false, with_file,
            );
            Some(0)
        }
        "friend_request" => {
            let peer = choose_stranger(world, rng, actor)?;
            let method = method_for(config, rng);
            let decision_delay = rng.range(
                config.life.friend_decision_min_s.max(1) * 1_000,
                config.life.friend_decision_max_s.max(1) * 1_000,
            );
            let decision = if rng.chance(config.life.accept_share) {
                "accept"
            } else if rng.chance(config.life.decline_share) {
                "decline"
            } else {
                "ignore"
            };
            friend_request(
                actions,
                world,
                rng,
                actor,
                &peer,
                method,
                at,
                decision_delay,
                decision,
            );
            Some(0)
        }
        "share_space_invite" => {
            let space = choose_space(world, rng, actor, false)?;
            let peer = choose_nonmember_friend(world, rng, actor, &space)?;
            let approval = rng.chance(config.life.approval_link_share);
            let approve = rng.chance(config.life.approve_share);
            let join_after = rng.range(
                config.life.join_min_s.max(1) * 1_000,
                config.life.join_max_s.max(1) * 1_000,
            );
            share_and_join(
                actions, world, rng, actor, &peer, &space, false, approval, approve, at,
                join_after, config,
            );
            Some(0)
        }
        "create_group" => {
            let group = create_group(world, rng, actor);
            actions.push(LifeAction {
                id: next_id(actions),
                at_ms: at,
                kind: "create_group".to_owned(),
                actor: actor.to_owned(),
                device: pick_device(world, rng, actor, at),
                space: group.clone(),
                ..LifeAction::default()
            });
            let mut peers: Vec<String> = world
                .friends
                .iter()
                .filter_map(|(a, b)| {
                    if a == actor {
                        Some(b.clone())
                    } else if b == actor {
                        Some(a.clone())
                    } else {
                        None
                    }
                })
                .collect();
            rng.shuffle(&mut peers);
            for (index, peer) in peers.into_iter().take(2).enumerate() {
                let join_after = rng.range(
                    config.life.join_min_s.max(1) * 1_000,
                    config.life.join_max_s.max(1) * 1_000,
                );
                share_and_join(
                    actions,
                    world,
                    rng,
                    actor,
                    &peer,
                    &group,
                    true,
                    false,
                    true,
                    at + 5_000 + index as u64 * 3_000,
                    join_after,
                    config,
                );
            }
            Some(0)
        }
        "leave_group" => {
            let group = choose_space(world, rng, actor, true)?;
            if world
                .groups
                .get(&group)
                .is_some_and(|state| state.owner == actor)
            {
                return None;
            }
            leave_space(actions, world, actor, &group, true, at);
            Some(0)
        }
        "block" => {
            let (blocker, blocked) = choose_block_pair(world, rng, actor)?;
            let unblock_after = rng.range(
                config.life.unblock_min_s.max(1) * 1_000,
                config.life.unblock_max_s.max(1) * 1_000,
            );
            if remaining < unblock_after + 60_000 {
                return None;
            }
            block_flow(actions, world, rng, &blocker, &blocked, at, unblock_after);
            Some(0)
        }
        "remove_friend" => {
            let peer = choose_unreserved_friend(world, rng, actor)?;
            actions.push(LifeAction {
                id: next_id(actions),
                at_ms: at,
                kind: "remove_friend".to_owned(),
                actor: actor.to_owned(),
                peer: peer.clone(),
                ..LifeAction::default()
            });
            world.friends.remove(&pair(actor, &peer));
            Some(0)
        }
        "create_space" => {
            let space = create_space(config, world, rng, actor, at);
            let history = world
                .spaces
                .get(&space)
                .map_or_else(|| "all_retained".to_owned(), |space| space.history.clone());
            let join_policy = world
                .spaces
                .get(&space)
                .map_or_else(|| "open".to_owned(), |space| space.join_policy.clone());
            let extra_channels = world
                .spaces
                .get(&space)
                .map(|space| space.channels.iter().skip(1).cloned().collect())
                .unwrap_or_default();
            actions.push(LifeAction {
                id: next_id(actions),
                at_ms: at,
                kind: "create_space".to_owned(),
                actor: actor.to_owned(),
                device: pick_device(world, rng, actor, at),
                space,
                history,
                method: join_policy,
                extra_channels,
                ..LifeAction::default()
            });
            Some(0)
        }
        "join_space" => {
            let (owner, space) = world
                .spaces
                .iter()
                .find(|(_, candidate)| {
                    candidate.owner != actor
                        && !candidate.members.contains(actor)
                        && is_friend(world, actor, &candidate.owner)
                })
                .map(|(id, candidate)| (candidate.owner.clone(), id.clone()))?;
            let approval = rng.chance(config.life.approval_link_share);
            let approve = rng.chance(config.life.approve_share);
            let join_after = rng.range(
                config.life.join_min_s.max(1) * 1_000,
                config.life.join_max_s.max(1) * 1_000,
            );
            share_and_join(
                actions, world, rng, &owner, actor, &space, false, approval, approve, at,
                join_after, config,
            );
            Some(0)
        }
        "post" | "reply" | "send_file" => {
            let group = rng.chance(0.3);
            let space = choose_space(world, rng, actor, group)?;
            let channel = u32::try_from(
                rng.index(usize::try_from(channel_count(world, &space)).unwrap_or(1)),
            )
            .unwrap_or(0);
            let reply = kind == "reply";
            let file = kind == "send_file";
            post(
                actions, world, rng, actor, &space, group, channel, at, config, reply, file,
            );
            Some(0)
        }
        "react" | "edit" => {
            let group = rng.chance(0.3);
            let space = choose_space(world, rng, actor, group)?;
            let target = latest_post(world, &space, None)?;
            let own = if kind == "edit" {
                latest_post(world, &space, Some(actor))
            } else {
                Some(target.clone())
            };
            let item = own?;
            if kind == "edit" && world.edited.contains(&item.nonce) {
                return None;
            }
            if kind == "edit" {
                world.edited.insert(item.nonce.clone());
            }
            // The edited text keeps the item's own marker, so a later react, reply or
            // pre-join probe still finds the message by its original nonce (2026-12-05
            // busy run: `no channel message carries 707ad832e677`); the edit's own
            // arrival is the `[e:..]` marker.
            let count = rng.range(2, 10);
            let edited_text = format!(
                "{} {} edited {}",
                nonce::item_marker(&item.nonce),
                plan::words(rng, count),
                nonce::edit_marker(&nonce::edit_nonce(at, &item.nonce)),
            );
            actions.push(LifeAction {
                id: next_id(actions),
                at_ms: at,
                kind: kind.to_owned(),
                actor: actor.to_owned(),
                device: pick_device(world, rng, actor, at),
                space,
                group,
                channel: item.channel,
                item: item.nonce,
                text: edited_text,
                ..LifeAction::default()
            });
            Some(0)
        }
        "create_poll" => {
            let space = choose_space(world, rng, actor, false)?;
            poll(actions, world, rng, actor, &space, false, at);
            Some(0)
        }
        "vote" => {
            let space = choose_space(world, rng, actor, false)?;
            vote(actions, world, rng, actor, &space, false, at);
            Some(0)
        }
        "voice_join" => {
            let space = choose_space(world, rng, actor, false)?;
            voice(actions, world, rng, actor, &space, false, at, config);
            Some(0)
        }
        "leave_space" => {
            let space = choose_space(world, rng, actor, false)?;
            if world
                .spaces
                .get(&space)
                .is_some_and(|state| state.owner == actor)
            {
                return None;
            }
            leave_space(actions, world, actor, &space, false, at);
            Some(0)
        }
        "rejoin_space" => {
            let (owner, space) = world
                .spaces
                .iter()
                .find(|(_, candidate)| {
                    candidate.owner != actor
                        && !candidate.members.contains(actor)
                        && is_friend(world, actor, &candidate.owner)
                })
                .map(|(id, candidate)| (candidate.owner.clone(), id.clone()))?;
            let join_after = rng.range(
                config.life.rejoin_min_s.max(1) * 1_000,
                config.life.rejoin_max_s.max(1) * 1_000,
            );
            rejoin_space(
                actions, world, rng, &owner, actor, &space, false, at, join_after, config,
            );
            Some(0)
        }
        "promote" | "demote" => {
            // A demote needs someone who holds the role now (2026-12-05 busy run: a
            // demote planned before the only promote failed `scoped_not_found`).
            let wanted = |space: &str, member: &str| {
                member != actor
                    && (kind == "promote"
                        || world
                            .roles
                            .get(space)
                            .is_some_and(|roles| roles.contains_key(member)))
            };
            let (owner, space, target) = world
                .spaces
                .iter()
                .find_map(|(id, candidate)| {
                    if candidate.owner != actor {
                        return None;
                    }
                    candidate
                        .members
                        .iter()
                        .find(|member| wanted(id, member))
                        .map(|target| (actor.to_owned(), id.clone(), target.clone()))
                })
                .or_else(|| {
                    world.groups.iter().find_map(|(id, candidate)| {
                        if candidate.owner != actor {
                            return None;
                        }
                        candidate
                            .members
                            .iter()
                            .find(|member| wanted(id, member))
                            .map(|target| (actor.to_owned(), id.clone(), target.clone()))
                    })
                })?;
            let group = world.groups.contains_key(&space);
            if kind == "promote" {
                promote(actions, world, rng, &owner, &target, &space, group, at);
            } else {
                demote(actions, world, &owner, &target, &space, group, at);
            }
            Some(0)
        }
        "kick" | "ban" => {
            let the_space = world
                .spaces
                .iter()
                .find(|(_, space)| space.owner == actor && space.members.len() > 2)
                .map(|(id, _)| id.clone())?;
            let target = member_other_than(world, &the_space, actor)?;
            if kind == "ban" {
                let unban_after = rng.range(
                    config.life.unban_min_s.max(1) * 1_000,
                    config.life.unban_max_s.max(1) * 1_000,
                );
                if remaining < unban_after + 60_000 {
                    return None;
                }
                let rejoin_after = rng.range(
                    config.life.rejoin_min_s.max(1) * 1_000,
                    config.life.rejoin_max_s.max(1) * 1_000,
                );
                ban_flow(
                    actions,
                    world,
                    rng,
                    actor,
                    &target,
                    &the_space,
                    at,
                    unban_after,
                    rejoin_after,
                    config,
                );
            } else {
                let rejoin_after = rng.range(
                    config.life.rejoin_min_s.max(1) * 1_000,
                    config.life.rejoin_max_s.max(1) * 1_000,
                );
                kick_flow(
                    actions,
                    world,
                    rng,
                    actor,
                    &target,
                    &the_space,
                    false,
                    "kick",
                    at,
                    rejoin_after,
                    config,
                );
            }
            Some(0)
        }
        "device_offline" | "device_restart" => {
            device_churn(
                actions,
                world,
                rng,
                actor,
                at,
                config,
                kind == "device_restart",
            );
            Some(0)
        }
        "pair_device" => {
            let device = world.spares.get(actor)?.first().cloned()?;
            pair_device(actions, world, rng, actor, &device, at);
            Some(0)
        }
        "remove_device" => {
            if !rng.chance(config.life.remove_device_share) {
                return None;
            }
            remove_device(actions, world, rng, actor, at);
            Some(0)
        }
        _ => None,
    }
}

fn action_seed(id: &str) -> u64 {
    crate::prng::fnv1a(id.as_bytes())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn config() -> Config {
        Config::life()
    }

    #[test]
    fn no_action_uses_a_space_or_group_before_it_is_created() {
        // 2026-12-05 two-hour intensive run (seed 7): s3 was created at 2311 s while
        // a11 already reacted in it at 875 s.
        for (config, seeds) in [(Config::intensive(7_200), 1..=8_u64), (config(), 1..=8_u64)] {
            for seed in seeds {
                let mut config = config.clone();
                config.seed = seed;
                let mut base = plan::generate(&config);
                let life = generate(&config, &mut base);
                let created: BTreeMap<&str, u64> = life
                    .actions
                    .iter()
                    .filter(|action| {
                        matches!(action.kind.as_str(), "create_space" | "create_group")
                    })
                    .map(|action| (action.space.as_str(), action.at_ms))
                    .collect();
                for action in &life.actions {
                    if let Some(at) = created.get(action.space.as_str()) {
                        assert!(
                            action.at_ms >= *at,
                            "seed {seed}: {} {} at {} before {} is created at {at}",
                            action.id,
                            action.kind,
                            action.at_ms,
                            action.space
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn no_main_dm_is_planned_after_the_pair_is_blocked_or_removed() {
        // 2026-12-06 intensive run s14: the busy DM plan kept sending between pairs the
        // life plan had blocked or removed, 173 refusals by design.
        for config in [Config::intensive(7_200), config()] {
            for seed in 1..=8_u64 {
                let mut config = config.clone();
                config.seed = seed;
                let mut base = plan::generate(&config);
                let life = generate(&config, &mut base);
                let broken: Vec<_> = life
                    .actions
                    .iter()
                    .filter(|action| matches!(action.kind.as_str(), "block" | "remove_friend"))
                    .collect();
                for action in broken {
                    let pair = pair(&action.actor, &action.peer);
                    for dm in &base.dms {
                        if super::pair(&dm.from, &dm.to) != pair {
                            continue;
                        }
                        let last = [
                            Some(dm.at_ms),
                            dm.edit.as_ref().map(|edit| edit.at_ms),
                            dm.delete_at_ms,
                        ]
                        .into_iter()
                        .flatten()
                        .chain(dm.reactions.iter().map(|reaction| reaction.at_ms))
                        .max()
                        .unwrap_or(0);
                        assert!(
                            last < action.at_ms,
                            "seed {seed}: {} touches a DM of {pair:?} at {last}, after {} at {}",
                            dm.key,
                            action.kind,
                            action.at_ms
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn same_seed_same_life_plan() {
        let mut plan = plan::generate(&config());
        let first = serde_json::to_string(&generate(&config(), &mut plan)).unwrap();
        let mut plan = plan::generate(&config());
        let second = serde_json::to_string(&generate(&config(), &mut plan)).unwrap();
        assert_eq!(first, second);
        let mut other = config();
        other.seed += 1;
        let mut plan = plan::generate(&other);
        assert_ne!(
            first,
            serde_json::to_string(&generate(&other, &mut plan)).unwrap()
        );
    }

    #[test]
    fn the_prologue_exercises_every_core_flow() {
        let mut plan = plan::generate(&config());
        let life = generate(&config(), &mut plan);
        let kinds: BTreeSet<&str> = life
            .actions
            .iter()
            .map(|action| action.kind.as_str())
            .collect();
        for kind in [
            "friend_request",
            "friend_decision",
            "share_space_invite",
            "join_from_message",
            "create_space",
            "create_group",
            "post",
            "create_poll",
            "vote",
            "voice_join",
            "voice_leave",
            "block",
            "block_probe_dm",
            "blocked_friend_request",
            "unblock",
            "kick",
            "ban",
            "banned_old_link",
            "unban",
            "rejoin_after_removal",
            "promote",
            "demote",
            "leave_space",
            "device_offline",
            "pair_device",
            "remove_device",
        ] {
            assert!(kinds.contains(kind), "missing {kind}");
        }
        assert!(life.actions.iter().any(|action| action.kind == "send_file"));
        let ids: BTreeSet<&str> = life
            .actions
            .iter()
            .map(|action| action.id.as_str())
            .collect();
        assert_eq!(ids.len(), life.actions.len(), "action ids must be unique");
    }

    #[test]
    fn a_block_flow_keeps_the_blocked_request_probe_and_ends_at_unblock() {
        let mut world = World::default();
        let mut actions = Vec::new();
        block_flow(
            &mut actions,
            &mut world,
            &mut Rng::new(7),
            "blocker",
            "blocked",
            10_000,
            20_000,
        );
        assert!(actions.iter().any(|action| {
            action.kind == "blocked_friend_request"
                && action.actor == "blocked"
                && action.peer == "blocker"
                && action.required
        }));
        assert!(actions.iter().any(|action| {
            action.kind == "unblock" && action.actor == "blocker" && action.peer == "blocked"
        }));
        assert!(!actions.iter().any(|action| {
            action.kind == "friend_request"
                || action.kind == "friend_decision"
                || action.kind == "dm"
        }));
    }

    #[test]
    fn a_rejected_joiner_is_not_a_kick_or_ban_target() {
        let mut world = World::default();
        world.spaces.insert(
            "s1".to_owned(),
            WSpace {
                owner: "owner".to_owned(),
                history: "all_retained".to_owned(),
                join_policy: "open".to_owned(),
                members: BTreeSet::from(["owner".to_owned()]),
                channels: vec!["general-chat".to_owned()],
            },
        );
        add_planned_member(&mut world, "s1", false, "rejected", true, false);
        assert!(!world.spaces["s1"].members.contains("rejected"));
        add_planned_member(&mut world, "s1", false, "approved", true, true);
        assert!(world.spaces["s1"].members.contains("approved"));
    }

    #[test]
    fn the_plan_stays_inside_the_window_and_the_smoke_plan_is_smaller() {
        let mut plan = plan::generate(&config());
        let life = generate(&config(), &mut plan);
        assert!(
            life.actions
                .iter()
                .all(|action| action.at_ms <= life.activity_ms)
        );
        assert!(life.actions.len() > 100);
        let mut plan = plan::generate(&Config::life_smoke());
        let smoke = generate(&Config::life_smoke(), &mut plan);
        assert!(smoke.activity_ms == 300_000);
        assert!(smoke.actions.len() < life.actions.len());
        assert!(
            smoke
                .actions
                .iter()
                .any(|action| action.kind == "join_from_message")
        );
    }

    #[test]
    fn a_local_only_plan_never_uses_a_short_code() {
        let mut config = config();
        config.network.mode = "local_only".to_owned();
        let mut plan = plan::generate(&config);
        let life = generate(&config, &mut plan);
        assert!(
            life.actions
                .iter()
                .filter(|action| action.kind == "friend_request")
                .all(|action| action.method != "short")
        );
    }
}
