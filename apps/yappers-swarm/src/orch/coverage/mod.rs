//! Isolated post-convergence probes using the normal action ledger and findings.
use super::{
    exec::{Act, Exec, Retry},
    ledger,
    plan::PlanAccount,
    verify::Finding,
};
use fixture::{fixture, setup};
use serde_json::{Value, json};
use std::{sync::Arc, time::Duration};
mod account_switch;
mod app_durability;
mod app_live;
mod app_mirror;
mod app_room;
mod ban_invites;
mod bot_crons;
mod bots_ai;
mod bots_mcp_local;
mod bots_e2e;
mod calls;
mod catch_up;
mod clock_skew;
mod clock_skew_grid;
mod covers;
mod creation_flood;
mod cross_restore;
mod demotion;
mod device_remove;
mod dm_history;
mod dm_poke;
mod dm_reaction_sets;
mod download_lifecycle;
mod enrollment;
mod expressions;
mod fixture;
mod forward;
mod friends;
mod governance;
mod group_admin;
mod groups;
mod hidden;
mod history;
mod join_usable;
mod lifetime_stress;
mod link_previews;
mod link_v5;
mod load;
mod mailbox;
mod mailbox_change;
mod mailbox_cross;
mod mailbox_switch;
mod messages;
mod moderation_pack;
mod multi_device;
mod my_yapps;
mod offline_signup;
mod onboarding;
mod ownership;
mod pairing;
pub(super) mod paths;
mod polls;
mod pressure;
mod push;
mod recover;
mod relationships;
mod relay;
mod relay_route;
mod remote_control;
mod restore;
mod safety_words;
mod search;
mod seeder;
mod personal_sounds;
mod soundboard;
mod space_admin;
mod space_avatar;
mod space_codes;
mod space_flood;
mod spaces;
mod spam_stress;
mod sticker_packs;
mod sticker_sources;
mod storage;
mod threads;
mod voice_reports;
mod webxdc_lane;
mod yapp_crowd;
mod yapp_gate;
mod yappers_server;
mod yappers_server_samples;

pub(super) async fn call(
    exec: &Exec,
    device: &str,
    cmd: &str,
    args: Value,
) -> Result<Value, String> {
    call_within(exec, device, cmd, args, Duration::from_secs(60)).await
}

/// [`call`] with its own answer bound, for a command that takes longer than a minute.
pub(super) async fn call_within(
    exec: &Exec,
    device: &str,
    cmd: &str,
    args: Value,
    timeout: Duration,
) -> Result<Value, String> {
    let account = exec
        .plan
        .devices
        .iter()
        .find(|d| d.id == device)
        .ok_or("unknown device")?;
    exec.act(Act {
        kind: "coverage",
        key: cmd,
        account: &account.account,
        pref: 0,
        device: Some(device),
        cmd,
        args,
        timeout,
        retry: Retry::Optional,
    })
    .await
    .map(|done| done.answer.result)
    .map_err(|failed| failed.error.code())
}

pub(super) fn pair(exec: &Exec) -> Result<(PlanAccount, PlanAccount, String, String), String> {
    let ledger = ledger::lock(&exec.ledger);
    let friend = ledger
        .friends
        .iter()
        .find(|f| f.plan_id == exec.plan.friendships[0].id && f.outcome == "accepted")
        .ok_or("fixture friendship not accepted")?;
    let account = |id: &str| {
        exec.plan
            .accounts
            .iter()
            .find(|a| a.id == id)
            .cloned()
            .ok_or("account missing")
    };
    Ok((
        account(&friend.requester)?,
        account(&friend.target)?,
        ledger
            .account_id(&friend.requester)
            .ok_or("sender missing")?,
        ledger
            .account_id(&friend.target)
            .ok_or("recipient missing")?,
    ))
}

