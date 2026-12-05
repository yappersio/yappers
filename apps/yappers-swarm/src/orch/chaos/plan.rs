//! The chaos schedule (`chaos-plan.json`): which account takes which
//! offline/online episode and when, and the random actions every online
//! device takes, from the seed and the configuration alone. Times are
//! offsets into the activity window, like the main plan's.
//!
//! The actions land in the main plan as ordinary DMs and channel messages
//! with their edits, deletes, reactions and pins, and the episodes'
//! governance in its Spaces (a role, a new channel, a kick or a leave), so
//! the executor drives them and the ledger records what happened, as for
//! every other action; the main verification judges them at the end. Every
//! action goes from a device that is online at its time by this plan: one no
//! episode holds down, from [`PRE_DOWN_MS`] before its departure to
//! [`POST_RETURN_MS`] after its return. A late friendship or join that would
//! need an account (or a Space owner) while it is away moves to a time when
//! it is not, or before the window ([`ChaosPlan::main_plan_changes`]).

use std::collections::{BTreeMap, BTreeSet};

use serde::Serialize;

use crate::{
    config::Config,
    nonce,
    orch::{
        moderation::plan::{
            self as moderation, LATE_SPECS, PlanApproval, PlanProbeEdit, ProbeMaker, Spec, Timing,
        },
        plan::{
            self, EMOJIS, Plan, PlanChannel, PlanDm, PlanEdit, PlanPin, PlanReaction, PlanRemoval,
            PlanRole, PlanSpace, PlanSpaceMsg, ROLE_PERMISSIONS, frac,
        },
    },
    prng::Rng,
};

/// A device counts as away from this long before its planned departure...
pub const PRE_DOWN_MS: u64 = 5_000;
/// ...until this long after its planned return (restart and ready event).
pub const POST_RETURN_MS: u64 = 30_000;
/// An edit, delete, reaction or pin comes at least this long after its item.
const FOLLOWUP_GAP_MS: u64 = 15_000;
/// In a `sibling_pair_rejoin`, C alone changes the account's DMs while A and B are away, then
/// leaves before they return (P-SIBLING-MAILBOX-CARRIER): its DM comes this long after B's
/// departure...
pub const CARRIER_START_MS: u64 = 3_000;
/// ...its edit and reaction of that DM a followup gap later, its delete of an older own DM in
/// between...
const CARRIER_LAST_MS: u64 = CARRIER_START_MS + FOLLOWUP_GAP_MS + 2_000;
/// ...and the last of them at least this long before C's own departure: the carrier's 5 s grace
/// and its mailbox submit happen while C is still up, before a hard kill too.
pub const CARRIER_LEAD_MS: u64 = 15_000;
/// Episode kinds, in the order they are planned (most constrained first).
pub const KINDS: [&str; 4] = [
    "space_member_away",
    "sibling_pair_rejoin",
    "sibling_offline",
    "account_dark",
];

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ChaosPlan {
    pub episodes: Vec<Episode>,
    /// Every planned action in time order: who acts, from which device, on
    /// what, and for which episode when directed at one.
    pub actions: Vec<PlannedAction>,
    /// What the schedule changed in the main plan besides adding actions:
    /// late friendships and joins moved, governance added.
    pub main_plan_changes: Vec<String>,
    /// The transport every other device runs: `public`, or `local_only` on
    /// a loopback network.
    pub default_mode: String,
    /// The devices on the relay-only transport ([`relay_only_devices`]); the
    /// plan's devices carry each one's mode too.
    pub relay_only: Vec<String>,
}

impl ChaosPlan {
    /// The transport `device` runs: `relay_only` or the default.
    #[must_use]
    pub fn endpoint_mode(&self, device: &str) -> &str {
        if self.relay_only.iter().any(|candidate| candidate == device) {
            "relay_only"
        } else {
            &self.default_mode
        }
    }
}

/// The devices that run the relay-only transport, from the seed:
/// `relay_only_share` of them (rounded), and at least one device of every
/// multi-device account and one of a single-device person (a `single`
/// person, else any one-device account). None on a loopback network or
/// with a zero share.
#[must_use]
pub fn relay_only_devices(config: &Config, plan: &Plan) -> Vec<String> {
    let share = config.chaos.relay_only_share.clamp(0.0, 1.0);
    if share <= 0.0 || config.local_only() || plan.devices.is_empty() {
        return Vec::new();
    }
    let mut rng = Rng::stream(config.seed, "chaos-relay-only");
    let mut chosen: BTreeSet<String> = BTreeSet::new();
    for account in plan
        .accounts
        .iter()
        .filter(|account| account.devices.len() > 1)
    {
        if let Some(device) = rng.pick(&account.devices) {
            chosen.insert(device.clone());
        }
    }
    let single_kind = |kind: &str| -> Vec<String> {
        plan.persons
            .iter()
            .filter(|person| kind.is_empty() || person.kind == kind)
            .flat_map(|person| person.accounts.iter())
            .filter_map(|id| plan.accounts.iter().find(|account| account.id == *id))
            .filter(|account| account.devices.len() == 1)
            .map(|account| account.devices[0].clone())
            .collect()
    };
    let mut singles = single_kind("single");
    if singles.is_empty() {
        singles = single_kind("");
    }
    if let Some(device) = rng.pick(&singles) {
        chosen.insert(device.clone());
    }
    #[allow(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        clippy::cast_precision_loss
    )]
    let wanted = (plan.devices.len() as f64 * share).round() as usize;
    let mut rest: Vec<String> = plan
        .devices
        .iter()
        .map(|device| device.id.clone())
        .filter(|device| !chosen.contains(device))
        .collect();
    rng.shuffle(&mut rest);
    for device in rest {
        if chosen.len() >= wanted {
            break;
        }
        chosen.insert(device);
    }
    chosen.into_iter().collect()
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Episode {
    pub id: String,
    /// `sibling_offline`, `sibling_pair_rejoin`, `account_dark` or
    /// `space_member_away`.
    pub kind: String,
    pub account: String,
    /// The Space whose changes a `space_member_away` episode is about.
    pub space: Option<String>,
    pub steps: Vec<EpisodeStep>,
    /// The account's span: from shortly before the first departure to the
    /// last return's catch-up deadline plus the gap. No other episode of the
    /// account overlaps it.
    pub busy_from_ms: u64,
    pub busy_to_ms: u64,
}

impl Episode {
    #[must_use]
    pub fn first_down(&self) -> u64 {
        self.steps
            .iter()
            .map(|step| step.down_ms)
            .min()
            .unwrap_or(0)
    }

    #[must_use]
    pub fn last_up(&self) -> u64 {
        self.steps.iter().map(|step| step.up_ms).max().unwrap_or(0)
    }
}

