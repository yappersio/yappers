//! Which device takes which fault, and when (`faults-plan.json`): from the
//! seed and the configuration alone. Times are offsets into the activity
//! window, like the main plan's.
//!
//! The main-population faults land on the smoke's own devices, so the main
//! verification (every item on every device exactly once, edits, deletes,
//! reactions, files) judges what they did; [`adjust_main_plan`] removes the
//! main plan's actions the long-offline account could not take while it is
//! away (a person who is offline sends nothing), so its absence is the
//! fault's, not a failed action's. The storage and recovery faults run on
//! dedicated bots outside the main plan.

use std::collections::{BTreeMap, BTreeSet};

use serde::Serialize;

use crate::{config::Config, orch::plan::Plan, prng::Rng};

/// A fault on one or more main-plan devices.
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MainFault {
    /// `freeze`, `kill_burst`, `partition`, `long_offline`, `dup_delay` or
    /// `network_change`.
    pub kind: String,
    pub at_ms: u64,
    pub duration_ms: u64,
    /// The devices it acts on (for a partition: the cut-off side).
    pub devices: Vec<String>,
    pub accounts: Vec<String>,
}

/// A dedicated fault bot (one device unless noted), outside the main plan.
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FaultAccount {
    pub id: String,
    pub devices: Vec<String>,
    pub display_name: String,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FaultPlan {
    pub seed: u64,
    pub main: Vec<MainFault>,
    /// `fs` is the storage subject (disk full, half-written files, backup),
    /// `fo` its friend (also the pairing subject's), observer and backup
    /// holder, `fp` the pairing subject (its first device approves, the
    /// other three join).
    pub accounts: Vec<FaultAccount>,
    pub disk_full_at_ms: Option<u64>,
    pub half_written_at_ms: Option<u64>,
    /// Main faults turned on that no device or account of this seed's plan
    /// could take, with why: each is the HARD `fault_not_exercised`.
    pub unplaced: BTreeMap<String, String>,
}

impl FaultPlan {
    #[must_use]
    pub fn devices(&self) -> Vec<String> {
        self.accounts
            .iter()
            .flat_map(|account| account.devices.clone())
            .collect()
    }

    #[must_use]
    pub fn fault(&self, kind: &str) -> Option<&MainFault> {
        self.main.iter().find(|fault| fault.kind == kind)
    }
}

#[allow(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    clippy::cast_precision_loss
)]
fn share(total: u64, share: f64) -> u64 {
    (total as f64 * share) as u64
}

