use super::friends::wait_contact;
use super::{online, poll};
use crate::orch::{
    exec::Exec,
    ledger,
    plan::{Plan, PlanAccount, PlanDevice, PlanFriendship},
};
use serde_json::json;
use std::{
    sync::{Arc, Mutex},
    time::Duration,
};

fn fixture_plan(base: &Plan, rank: u8) -> Plan {
    let mut plan = Plan {
        coverage: vec![rank],
        seed: base.seed,
        activity_ms: base.activity_ms,
        persons: vec![],
        accounts: vec![],
        devices: vec![],
        friendships: vec![],
        declines: vec![],
        block: None,
        spaces: vec![],
        dms: vec![],
        space_msgs: vec![],
        churn: vec![],
        voice: vec![],
        moderation: vec![],
        deferred_accounts: vec![],
    };
    for index in 0..if rank == 18 {
        1
    } else if rank == 92 {
        // The owner and ten members.
        super::yapp_crowd::ACCOUNTS
    } else if matches!(rank, 79 | 85) {
        // 79: the owner, the code joiner, the link joiner and the refused one. 85: the group
        // owner, its member and the two accounts the member invites.
        4
    } else if matches!(rank, 81 | 83 | 86 | 89 | 93) {
        // 81 and 86: the hub, the sender and the third party. 83: the owner, the member and
        // the outsider. 89: the owner, the honest member and the flooder.
        3
    } else if rank == 4 {
        if base.activity_ms > 150_000 { 12 } else { 10 }
    } else if rank == 35 {
        5
    } else if rank == 58 {
        // A five-member group, then a Space of every account: its live devices, one viewer
        // and one hostile sender (`HUB_SWARM_APP_LIVE_ACCOUNTS`, default 14).
        super::app_live::fixture_accounts()
    } else if rank == 41 {
        // The Space owner, the bot hosting the seeder, the seeding account, the late member
        // and the member the owner kicks while the account seeds.
        5
    } else if rank == 38 || rank == 59 {
        // 59: the owner, the member, the mirror and the fresh joiner.
        4
    } else if rank == 48 {
        // The owner, the member it bans, the member it kicks and the outsider.
        4
    } else if matches!(rank, 45 | 47) {
        // 45: the synced account, its friend and a later friend. 47: the common friend, the
        // host account and the account the host opens.
        3
    } else if rank == 39 {
        // The owner, the fresh joiner and five bots chatting through the backfill.
        7
    } else if rank == 71 {
        // A (primary and one reused spare), B, C and eight stranger slots.
        3 + super::load::SLOTS
    } else if rank == 73 {
        // A, B and eight stranger slots.
        2 + super::load::SLOTS
    } else if rank == 51 || rank == 55 {
        // 51: two friends and a third account. 55: the author (two devices), the
        // downloader and the second holder.
        3
    } else if rank == 49 {
        // A, B and C, and eight listeners that tip the call past the mesh
        // (`VOICE_MESH_MAX` = 10) for the forwarder repeat.
        11
    } else if matches!(rank, 32 | 34 | 63) {
        // 63: the owner, the member it times out and the outsider.
        3
    } else if matches!(rank, 57 | 61) {
        // 57: the owner, the moderator (two devices), the third account and
        // the accomplice. 61: three writers and the late joiner.
        4
    } else if rank == 19 && base.activity_ms > 150_000 {
        4
    } else if rank == 11
        || matches!(rank, 31 | 70 | 72)
        || rank == 42
        || rank == 43
        || rank == 60
        || rank == 64
        || (rank == 7 && base.activity_ms > 150_000)
    {
        3
    } else {
        2
    } {
        let id = format!("cov{rank:02}-a{index}");
        let count = if (rank == 19 && index == 2)
            || (rank == 4 && index == 10)
            || rank == 18
            || (index == 1 && rank == 57)
            || (index == 0 && matches!(rank, 31 | 32 | 71))
            || (index == 0 && matches!(rank, 33 | 36 | 37 | 44 | 45 | 55 | 88))
            || (index == 1 && rank == 55)
            || (index == 1
                && matches!(
                    rank,
                    1 | 2 | 4 | 5 | 6 | 7 | 8 | 11 | 13 | 17 | 23 | 36 | 37 | 42 | 46 | 62
                )) {
            2
        } else {
            1
        };
        let devices: Vec<_> = (1..=count).map(|d| format!("{id}-d{d}")).collect();
        for (index, device) in devices.iter().enumerate() {
            plan.devices.push(PlanDevice {
                id: device.clone(),
                account: id.clone(),
                index: index as u32,
                endpoint_mode: None,
            });
        }
        plan.accounts.push(PlanAccount {
            id: id.clone(),
            person: id.clone(),
            display_name: id,
            devices,
        });
    }
    for index in 1..if matches!(rank, 71 | 73) {
        2
    } else if matches!(rank, 4 | 16 | 18 | 19 | 25) {
        1
    } else {
        plan.accounts.len()
    } {
        plan.friendships.push(PlanFriendship {
            id: format!("cov{rank:02}-f{index}"),
            requester: plan.accounts[0].id.clone(),
            target: plan.accounts[index].id.clone(),
            method: "invite".into(),
            at_ms: None,
        });
    }
    if rank == 38 {
        // The restored pair, and a second fresh pair whose friend declines.
        plan.friendships.truncate(1);
        plan.friendships.push(PlanFriendship {
            id: "cov38-f2".into(),
            requester: plan.accounts[2].id.clone(),
            target: plan.accounts[3].id.clone(),
            method: "invite".into(),
            at_ms: None,
        });
    }
    if rank == 93 {
        // A's two spare slots: fresh devices the account is restored on (`cross_restore`).
        for suffix in super::cross_restore::SPARES {
            let id = format!("{}{suffix}", plan.accounts[0].id);
            plan.devices.push(PlanDevice {
                id: id.clone(),
                account: plan.accounts[0].id.clone(),
                index: plan.accounts[0].devices.len() as u32,
                endpoint_mode: None,
            });
            plan.accounts[0].devices.push(id);
        }
    }
    if rank == 45 {
        // The third account becomes a friend during the probe, from the synced account's sibling.
        plan.friendships.truncate(1);
    }
    if rank == 7 && plan.accounts.len() == 3 {
        plan.friendships.push(PlanFriendship {
            id: "cov07-busy".into(),
            requester: plan.accounts[2].id.clone(),
            target: plan.accounts[1].id.clone(),
            method: "invite".into(),
            at_ms: None,
        });
    }
    if rank == 35 {
        // The four peers chat among themselves while the fifth recovers.
        for requester in 1..plan.accounts.len() {
            for target in (requester + 1)..plan.accounts.len() {
                plan.friendships.push(PlanFriendship {
                    id: format!("cov35-f{requester}-{target}"),
                    requester: plan.accounts[requester].id.clone(),
                    target: plan.accounts[target].id.clone(),
                    method: "invite".into(),
                    at_ms: None,
                });
            }
        }
    }
    plan
}