pub(super) async fn online(exec: &Exec, account: &PlanAccount, up: bool) -> Result<(), String> {
    for device in &account.devices {
        let slot = exec.fleet.slot(device).ok_or("missing slot")?;
        if up {
            if !slot.is_online() {
                exec.fleet.start(&slot).await?;
            }
            if !exec.fleet.wait_online(&slot, Duration::from_secs(30)).await {
                return Err("restart timed out".into());
            }
            // Process readiness precedes the app's asynchronous network start.
            // A fresh onboarding/restore fixture has no ready account yet.
            if call(exec, device, "info", json!({})).await?["accountReady"] == true {
                poll(exec, device, "info", json!({}), |v| v["network"] == "ready").await?;
            }
        } else {
            exec.fleet.quit(&slot, Duration::from_secs(3)).await;
        }
    }
    Ok(())
}

/// One member's honest send pace in one Space channel: the per-author rate limit
/// (`hub_core::limits::SPACE_MESSAGE_RATE_LIMIT_CREATES` creates per
/// `SPACE_MESSAGE_RATE_LIMIT_WINDOW_MS`) that every device enforces and an honest client
/// refuses before signing (`scoped_send_paced`). A probe that writes a backlog through a
/// member who is not exempt waits here, as a person would, rather than being refused.
pub(super) struct SendPace {
    sent: std::collections::VecDeque<tokio::time::Instant>,
}

impl SendPace {
    pub(super) fn new() -> Self {
        Self {
            sent: std::collections::VecDeque::new(),
        }
    }

    /// When the next create would be inside the limit. A send is recorded once its answer
    /// came back, at or after the time its device signed it, so this never runs early.
    fn free_at(&self) -> Option<tokio::time::Instant> {
        let window = Duration::from_millis(hub_core::limits::SPACE_MESSAGE_RATE_LIMIT_WINDOW_MS);
        (self.sent.len() >= hub_core::limits::SPACE_MESSAGE_RATE_LIMIT_CREATES)
            .then(|| self.sent.front().copied())
            .flatten()
            .map(|oldest| oldest + window + Duration::from_millis(50))
    }

    /// Sends `args` with `send_space` from `device` once the pace has room, and records it.
    pub(super) async fn send(
        &mut self,
        exec: &Exec,
        device: &str,
        args: Value,
    ) -> Result<Value, String> {
        if let Some(at) = self.free_at() {
            tokio::time::sleep_until(at).await;
        }
        let sent = call(exec, device, "send_space", args).await?;
        self.sent.push_back(tokio::time::Instant::now());
        while self.sent.len() > hub_core::limits::SPACE_MESSAGE_RATE_LIMIT_CREATES {
            self.sent.pop_front();
        }
        Ok(sent)
    }
}

pub(super) async fn wait_dm(
    exec: &Exec,
    device: &str,
    peer: &str,
    nonce: &str,
) -> Result<Value, String> {
    wait_dm_within(exec, device, peer, nonce, Duration::from_secs(30)).await
}

/// [`wait_dm`] with its own bound, for a DM that may take the deferred path.
pub(super) async fn wait_dm_within(
    exec: &Exec,
    device: &str,
    peer: &str,
    nonce: &str,
    bound: Duration,
) -> Result<Value, String> {
    let deadline = tokio::time::Instant::now() + bound;
    loop {
        match call(
            exec,
            device,
            "dm_find",
            json!({"peer": peer, "nonce": nonce}),
        )
        .await
        {
            Ok(value) => return Ok(value),
            Err(error) if tokio::time::Instant::now() >= deadline => return Err(error),
            Err(_) => tokio::time::sleep(Duration::from_millis(500)).await,
        }
    }
}