/// One device's absence in an episode.
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct EpisodeStep {
    pub device: String,
    /// `A`, `B` or `C` in a `sibling_pair_rejoin`; empty otherwise.
    pub role: String,
    pub down_ms: u64,
    pub up_ms: u64,
    /// `kill` (TerminateProcess, kill -9) or `quit` (graceful).
    pub mode: String,
    /// Returns only once the episode's earlier returns were checked.
    pub after_checks: bool,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PlannedAction {
    pub at_ms: u64,
    /// `dm`, `dm_edit`, `dm_delete`, `dm_react`, `space_message`,
    /// `space_edit`, `space_delete`, `space_react`, `space_pin`, `role`,
    /// `channel`, `kick`, `leave`, `late_join` or `late_friendship`.
    pub kind: String,
    pub account: String,
    /// The device it goes from; empty when the executor picks an online
    /// device of the account (late friendships and joins).
    pub device: String,
    /// The item key, peer, Space or member it acts on.
    pub target: String,
    pub episode: Option<String>,
}

impl ChaosPlan {
    /// Every device's planned absences, widened by the margins.
    #[must_use]
    pub fn away_spans(&self) -> BTreeMap<String, Vec<(u64, u64)>> {
        let mut spans: BTreeMap<String, Vec<(u64, u64)>> = BTreeMap::new();
        for episode in &self.episodes {
            for step in &episode.steps {
                spans.entry(step.device.clone()).or_default().push((
                    step.down_ms.saturating_sub(PRE_DOWN_MS),
                    step.up_ms + POST_RETURN_MS,
                ));
            }
        }
        spans
    }

    /// Whether `device` is online at `at` by this plan.
    #[cfg(test)]
    #[must_use]
    pub fn online(&self, device: &str, at: u64) -> bool {
        self.away_spans()
            .get(device)
            .is_none_or(|spans| spans.iter().all(|(from, to)| at < *from || at > *to))
    }
}

/// Who is where, and who is away when.
struct World {
    /// Account -> its devices, first (creating) device first.
    devices: BTreeMap<String, Vec<String>>,
    away: BTreeMap<String, Vec<(u64, u64)>>,
}

impl World {
    fn new(plan: &Plan) -> Self {
        Self {
            devices: plan
                .accounts
                .iter()
                .map(|account| (account.id.clone(), account.devices.clone()))
                .collect(),
            away: BTreeMap::new(),
        }
    }

    fn devices(&self, account: &str) -> &[String] {
        self.devices.get(account).map_or(&[], Vec::as_slice)
    }

    /// Whether `device` is online over all of `[from, to]`.
    fn free(&self, device: &str, from: u64, to: u64) -> bool {
        self.away
            .get(device)
            .is_none_or(|spans| spans.iter().all(|(start, end)| to < *start || from > *end))
    }

    /// The device indices of `account` online at `at`.
    fn online(&self, account: &str, at: u64) -> Vec<u32> {
        self.devices(account)
            .iter()
            .enumerate()
            .filter(|(_, device)| self.free(device, at, at))
            .map(|(index, _)| u32::try_from(index).unwrap_or(0))
            .collect()
    }

    fn all_free(&self, account: &str, from: u64, to: u64) -> bool {
        self.devices(account)
            .iter()
            .all(|device| self.free(device, from, to))
    }

    fn some_free(&self, account: &str, from: u64, to: u64) -> bool {
        self.devices(account)
            .iter()
            .any(|device| self.free(device, from, to))
    }
}

fn mode(rng: &mut Rng, kill_share: f64) -> String {
    if rng.chance(kill_share) {
        "kill".to_owned()
    } else {
        "quit".to_owned()
    }
}

/// When `account` is a member of `space` by the plan: `(from, to)`, from its
/// join (plus the time a join takes to reach its devices) to shortly before
/// its kick or leave.
fn member_span(space: &PlanSpace, account: &str) -> Option<(u64, u64)> {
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
}

fn member_at(space: &PlanSpace, account: &str, at: u64) -> bool {
    member_span(space, account).is_some_and(|(from, to)| at >= from && at <= to)
}

/// Messages of `space` that `account` can see: in a `from_grant` Space a
/// late joiner sees only what was sent after its join.
fn sees(space: &PlanSpace, account: &str, sent_at: u64) -> bool {
    if space.history != "from_grant" || space.owner == account {
        return true;
    }
    space
        .members
        .iter()
        .find(|member| member.account == account)
        .is_some_and(|member| member.at_ms.is_none_or(|at| sent_at >= at + 45_000))
}

/// The members of `space` that stay from before the window to its end.
fn stable_members(space: &PlanSpace) -> Vec<String> {
    let removed: BTreeSet<&String> = space
        .kick
        .iter()
        .chain(space.leave.iter())
        .map(|removal| &removal.account)
        .collect();
    space
        .members
        .iter()
        .filter(|member| member.at_ms.is_none() && !removed.contains(&member.account))
        .map(|member| member.account.clone())
        .collect()
}

/// Generates the chaos schedule over the main `plan` and writes its actions
/// and governance into it.
#[must_use]
pub fn generate(config: &Config, plan: &mut Plan) -> ChaosPlan {
    let mut changes = Vec::new();
    let mut world = World::new(plan);
    let episodes = Episodes::plan(config, plan, &world, &mut changes);
    let relay_only = relay_only_devices(config, plan);
    let mut chaos = ChaosPlan {
        episodes,
        actions: Vec::new(),
        main_plan_changes: Vec::new(),
        default_mode: if config.local_only() {
            "local_only"
        } else {
            "public"
        }
        .to_owned(),
        relay_only,
    };
    for device in &mut plan.devices {
        device.endpoint_mode = Some(chaos.endpoint_mode(&device.id).to_owned());
    }
    world.away = chaos.away_spans();
    let mut actions = fix_late_links(config, plan, &world, &mut changes);
    for space in &plan.spaces {
        let owner_device = world
            .devices(&space.owner)
            .first()
            .cloned()
            .unwrap_or_default();
        for role in &space.roles {
            actions.push(PlannedAction {
                at_ms: role.at_ms,
                kind: "role".to_owned(),
                account: space.owner.clone(),
                device: owner_device.clone(),
                target: format!("{} {} -> {}", space.id, role.name, role.target),
                episode: None,
            });
        }
        for channel in &space.new_channels {
            actions.push(PlannedAction {
                at_ms: channel.at_ms,
                kind: "channel".to_owned(),
                account: space.owner.clone(),
                device: owner_device.clone(),
                target: format!("{} {}", space.id, channel.name),
                episode: None,
            });
        }
        if let Some(kick) = &space.kick {
            actions.push(PlannedAction {
                at_ms: kick.at_ms,
                kind: "kick".to_owned(),
                account: space.owner.clone(),
                device: owner_device.clone(),
                target: format!("{} {}", space.id, kick.account),
                episode: None,
            });
        }
        if let Some(leave) = &space.leave {
            actions.push(PlannedAction {
                at_ms: leave.at_ms,
                kind: "leave".to_owned(),
                account: leave.account.clone(),
                device: world
                    .devices(&leave.account)
                    .first()
                    .cloned()
                    .unwrap_or_default(),
                target: space.id.clone(),
                episode: None,
            });
        }
    }
    // Governance belongs to the episode whose window it falls in.
    for action in &mut actions {
        if matches!(action.kind.as_str(), "role" | "channel" | "kick" | "leave") {
            let space = action.target.split(' ').next().unwrap_or_default();
            action.episode = chaos
                .episodes
                .iter()
                .find(|episode| {
                    episode.space.as_deref() == Some(space)
                        && action.at_ms >= episode.first_down()
                        && action.at_ms <= episode.last_up()
                })
                .map(|episode| episode.id.clone());
        }
    }
    let mut timeline = Timeline {
        config,
        world: &world,
        plan,
        rng: Rng::stream(config.seed, "chaos-activity"),
        actions,
        dms: 0,
        messages: 0,
        reacted: BTreeSet::new(),
        carried: BTreeMap::new(),
        reserved: BTreeSet::new(),
    };
    timeline.run(&chaos.episodes);
    timeline.moderation_steps();
    let mut actions = timeline.actions;
    actions.sort_by_key(|action| action.at_ms);
    chaos.actions = actions;
    chaos.main_plan_changes = changes;
    chaos
}

/// The episode planner's state: what each account is busy with.
struct Episodes<'a> {
    config: &'a Config,
    activity_ms: u64,
    rng: Rng,
    episodes: Vec<Episode>,
    /// Account -> spans it must be online throughout or is in an episode.
    busy: BTreeMap<String, Vec<(u64, u64)>>,
    /// Space -> accounts that must stay members (their episode is about it).
    protected: BTreeMap<String, BTreeSet<String>>,
}

impl<'a> Episodes<'a> {
    fn plan(
        config: &'a Config,
        plan: &mut Plan,
        world: &World,
        changes: &mut Vec<String>,
    ) -> Vec<Episode> {
        let mut planner = Episodes {
            config,
            activity_ms: plan.activity_ms,
            rng: Rng::stream(config.seed, "chaos-episodes"),
            episodes: Vec::new(),
            busy: BTreeMap::new(),
            // A moderation step's Admin stays (`orch::moderation`).
            protected: plan
                .moderation
                .iter()
                .filter_map(|step| {
                    let admin = step.admin.clone()?;
                    Some((step.space.clone(), BTreeSet::from([admin])))
                })
                .collect(),
        };
        let counts = &config.chaos.episodes;
        for kind in KINDS {
            let count = match kind {
                "space_member_away" => counts.space_member_away,
                "sibling_pair_rejoin" => counts.sibling_pair_rejoin,
                "sibling_offline" => counts.sibling_offline,
                _ => counts.account_dark,
            };
            for _ in 0..count {
                let planned = (0..80).any(|_| planner.try_one(kind, plan, world, changes));
                if !planned {
                    changes.push(format!("no room for another {kind} episode"));
                }
            }
        }
        let mut episodes = planner.episodes;
        episodes.sort_by_key(Episode::first_down);
        for (index, episode) in episodes.iter_mut().enumerate() {
            let id = format!("e{:02}", index + 1);
            // Governance names carry the planning id; keep them as planned.
            episode.id = id;
        }
        episodes
    }

    fn deadline_ms(&self) -> u64 {
        self.config.chaos.catch_up_deadline_s * 1_000
    }

    fn offline_ms(&mut self, min_ms: u64) -> u64 {
        let chaos = &self.config.chaos;
        let min = (chaos.min_offline_s * 1_000).max(min_ms);
        let max = (chaos.max_offline_s * 1_000).max(min);
        self.rng.range(min, max)
    }

    fn is_free(&self, account: &str, from: u64, to: u64) -> bool {
        self.busy.get(account).is_none_or(|spans| {
            spans
                .iter()
                .all(|(start, end)| to <= *start || from >= *end)
        })
    }

    /// Fewer than `max_parallel_episodes` episodes away during `[from, to]`.
    fn parallel_ok(&self, from: u64, to: u64) -> bool {
        let overlapping = self
            .episodes
            .iter()
            .filter(|episode| episode.first_down() < to && from < episode.last_up())
            .count();
        overlapping < self.config.chaos.max_parallel_episodes.max(1) as usize
    }