/// The device ids [`fixture_plan`] makes for `rank`.
pub(super) fn fixture_devices(base: &Plan, rank: u8) -> Vec<String> {
    fixture_plan(base, rank)
        .devices
        .into_iter()
        .map(|device| device.id)
        .collect()
}

pub(super) async fn fixture(
    base: &Arc<Exec>,
    rank: u8,
    env: &[(String, String)],
) -> Result<Arc<Exec>, String> {
    let plan = fixture_plan(&base.plan, rank);
    let root = base
        .fleet
        .slots()
        .next()
        .ok_or("empty base fleet")?
        .data_dir
        .parent()
        .and_then(|p| p.parent())
        .ok_or("missing bots directory")?
        .to_path_buf();
    let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
    let fleet = base.fleet.isolated(
        plan.devices
            .iter()
            .map(|d| (d.id.clone(), root.join(&d.id)))
            .collect(),
        tx,
        env,
    )?;
    let ledger = Arc::new(Mutex::new(ledger::Ledger::default()));
    ledger::spawn_recorder(Arc::clone(&ledger), rx, base.log.clone());
    let exec = Exec::new(base.config.clone(), plan, fleet, ledger, base.log.clone());
    Ok(exec)
}

pub(super) async fn setup(exec: &Arc<Exec>) -> Result<(), String> {
    for (index, account) in exec.plan.accounts.iter().enumerate() {
        // The stress ranks start their stranger slots as fresh accounts
        // inside the probe; the fixture leaves those slots offline.
        if (exec.plan.coverage[0] == 71 && index >= 3)
            || (exec.plan.coverage[0] == 73 && index >= 2)
        {
            continue;
        }
        // Rank 93's spare slots stay fresh and offline until the probe restores onto them.
        let account = &crate::orch::plan::PlanAccount {
            devices: account
                .devices
                .iter()
                .filter(|device| !super::cross_restore::is_spare(device))
                .cloned()
                .collect(),
            ..account.clone()
        };
        online(exec, account, true).await?;
        if exec.plan.coverage[0] == 71
            && index == 0
            && let Some(spare) = account.devices.get(1)
            && let Some(slot) = exec.fleet.slot(spare)
        {
            // The spare starts blank in the probe; keep it out of fixture
            // requests until the first pairing cycle.
            exec.fleet.quit(&slot, Duration::from_secs(3)).await;
        }
        let mut initial = account.clone();
        if matches!(
            exec.plan.coverage[0],
            4 | 8 | 17 | 19 | 23 | 31 | 32 | 33 | 36 | 37 | 55 | 71
        ) {
            initial.devices.truncate(1);
        }
        exec.account_setup(&initial).await;
        if matches!(exec.plan.coverage[0], 4 | 8 | 19 | 23 | 31 | 32 | 33 | 55) {
            super::enrollment::ready(exec, &initial.devices[0], 2).await?;
            let account_id = exec.real_account(&account.id).ok_or("account missing")?;
            for joiner in &account.devices[1..] {
                exec.pair(account, &account.devices[0], joiner, Some(&account_id))
                    .await;
            }
        }
        let id = exec
            .real_account(&account.id)
            .ok_or("fixture account creation failed")?;
        for device in &initial.devices {
            poll(exec, device, "info", json!({}), |v| {
                v["accountReady"] == true && v["accountId"] == id
            })
            .await?;
        }
    }
    for friendship in exec
        .plan
        .friendships
        .iter()
        .filter(|_| exec.plan.coverage != [30])
    {
        exec.befriend(friendship, "befriend").await;
        for (a, b) in [
            (&friendship.requester, &friendship.target),
            (&friendship.target, &friendship.requester),
        ] {
            let peer = exec.real_account(b).ok_or("fixture peer missing")?;
            for d in &exec
                .plan
                .accounts
                .iter()
                .find(|account| &account.id == a)
                .ok_or("fixture account missing")?
                .devices
            {
                // T49 and reverse pairing keep their spare slots unpaired until the probe
                // uses them.
                if matches!(exec.plan.coverage.as_slice(), [36 | 37]) && d.ends_with("-d2") {
                    continue;
                }
                if exec.plan.coverage == [71] && d.ends_with("-d2") {
                    continue;
                }
                if super::cross_restore::is_spare(d) {
                    continue;
                }
                if exec.plan.coverage != [17] || d.ends_with("-d1") {
                    wait_contact(exec, d, &peer, "accepted").await?;
                }
            }
        }
    }
    if matches!(exec.plan.coverage[0], 1 | 2 | 17 | 22 | 24) {
        let (a, b, aid, bid) = super::pair(exec)?;
        super::mailbox::confirm_handoff(exec, &a, &b, &aid, &bid).await?;
    }
    Ok(())
}