async fn poll(
    exec: &Exec,
    device: &str,
    cmd: &str,
    args: Value,
    matches: impl Fn(&Value) -> bool,
) -> Result<Value, String> {
    // Rank 18: a signup that failed while both stores were down retries after about a minute
    // on the real network (2026-12-05: both stores up at 14:16:20, signed up at 14:17:19).
    let deadline = tokio::time::Instant::now()
        + Duration::from_secs(
            if matches!(
                exec.plan.coverage.as_slice(),
                [
                    9
                    | 18
                    | 20
                    | 22
                    | 31
                    | 32
                    | 34
                    | 35
                    | 36
                    | 37
                    | 38
                    | 41
                    | 44..=48
                    | 50..=57
                    | 61
                    | 64
                    | 69
                    | 70..=75
                    | 78..=94,
                ]
            ) {
                180
            } else {
                60
            },
        );
    loop {
        if let Ok(value) = call(exec, device, cmd, args.clone()).await
            && matches(&value)
        {
            return Ok(value);
        }
        if tokio::time::Instant::now() >= deadline {
            let last = call(exec, device, cmd, args.clone()).await;
            return Err(format!(
                "{device} {cmd} assertion did not converge: {last:?}"
            ));
        }
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
}
/// The code of a product refusal; an error when the command succeeded, or failed in the harness
/// (a timeout or a lost bot is no refusal).
pub(super) fn refused(result: Result<Value, String>) -> Result<String, String> {
    match result {
        Ok(value) => Err(format!("the command was not refused: {value}")),
        Err(code)
            if matches!(
                code.as_str(),
                "timeout" | "bot_exited" | "bot_offline" | "harness"
            ) =>
        {
            Err(format!("the refusal was a harness failure: {code}"))
        }
        Err(code) => Ok(code),
    }
}

/// Ranks whose accounts and mailbox traffic must stay on stores this run owns, never the
/// configured operator mailbox; for a run whose bots span machines (`remote`) the run-owned
/// stores still serve them (their catalog travels to each host, `orch::procs`), while the base
/// run uses the operator mailbox, as a multi-host run must.
pub(super) fn run_owned_store_guard_on(
    rank: u8,
    config: &crate::config::Config,
    remote: bool,
) -> Option<String> {
    if remote && matches!(rank, 16..=18 | 22 | 24 | 54) {
        return None;
    }
    if rank == 54 && config.network.mailbox.starts_with("file:") {
        return None;
    }
    if matches!(rank, 16..=18 | 22 | 24 | 30 | 31 | 54 | 70 | 71 | 73)
        && config.network.mailbox != "local"
    {
        return Some(format!(
            "coverage rank {rank} requires run-owned local mailbox stores (--mailbox local), not {:?}",
            config.network.mailbox
        ));
    }
    None
}

/// The ranks that run with bots on other machines (`--hosts`): each acts only through bot
/// commands and the slots' own file operations (`orch::procs::BotSlot`), never on a local
/// path a remote bot cannot see. The devices across machines suite runs these.
pub(crate) const REMOTE_SAFE: &[u8] = &[
    9, 16, 17, 18, 20, 22, 24, 32, 33, 35, 36, 37, 38, 44, 45, 47, 54, 93,
];

/// The coverage fixture's device ids for `rank` under `base`, so a hosts file can pin them.
pub(crate) fn fixture_devices(base: &crate::orch::plan::Plan, rank: u8) -> Vec<String> {
    fixture::fixture_devices(base, rank)
}

/// The prefix of a probe's error that is a skip, not a failure: a service the probe needs is
/// missing where it runs (the mailbox's link preview service, say). The rank is recorded skipped
/// with the rest as its reason.
pub(super) const SKIPPED: &str = "skipped: ";

fn skip_reason(rank: u8) -> Option<String> {
    match rank {
        74 => onboarding::skip_reason(),
        75 => bot_crons::skip_reason(),
        _ => None,
    }
}

pub async fn run(
    exec: &Arc<Exec>,
    gateway: Option<&crate::push::RecordingGateway>,
) -> Vec<Finding> {
    let mut findings = Vec::new();
    for rank in &exec.config.coverage {
        if matches!(*rank, 31 | 70) && !exec.config.local_only() {
            findings.push(Finding {
                category: format!("coverage_rank_{rank}"),
                hard: true,
                device: None,
                account: None,
                item: None,
                detail: "mailbox switching coverage requires --network local_only".into(),
            });
            continue;
        }
        let remote = exec.fleet.remote();
        if let Some(detail) = run_owned_store_guard_on(*rank, &exec.config, remote) {
            findings.push(Finding {
                category: format!("coverage_rank_{rank}"),
                hard: true,
                device: None,
                account: None,
                item: None,
                detail,
            });
            continue;
        }
        if let Some(reason) = skip_reason(*rank) {
            ledger::lock(&exec.ledger).coverage.insert(
                *rank,
                ledger::CoverageOutcome::Skipped {
                    reason: reason.clone(),
                },
            );
            exec.log.write(&json!({
                "event":"coverage_skipped",
                "rank":rank,
                "reason":reason,
            }));
            continue;
        }
        let external_mailbox = *rank == 54 && exec.config.network.mailbox.starts_with("file:");
        let mut stores = if matches!(rank, 16..=18 | 22 | 24 | 30 | 31 | 54 | 70 | 71 | 73)
            && !external_mailbox
        {
            if exec.config.network.mailbox != "local" && !remote {
                findings.push(Finding {
                    category: format!("coverage_rank_{rank}"),
                    hard: true,
                    device: None,
                    account: None,
                    item: None,
                    detail: "run-owned local stores required".into(),
                });
                continue;
            }
            let root = exec
                .fleet
                .slots()
                .next()
                .unwrap()
                .data_dir
                .parent()
                .unwrap()
                .parent()
                .unwrap()
                .parent()
                .unwrap()
                .join(format!("coverage-{rank}-mailboxes"));
            match crate::mailbox::coverage::Stores::start(
                root,
                if matches!(*rank, 22 | 31) { 3 } else { 2 },
                if exec.config.local_only() {
                    hub_net::EndpointMode::LocalOnly
                } else {
                    hub_net::EndpointMode::Public
                },
            )
            .await
            {
                Ok(value) => Some(value),
                Err(detail) => {
                    findings.push(Finding {
                        category: format!("coverage_rank_{rank}"),
                        hard: true,
                        device: None,
                        account: None,
                        item: None,
                        detail,
                    });
                    continue;
                }
            }
        } else {
            None
        };
        let initial_outage = async {
            if matches!(*rank, 16 | 18 | 30) {
                stores.as_mut().unwrap().down(1).await?;
            }
            if matches!(*rank, 18 | 30) {
                stores.as_mut().unwrap().down(0).await?;
            }
            Ok::<(), String>(())
        }
        .await;
        let external_env = if external_mailbox {
            std::env::var("HUB_SWARM_HINTS")
                .ok()
                .map(|hints| vec![("HUB_SWARM_HINTS".to_owned(), hints)])
                .unwrap_or_default()
        } else {
            Vec::new()
        };
        let isolated = fixture(
            exec,
            *rank,
            stores
                .as_ref()
                .map_or(external_env.as_slice(), |s| s.env.as_slice()),
        )
        .await;
        let result = match &isolated {
            Err(error) => Err(error.clone()),
            Ok(probe) => {
                let result = match async {
                    initial_outage?;
                    setup(probe).await
                }
                .await
                {
                    Err(error) => Err(format!("fixture: {error}")),
                    Ok(()) => run_rank(probe, *rank, gateway, stores.as_mut()).await,
                };
                // The path proof: what every probe device's connections did, judged by the
                // run's path mode; a forbidden path fails the rank.
                let devices: Vec<String> =
                    probe.fleet.slots().map(|slot| slot.id.clone()).collect();
                let paths = paths::collect(probe, &devices, &exec.config.network.path_mode).await;
                let result = match result {
                    Ok(()) if !paths.violations.is_empty() => Err(format!(
                        "{} forbidden paths, first: {} {}",
                        paths.violations.len(),
                        paths.violations[0].0,
                        paths.violations[0].1
                    )),
                    other => other,
                };
                probe.stop_probes();
                probe.fleet.stop_all(true).await;
                let path = probe
                    .fleet
                    .slots()
                    .next()
                    .unwrap()
                    .data_dir
                    .parent()
                    .unwrap()
                    .parent()
                    .unwrap()
                    .parent()
                    .unwrap()
                    .join(format!("coverage-{rank}-ledger.json"));
                let _ = std::fs::write(
                    path.with_file_name(format!("coverage-{rank}-paths.json")),
                    serde_json::to_vec_pretty(&paths.evidence).unwrap_or_default(),
                );
                let evidence = serde_json::to_vec_pretty(&*ledger::lock(&probe.ledger))
                    .map_err(|e| e.to_string())
                    .and_then(|bytes| std::fs::write(path, bytes).map_err(|e| e.to_string()));
                if let Err(detail) = evidence {
                    findings.push(Finding {
                        category: "coverage_evidence".into(),
                        hard: true,
                        device: None,
                        account: None,
                        item: None,
                        detail,
                    });
                }

                result
            }
        };
        if let Some(stores) = &mut stores
            && let Err(error) = stores.shutdown().await
        {
            exec.log
                .write(&json!({"event":"coverage_store_shutdown", "rank":rank, "error":error}));
        }
        // A probe whose service is missing says so (`skipped: ...`) rather than passing.
        if let Err(detail) = &result
            && let Some(reason) = detail.strip_prefix(SKIPPED)
        {
            ledger::lock(&exec.ledger).coverage.insert(
                *rank,
                ledger::CoverageOutcome::Skipped {
                    reason: reason.to_owned(),
                },
            );
            exec.log.write(&json!({
                "event":"coverage_skipped",
                "rank":rank,
                "reason":reason,
            }));
            continue;
        }
        let outcome = match &result {
            Ok(()) => ledger::CoverageOutcome::Passed,
            Err(detail) => ledger::CoverageOutcome::Failed {
                reason: detail.clone(),
            },
        };
        ledger::lock(&exec.ledger).coverage.insert(*rank, outcome);
        exec.log.write(&json!({"event":"coverage",
             "rank":rank,
             "pass":result.is_ok(),
             "error":result.as_ref().err()}));
        if let Err(detail) = result {
            findings.push(Finding {
                category: format!("coverage_rank_{rank}"),
                hard: true,
                device: None,
                account: None,
                item: None,
                detail,
            });
        }
    }
    findings
}

/// Defines the one rank list the CLI validator and [`run_rank`] read. A rank cannot
/// pass validation without a probe arm, and a probe arm cannot exist off the list.
macro_rules! coverage_ranks {
    ($exec:ident, $rank:ident, $gateway:ident, $stores:ident;
     $( $number:literal => $handler:expr ),+ $(,)?) => {
        /// Every rank `run_rank` implements, in order.
        pub(crate) const COVERAGE_RANKS: &[u8] = &[$($number),+];

        /// Whether `rank` has a probe. `--coverage` validation and the tests read this.
        pub(crate) fn implements(rank: u8) -> bool {
            matches!(rank, $($number)|+)
        }

        async fn run_rank(
            $exec: &Arc<Exec>,
            $rank: u8,
            $gateway: Option<&crate::push::RecordingGateway>,
            $stores: Option<&mut crate::mailbox::coverage::Stores>,
        ) -> Result<(), String> {
            match $rank {
                $( $number => $handler, )+
                _ => Err("coverage rank not implemented".into()),
            }
        }
    };
}

coverage_ranks! {
    exec, rank, gateway, stores;
    1 => mailbox::mailbox(exec).await,
    2 => mailbox::receipts(exec).await,
    3 => relay::relay_trust(exec).await,
    4 => friends::friends(exec).await,
    5 => messages::reactions(exec).await,
    6 => governance::governance(exec).await,
    7 => calls::calls(exec).await,
    8 => push::push(exec, gateway).await,
    9 => restore::restore(exec).await,
    10 => messages::file_safety(exec).await,
    11 => groups::groups(exec).await,
    12 => messages::logs(exec).await,
    13 => messages::mentions(exec).await,
    16 => enrollment::late_store(exec, stores.ok_or("local stores missing")?).await,
    17 => enrollment::manifest_outage(exec, stores.ok_or("local stores missing")?).await,
    18 => enrollment::pair_before_signup(exec, stores.ok_or("local stores missing")?).await,
    19 => friends::expired_requests(exec, 0).await,
    20 => restore::restore(exec).await,
    21 => {
        let (a, b, aid, bid) = pair(exec)?;
        friends::block_restart(exec, &a, &b, &aid, &bid).await
    },
    22 => enrollment::custom_store(exec, stores.ok_or("local stores missing")?).await,
    23 => push::sibling_wake(exec, gateway).await,
    24 => enrollment::write_recovery(exec, stores.ok_or("local stores missing")?).await,
    25 => call(
        exec,
        &exec.plan.accounts[0].devices[0],
        "coverage_push_buckets",
        json!({}),
    )
    .await
    .map(|_| ()),
    26 => pressure::known_contacts(exec).await,
    27 => pressure::network_restart(exec).await,
    30 => offline_signup::run(exec, stores.ok_or("local stores missing")?).await,
    31 => mailbox_switch::run(exec, stores.ok_or("local stores missing")?).await,
    32 => catch_up::stale_authority_issue_210(exec).await,
    33 => relationships::block_across_devices(exec).await,
    34 => ownership::offline_member_sees_handover(exec).await,
    35 => recover::recover_under_traffic(exec).await,
    36 => pairing::comparison_words(exec).await,
    37 => pairing::reverse_pairing(exec).await,
    38 => dm_history::dm_history_rerequest(exec).await,
    39 => join_usable::run(exec).await,
    40 => polls::polls(exec).await,
    41 => seeder::run(exec).await,
    42 => webxdc_lane::run(exec).await,
    43 => app_room::run(exec).await,
    44 => device_remove::device_remove(exec).await,
    45 => multi_device::multi_device(exec).await,
    46 => expressions::expressions(exec).await,
    47 => account_switch::account_switch(exec).await,
    48 => ban_invites::ban_invites(exec).await,
    49 => soundboard::run(exec).await,
    95 => personal_sounds::run(exec).await,
    50 => yapp_gate::run(exec).await,
    51 => safety_words::run(exec).await,
    52 => link_v5::run(exec).await,
    53 => clock_skew::run(exec).await,
    54 => mailbox_cross::run(exec, stores).await,
    55 => download_lifecycle::run(exec).await,
    56 => relay_route::run(exec).await,
    57 => demotion::run(exec).await,
    58 => app_live::run(exec).await,
    59 => app_mirror::run(exec).await,
    60 => app_mirror::windowed_room(exec).await,
    61 => app_durability::run(exec).await,
    64 => threads::run(exec).await,
    62 => sticker_packs::sticker_packs(exec).await,
    63 => moderation_pack::run(exec).await,
    65 => space_flood::run(exec).await,
    66 => yappers_server::run(exec).await,
    67 => dm_poke::run(exec).await,
    68 => remote_control::run(exec).await,
    69 => yappers_server_samples::run(exec).await,
    70 => tokio::time::timeout(
        mailbox_change::TIMEOUT,
        mailbox_change::run(exec, stores.ok_or("local stores missing")?),
    )
    .await
    .map_err(|_| "coverage rank 70 (mailbox-change) timed out".to_owned())?,
    71 => tokio::time::timeout(lifetime_stress::TIMEOUT, lifetime_stress::run(exec))
        .await
        .map_err(|_| "coverage rank 71 (lifetime-stress) timed out".to_owned())?,
    72 => tokio::time::timeout(clock_skew_grid::TIMEOUT, clock_skew_grid::run(exec))
        .await
        .map_err(|_| "coverage rank 72 (clock-skew-grid) timed out".to_owned())?,
    73 => tokio::time::timeout(spam_stress::TIMEOUT, spam_stress::run(exec))
        .await
        .map_err(|_| "coverage rank 73 (spam-stress) timed out".to_owned())?,
    74 => tokio::time::timeout(onboarding::TIMEOUT, onboarding::run(exec))
        .await
        .map_err(|_| "coverage rank 74 (onboarding) timed out".to_owned())?,
    75 => tokio::time::timeout(bot_crons::TIMEOUT, bot_crons::run(exec))
        .await
        .map_err(|_| "coverage rank 75 (bot-crons) timed out".to_owned())?,
    76 => covers::run(exec).await,
    77 => tokio::time::timeout(bots_e2e::TIMEOUT, bots_e2e::run(exec))
        .await
        .map_err(|_| "coverage rank 77 (bots-e2e) timed out".to_owned())?,
    78 => link_previews::run(exec).await,
    79 => space_codes::run(exec).await,
    80 => space_avatar::run(exec).await,
    81 => my_yapps::run(exec).await,
    82 => space_admin::run(exec).await,
    83 => search::run(exec).await,
    84 => storage::run(exec).await,
    85 => group_admin::run(exec).await,
    86 => forward::run(exec).await,
    87 => sticker_sources::run(exec).await,
    88 => dm_reaction_sets::run(exec).await,
    89 => creation_flood::run(exec).await,
    90 => voice_reports::run(exec).await,
    91 => tokio::time::timeout(bots_ai::TIMEOUT, bots_ai::run(exec))
        .await
        .map_err(|_| "coverage rank 91 (bots-ai) timed out".to_owned())?,
    92 => tokio::time::timeout(yapp_crowd::TIMEOUT, yapp_crowd::run(exec))
        .await
        .map_err(|_| "coverage rank 92 (yapp-crowd) timed out".to_owned())?,
    93 => cross_restore::run(exec).await,
    94 => tokio::time::timeout(bots_mcp_local::TIMEOUT, bots_mcp_local::run(exec))
        .await
        .map_err(|_| "coverage rank 94 (bots-mcp-local) timed out".to_owned())?,
}

#[cfg(test)]
mod tests {
    use super::{COVERAGE_RANKS, implements};

    #[test]
    fn the_rank_list_has_no_duplicates() {
        let mut ranks = COVERAGE_RANKS.to_vec();
        ranks.sort_unstable();
        ranks.dedup();
        assert_eq!(ranks.len(), COVERAGE_RANKS.len());
    }

    #[test]
    fn the_stress_ranks_are_registered() {
        for rank in 70..=75 {
            assert!(implements(rank), "coverage rank {rank} is not implemented");
        }
    }

    #[test]
    fn the_stress_ranks_refuse_a_production_mailbox() {
        let mut config = crate::config::Config::default();
        assert_eq!(config.network.mailbox, "production");
        for rank in [31, 70, 71, 73] {
            assert!(
                super::run_owned_store_guard_on(rank, &config, false).is_some(),
                "rank {rank} accepted the production mailbox"
            );
        }
        config.network.mailbox = "local".to_owned();
        for rank in [31, 70, 71, 73] {
            assert!(
                super::run_owned_store_guard_on(rank, &config, false).is_none(),
                "rank {rank} refused the run-owned mailbox"
            );
        }
        config.network.mailbox = "file:operator.json".to_owned();
        assert!(super::run_owned_store_guard_on(71, &config, false).is_some());
    }
}