    #[allow(clippy::too_many_lines)]
    fn try_one(
        &mut self,
        kind: &str,
        plan: &mut Plan,
        world: &World,
        changes: &mut Vec<String>,
    ) -> bool {
        let chaos = self.config.chaos.clone();
        let lo = frac(self.activity_ms, chaos.start_share);
        let hi = frac(self.activity_ms, chaos.end_share);
        let deadline = self.deadline_ms();
        let multi: Vec<String> = plan
            .accounts
            .iter()
            .filter(|account| match kind {
                "sibling_offline" => account.devices.len() >= 2,
                "sibling_pair_rejoin" => account.devices.len() == 3,
                _ => true,
            })
            .map(|account| account.id.clone())
            .collect();
        let Some(account) = self.rng.pick(&multi).cloned() else {
            return false;
        };
        let devices = world.devices(&account).to_vec();
        let mut space = None;
        let steps: Vec<EpisodeStep> = match kind {
            "sibling_offline" => {
                let count = self.rng.range(1, devices.len() as u64 - 1) as usize;
                let mut chosen = devices.clone();
                self.rng.shuffle(&mut chosen);
                chosen.truncate(count);
                chosen.sort();
                let length = self.offline_ms(0);
                let latest = hi.saturating_sub(length + deadline);
                if latest <= lo {
                    return false;
                }
                let down = self.rng.range(lo, latest);
                chosen
                    .into_iter()
                    .map(|device| EpisodeStep {
                        down_ms: down + self.rng.range(0, 2_000),
                        up_ms: down + length,
                        mode: mode(&mut self.rng, chaos.kill_share),
                        device,
                        role: String::new(),
                        after_checks: false,
                    })
                    .collect()
            }
            "sibling_pair_rejoin" => {
                let mut order = devices.clone();
                self.rng.shuffle(&mut order);
                // B to C leaves room for C's own changes and the carrier's lead.
                let carrier_ms = CARRIER_LAST_MS + CARRIER_LEAD_MS;
                let (gap_ab, gap_bc) = (
                    self.rng.range(20_000, 45_000),
                    self.rng.range(carrier_ms + 5_000, carrier_ms + 25_000),
                );
                let all_dark = self.rng.range(30_000, 75_000);
                let c_after = deadline + self.rng.range(10_000, 40_000);
                let length = gap_ab + gap_bc + all_dark + c_after;
                let latest = hi.saturating_sub(length + deadline);
                if latest <= lo {
                    return false;
                }
                let a_down = self.rng.range(lo, latest);
                let b_down = a_down + gap_ab;
                let c_down = b_down + gap_bc;
                let ab_up = c_down + all_dark;
                let c_up = ab_up + c_after;
                [
                    ("A", a_down, ab_up, false),
                    ("B", b_down, ab_up, false),
                    ("C", c_down, c_up, true),
                ]
                .into_iter()
                .zip(order)
                .map(|((role, down, up, after), device)| EpisodeStep {
                    device,
                    role: role.to_owned(),
                    down_ms: down,
                    up_ms: up,
                    mode: mode(&mut self.rng, chaos.kill_share),
                    after_checks: after,
                })
                .collect()
            }
            "account_dark" => {
                let length = self.offline_ms(0);
                let latest = hi.saturating_sub(length + deadline + 3_000);
                if latest <= lo {
                    return false;
                }
                let down = self.rng.range(lo, latest);
                devices
                    .iter()
                    .map(|device| EpisodeStep {
                        device: device.clone(),
                        role: String::new(),
                        down_ms: down + self.rng.range(0, 3_000),
                        up_ms: down + length + self.rng.range(0, 3_000),
                        mode: mode(&mut self.rng, chaos.kill_share),
                        after_checks: false,
                    })
                    .collect()
            }
            _ => {
                // space_member_away: a member that stays, not the owner.
                let candidates: Vec<String> = plan
                    .spaces
                    .iter()
                    .filter(|candidate| {
                        candidate.owner != account && stable_members(candidate).contains(&account)
                    })
                    .map(|candidate| candidate.id.clone())
                    .collect();
                let Some(chosen) = self.rng.pick(&candidates).cloned() else {
                    return false;
                };
                space = Some(chosen);
                let mut away = devices.clone();
                if away.len() > 1 && !self.rng.chance(0.5) {
                    self.rng.shuffle(&mut away);
                    let keep = self.rng.range(1, away.len() as u64 - 1) as usize;
                    away.truncate(keep);
                    away.sort();
                }
                let length = self.offline_ms(120_000);
                let latest = hi.saturating_sub(length + deadline);
                if latest <= lo {
                    return false;
                }
                let down = self.rng.range(lo, latest);
                away.into_iter()
                    .map(|device| EpisodeStep {
                        device,
                        role: String::new(),
                        down_ms: down,
                        up_ms: down + length,
                        mode: mode(&mut self.rng, chaos.kill_share),
                        after_checks: false,
                    })
                    .collect()
            }
        };
        let first_down = steps.iter().map(|step| step.down_ms).min().unwrap_or(0);
        let last_up = steps.iter().map(|step| step.up_ms).max().unwrap_or(0);
        let busy_from = first_down.saturating_sub(10_000);
        let busy_to = last_up + deadline + chaos.episode_gap_s * 1_000;
        if !self.is_free(&account, busy_from, busy_to) || !self.parallel_ok(first_down, last_up) {
            return false;
        }
        // A Space episode needs the owner online throughout, and a member to
        // kick or let leave.
        let mut reserve: Vec<(String, u64, u64)> = Vec::new();
        if let Some(space_id) = &space {
            let Some(index) = plan.spaces.iter().position(|item| item.id == *space_id) else {
                return false;
            };
            let owner = plan.spaces[index].owner.clone();
            let (from, to) = (first_down.saturating_sub(10_000), last_up + 60_000);
            if !self.is_free(&owner, from, to) {
                return false;
            }
            reserve.push((owner, from, to));
            let length = last_up - first_down;
            let at = |share: f64| first_down + frac(length, share);
            let protected = self.protected.get(space_id).cloned().unwrap_or_default();
            let target_space = &plan.spaces[index];
            let role_targets: BTreeSet<String> = target_space
                .roles
                .iter()
                .map(|role| role.target.clone())
                .collect();
            let mut removable: Vec<String> = stable_members(target_space)
                .into_iter()
                .filter(|member| {
                    *member != account
                        && !protected.contains(member)
                        && !role_targets.contains(member)
                })
                .collect();
            removable.sort();
            let removal_at = at(0.5);
            let kick_free = target_space.kick.is_none();
            let leave_free = target_space.leave.is_none();
            let removal = match (kick_free, leave_free) {
                (false, false) => None,
                (true, false) => Some("kick"),
                (false, true) => Some("leave"),
                (true, true) => Some(if self.rng.chance(0.5) {
                    "kick"
                } else {
                    "leave"
                }),
            }
            .and_then(|kind| {
                let candidates: Vec<&String> = removable
                    .iter()
                    .filter(|member| {
                        // A leaver acts itself: no episode of it around then.
                        kind == "kick"
                            || self.is_free(
                                member,
                                removal_at.saturating_sub(30_000),
                                removal_at + 90_000,
                            )
                    })
                    .collect();
                // Leave at least the owner, the member away and one more.
                (removable.len() >= 2)
                    .then(|| {
                        self.rng
                            .pick(&candidates)
                            .map(|member| (kind, (*member).clone()))
                    })
                    .flatten()
            });
            let mut roles_pool: Vec<String> = stable_members(target_space)
                .into_iter()
                .filter(|member| {
                    removal
                        .as_ref()
                        .is_none_or(|(_, removed)| removed != member)
                })
                .collect();
            roles_pool.sort();
            let role_target = self.rng.pick(&roles_pool).cloned();
            let planning_id = format!("{}{}", space_id, self.episodes.len() + 1);
            let target_space = &mut plan.spaces[index];
            if let Some(target) = role_target {
                target_space.roles.push(PlanRole {
                    name: format!("role-{planning_id}"),
                    permissions: ROLE_PERMISSIONS
                        .iter()
                        .map(|name| (*name).to_owned())
                        .collect(),
                    target,
                    at_ms: at(0.15),
                });
            }
            target_space.new_channels.push(PlanChannel {
                name: format!("chan-{planning_id}"),
                at_ms: at(0.3),
            });
            match removal {
                Some(("kick", member)) => {
                    target_space.kick = Some(PlanRemoval {
                        account: member,
                        at_ms: removal_at,
                    });
                }
                Some((_, member)) => {
                    reserve.push((
                        member.clone(),
                        removal_at.saturating_sub(30_000),
                        removal_at + 90_000,
                    ));
                    target_space.leave = Some(PlanRemoval {
                        account: member,
                        at_ms: removal_at,
                    });
                }
                None => changes.push(format!(
                    "{space_id}: no member left to kick or let leave during {account}'s absence"
                )),
            }
            changes.push(format!(
                "{space_id}: a role, a channel and a removal planned during {account}'s absence"
            ));
            self.protected
                .entry(space_id.clone())
                .or_default()
                .insert(account.clone());
        }
        for (owner, from, to) in reserve {
            self.busy.entry(owner).or_default().push((from, to));
        }
        self.busy
            .entry(account.clone())
            .or_default()
            .push((busy_from, busy_to));
        self.episodes.push(Episode {
            id: String::new(),
            kind: kind.to_owned(),
            account,
            space,
            steps,
            busy_from_ms: busy_from,
            busy_to_ms: busy_to,
        });
        true
    }
}

/// Moves late friendships and joins that would need an account away (or,
/// for a join, the Space owner's devices) to a time when they are not, else
/// before the window; answers them as actions.
fn fix_late_links(
    config: &Config,
    plan: &mut Plan,
    world: &World,
    changes: &mut Vec<String>,
) -> Vec<PlannedAction> {
    let mut rng = Rng::stream(config.seed, "chaos-late-links");
    let window = plan.activity_ms;
    let mut actions = Vec::new();
    for friendship in &mut plan.friendships {
        let Some(at) = friendship.at_ms else { continue };
        let ok = |at: u64| {
            world.some_free(&friendship.requester, at, at + 90_000)
                && world.some_free(&friendship.target, at, at + 90_000)
        };
        if !ok(at) {
            let moved = (0..40)
                .map(|_| rng.range(frac(window, 0.05), frac(window, 0.45)))
                .find(|candidate| ok(*candidate));
            changes.push(format!(
                "late friendship {} moved from {at} ms to {}",
                friendship.id,
                moved.map_or_else(|| "before the window".to_owned(), |to| format!("{to} ms"))
            ));
            friendship.at_ms = moved;
        }
        if let Some(at) = friendship.at_ms {
            actions.push(PlannedAction {
                at_ms: at,
                kind: "late_friendship".to_owned(),
                account: friendship.requester.clone(),
                device: String::new(),
                target: friendship.target.clone(),
                episode: None,
            });
        }
    }
    for space in &mut plan.spaces {
        let owner = space.owner.clone();
        for member in &mut space.members {
            let Some(at) = member.at_ms else { continue };
            // The joiner, every owner device (a link's host, the approver)
            // and a member who invites.
            let ok = |at: u64| {
                world.some_free(&member.account, at, at + 120_000)
                    && world.all_free(&owner, at, at + 150_000)
                    && (member.via != "invite"
                        || member.inviter == owner
                        || world.some_free(&member.inviter, at, at + 60_000))
            };
            if !ok(at) {
                let moved = (0..40)
                    .map(|_| rng.range(frac(window, 0.1), frac(window, 0.55)))
                    .find(|candidate| ok(*candidate));
                changes.push(format!(
                    "late join of {} to {} moved from {at} ms to {}",
                    member.account,
                    space.id,
                    moved.map_or_else(|| "before the window".to_owned(), |to| format!("{to} ms"))
                ));
                member.at_ms = moved;
            }
            if let Some(at) = member.at_ms {
                actions.push(PlannedAction {
                    at_ms: at,
                    kind: "late_join".to_owned(),
                    account: member.account.clone(),
                    device: String::new(),
                    target: space.id.clone(),
                    episode: None,
                });
            }
        }
    }
    actions
}

/// What an intent asks for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Want {
    /// A device picked at random picks a weighted random action.
    Random,
    /// A friend writes to the episode's account.
    DmTo,
    /// The episode's account writes from a device still online.
    DmFrom,
    /// A member posts in the episode's Space(s).
    SpaceMessage,
    /// An item the episode's account sees is edited, deleted or reacted to.
    Edit,
    Delete,
    React,
    /// The Space owner pins a message in the episode's Space.
    Pin,
    /// `sibling_pair_rejoin` (P-SIBLING-MAILBOX-CARRIER): C, the account's only device up, writes
    /// a DM...
    CarrierDm,
    /// ...edits it and reacts to it...
    CarrierEdit,
    CarrierReact,
    /// ...and deletes an older DM of the account; then C leaves before A and B return.
    CarrierDelete,
}

/// The random actions and the episodes' own, in time order.
struct Timeline<'a> {
    config: &'a Config,
    world: &'a World,
    plan: &'a mut Plan,
    rng: Rng,
    actions: Vec<PlannedAction>,
    dms: usize,
    messages: usize,
    /// `(item key, account)` pairs that reacted.
    reacted: BTreeSet<(String, String)>,
    /// Episode id -> the DM C wrote in it ([`Want::CarrierDm`]).
    carried: BTreeMap<String, String>,
    /// DMs only their episode's carrier actions change: no random or other directed edit,
    /// delete or reaction picks them.
    reserved: BTreeSet<String>,
}

/// Times spread over `[from, to]`, `count` of them.
fn spread(from: u64, to: u64, count: u32) -> Vec<u64> {
    if to <= from || count == 0 {
        return Vec::new();
    }
    let step = (to - from) / (u64::from(count) + 1);
    (1..=u64::from(count))
        .map(|index| from + step * index)
        .collect()
}