#[cfg(test)]
mod isolation_tests {
    use super::*;
    #[test]
    fn ranks_have_disjoint_accounts_and_no_base_actions() {
        let base = crate::orch::plan::generate(&crate::config::Config::default());
        let mut devices = std::collections::BTreeSet::new();
        for rank in (1..=13)
            .chain(16..=27)
            .chain([30, 31, 32, 33, 34, 35, 36, 37, 38, 39, 42, 43])
            .chain(44..=48)
            .chain(50..=56)
            .chain([58, 59, 60, 61, 63, 65, 68])
            .chain([70, 71, 72, 73, 74, 75])
            .chain(78..=93)
        {
            let plan = fixture_plan(&base, rank);
            for device in &plan.devices {
                assert!(devices.insert(device.id.clone()));
                assert!(!base.devices.iter().any(|d| d.id == device.id));
            }
            assert!(plan.spaces.is_empty() && plan.dms.is_empty() && plan.churn.is_empty());
            for friendship in &plan.friendships {
                assert!(plan.accounts.iter().any(|a| a.id == friendship.requester));
                assert!(plan.accounts.iter().any(|a| a.id == friendship.target));
            }
        }
    }
    #[test]
    fn round_two_cli_accepts_each_opt_in_rank() {
        use clap::Parser;
        for rank in crate::orch::coverage::COVERAGE_RANKS {
            let args =
                crate::orch::SwarmArgs::try_parse_from(["swarm", "--coverage", &rank.to_string()])
                    .unwrap();
            assert_eq!(args.coverage, [*rank]);
        }
    }