/// The fault plan of `config` over the main `plan`.
#[must_use]
pub fn generate(config: &Config, plan: &Plan) -> FaultPlan {
    let faults = &config.faults;
    let window = plan.activity_ms;
    let mut rng = Rng::stream(config.seed, "faults");
    let single_accounts: Vec<String> = plan
        .accounts
        .iter()
        .filter(|account| account.devices.len() == 1)
        .map(|account| account.id.clone())
        .collect();
    let owners: BTreeSet<&String> = plan.spaces.iter().map(|space| &space.owner).collect();
    let device_of = |account: &str| -> Vec<String> {
        plan.accounts
            .iter()
            .find(|candidate| candidate.id == account)
            .map(|candidate| candidate.devices.clone())
            .unwrap_or_default()
    };
    let mut main = Vec::new();
    let mut unplaced = BTreeMap::new();
    // Long offline: a one-device account that owns no Space, so its whole
    // account is away and nothing the Spaces need waits on it.
    let mut candidates: Vec<String> = single_accounts
        .iter()
        .filter(|account| !owners.contains(account))
        .cloned()
        .collect();
    rng.shuffle(&mut candidates);
    let long_offline = faults
        .long_offline
        .enabled
        .then(|| candidates.first().cloned())
        .flatten();
    if let Some(account) = &long_offline {
        main.push(MainFault {
            kind: "long_offline".to_owned(),
            at_ms: share(window, faults.long_offline.at_share),
            duration_ms: faults.long_offline.offline_s * 1_000,
            devices: device_of(account),
            accounts: vec![account.clone()],
        });
    } else if faults.long_offline.enabled {
        unplaced.insert(
            "long_offline".to_owned(),
            "no one-device account that owns no Space".to_owned(),
        );
    }
    let others: Vec<String> = plan
        .accounts
        .iter()
        .map(|account| account.id.clone())
        .filter(|account| Some(account) != long_offline.as_ref())
        .collect();
    let pick_device = |rng: &mut Rng, prefer_sibling: bool| -> Option<(String, String)> {
        let multi: Vec<&String> = others
            .iter()
            .filter(|account| device_of(account).len() > 1)
            .collect();
        if prefer_sibling && let Some(account) = rng.pick(&multi) {
            let devices = device_of(account);
            let device = devices[1 + rng.index(devices.len() - 1)].clone();
            return Some(((*account).clone(), device));
        }
        let account = rng.pick(&others)?.clone();
        let devices = device_of(&account);
        let device = devices[rng.index(devices.len())].clone();
        Some((account, device))
    };
    let no_device = "no account besides the long-offline one".to_owned();
    if faults.freeze.enabled {
        if let Some((account, device)) = pick_device(&mut rng, true) {
            main.push(MainFault {
                kind: "freeze".to_owned(),
                at_ms: share(window, faults.freeze.at_share),
                duration_ms: faults.freeze.frozen_s * 1_000,
                devices: vec![device],
                accounts: vec![account],
            });
        } else {
            unplaced.insert("freeze".to_owned(), no_device.clone());
        }
    }
    if faults.kill_burst.enabled {
        // A one-device account, so its burst has no sibling to finish it.
        let mut singles: Vec<String> = single_accounts
            .iter()
            .filter(|account| Some(*account) != long_offline.as_ref())
            .cloned()
            .collect();
        rng.shuffle(&mut singles);
        if let Some(account) = singles.first() {
            main.push(MainFault {
                kind: "kill_burst".to_owned(),
                at_ms: share(window, faults.kill_burst.at_share),
                duration_ms: faults.kill_burst.down_s * 1_000,
                devices: device_of(account),
                accounts: vec![account.clone()],
            });
        } else {
            unplaced.insert(
                "kill_burst".to_owned(),
                "no one-device account besides the long-offline one".to_owned(),
            );
        }
    }
    if faults.partition.enabled && others.len() < 2 {
        unplaced.insert(
            "partition".to_owned(),
            "fewer than two accounts besides the long-offline one, so no two sides".to_owned(),
        );
    } else if faults.partition.enabled {
        // Whole accounts on the cut-off side, never a split account.
        let mut side: Vec<String> = others.clone();
        rng.shuffle(&mut side);
        side.truncate(
            (faults.partition.accounts as usize).clamp(1, others.len().saturating_sub(1)),
        );
        main.push(MainFault {
            kind: "partition".to_owned(),
            at_ms: share(window, faults.partition.at_share),
            duration_ms: faults.partition.duration_s * 1_000,
            devices: side.iter().flat_map(|account| device_of(account)).collect(),
            accounts: side,
        });
    }
    if faults.dup_delay.enabled {
        if let Some((account, device)) = pick_device(&mut rng, false) {
            main.push(MainFault {
                kind: "dup_delay".to_owned(),
                at_ms: share(window, faults.dup_delay.at_share),
                duration_ms: faults.dup_delay.duration_s * 1_000,
                devices: vec![device],
                accounts: vec![account],
            });
        } else {
            unplaced.insert("dup_delay".to_owned(), no_device.clone());
        }
    }
    if faults.network_change.enabled {
        if let Some((account, device)) = pick_device(&mut rng, false) {
            main.push(MainFault {
                kind: "network_change".to_owned(),
                at_ms: share(window, faults.network_change.at_share),
                duration_ms: 0,
                devices: vec![device],
                accounts: vec![account],
            });
        } else {
            unplaced.insert("network_change".to_owned(), no_device);
        }
    }
    let account = |id: &str, devices: u32, name: &str| FaultAccount {
        id: id.to_owned(),
        devices: (1..=devices)
            .map(|index| format!("{id}-d{index}"))
            .collect(),
        display_name: format!("{name}-{id}"),
    };
    let mut accounts = Vec::new();
    if faults.disk_full.enabled || faults.half_written.enabled || faults.backup.enabled {
        accounts.push(account("fs", 1, "Storage"));
        accounts.push(account("fo", 1, "Observer"));
    }
    if faults.pairing.enabled {
        accounts.push(account("fp", 4, "Pairing"));
    }
    FaultPlan {
        seed: config.seed,
        main,
        accounts,
        disk_full_at_ms: faults
            .disk_full
            .enabled
            .then(|| share(window, faults.disk_full.at_share)),
        half_written_at_ms: faults
            .half_written
            .enabled
            .then(|| share(window, faults.half_written.at_share)),
        unplaced,
    }
}