impl Timeline<'_> {
    fn run(&mut self, episodes: &[Episode]) {
        let window = self.plan.activity_ms;
        let chaos = &self.config.chaos;
        #[allow(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            clippy::cast_precision_loss
        )]
        let random =
            (chaos.actions_per_minute.max(0.0) * (window as f64 / 60_000.0) * 0.9).round() as usize;
        let mut intents: Vec<(u64, usize, Want, Option<usize>)> = Vec::new();
        let (from, to) = (frac(window, 0.02), frac(window, 0.92));
        for _ in 0..random {
            let at = self.rng.range(from, to);
            intents.push((at, intents.len(), Want::Random, None));
        }
        for (index, episode) in episodes.iter().enumerate() {
            for (at, want) in Self::episode_intents(self.config, episode) {
                intents.push((at, intents.len(), want, Some(index)));
            }
        }
        intents.sort_by_key(|(at, order, _, _)| (*at, *order));
        for (at, _, want, episode) in intents {
            match (want, episode) {
                (Want::Random, _) | (_, None) => self.random(at),
                (want, Some(index)) => {
                    if let Some(mut action) = self.directed(want, &episodes[index], at) {
                        action.episode = Some(episodes[index].id.clone());
                        self.actions.push(action);
                    }
                }
            }
        }
    }

    /// What happens to an account while it is away, by episode kind.
    fn episode_intents(config: &Config, episode: &Episode) -> Vec<(u64, Want)> {
        let chaos = &config.chaos;
        let (down, up) = (
            episode.first_down() + 8_000,
            episode.last_up().saturating_sub(8_000),
        );
        let mut intents = Vec::new();
        let mut add = |from: u64, to: u64, count: u32, want: Want| {
            for at in spread(from, to, count) {
                intents.push((at, want));
            }
        };
        match episode.kind.as_str() {
            "sibling_pair_rejoin" => {
                let step = |role: &str| episode.steps.iter().find(|step| step.role == role);
                let (Some(a), Some(b), Some(c)) = (step("A"), step("B"), step("C")) else {
                    return intents;
                };
                // B and C see these, A does not; the account's own DM is one C can delete
                // later.
                add(
                    a.down_ms + 4_000,
                    b.down_ms.saturating_sub(4_000),
                    2,
                    Want::DmTo,
                );
                add(
                    a.down_ms + 4_000,
                    b.down_ms.saturating_sub(4_000),
                    1,
                    Want::SpaceMessage,
                );
                add(
                    a.down_ms + 4_000,
                    b.down_ms.saturating_sub(4_000),
                    1,
                    Want::DmFrom,
                );
                // Every device away: the mailbox holds the DMs.
                add(
                    c.down_ms + 4_000,
                    a.up_ms.saturating_sub(4_000),
                    2,
                    Want::DmTo,
                );
                add(
                    c.down_ms + 4_000,
                    a.up_ms.saturating_sub(4_000),
                    1,
                    Want::SpaceMessage,
                );
                add(b.down_ms, a.up_ms, 1, Want::Delete);
                // A and B back, C still away.
                let back = a.up_ms + POST_RETURN_MS + 2_000;
                let c_gone = c.up_ms.saturating_sub(4_000);
                add(back, c_gone, 1, Want::DmTo);
                add(back, c_gone, 1, Want::DmFrom);
                add(back, c_gone, 1, Want::Edit);
                add(back, c_gone, 1, Want::React);
                // C alone between B's departure and its own: A and B, back while C is away,
                // get these only from the account's mailbox. The delete comes before the new
                // DM is a followup gap old, so it takes an older one.
                let first = b.down_ms + CARRIER_START_MS;
                intents.push((first, Want::CarrierDm));
                intents.push((first + 2_000, Want::CarrierDelete));
                intents.push((first + FOLLOWUP_GAP_MS + 1_000, Want::CarrierEdit));
                intents.push((b.down_ms + CARRIER_LAST_MS, Want::CarrierReact));
            }
            "sibling_offline" => {
                add(down, up, chaos.episode_dms, Want::DmTo);
                add(down, up, 2, Want::DmFrom);
                add(down, up, chaos.episode_space_messages, Want::SpaceMessage);
                add(down, up, 2, Want::Edit);
                add(down, up, 1, Want::Delete);
                add(down, up, 2, Want::React);
            }
            "account_dark" => {
                add(down, up, chaos.episode_dms, Want::DmTo);
                add(down, up, chaos.episode_space_messages, Want::SpaceMessage);
                add(down, up, 1, Want::Edit);
                add(down, up, 1, Want::Delete);
                add(down, up, 2, Want::React);
            }
            _ => {
                add(
                    down,
                    up,
                    chaos.episode_space_messages + 2,
                    Want::SpaceMessage,
                );
                add(down, up, 1, Want::Edit);
                add(down, up, 1, Want::Delete);
                add(down, up, 2, Want::React);
                add(down, up, 1, Want::DmTo);
                let length = episode.last_up() - episode.first_down();
                intents.push((episode.first_down() + frac(length, 0.4), Want::Pin));
            }
        }
        intents
    }

    fn device(&self, account: &str, index: u32) -> String {
        self.world
            .devices(account)
            .get(index as usize)
            .cloned()
            .unwrap_or_default()
    }

    /// A random online device picks a weighted random action.
    fn random(&mut self, at: u64) {
        let online: Vec<(String, u32)> = self
            .plan
            .devices
            .iter()
            .filter(|device| self.world.free(&device.id, at, at))
            .map(|device| (device.account.clone(), device.index))
            .collect();
        let Some((account, index)) = self.rng.pick(&online).cloned() else {
            return;
        };
        let weights = &self.config.chaos.weights;
        let table = [
            ("dm", weights.dm),
            ("dm_edit", weights.dm_edit),
            ("dm_delete", weights.dm_delete),
            ("dm_react", weights.dm_react),
            ("space_message", weights.space_message),
            ("space_edit", weights.space_edit),
            ("space_delete", weights.space_delete),
            ("space_react", weights.space_react),
            ("space_pin", weights.space_pin),
            ("moderation", weights.moderation),
        ];
        let total: f64 = table.iter().map(|(_, weight)| weight.max(0.0)).sum();
        if total <= 0.0 {
            return;
        }
        for _ in 0..4 {
            let mut draw = self.rng.unit() * total;
            let kind = table
                .iter()
                .find(|(_, weight)| {
                    draw -= weight.max(0.0);
                    draw < 0.0
                })
                .map_or("dm", |(kind, _)| *kind);
            let done = match kind {
                "dm" => self.dm(&account, index, None, at),
                "dm_edit" => self.dm_edit(&account, index, at, None),
                "dm_delete" => self.dm_delete(&account, index, at, None),
                "dm_react" => self.dm_react(&account, index, at, None),
                "space_message" => self.space_message(&account, index, None, at),
                "space_edit" => self.space_edit(&account, index, at, None),
                "space_delete" => self.space_delete(&account, index, at, None),
                "space_react" => self.space_react(&account, index, at, None),
                "moderation" => self.moderation_random(&account, index, at),
                _ => self.space_pin(&account, index, at, None),
            };
            if let Some(action) = done {
                self.actions.push(action);
                return;
            }
        }
    }

    /// An action directed at `episode`'s account, from accounts that are
    /// online at `at`.
    fn directed(&mut self, want: Want, episode: &Episode, at: u64) -> Option<PlannedAction> {
        let target = episode.account.as_str();
        match want {
            Want::DmTo => {
                let mut friends: Vec<String> = self.friends(target, at);
                friends.retain(|friend| !self.world.online(friend, at).is_empty());
                let friend = self.rng.pick(&friends)?.clone();
                let index = *self.rng.pick(&self.world.online(&friend, at))?;
                self.dm(&friend, index, Some(target), at)
            }
            Want::DmFrom => {
                let index = *self.rng.pick(&self.world.online(target, at))?;
                self.dm(target, index, None, at)
            }
            Want::SpaceMessage => {
                let spaces = self.spaces_of(target, at, episode.space.as_deref());
                let space = self.rng.pick(&spaces)?.clone();
                let authors: Vec<String> = self
                    .plan
                    .spaces
                    .iter()
                    .find(|candidate| candidate.id == space)
                    .map(|space| self.members_online(space, at))
                    .unwrap_or_default()
                    .into_iter()
                    .filter(|author| author != target)
                    .collect();
                let author = self.rng.pick(&authors)?.clone();
                let index = *self.rng.pick(&self.world.online(&author, at))?;
                self.space_message(&author, index, Some(&space), at)
            }
            Want::Edit | Want::Delete | Want::React => {
                // A DM or a channel message the account sees; actors online.
                let space_focus = episode.space.as_deref();
                let use_space = space_focus.is_some() || self.rng.chance(0.5);
                let scope = Scope {
                    account: target,
                    space: space_focus,
                    since: episode.first_down(),
                };
                let first = if use_space {
                    self.directed_space(want, &scope, at)
                } else {
                    self.directed_dm(want, &scope, at)
                };
                first.or_else(|| {
                    if use_space && space_focus.is_none() {
                        self.directed_dm(want, &scope, at)
                    } else if !use_space {
                        self.directed_space(want, &scope, at)
                    } else {
                        None
                    }
                })
            }
            Want::Pin => {
                let space = episode.space.clone()?;
                let owner = self
                    .plan
                    .spaces
                    .iter()
                    .find(|s| s.id == space)?
                    .owner
                    .clone();
                let index = *self.rng.pick(&self.world.online(&owner, at))?;
                self.space_pin(&owner, index, at, Some(&space))
            }
            Want::CarrierDm | Want::CarrierEdit | Want::CarrierReact | Want::CarrierDelete => {
                self.carrier(want, episode, at)
            }
            Want::Random => None,
        }
    }

    /// C's own DM changes in a `sibling_pair_rejoin`, from C while it is the account's only
    /// device up: a DM (reserved for the edit and reaction that follow), its edit, the account's
    /// reaction to it, and the delete of an older DM of the account.
    fn carrier(&mut self, want: Want, episode: &Episode, at: u64) -> Option<PlannedAction> {
        let account = episode.account.as_str();
        let c = episode.steps.iter().find(|step| step.role == "C")?;
        let index = self
            .world
            .devices(account)
            .iter()
            .position(|device| *device == c.device)?;
        let index = u32::try_from(index).ok()?;
        if self.world.online(account, at) != [index] {
            return None;
        }
        match want {
            Want::CarrierDm => {
                let action = self.dm(account, index, None, at)?;
                self.reserved.insert(action.target.clone());
                self.carried
                    .insert(episode.id.clone(), action.target.clone());
                Some(action)
            }
            Want::CarrierEdit => {
                let key = self.carried.get(&episode.id)?.clone();
                self.dm_edit(account, index, at, Some(&key))
            }
            Want::CarrierReact => {
                let key = self.carried.get(&episode.id)?.clone();
                self.dm_react(account, index, at, Some(&key))
            }
            _ => self.dm_delete(account, index, at, None),
        }
    }

    fn directed_dm(&mut self, want: Want, scope: &Scope<'_>, at: u64) -> Option<PlannedAction> {
        // The actor: the author (edit, delete) or either side (react), online.
        let candidates: Vec<(String, String)> = self
            .plan
            .dms
            .iter()
            .filter(|dm| dm.key.starts_with("cd") && dm.at_ms + FOLLOWUP_GAP_MS <= at)
            .filter(|dm| !self.reserved.contains(&dm.key))
            .filter(|dm| dm.from == scope.account || dm.to == scope.account)
            .filter(|dm| dm.delete_at_ms.is_none())
            .flat_map(|dm| {
                let actors: Vec<String> = match want {
                    Want::React => vec![dm.from.clone(), dm.to.clone()],
                    _ => vec![dm.from.clone()],
                };
                actors.into_iter().map(|actor| (dm.key.clone(), actor))
            })
            .filter(|(_, actor)| !self.world.online(actor, at).is_empty())
            .collect();
        let recent: Vec<(String, String)> = candidates
            .iter()
            .filter(|(key, _)| {
                self.plan
                    .dms
                    .iter()
                    .any(|dm| dm.key == *key && dm.at_ms >= scope.since)
            })
            .cloned()
            .collect();
        let pool = if recent.is_empty() {
            candidates
        } else {
            recent
        };
        let mut order: Vec<usize> = (0..pool.len()).collect();
        self.rng.shuffle(&mut order);
        for position in order {
            let (key, actor) = &pool[position];
            let index = *self.rng.pick(&self.world.online(actor, at))?;
            let done = match want {
                Want::Edit => self.dm_edit(actor, index, at, Some(key)),
                Want::Delete => self.dm_delete(actor, index, at, Some(key)),
                _ => self.dm_react(actor, index, at, Some(key)),
            };
            if done.is_some() {
                return done;
            }
        }
        None
    }

    fn directed_space(&mut self, want: Want, scope: &Scope<'_>, at: u64) -> Option<PlannedAction> {
        let spaces: BTreeSet<String> = self
            .spaces_of(scope.account, at, scope.space)
            .into_iter()
            .collect();
        let candidates: Vec<(String, String)> = self
            .plan
            .space_msgs
            .iter()
            .filter(|message| {
                message.key.starts_with("cs")
                    && spaces.contains(&message.space)
                    && message.at_ms + FOLLOWUP_GAP_MS <= at
                    && message.delete_at_ms.is_none()
            })
            .flat_map(|message| {
                let actors: Vec<String> = match want {
                    Want::React => self
                        .plan
                        .spaces
                        .iter()
                        .find(|space| space.id == message.space)
                        .map(|space| self.members_online(space, at))
                        .unwrap_or_default(),
                    _ => vec![message.author.clone()],
                };
                actors
                    .into_iter()
                    .map(|actor| (message.key.clone(), actor))
                    .collect::<Vec<_>>()
            })
            .filter(|(_, actor)| !self.world.online(actor, at).is_empty())
            .collect();
        let recent: Vec<(String, String)> = candidates
            .iter()
            .filter(|(key, _)| {
                self.plan
                    .space_msgs
                    .iter()
                    .any(|message| message.key == *key && message.at_ms >= scope.since)
            })
            .cloned()
            .collect();
        let pool = if recent.is_empty() {
            candidates
        } else {
            recent
        };
        let mut order: Vec<usize> = (0..pool.len()).collect();
        self.rng.shuffle(&mut order);
        for position in order {
            let (key, actor) = &pool[position];
            let index = *self.rng.pick(&self.world.online(actor, at))?;
            let done = match want {
                Want::Edit => self.space_edit(actor, index, at, Some(key)),
                Want::Delete => self.space_delete(actor, index, at, Some(key)),
                _ => self.space_react(actor, index, at, Some(key)),
            };
            if done.is_some() {
                return done;
            }
        }
        None
    }

    /// The friends of `account` that can carry a DM at `at` (a late
    /// friendship a minute after it was planned, as in the main plan).
    fn friends(&self, account: &str, at: u64) -> Vec<String> {
        let blocked = self.plan.block.as_ref();
        let mut friends: Vec<String> = self
            .plan
            .friendships
            .iter()
            .filter(|friendship| friendship.at_ms.is_none_or(|from| from + 60_000 <= at))
            .filter_map(|friendship| {
                if friendship.requester == account {
                    Some(friendship.target.clone())
                } else if friendship.target == account {
                    Some(friendship.requester.clone())
                } else {
                    None
                }
            })
            .filter(|peer| {
                !blocked.is_some_and(|block| {
                    (block.blocker == account && block.blocked == *peer)
                        || (block.blocked == account && block.blocker == *peer)
                })
            })
            .collect();
        friends.sort();
        friends.dedup();
        friends
    }

    /// The Spaces `account` is a member of at `at` (only `only` when given).
    fn spaces_of(&self, account: &str, at: u64, only: Option<&str>) -> Vec<String> {
        self.plan
            .spaces
            .iter()
            .filter(|space| only.is_none_or(|only| space.id == only))
            .filter(|space| member_at(space, account, at))
            .map(|space| space.id.clone())
            .collect()
    }

    /// The members of `space` at `at` with a device online.
    fn members_online(&self, space: &PlanSpace, at: u64) -> Vec<String> {
        std::iter::once(&space.owner)
            .chain(space.members.iter().map(|member| &member.account))
            .filter(|account| member_at(space, account, at))
            .filter(|account| !self.world.online(account, at).is_empty())
            .cloned()
            .collect()
    }

    fn action(
        &self,
        kind: &str,
        account: &str,
        index: u32,
        target: &str,
        at: u64,
    ) -> PlannedAction {
        PlannedAction {
            at_ms: at,
            kind: kind.to_owned(),
            account: account.to_owned(),
            device: self.device(account, index),
            target: target.to_owned(),
            episode: None,
        }
    }

    fn text(&mut self, nonce_value: &str) -> String {
        let count = self.rng.range(2, 12);
        format!(
            "{} {}",
            nonce::item_marker(nonce_value),
            plan::words(&mut self.rng, count)
        )
    }

    /// A DM from `account`'s device `index` to `to` (a random friend when
    /// not given).
    fn dm(
        &mut self,
        account: &str,
        index: u32,
        to: Option<&str>,
        at: u64,
    ) -> Option<PlannedAction> {
        let friends = self.friends(account, at);
        let peer = match to {
            Some(peer) => friends
                .iter()
                .find(|friend| friend.as_str() == peer)?
                .clone(),
            None => self.rng.pick(&friends)?.clone(),
        };
        let key = format!("cd{:04}", self.dms);
        self.dms += 1;
        let nonce_value = nonce::item_nonce(self.config.seed, &key);
        let text = self.text(&nonce_value);
        let files = plan::files(
            &mut self.rng,
            self.config,
            &nonce_value,
            self.config.dms.attachment_prob,
        );
        self.plan.dms.push(PlanDm {
            key: key.clone(),
            nonce: nonce_value,
            from: account.to_owned(),
            to: peer,
            device_pref: index,
            at_ms: at,
            text,
            files,
            edit: None,
            delete_at_ms: None,
            delete_device_pref: None,
            reactions: Vec::new(),
        });
        Some(self.action("dm", account, index, &key, at))
    }

    /// A random DM `account` wrote (or `key`) that may still change at `at`.
    fn own_dm(
        &mut self,
        account: &str,
        at: u64,
        key: Option<&String>,
        edit: bool,
    ) -> Option<usize> {
        let candidates: Vec<usize> = self
            .plan
            .dms
            .iter()
            .enumerate()
            .filter(|(_, dm)| {
                dm.key.starts_with("cd")
                    && dm.from == account
                    && key.map_or(!self.reserved.contains(&dm.key), |key| dm.key == *key)
                    && dm.at_ms + FOLLOWUP_GAP_MS <= at
                    && dm.delete_at_ms.is_none()
                    && (!edit || dm.edit.is_none())
                    // A delete comes after every earlier change of the item.
                    && (edit
                        || dm
                            .edit
                            .iter()
                            .map(|change| change.at_ms)
                            .chain(dm.reactions.iter().map(|reaction| reaction.at_ms))
                            .all(|changed| changed < at))
            })
            .map(|(position, _)| position)
            .collect();
        self.rng.pick(&candidates).copied()
    }

    fn dm_edit(
        &mut self,
        account: &str,
        index: u32,
        at: u64,
        key: Option<&String>,
    ) -> Option<PlannedAction> {
        let position = self.own_dm(account, at, key, true)?;
        let dm = &mut self.plan.dms[position];
        let edit_nonce = nonce::edit_nonce(self.config.seed, &dm.key);
        dm.edit = Some(PlanEdit {
            at_ms: at,
            device_pref: index,
            text: format!("{} {} edited", dm.text, nonce::edit_marker(&edit_nonce)),
            nonce: edit_nonce,
        });
        let key = dm.key.clone();
        Some(self.action("dm_edit", account, index, &key, at))
    }

    fn dm_delete(
        &mut self,
        account: &str,
        index: u32,
        at: u64,
        key: Option<&String>,
    ) -> Option<PlannedAction> {
        let position = self.own_dm(account, at, key, false)?;
        let dm = &mut self.plan.dms[position];
        dm.delete_at_ms = Some(at);
        dm.delete_device_pref = Some(index);
        let key = dm.key.clone();
        Some(self.action("dm_delete", account, index, &key, at))
    }

    fn dm_react(
        &mut self,
        account: &str,
        index: u32,
        at: u64,
        key: Option<&String>,
    ) -> Option<PlannedAction> {
        let candidates: Vec<usize> = self
            .plan
            .dms
            .iter()
            .enumerate()
            .filter(|(_, dm)| {
                dm.key.starts_with("cd")
                    && (dm.from == account || dm.to == account)
                    && key.map_or(!self.reserved.contains(&dm.key), |key| dm.key == *key)
                    && dm.at_ms + FOLLOWUP_GAP_MS <= at
                    && dm.delete_at_ms.is_none()
                    && !self.reacted.contains(&(dm.key.clone(), account.to_owned()))
            })
            .map(|(position, _)| position)
            .collect();
        let position = *self.rng.pick(&candidates)?;
        let emoji = (*self.rng.pick(&EMOJIS).unwrap_or(&"👍")).to_owned();
        let dm = &mut self.plan.dms[position];
        dm.reactions.push(PlanReaction {
            by: account.to_owned(),
            device_pref: index,
            emoji,
            at_ms: at,
        });
        let key = dm.key.clone();
        self.reacted.insert((key.clone(), account.to_owned()));
        Some(self.action("dm_react", account, index, &key, at))
    }

    /// A channel message from `account`'s device `index` into `space` (a
    /// random Space it is a member of when not given).
    fn space_message(
        &mut self,
        account: &str,
        index: u32,
        space: Option<&String>,
        at: u64,
    ) -> Option<PlannedAction> {
        let spaces = self.spaces_of(account, at, space.map(String::as_str));
        let space_id = self.rng.pick(&spaces)?.clone();
        let channels = self
            .plan
            .spaces
            .iter()
            .find(|candidate| candidate.id == space_id)?
            .text_channel_count();
        let channel = u32::try_from(self.rng.index(channels)).unwrap_or(0);
        let key = format!("cs{:04}", self.messages);
        self.messages += 1;
        let nonce_value = nonce::item_nonce(self.config.seed, &key);
        let text = self.text(&nonce_value);
        let files = plan::files(
            &mut self.rng,
            self.config,
            &nonce_value,
            self.config.spaces.attachment_prob,
        );
        self.plan.space_msgs.push(PlanSpaceMsg {
            key: key.clone(),
            nonce: nonce_value,
            space: space_id.clone(),
            channel,
            author: account.to_owned(),
            device_pref: index,
            at_ms: at,
            text,
            files,
            edit: None,
            delete_at_ms: None,
            delete_device_pref: None,
            reactions: Vec::new(),
            reply_to: None,
            mentions: Vec::new(),
            typing_ms: 0,
        });
        Some(self.action(
            "space_message",
            account,
            index,
            &format!("{space_id} {key}"),
            at,
        ))
    }

    /// Whether `space` is still pinning or about to pin message `key`.
    fn pinned(&self, space: &str, key: &str) -> bool {
        self.plan
            .spaces
            .iter()
            .find(|candidate| candidate.id == space)
            .is_some_and(|space| space.pins.iter().any(|pin| pin.message == key))
    }

    /// A random message `account` wrote (or `key`) that may still change at
    /// `at`, in a Space it is still a member of.
    fn own_message(
        &mut self,
        account: &str,
        at: u64,
        key: Option<&String>,
        edit: bool,
    ) -> Option<usize> {
        let candidates: Vec<usize> = self
            .plan
            .space_msgs
            .iter()
            .enumerate()
            .filter(|(_, message)| {
                message.key.starts_with("cs")
                    && message.author == account
                    && key.is_none_or(|key| message.key == *key)
                    && message.at_ms + FOLLOWUP_GAP_MS <= at
                    && message.delete_at_ms.is_none()
                    && (!edit || message.edit.is_none())
                    && (edit
                        || message
                            .edit
                            .iter()
                            .map(|change| change.at_ms)
                            .chain(message.reactions.iter().map(|reaction| reaction.at_ms))
                            .all(|changed| changed < at))
                    && (edit || !self.pinned(&message.space, &message.key))
                    && self
                        .plan
                        .spaces
                        .iter()
                        .find(|space| space.id == message.space)
                        .is_some_and(|space| member_at(space, account, at))
            })
            .map(|(position, _)| position)
            .collect();
        self.rng.pick(&candidates).copied()
    }

    fn space_edit(
        &mut self,
        account: &str,
        index: u32,
        at: u64,
        key: Option<&String>,
    ) -> Option<PlannedAction> {
        let position = self.own_message(account, at, key, true)?;
        let message = &mut self.plan.space_msgs[position];
        let edit_nonce = nonce::edit_nonce(self.config.seed, &message.key);
        message.edit = Some(PlanEdit {
            at_ms: at,
            device_pref: index,
            text: format!(
                "{} {} edited",
                message.text,
                nonce::edit_marker(&edit_nonce)
            ),
            nonce: edit_nonce,
        });
        let target = format!("{} {}", message.space, message.key);
        Some(self.action("space_edit", account, index, &target, at))
    }

    fn space_delete(
        &mut self,
        account: &str,
        index: u32,
        at: u64,
        key: Option<&String>,
    ) -> Option<PlannedAction> {
        let position = self.own_message(account, at, key, false)?;
        let message = &mut self.plan.space_msgs[position];
        message.delete_at_ms = Some(at);
        message.delete_device_pref = Some(index);
        let target = format!("{} {}", message.space, message.key);
        Some(self.action("space_delete", account, index, &target, at))
    }

    fn space_react(
        &mut self,
        account: &str,
        index: u32,
        at: u64,
        key: Option<&String>,
    ) -> Option<PlannedAction> {
        let candidates: Vec<usize> = self
            .plan
            .space_msgs
            .iter()
            .enumerate()
            .filter(|(_, message)| {
                message.key.starts_with("cs")
                    && key.is_none_or(|key| message.key == *key)
                    && message.at_ms + FOLLOWUP_GAP_MS <= at
                    && message.delete_at_ms.is_none()
                    && !self
                        .reacted
                        .contains(&(message.key.clone(), account.to_owned()))
                    && self
                        .plan
                        .spaces
                        .iter()
                        .find(|space| space.id == message.space)
                        .is_some_and(|space| {
                            member_at(space, account, at) && sees(space, account, message.at_ms)
                        })
            })
            .map(|(position, _)| position)
            .collect();
        let position = *self.rng.pick(&candidates)?;
        let emoji = (*self.rng.pick(&EMOJIS).unwrap_or(&"👍")).to_owned();
        let message = &mut self.plan.space_msgs[position];
        message.reactions.push(PlanReaction {
            by: account.to_owned(),
            device_pref: index,
            emoji,
            at_ms: at,
        });
        let key = message.key.clone();
        let target = format!("{} {key}", message.space);
        self.reacted.insert((key, account.to_owned()));
        Some(self.action("space_react", account, index, &target, at))
    }

    /// The owner `account` pins a message of one of its Spaces (`space`
    /// when given).
    fn space_pin(
        &mut self,
        account: &str,
        index: u32,
        at: u64,
        space: Option<&String>,
    ) -> Option<PlannedAction> {
        let owned: Vec<usize> = self
            .plan
            .spaces
            .iter()
            .enumerate()
            .filter(|(_, candidate)| {
                candidate.owner == account && space.is_none_or(|space| candidate.id == *space)
            })
            .map(|(position, _)| position)
            .collect();
        let position = *self.rng.pick(&owned)?;
        let space_id = self.plan.spaces[position].id.clone();
        let candidates: Vec<String> = self
            .plan
            .space_msgs
            .iter()
            .filter(|message| {
                message.key.starts_with("cs")
                    && message.space == space_id
                    && message.at_ms + FOLLOWUP_GAP_MS <= at
                    && message.delete_at_ms.is_none()
            })
            .map(|message| message.key.clone())
            .filter(|key| !self.pinned(&space_id, key))
            .collect();
        let key = self.rng.pick(&candidates)?.clone();
        self.plan.spaces[position].pins.push(PlanPin {
            message: key.clone(),
            at_ms: at,
            device_pref: Some(index),
        });
        Some(self.action(
            "space_pin",
            account,
            index,
            &format!("{space_id} {key}"),
            at,
        ))
    }
}