    #[test]
    fn the_soundboard_name_is_rank_forty_nine_with_eleven_single_device_accounts() {
        use clap::Parser;
        let args =
            crate::orch::SwarmArgs::try_parse_from(["swarm", "--coverage", "soundboard"]).unwrap();
        assert_eq!(args.coverage, [49]);
        assert!(crate::orch::coverage::implements(49));
        let base = crate::orch::plan::generate(&crate::config::Config::default());
        let plan = fixture_plan(&base, 49);
        assert_eq!(plan.accounts.len(), 11);
        assert!(
            plan.accounts
                .iter()
                .all(|account| account.devices.len() == 1)
        );
        assert_eq!(plan.friendships.len(), 10);
    }

    #[test]
    fn the_join_usable_name_is_rank_thirty_nine() {
        use clap::Parser;
        let args =
            crate::orch::SwarmArgs::try_parse_from(["swarm", "--coverage", "join-usable"]).unwrap();
        assert_eq!(args.coverage, [39]);
        assert!(crate::orch::coverage::implements(39));
    }
    #[test]
    fn renewal_and_pairing_fixtures_have_the_required_devices() {
        let full = crate::orch::plan::generate(&crate::config::Config::default());
        assert_eq!(fixture_plan(&full, 17).accounts[1].devices.len(), 2);
        assert_eq!(fixture_plan(&full, 18).accounts[0].devices.len(), 2);
        assert_eq!(fixture_plan(&full, 19).accounts[2].devices.len(), 2);
        let smoke = crate::orch::plan::generate(&crate::config::Config::smoke());
        assert_eq!(fixture_plan(&smoke, 19).accounts.len(), 2);
    }
    #[test]
    fn ownership_and_recovery_fixtures_have_the_accounts_their_probes_need() {
        let full = crate::orch::plan::generate(&crate::config::Config::default());
        let ownership = fixture_plan(&full, 34);
        assert_eq!(ownership.accounts.len(), 3);
        assert!(
            ownership
                .accounts
                .iter()
                .all(|account| account.devices.len() == 1)
        );
        let recovery = fixture_plan(&full, 35);
        assert_eq!(recovery.accounts.len(), 5);
        assert!(
            recovery
                .accounts
                .iter()
                .all(|account| account.devices.len() == 1)
        );
        assert_eq!(recovery.friendships.len(), 10);
    }

    #[test]
    fn pairing_fixtures_have_a_spare_unpaired_slot_on_both_accounts() {
        let base = crate::orch::plan::generate(&crate::config::Config::default());
        for rank in [36, 37] {
            let plan = fixture_plan(&base, rank);
            assert_eq!(plan.accounts.len(), 2);
            assert!(
                plan.accounts
                    .iter()
                    .all(|account| account.devices.len() == 2),
                "rank {rank}"
            );
            assert_eq!(plan.friendships.len(), 1, "rank {rank}");
        }
    }

    #[test]
    fn dm_history_fixture_has_a_restored_pair_and_a_second_fresh_pair() {
        let base = crate::orch::plan::generate(&crate::config::Config::default());
        let plan = fixture_plan(&base, 38);
        assert_eq!(plan.accounts.len(), 4);
        assert!(
            plan.accounts
                .iter()
                .all(|account| account.devices.len() == 1)
        );
        assert_eq!(plan.friendships.len(), 2);
        assert_eq!(plan.friendships[0].requester, plan.accounts[0].id);
        assert_eq!(plan.friendships[0].target, plan.accounts[1].id);
        assert_eq!(plan.friendships[1].requester, plan.accounts[2].id);
        assert_eq!(plan.friendships[1].target, plan.accounts[3].id);
    }