/// Removes from the main plan what the long-offline account would have
/// done while away: its DMs and channel messages, its reactions, edits and
/// deletes, its late friendships and joins, its leave, and the block flow
/// when it takes part (a person who is offline does nothing). What others
/// send it stays: that is what the fault is about. The partitioned accounts'
/// late friendships and every late join move before the window too (a
/// friend request or a join needs the other side; the messages stay,
/// written on both sides of the split). Answers what it changed.
pub fn adjust_main_plan(plan: &mut Plan, faults: &FaultPlan) -> Vec<String> {
    let mut removed = Vec::new();
    if let Some(fault) = faults.fault("partition") {
        let inside = window(fault, 10_000, 10_000);
        for account in &fault.accounts {
            move_late_links(plan, account, &inside, &mut removed);
        }
        // A join needs its inviter, the owner or an admin reachable, any of
        // whom may be on the other side: every late join moves.
        for space in &mut plan.spaces {
            for member in &mut space.members {
                if member.at_ms.is_some_and(&inside) {
                    member.at_ms = None;
                    removed.push(format!(
                        "late join of {} to {} moved before the partition",
                        member.account, space.id
                    ));
                }
            }
        }
    }
    let Some(fault) = faults.fault("long_offline") else {
        return removed;
    };
    let Some(account) = fault.accounts.first().cloned() else {
        return removed;
    };
    // A margin before (an action may wait for a device that just left) and
    // after (it may still be starting).
    let inside = window(fault, 30_000, 60_000);
    plan.dms.retain(|dm| {
        let keep = !(dm.from == account && inside(dm.at_ms));
        if !keep {
            removed.push(format!("dm {}", dm.key));
        }
        keep
    });
    plan.space_msgs.retain(|message| {
        let keep = !(message.author == account && inside(message.at_ms));
        if !keep {
            removed.push(format!("channel message {}", message.key));
        }
        keep
    });
    for dm in &mut plan.dms {
        if dm.from == account {
            if dm.edit.as_ref().is_some_and(|edit| inside(edit.at_ms)) {
                dm.edit = None;
                removed.push(format!("edit of {}", dm.key));
            }
            if dm.delete_at_ms.is_some_and(&inside) {
                dm.delete_at_ms = None;
                removed.push(format!("delete of {}", dm.key));
            }
        }
        dm.reactions
            .retain(|reaction| !(reaction.by == account && inside(reaction.at_ms)));
    }
    for message in &mut plan.space_msgs {
        if message.author == account {
            if message.edit.as_ref().is_some_and(|edit| inside(edit.at_ms)) {
                message.edit = None;
                removed.push(format!("edit of {}", message.key));
            }
            if message.delete_at_ms.is_some_and(&inside) {
                message.delete_at_ms = None;
                removed.push(format!("delete of {}", message.key));
            }
        }
        message
            .reactions
            .retain(|reaction| !(reaction.by == account && inside(reaction.at_ms)));
    }
    move_late_links(plan, &account, &inside, &mut removed);
    for space in &mut plan.spaces {
        if space
            .leave
            .as_ref()
            .is_some_and(|leave| leave.account == account)
        {
            space.leave = None;
            removed.push(format!("leave of {}", space.id));
        }
    }
    if plan
        .block
        .as_ref()
        .is_some_and(|block| block.blocker == account || block.blocked == account)
    {
        plan.block = None;
        removed.push("the block flow".to_owned());
    }
    removed
}

/// Whether an offset falls in `fault`'s span widened by the margins.
fn window(fault: &MainFault, before: u64, after: u64) -> impl Fn(u64) -> bool {
    let from = fault.at_ms.saturating_sub(before);
    let to = fault.at_ms + fault.duration_ms + after;
    move |at| at >= from && at <= to
}

/// Moves `account`'s late friendships and Space joins inside the window to
/// before it, as the person would have made them.
fn move_late_links(
    plan: &mut Plan,
    account: &str,
    inside: &impl Fn(u64) -> bool,
    removed: &mut Vec<String>,
) {
    for friendship in &mut plan.friendships {
        if (friendship.requester == account || friendship.target == account)
            && friendship.at_ms.is_some_and(inside)
        {
            friendship.at_ms = None;
            removed.push(format!(
                "late friendship {} moved before the window",
                friendship.id
            ));
        }
    }
    for space in &mut plan.spaces {
        for member in &mut space.members {
            if member.account == account && member.at_ms.is_some_and(inside) {
                member.at_ms = None;
                removed.push(format!("late join of {} moved before the window", space.id));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_faults_preset_plans_every_fault_on_distinct_roles() {
        for seed in 1..=20 {
            let mut config = Config::faults();
            config.seed = seed;
            let mut plan = crate::orch::plan::generate(&config);
            let faults = generate(&config, &plan);
            for kind in [
                "long_offline",
                "freeze",
                "kill_burst",
                "partition",
                "dup_delay",
                "network_change",
            ] {
                assert!(faults.fault(kind).is_some(), "seed {seed}: no {kind}");
            }
            let away = faults.fault("long_offline").unwrap().accounts[0].clone();
            for fault in &faults.main {
                if fault.kind != "long_offline" {
                    assert!(
                        !fault.accounts.contains(&away),
                        "seed {seed}: {}",
                        fault.kind
                    );
                }
            }
            adjust_main_plan(&mut plan, &faults);
            let fault = faults.fault("long_offline").unwrap();
            assert!(plan.dms.iter().all(|dm| dm.from != away
                || dm.at_ms + 30_000 < fault.at_ms
                || dm.at_ms > fault.at_ms + fault.duration_ms + 60_000));
            // The long absence ends inside the activity window.
            assert!(fault.at_ms + fault.duration_ms < plan.activity_ms);
            let again = generate(&config, &crate::orch::plan::generate(&config));
            assert_eq!(
                serde_json::to_string(&faults).unwrap(),
                serde_json::to_string(&again).unwrap()
            );
        }
    }
}