/// The moderation step in the chaos schedule (`orch::moderation`): its
/// probes come from devices online at their time, as a random action family
/// ([`Timeline::moderation_random`]) and as the catalog every run writes once
/// ([`Timeline::moderation_steps`]); approvals from a moderator, edits from
/// the author, each from a device online then.
impl Timeline<'_> {
    /// The latest a probe's approval or edit is planned.
    fn moderation_end(&self) -> u64 {
        frac(self.plan.activity_ms, 0.97)
    }

    /// The moderation steps whose Space `account` writes probes in at `at`:
    /// after the rule, before the probes end, as a member that stays.
    fn moderated_for(&self, account: &str, at: u64) -> Vec<usize> {
        let to = frac(
            self.plan.activity_ms,
            self.config.moderation.probes_to_share,
        );
        self.plan
            .moderation
            .iter()
            .enumerate()
            .filter(|(_, step)| at >= step.rule_at_ms + 10_000 && at <= to)
            .filter(|(_, step)| {
                self.plan
                    .spaces
                    .iter()
                    .find(|space| space.id == step.space)
                    .is_some_and(|space| {
                        member_at(space, account, at)
                            && (space.owner == account
                                || stable_members(space).iter().any(|member| member == account))
                    })
            })
            .map(|(index, _)| index)
            .collect()
    }

    /// A probe of the random family from `account`'s device `index`.
    fn moderation_random(&mut self, account: &str, index: u32, at: u64) -> Option<PlannedAction> {
        let steps = self.moderated_for(account, at);
        let step = *self.rng.pick(&steps)?;
        let spec = moderation::random_spec(&mut self.rng);
        self.moderation_probe(step, &spec, account, index, at, true)
    }

    /// Writes a probe of `spec` into step `step` with its approval (by a
    /// moderator with a device online then) and edit (from the author's
    /// device online then) when `spec` asks and they can be had; answers the
    /// probe's action, the followups' go straight to the actions.
    fn moderation_probe(
        &mut self,
        step: usize,
        spec: &Spec,
        account: &str,
        index: u32,
        at: u64,
        random: bool,
    ) -> Option<PlannedAction> {
        let space_id = self.plan.moderation.get(step)?.space.clone();
        let channels = self
            .plan
            .spaces
            .iter()
            .find(|space| space.id == space_id)?
            .text_channel_count();
        let channel = u32::try_from(self.rng.index(channels)).unwrap_or(0);
        let existing = self
            .plan
            .moderation
            .iter()
            .map(|step| step.probes.len())
            .sum();
        let mut maker = ProbeMaker::new(self.config.seed, existing);
        let mut probe = maker.make(spec, account, index, channel, at, &mut self.rng);
        probe.random = random;
        let target = format!("{space_id} {}", probe.key);
        let end = self.moderation_end();
        if spec.approve {
            let approve_at = at + self.rng.range(20_000, 60_000);
            let options: Vec<(String, u32)> = self.plan.moderation[step]
                .moderators()
                .into_iter()
                .flat_map(|moderator| {
                    self.world
                        .online(&moderator, approve_at)
                        .into_iter()
                        .map(move |device| (moderator.clone(), device))
                })
                .collect();
            if approve_at <= end
                && let Some((by, device)) = self.rng.pick(&options).cloned()
            {
                self.actions.push(self.action(
                    "moderation_approve",
                    &by,
                    device,
                    &target,
                    approve_at,
                ));
                probe.approve = Some(PlanApproval {
                    by,
                    device_pref: device,
                    at_ms: approve_at,
                });
            }
        }
        if let Some(kind) = spec.edit {
            let after = probe.approve.as_ref().map_or(at, |approve| approve.at_ms);
            let edit_at = after + self.rng.range(15_000, 40_000);
            let online = self.world.online(account, edit_at);
            if edit_at <= end
                && let Some(device) = self.rng.pick(&online).copied()
            {
                self.actions.push(self.action(
                    "moderation_edit",
                    account,
                    device,
                    &target,
                    edit_at,
                ));
                probe.edit = Some(PlanProbeEdit {
                    kind: kind.to_owned(),
                    device_pref: device,
                    at_ms: edit_at,
                    segments: moderation::edit_segments(kind, &mut self.rng),
                });
            }
        }
        self.plan.moderation[step].probes.push(probe);
        Some(self.action("moderation_probe", account, index, &target, at))
    }

    /// Every step's catalog at random times in its range, from writers
    /// online then (a hold kind from a plain member when one is), every
    /// third from a relay-only device and every third from a sibling device
    /// where one is online; before that, the rule's writes, each moved to
    /// when its writer (or the other moderator) has a device online.
    fn moderation_steps(&mut self) {
        let window = self.plan.activity_ms;
        let skew = moderation::hub_skew_ms();
        let settings = self.config.moderation.clone();
        for step in 0..self.plan.moderation.len() {
            self.moderation_writes(step);
            let (rule_at, late_mask_at, late_hold_at, space_id) = {
                let planned = &self.plan.moderation[step];
                (
                    planned.rule_at_ms,
                    planned
                        .changes
                        .first()
                        .map_or(window, |change| change.at_ms),
                    planned.changes.get(1).map_or(window, |change| change.at_ms),
                    planned.space.clone(),
                )
            };
            let from = frac(window, settings.probes_from_share).max(rule_at + 10_000);
            let to = frac(window, settings.probes_to_share);
            let mut specs: Vec<(Spec, u64, u64)> = moderation::CATALOG
                .iter()
                .map(|spec| (*spec, from, to))
                .collect();
            for (spec, timing) in LATE_SPECS {
                let (lo, hi) = match timing {
                    Timing::PreRule => (rule_at * 2 / 3, rule_at * 2 / 3),
                    Timing::BeforeLateMask => (from, late_mask_at.saturating_sub(30_000)),
                    Timing::LateHoldEarly => (from, late_hold_at.saturating_sub(skew + 60_000)),
                    Timing::LateHoldBefore => (
                        late_hold_at.saturating_sub(120_000),
                        late_hold_at.saturating_sub(20_000),
                    ),
                    Timing::LateHoldAfter => (late_hold_at + 20_000, late_hold_at + 120_000),
                };
                if hi < lo || (timing != Timing::PreRule && lo < rule_at) {
                    continue;
                }
                specs.push((spec, lo, hi));
            }
            let Some(space) = self
                .plan
                .spaces
                .iter()
                .find(|space| space.id == space_id)
                .cloned()
            else {
                continue;
            };
            let moderators = self.plan.moderation[step].moderators();
            let writers: Vec<String> = std::iter::once(space.owner.clone())
                .chain(stable_members(&space))
                .collect();
            for (turn, (spec, lo, hi)) in specs.into_iter().enumerate() {
                for _ in 0..30 {
                    let at = self.rng.range(lo, hi);
                    let online: Vec<&String> = writers
                        .iter()
                        .filter(|writer| member_at(&space, writer, at))
                        .filter(|writer| !self.world.online(writer, at).is_empty())
                        .collect();
                    let plain: Vec<&String> = online
                        .iter()
                        .copied()
                        .filter(|writer| !moderators.contains(writer))
                        .collect();
                    let holds = matches!(spec.kind, "hold" | "late_hold" | "pre_rule");
                    let pool = if holds && !plain.is_empty() {
                        plain
                    } else {
                        online
                    };
                    let devices: Vec<(String, u32)> = pool
                        .iter()
                        .flat_map(|writer| {
                            self.world
                                .online(writer, at)
                                .into_iter()
                                .map(|index| ((*writer).clone(), index))
                        })
                        .collect();
                    let preferred: Vec<(String, u32)> = devices
                        .iter()
                        .filter(|(writer, index)| match turn % 3 {
                            0 => self.endpoint_mode(writer, *index) == Some("relay_only"),
                            1 => *index > 0,
                            _ => true,
                        })
                        .cloned()
                        .collect();
                    let choice = self
                        .rng
                        .pick(if preferred.is_empty() {
                            &devices
                        } else {
                            &preferred
                        })
                        .cloned();
                    let Some((writer, index)) = choice else {
                        continue;
                    };
                    if let Some(action) =
                        self.moderation_probe(step, &spec, &writer, index, at, false)
                    {
                        self.actions.push(action);
                    }
                    break;
                }
            }
        }
    }

    /// The transport device `index` of `account` runs.
    fn endpoint_mode(&self, account: &str, index: u32) -> Option<&str> {
        let device = self.world.devices(account).get(index as usize)?;
        self.plan
            .devices
            .iter()
            .find(|candidate| candidate.id == *device)
            .and_then(|candidate| candidate.endpoint_mode.as_deref())
    }

    /// The Admin's appointment, the rule and its changes as actions; a
    /// change whose writer has no device online at its time goes to the
    /// other moderator, else 20 s later until one has.
    fn moderation_writes(&mut self, step: usize) {
        let planned = self.plan.moderation[step].clone();
        let target = planned.space.clone();
        if let Some(admin) = &planned.admin {
            self.actions.push(PlannedAction {
                at_ms: planned.admin_at_ms,
                kind: "moderation_admin".to_owned(),
                account: planned.owner.clone(),
                device: String::new(),
                target: format!("{target} {admin}"),
                episode: None,
            });
        }
        self.actions.push(PlannedAction {
            at_ms: planned.rule_at_ms,
            kind: "moderation_rule".to_owned(),
            account: planned.setter.clone(),
            device: String::new(),
            target: target.clone(),
            episode: None,
        });
        let moderators = planned.moderators();
        for (index, change) in planned.changes.iter().enumerate() {
            let mut at = change.at_ms;
            let mut by = change.by.clone();
            for _ in 0..60 {
                if let Some(online) = std::iter::once(change.by.clone())
                    .chain(moderators.iter().cloned())
                    .find(|moderator| !self.world.online(moderator, at).is_empty())
                {
                    by = online;
                    break;
                }
                at += 20_000;
            }
            let moved = &mut self.plan.moderation[step].changes[index];
            moved.at_ms = at;
            moved.by.clone_from(&by);
            self.actions.push(PlannedAction {
                at_ms: at,
                kind: format!("moderation_{}", change.kind),
                account: by,
                device: String::new(),
                target: target.clone(),
                episode: None,
            });
        }
    }
}