    #[test]
    fn the_0_0_2_probe_fixtures_have_the_accounts_and_devices_their_probes_read() {
        let base = crate::orch::plan::generate(&crate::config::Config::default());
        let devices = |rank: u8| -> Vec<usize> {
            fixture_plan(&base, rank)
                .accounts
                .iter()
                .map(|account| account.devices.len())
                .collect()
        };
        let friendships = |rank: u8| fixture_plan(&base, rank).friendships.len();
        assert_eq!(devices(44), [2, 1]);
        assert_eq!(friendships(44), 1);
        assert_eq!(devices(45), [2, 1, 1]);
        assert_eq!(friendships(45), 1);
        assert_eq!(devices(46), [1, 2]);
        assert_eq!(friendships(46), 1);
        assert_eq!(devices(62), [1, 2]);
        assert_eq!(friendships(62), 1);
        assert_eq!(devices(47), [1, 1, 1]);
        assert_eq!(friendships(47), 2);
        assert_eq!(devices(48), [1, 1, 1, 1]);
        assert_eq!(friendships(48), 3);
        assert_eq!(devices(50), [1, 1]);
        assert_eq!(friendships(50), 1);
        assert_eq!(devices(51), [1, 1, 1]);
        assert_eq!(friendships(51), 2);
        assert_eq!(devices(52), [1, 1]);
        assert_eq!(friendships(52), 1);
        assert_eq!(devices(53), [1, 1]);
        assert_eq!(friendships(53), 1);
        assert_eq!(devices(54), [1, 1]);
        assert_eq!(friendships(54), 1);
        assert_eq!(devices(55), [2, 2, 1]);
        assert_eq!(friendships(55), 2);
        assert_eq!(devices(56), [1, 1]);
        assert_eq!(friendships(56), 1);
        assert_eq!(devices(59), [1, 1, 1, 1]);
        assert_eq!(friendships(59), 3);
        assert_eq!(devices(60), [1, 1, 1]);
        assert_eq!(friendships(60), 2);
        for rank in 44..=48 {
            let plan = fixture_plan(&base, rank);
            assert!(
                plan.friendships
                    .iter()
                    .all(|friendship| friendship.requester == plan.accounts[0].id),
                "rank {rank}"
            );
        }
    }

    #[test]
    fn the_stress_fixtures_have_their_spare_and_stranger_slots() {
        let base = crate::orch::plan::generate(&crate::config::Config::default());
        let mailbox = fixture_plan(&base, 70);
        assert_eq!(mailbox.accounts.len(), 3);
        assert_eq!(mailbox.friendships.len(), 2);
        let lifetime = fixture_plan(&base, 71);
        assert_eq!(lifetime.accounts.len(), 3 + super::super::load::SLOTS);
        assert_eq!(lifetime.accounts[0].devices.len(), 2);
        assert_eq!(lifetime.friendships.len(), 1);
        let clock = fixture_plan(&base, 72);
        assert_eq!(clock.accounts.len(), 3);
        assert_eq!(clock.friendships.len(), 2);
        let spam = fixture_plan(&base, 73);
        assert_eq!(spam.accounts.len(), 2 + super::super::load::SLOTS);
        assert_eq!(spam.friendships.len(), 1);
        for rank in [74, 75] {
            let plan = fixture_plan(&base, rank);
            assert_eq!(plan.accounts.len(), 2, "rank {rank}");
            assert_eq!(plan.friendships.len(), 1, "rank {rank}");
        }
    }

    #[test]
    fn the_new_feature_fixtures_have_the_accounts_their_probes_read() {
        let base = crate::orch::plan::generate(&crate::config::Config::default());
        let shape = |rank: u8| -> Vec<usize> {
            fixture_plan(&base, rank)
                .accounts
                .iter()
                .map(|account| account.devices.len())
                .collect()
        };
        for (rank, devices) in [
            (78, vec![1, 1]),
            (79, vec![1, 1, 1, 1]),
            (80, vec![1, 1]),
            (81, vec![1, 1, 1]),
            (82, vec![1, 1]),
            (83, vec![1, 1, 1]),
            (84, vec![1, 1]),
            (85, vec![1, 1, 1, 1]),
            (86, vec![1, 1, 1]),
            (87, vec![1, 1]),
            (88, vec![2, 1]),
            (89, vec![1, 1, 1]),
            (90, vec![1, 1]),
            (91, vec![1, 1]),
            (92, vec![1; 11]),
            (93, vec![3, 1, 1]),
        ] {
            assert_eq!(shape(rank), devices, "rank {rank}");
            let plan = fixture_plan(&base, rank);
            assert_eq!(plan.friendships.len(), devices.len() - 1, "rank {rank}");
            assert!(
                plan.friendships
                    .iter()
                    .all(|friendship| friendship.requester == plan.accounts[0].id),
                "rank {rank}"
            );
        }
    }

    #[test]
    fn offline_signup_starts_two_single_devices_with_a_deferred_friendship() {
        let base = crate::orch::plan::generate(&crate::config::Config::default());
        let plan = fixture_plan(&base, 30);
        assert_eq!(plan.accounts.len(), 2);
        assert!(plan.accounts.iter().all(|a| a.devices.len() == 1));
        assert_eq!(plan.friendships.len(), 1);
        assert_eq!(plan.friendships[0].requester, plan.accounts[0].id);
        assert_eq!(plan.friendships[0].target, plan.accounts[1].id);
    }
}