/// What a directed edit, delete or reaction may touch.
struct Scope<'a> {
    account: &'a str,
    space: Option<&'a str>,
    /// Items sent since then are preferred.
    since: u64,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::orch::plan::generate as main_plan;

    fn chaos(seed: u64) -> (Config, Plan, ChaosPlan) {
        let mut config = Config::chaos();
        config.seed = seed;
        let mut plan = main_plan(&config);
        let chaos = generate(&config, &mut plan);
        (config, plan, chaos)
    }

    #[test]
    fn the_schedule_is_deterministic_per_seed() {
        let (_, plan, first) = chaos(3);
        let (_, again_plan, again) = chaos(3);
        assert_eq!(
            serde_json::to_string(&first).unwrap(),
            serde_json::to_string(&again).unwrap()
        );
        assert_eq!(
            serde_json::to_string(&plan).unwrap(),
            serde_json::to_string(&again_plan).unwrap()
        );
        let (_, _, other) = chaos(4);
        assert_ne!(
            serde_json::to_string(&first).unwrap(),
            serde_json::to_string(&other).unwrap()
        );
    }

    #[test]
    fn several_episodes_of_every_kind_without_overlap_per_account() {
        for seed in 1..=12 {
            let (config, plan, chaos) = chaos(seed);
            assert_eq!(plan.devices.len(), 24);
            for kind in KINDS {
                let count = chaos
                    .episodes
                    .iter()
                    .filter(|episode| episode.kind == kind)
                    .count();
                assert!(count >= 2, "seed {seed}: {count} {kind}");
            }
            let deadline = config.chaos.catch_up_deadline_s * 1_000;
            for (index, episode) in chaos.episodes.iter().enumerate() {
                assert!(episode.busy_from_ms < episode.first_down());
                assert!(episode.busy_to_ms >= episode.last_up() + deadline);
                assert!(
                    episode.last_up() + deadline <= plan.activity_ms,
                    "seed {seed}: {} ends after the window",
                    episode.id
                );
                for other in &chaos.episodes[index + 1..] {
                    if other.account == episode.account {
                        assert!(
                            other.busy_from_ms >= episode.busy_to_ms
                                || other.busy_to_ms <= episode.busy_from_ms,
                            "seed {seed}: {} and {} overlap on {}",
                            episode.id,
                            other.id,
                            episode.account
                        );
                    }
                }
                for step in &episode.steps {
                    assert!(step.down_ms < step.up_ms);
                    assert!(matches!(step.mode.as_str(), "kill" | "quit"));
                }
            }
        }
    }

    #[test]
    fn episode_shapes_hold() {
        for seed in 1..=12 {
            let (_, plan, chaos) = chaos(seed);
            let devices_of = |account: &str| -> Vec<String> {
                plan.accounts
                    .iter()
                    .find(|candidate| candidate.id == account)
                    .map(|candidate| candidate.devices.clone())
                    .unwrap()
            };
            for episode in &chaos.episodes {
                let devices = devices_of(&episode.account);
                let away: BTreeSet<&String> =
                    episode.steps.iter().map(|step| &step.device).collect();
                assert_eq!(away.len(), episode.steps.len(), "seed {seed}");
                assert!(away.iter().all(|device| devices.contains(device)));
                match episode.kind.as_str() {
                    "sibling_offline" => {
                        assert!(devices.len() >= 2);
                        assert!(!away.is_empty() && away.len() < devices.len());
                    }
                    "account_dark" => assert_eq!(away.len(), devices.len()),
                    "sibling_pair_rejoin" => {
                        assert_eq!(devices.len(), 3);
                        let step = |role: &str| {
                            episode.steps.iter().find(|step| step.role == role).unwrap()
                        };
                        let (a, b, c) = (step("A"), step("B"), step("C"));
                        assert!(a.down_ms < b.down_ms && b.down_ms < c.down_ms);
                        assert_eq!(a.up_ms, b.up_ms);
                        assert!(c.down_ms < a.up_ms, "C leaves before A and B return");
                        assert!(c.up_ms > a.up_ms, "C returns last");
                        assert!(c.after_checks && !a.after_checks && !b.after_checks);
                    }
                    "space_member_away" => {
                        let space = plan
                            .spaces
                            .iter()
                            .find(|space| Some(&space.id) == episode.space.as_ref())
                            .unwrap();
                        assert_ne!(space.owner, episode.account);
                        let (from, to) = (episode.first_down(), episode.last_up());
                        let inside = |at: u64| at > from && at < to;
                        assert!(space.roles.iter().any(|role| inside(role.at_ms)));
                        assert!(space.new_channels.iter().any(|c| inside(c.at_ms)));
                        for removal in space.kick.iter().chain(space.leave.iter()) {
                            assert_ne!(removal.account, episode.account);
                            assert_ne!(removal.account, space.owner);
                        }
                        // Its owner is online throughout.
                        let owner = devices_of(&space.owner);
                        for device in &owner {
                            for at in [from, (from + to) / 2, to] {
                                assert!(chaos.online(device, at), "seed {seed}");
                            }
                        }
                    }
                    other => panic!("unknown kind {other}"),
                }
            }
        }
    }

    #[test]
    fn every_action_goes_from_a_device_online_at_its_time() {
        for seed in 1..=12 {
            let (_, plan, chaos) = chaos(seed);
            assert!(
                chaos.actions.len() > 500,
                "seed {seed}: {}",
                chaos.actions.len()
            );
            for action in &chaos.actions {
                let devices = &plan
                    .accounts
                    .iter()
                    .find(|account| account.id == action.account)
                    .unwrap()
                    .devices;
                if action.device.is_empty() {
                    assert!(
                        devices
                            .iter()
                            .any(|device| chaos.online(device, action.at_ms)),
                        "seed {seed}: {action:?}"
                    );
                } else {
                    assert!(devices.contains(&action.device), "seed {seed}: {action:?}");
                    assert!(
                        chaos.online(&action.device, action.at_ms),
                        "seed {seed}: {action:?} from a device away"
                    );
                }
            }
            // The plan's items agree: every send and followup's preferred
            // device is online then.
            let device = |account: &str, index: u32| {
                plan.accounts
                    .iter()
                    .find(|candidate| candidate.id == account)
                    .unwrap()
                    .devices[index as usize]
                    .clone()
            };
            for dm in plan.dms.iter().filter(|dm| dm.key.starts_with("cd")) {
                assert!(chaos.online(&device(&dm.from, dm.device_pref), dm.at_ms));
                if let Some(edit) = &dm.edit {
                    assert!(edit.at_ms >= dm.at_ms + FOLLOWUP_GAP_MS);
                    assert!(chaos.online(&device(&dm.from, edit.device_pref), edit.at_ms));
                }
                if let Some(at) = dm.delete_at_ms {
                    let pref = dm.delete_device_pref.unwrap();
                    assert!(chaos.online(&device(&dm.from, pref), at));
                    assert!(dm.edit.as_ref().is_none_or(|edit| edit.at_ms < at));
                    assert!(dm.reactions.iter().all(|reaction| reaction.at_ms < at));
                }
                for reaction in &dm.reactions {
                    assert!(reaction.by == dm.from || reaction.by == dm.to);
                    assert!(
                        chaos.online(&device(&reaction.by, reaction.device_pref), reaction.at_ms)
                    );
                }
            }
            for message in plan.space_msgs.iter().filter(|m| m.key.starts_with("cs")) {
                let space = plan.spaces.iter().find(|s| s.id == message.space).unwrap();
                assert!(member_at(space, &message.author, message.at_ms));
                assert!(chaos.online(&device(&message.author, message.device_pref), message.at_ms));
                for reaction in &message.reactions {
                    assert!(member_at(space, &reaction.by, reaction.at_ms));
                    assert!(sees(space, &reaction.by, message.at_ms));
                }
                if let Some(at) = message.delete_at_ms {
                    assert!(!space.pins.iter().any(|pin| pin.message == message.key));
                    assert!(member_at(space, &message.author, at));
                    assert!(message.edit.as_ref().is_none_or(|edit| edit.at_ms < at));
                    assert!(message.reactions.iter().all(|reaction| reaction.at_ms < at));
                }
                for pin in space.pins.iter().filter(|pin| pin.message == message.key) {
                    let pref = pin.device_pref.unwrap_or(0);
                    assert!(pin.at_ms >= message.at_ms + FOLLOWUP_GAP_MS);
                    assert!(chaos.online(&device(&space.owner, pref), pin.at_ms));
                }
            }
        }
    }

    /// P-SIBLING-MAILBOX-CARRIER: in every `sibling_pair_rejoin`, C alone writes a DM, edits it,
    /// reacts to it and deletes an older DM of the account, all well before it leaves; A and B
    /// return while C is away, so only the account's mailbox holds these for them.
    #[test]
    fn sibling_pair_rejoin_c_changes_dms_alone_and_leaves_before_a_and_b_return() {
        for seed in 1..=12 {
            let (_, plan, chaos) = chaos(seed);
            let mut episodes = 0;
            for episode in chaos
                .episodes
                .iter()
                .filter(|episode| episode.kind == "sibling_pair_rejoin")
            {
                episodes += 1;
                let step =
                    |role: &str| episode.steps.iter().find(|step| step.role == role).unwrap();
                let (a, b, c) = (step("A"), step("B"), step("C"));
                assert!(
                    b.down_ms + CARRIER_LAST_MS + CARRIER_LEAD_MS <= c.down_ms,
                    "seed {seed}: {} leaves C no room",
                    episode.id
                );
                assert!(c.down_ms < a.up_ms && c.up_ms > a.up_ms);
                let action = |kind: &str, at: u64| {
                    chaos
                        .actions
                        .iter()
                        .find(|action| {
                            action.kind == kind
                                && action.at_ms == at
                                && action.episode.as_deref() == Some(episode.id.as_str())
                        })
                        .unwrap_or_else(|| {
                            panic!("seed {seed}: {} has no carrier {kind}", episode.id)
                        })
                };
                let first = b.down_ms + CARRIER_START_MS;
                let dm = action("dm", first);
                let delete = action("dm_delete", first + 2_000);
                let edit = action("dm_edit", first + FOLLOWUP_GAP_MS + 1_000);
                let react = action("dm_react", b.down_ms + CARRIER_LAST_MS);
                for done in [dm, delete, edit, react] {
                    assert_eq!(done.account, episode.account);
                    assert_eq!(done.device, c.device, "seed {seed}: {done:?}");
                    assert!(chaos.online(&c.device, done.at_ms));
                    assert!(!chaos.online(&a.device, done.at_ms));
                    assert!(!chaos.online(&b.device, done.at_ms));
                }
                assert_eq!(edit.target, dm.target);
                assert_eq!(react.target, dm.target);
                assert_ne!(delete.target, dm.target);
                // The plan agrees: C's DM keeps its edit and the account's reaction, and nothing
                // else changes it; the deleted DM is an older one of the account.
                let written = plan.dms.iter().find(|item| item.key == dm.target).unwrap();
                assert_eq!(written.from, episode.account);
                assert_eq!(written.edit.as_ref().unwrap().at_ms, edit.at_ms);
                assert_eq!(written.reactions.len(), 1);
                assert_eq!(written.reactions[0].by, episode.account);
                assert!(written.delete_at_ms.is_none());
                let deleted = plan
                    .dms
                    .iter()
                    .find(|item| item.key == delete.target)
                    .unwrap();
                assert_eq!(deleted.from, episode.account);
                assert_eq!(deleted.delete_at_ms, Some(delete.at_ms));
                assert!(deleted.at_ms + FOLLOWUP_GAP_MS <= delete.at_ms);
            }
            assert!(episodes >= 2, "seed {seed}: {episodes} sibling_pair_rejoin");
        }
    }

    #[test]
    fn episodes_get_content_while_away() {
        let (_, _, chaos) = chaos(5);
        for episode in &chaos.episodes {
            let directed = chaos
                .actions
                .iter()
                .filter(|action| action.episode.as_deref() == Some(episode.id.as_str()))
                .count();
            assert!(directed >= 3, "{}: {directed} directed actions", episode.id);
        }
    }

    #[test]
    fn other_presets_have_no_chaos_fields_in_their_plan() {
        let plan = main_plan(&Config::smoke());
        let json = serde_json::to_string(&plan).unwrap();
        assert!(!json.contains("newChannels"));
        assert!(!json.contains("endpointMode"));
        assert!(!json.contains("deleteDevicePref"));
        assert!(!json.contains("devicePref\":null"));
    }
    #[test]
    #[allow(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        clippy::cast_precision_loss
    )]
    fn relay_only_devices_cover_every_multi_device_account_and_a_single_person() {
        for seed in 1..=20 {
            let (config, plan, chaos) = chaos(seed);
            let relay: BTreeSet<&String> = chaos.relay_only.iter().collect();
            let multi: Vec<&crate::orch::plan::PlanAccount> = plan
                .accounts
                .iter()
                .filter(|account| account.devices.len() > 1)
                .collect();
            let wanted =
                (plan.devices.len() as f64 * config.chaos.relay_only_share).round() as usize;
            assert_eq!(relay.len(), wanted.max(multi.len() + 1), "seed {seed}");
            for account in &multi {
                assert!(
                    account.devices.iter().any(|device| relay.contains(device)),
                    "seed {seed}: {} has no relay-only device",
                    account.id
                );
            }
            let single_person = plan
                .persons
                .iter()
                .filter(|person| person.kind == "single")
                .flat_map(|person| person.accounts.iter())
                .filter_map(|id| plan.accounts.iter().find(|account| account.id == *id))
                .any(|account| relay.contains(&account.devices[0]));
            assert!(
                single_person,
                "seed {seed}: no single-device person is relay-only"
            );
            for device in &plan.devices {
                let expected = if relay.contains(&device.id) {
                    "relay_only"
                } else {
                    "public"
                };
                assert_eq!(device.endpoint_mode.as_deref(), Some(expected));
                assert_eq!(chaos.endpoint_mode(&device.id), expected);
            }
        }
        let (_, _, first) = chaos(3);
        let (_, _, again) = chaos(3);
        assert_eq!(first.relay_only, again.relay_only);
        let mut config = Config::chaos();
        let plan = main_plan(&config);
        config.chaos.relay_only_share = 0.0;
        assert!(relay_only_devices(&config, &plan).is_empty());
        config.chaos.relay_only_share = 0.3;
        config.network.mode = "local_only".to_owned();
        assert!(relay_only_devices(&config, &plan).is_empty());
        config.network.mode = "public".to_owned();
        config.chaos.relay_only_share = 1.0;
        assert_eq!(relay_only_devices(&config, &plan).len(), plan.devices.len());
    }
}
