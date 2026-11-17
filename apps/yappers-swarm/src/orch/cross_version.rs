//! The cross-version suite: bots of different builds on one scenario.
//!
//! Each scenario runs on its own small plan and fleet, with `--bot-exe-map`
//! choosing a binary per device. Every check reads both sides' views, so a
//! pass means the old build and the new build agree. The suite's command API
//! and the handshake that refuses an incompatible bot are documented in
//! `docs/testing/cross-version.md`.

use std::{
    collections::BTreeSet,
    path::Path,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

use serde::Serialize;
use serde_json::{Value, json};
use tokio::sync::mpsc;

use super::{
    exec::{Act, Exec, Retry},
    ledger::{self, EventLog, Ledger},
    plan::{Plan, PlanAccount, PlanDevice, PlanFriendship, PlanMember, PlanSpace},
    procs::{Fleet, LaunchConfig},
};
use crate::{config::Config, nonce};

/// One scenario may take this long before it is a failure.
const SCENARIO_TIMEOUT: Duration = Duration::from_secs(240);
/// How long one view may take to show a change.
const PROPAGATE: Duration = Duration::from_secs(90);

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Report {
    runner_api_version: u64,
    scenarios: Vec<ScenarioReport>,
    pass: bool,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ScenarioReport {
    scenario: String,
    pass: bool,
    elapsed_ms: u64,
    bots: Vec<BotReport>,
    checks: Vec<Check>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BotReport {
    device: String,
    api_version: u64,
    build_commit: Option<String>,
    binary: String,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Check {
    device: String,
    description: String,
    pass: bool,
    detail: String,
}

#[derive(Default)]
struct Recorder {
    bots: Vec<BotReport>,
    checks: Vec<Check>,
}

impl Recorder {
    fn ok(&mut self, device: &str, description: impl Into<String>, detail: impl Into<String>) {
        self.checks.push(Check {
            device: device.to_owned(),
            description: description.into(),
            pass: true,
            detail: detail.into(),
        });
    }

    fn fail(&mut self, device: &str, description: impl Into<String>, detail: impl Into<String>) {
        self.checks.push(Check {
            device: device.to_owned(),
            description: description.into(),
            pass: false,
            detail: detail.into(),
        });
    }

    fn result(
        &mut self,
        device: &str,
        description: impl Into<String>,
        result: Result<Value, String>,
    ) -> Option<Value> {
        match result {
            Ok(value) => {
                self.ok(device, description, compact(&value));
                Some(value)
            }
            Err(error) => {
                self.fail(device, description, error);
                None
            }
        }
    }

    fn pass(&self) -> bool {
        self.checks.iter().all(|check| check.pass)
    }
}

fn compact(value: &Value) -> String {
    let text = value.to_string();
    text.chars().take(300).collect()
}

/// Runs the chosen scenarios (`a`, `b`, `c` or `all`) and writes the suite's
/// report under `run_dir/cross-version`.
pub async fn run(
    run_dir: &Path,
    config: &Config,
    launch: LaunchConfig,
    which: &str,
) -> std::process::ExitCode {
    let root = run_dir.join("cross-version");
    if let Err(error) = std::fs::create_dir_all(&root) {
        eprintln!("yappers-swarm: {}: {error}", root.display());
        return std::process::ExitCode::from(2);
    }
    println!(
        "cross-version: runner command API {} (supports {}..={})",
        crate::protocol::API_VERSION,
        crate::protocol::MIN_API_VERSION,
        crate::protocol::API_VERSION
    );
    println!("cross-version: default bot {}", launch.bot_exe.display());
    for (device, binary) in &launch.bot_exes {
        println!("cross-version: {device} runs {}", binary.display());
    }
    let config = scenario_config(config);
    let letters: Vec<&str> = match which {
        "all" => vec!["a", "b", "c"],
        other => vec![other],
    };
    let mut scenarios = Vec::new();
    for letter in letters {
        let report = run_one(letter, &config, &launch, &root).await;
        println!(
            "cross-version {}: {} ({} checks, {} ms)",
            report.scenario,
            if report.pass { "PASS" } else { "FAIL" },
            report.checks.len(),
            report.elapsed_ms
        );
        for check in report.checks.iter().filter(|check| !check.pass) {
            println!(
                "cross-version {}: FAIL {}: {}: {}",
                report.scenario, check.device, check.description, check.detail
            );
        }
        scenarios.push(report);
    }
    let report = Report {
        runner_api_version: crate::protocol::API_VERSION,
        pass: scenarios.iter().all(|scenario| scenario.pass),
        scenarios,
    };
    write_report(&root, &report);
    println!(
        "cross-version: {} of {} scenarios pass; report {}",
        report
            .scenarios
            .iter()
            .filter(|scenario| scenario.pass)
            .count(),
        report.scenarios.len(),
        root.join("report.md").display()
    );
    if report.pass {
        std::process::ExitCode::SUCCESS
    } else {
        std::process::ExitCode::from(1)
    }
}

/// The main run's plan is empty in cross-version mode: each scenario builds
/// its own small plan and fleet.
pub fn trim_main_plan(config: &mut Config) {
    config.people.multi_device = 0;
    config.people.two_accounts = 0;
    config.people.single = 0;
    config.friends.per_account = 0.0;
    config.friends.declines = 0;
    config.friends.block_unblock = false;
    config.dms.messages = 0;
    config.spaces.count = 0;
    config.spaces.messages = 0;
    config.spaces.pins_per_space = 0;
    config.spaces.role_changes = 0;
    config.spaces.kicks = 0;
    config.spaces.leaves = 0;
    config.voice.enabled = false;
    config.churn.enabled = false;
    config.moderation.enabled = false;
    config.mirror.enabled = false;
    config.spam.enabled = false;
    config.faults.enabled = false;
    config.chaos.enabled = false;
    config.bloat.enabled = false;
}

/// The suite's own timeouts: fast setup, no optional phases, and a single
/// device's failure still readable in the report.
fn scenario_config(base: &Config) -> Config {
    let mut config = base.clone();
    config.coverage.clear();
    config.spam.enabled = false;
    config.faults.enabled = false;
    config.chaos.enabled = false;
    config.bloat.enabled = false;
    config.mirror.enabled = false;
    config.moderation.enabled = false;
    config.churn.enabled = false;
    config.voice.enabled = false;
    config.timeouts.command_s = 30;
    config.timeouts.attachment_s = 60;
    config.timeouts.startup_s = 90;
    config.timeouts.pairing_s = 90;
    config.timeouts.request_arrival_s = 60;
    config.timeouts.ping_s = 10;
    config.timeouts.dump_s = 30;
    config.timeouts.action_retry_s = 40;
    config.activity.spawn_parallelism = 4;
    config.activity.max_concurrent_actions = 8;
    config.activity.spawn_interval_ms = 0;
    config.network.bot_log_filter = "info,hub_net=warn,hub_app=warn".to_owned();
    config
}

async fn run_one(
    letter: &str,
    config: &Config,
    launch: &LaunchConfig,
    root: &Path,
) -> ScenarioReport {
    let started = Instant::now();
    let mut recorder = Recorder::default();
    let outcome = tokio::time::timeout(
        SCENARIO_TIMEOUT,
        scenario(letter, config, launch, root, &mut recorder),
    )
    .await;
    let error = match outcome {
        Ok(Ok(())) => None,
        Ok(Err(error)) => Some(error),
        Err(_) => Some(format!(
            "scenario exceeded {} s",
            SCENARIO_TIMEOUT.as_secs()
        )),
    };
    if let Some(error) = error {
        recorder.fail("scenario", "the scenario completes", error);
    }
    ScenarioReport {
        scenario: letter.to_owned(),
        pass: recorder.pass(),
        elapsed_ms: u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX),
        bots: recorder.bots,
        checks: recorder.checks,
    }
}

async fn scenario(
    letter: &str,
    config: &Config,
    launch: &LaunchConfig,
    root: &Path,
    recorder: &mut Recorder,
) -> Result<(), String> {
    match letter {
        "a" => scenario_a(config, launch, root, recorder).await,
        "b" => scenario_b(config, launch, root, recorder).await,
        "c" => scenario_c(config, launch, root, recorder).await,
        other => Err(format!("unknown cross-version scenario `{other}`")),
    }
}

// -- Fleet and calls ------------------------------------------------------

struct Fixture {
    exec: Arc<Exec>,
    fleet: Arc<Fleet>,
}

impl Fixture {
    async fn start(
        config: &Config,
        launch: &LaunchConfig,
        root: &Path,
        name: &str,
        plan: Plan,
        recorder: &mut Recorder,
    ) -> Result<Self, String> {
        let (events, receiver) = mpsc::unbounded_channel();
        let devices = plan
            .devices
            .iter()
            .map(|device| (device.id.clone(), root.join("bots").join(&device.id)))
            .collect();
        let fleet = Fleet::new(launch.clone(), devices, events)?;
        let log = EventLog::create(&root.join(format!("events-{name}.jsonl")))
            .map_err(|error| error.to_string())?;
        let ledger = Arc::new(Mutex::new(Ledger::default()));
        ledger::spawn_recorder(Arc::clone(&ledger), receiver, log.clone());
        let exec = Exec::new(config.clone(), plan, Arc::clone(&fleet), ledger, log);
        exec.start_all().await;
        let offline: Vec<&str> = fleet
            .slots()
            .filter(|slot| !slot.is_online())
            .map(|slot| slot.id.as_str())
            .collect();
        if !offline.is_empty() {
            fleet.stop_all(false).await;
            return Err(format!(
                "bots did not come online: {} (an incompatible command API is refused at startup; see the log above)",
                offline.join(", ")
            ));
        }
        for slot in fleet.slots() {
            let info = match call_retry(&exec, &slot.id, "info", json!({}), Retry::Always).await {
                Ok(info) => info,
                Err(error) => {
                    fleet.stop_all(false).await;
                    return Err(format!("{}: info failed: {error}", slot.id));
                }
            };
            recorder.bots.push(BotReport {
                device: slot.id.clone(),
                api_version: slot.api_version(),
                build_commit: info["buildCommit"].as_str().map(str::to_owned),
                binary: launch.exe_for(&slot.id).display().to_string(),
            });
        }
        Ok(Self { exec, fleet })
    }

    async fn finish(self) {
        let _ = self.exec.stop_probes();
        self.fleet.stop_all(true).await;
    }
}

async fn call_retry(
    exec: &Exec,
    device: &str,
    cmd: &str,
    args: Value,
    retry: Retry,
) -> Result<Value, String> {
    let account = exec
        .plan
        .devices
        .iter()
        .find(|candidate| candidate.id == device)
        .ok_or_else(|| format!("unknown device {device}"))?
        .account
        .clone();
    exec.act(Act {
        kind: "cross_version",
        key: cmd,
        account: &account,
        pref: 0,
        device: Some(device),
        cmd,
        args,
        timeout: Duration::from_secs(30),
        retry,
    })
    .await
    .map(|done| done.answer.result)
    .map_err(|failed| failed.error.code())
}

async fn call(exec: &Exec, device: &str, cmd: &str, args: Value) -> Result<Value, String> {
    call_retry(exec, device, cmd, args, Retry::Always).await
}

async fn poll(
    exec: &Exec,
    device: &str,
    cmd: &str,
    args: Value,
    wait: Duration,
    matches: impl Fn(&Value) -> bool,
) -> Result<Value, String> {
    let deadline = Instant::now() + wait;
    loop {
        let last = match call(exec, device, cmd, args.clone()).await {
            Ok(value) if matches(&value) => return Ok(value),
            Ok(value) => format!("last answer {}", compact(&value)),
            Err(error) => format!("last error {error}"),
        };
        if Instant::now() >= deadline {
            return Err(format!(
                "{device} `{cmd}` did not reach the expected state within {} s: {last}",
                wait.as_secs()
            ));
        }
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
}

async fn wait_ready(exec: &Exec, device: &str, wanted: &str) -> Result<Value, String> {
    poll(exec, device, "info", json!({}), PROPAGATE, |value| {
        value["accountReady"] == true && value["accountId"] == wanted
    })
    .await
}

// -- Scenario A: friends and DMs both directions ---------------------------

fn plan_a(seed: u64) -> Plan {
    let mut plan = empty_plan(seed);
    plan.accounts = vec![
        account("xv-a-old", "Cross Old", &["xv-a-old-d1"]),
        account("xv-a-new", "Cross New", &["xv-a-new-d1"]),
    ];
    plan.devices = vec![
        device("xv-a-old-d1", "xv-a-old", 0),
        device("xv-a-new-d1", "xv-a-new", 0),
    ];
    plan.friendships = vec![friendship("xv-a-f0", "xv-a-old", "xv-a-new")];
    plan
}

async fn scenario_a(
    config: &Config,
    launch: &LaunchConfig,
    root: &Path,
    recorder: &mut Recorder,
) -> Result<(), String> {
    let fixture = Fixture::start(config, launch, root, "a", plan_a(config.seed), recorder).await?;
    let exec = &fixture.exec;
    let result = scenario_a_body(exec, config, recorder).await;
    fixture.finish().await;
    result
}

async fn scenario_a_body(
    exec: &Arc<Exec>,
    config: &Config,
    recorder: &mut Recorder,
) -> Result<(), String> {
    let old = "xv-a-old-d1";
    let new = "xv-a-new-d1";
    exec.accounts().await;
    exec.friends_setup().await;
    let old_id = exec.real_account("xv-a-old").ok_or("old account missing")?;
    let new_id = exec.real_account("xv-a-new").ok_or("new account missing")?;
    recorder.result(
        old,
        "old account is ready",
        wait_ready(exec, old, &old_id).await,
    );
    recorder.result(
        new,
        "new account is ready",
        wait_ready(exec, new, &new_id).await,
    );
    check_handshake(exec, recorder, &[old, new]);

    // The friendship, seen from both sides.
    recorder.result(
        old,
        "old lists the new account as an accepted friend",
        poll(exec, old, "contacts", json!({}), PROPAGATE, |value| {
            has_contact(value, &new_id, "accepted")
        })
        .await,
    );
    recorder.result(
        new,
        "new lists the old account as an accepted friend",
        poll(exec, new, "contacts", json!({}), PROPAGATE, |value| {
            has_contact(value, &old_id, "accepted")
        })
        .await,
    );

    // Old sends, new shows it; new sends, old shows it.
    let first_nonce = nonce::item_nonce(config.seed, "xv-a-old-first");
    let first_text = format!(
        "{} old to new across builds",
        nonce::item_marker(&first_nonce)
    );
    recorder.result(
        old,
        "old sends a DM to new",
        call_retry(
            exec,
            old,
            "send_dm",
            json!({ "peer": new_id, "text": first_text }),
            Retry::Safe,
        )
        .await,
    );
    recorder.result(
        new,
        "new shows old's DM",
        find_dm(exec, new, &old_id, &first_nonce, "incoming").await,
    );
    recorder.result(
        old,
        "old shows its own DM as outgoing",
        find_dm(exec, old, &new_id, &first_nonce, "outgoing").await,
    );

    let reply_nonce = nonce::item_nonce(config.seed, "xv-a-new-first");
    let reply_text = format!(
        "{} new to old across builds",
        nonce::item_marker(&reply_nonce)
    );
    recorder.result(
        new,
        "new sends a DM to old",
        call_retry(
            exec,
            new,
            "send_dm",
            json!({ "peer": old_id, "text": reply_text }),
            Retry::Safe,
        )
        .await,
    );
    recorder.result(
        old,
        "old shows new's DM",
        find_dm(exec, old, &new_id, &reply_nonce, "incoming").await,
    );
    recorder.result(
        new,
        "new shows its own DM as outgoing",
        find_dm(exec, new, &old_id, &reply_nonce, "outgoing").await,
    );

    // Unknown-content tolerance: only the new build has the injection
    // command. Its DM body carries an even (ignorable) extension field the
    // old build's codec did not know when it was built.
    let unknown_nonce = nonce::item_nonce(config.seed, "xv-a-unknown-ext");
    let unknown_text = format!(
        "{} unknown extension field",
        nonce::item_marker(&unknown_nonce)
    );
    recorder.result(
        new,
        "new sends a DM with an unknown even ext field",
        call_retry(
            exec,
            new,
            "cross_version_inject_unknown",
            json!({ "peer": old_id, "text": unknown_text, "field": 2 }),
            Retry::Safe,
        )
        .await,
    );
    recorder.result(
        old,
        "old shows the unknown-ext DM and keeps working",
        find_dm(exec, old, &new_id, &unknown_nonce, "incoming").await,
    );

    // The old side still sends and receives normally after the unknown body.
    let after_nonce = nonce::item_nonce(config.seed, "xv-a-old-after-unknown");
    let after_text = format!(
        "{} old still works after unknown content",
        nonce::item_marker(&after_nonce)
    );
    recorder.result(
        old,
        "old sends again after the unknown-ext DM",
        call_retry(
            exec,
            old,
            "send_dm",
            json!({ "peer": new_id, "text": after_text }),
            Retry::Safe,
        )
        .await,
    );
    recorder.result(
        new,
        "new shows the old side's next DM",
        find_dm(exec, new, &old_id, &after_nonce, "incoming").await,
    );
    Ok(())
}

// -- Scenario B: Space join, governance and message sync -------------------

fn plan_b(seed: u64) -> Plan {
    let mut plan = empty_plan(seed);
    plan.accounts = vec![
        account("xv-b-old", "Cross Owner", &["xv-b-old-d1"]),
        account("xv-b-new", "Cross Member", &["xv-b-new-d1"]),
        account("xv-b-old2", "Cross Peer", &["xv-b-old2-d1"]),
    ];
    plan.devices = vec![
        device("xv-b-old-d1", "xv-b-old", 0),
        device("xv-b-new-d1", "xv-b-new", 0),
        device("xv-b-old2-d1", "xv-b-old2", 0),
    ];
    plan.friendships = vec![
        friendship("xv-b-f0", "xv-b-old", "xv-b-new"),
        friendship("xv-b-f1", "xv-b-old", "xv-b-old2"),
    ];
    plan.spaces = vec![PlanSpace {
        id: "xv-b-space".to_owned(),
        owner: "xv-b-old".to_owned(),
        name: "Cross Version Space".to_owned(),
        history: "all_retained".to_owned(),
        join_policy: "invite_only".to_owned(),
        extra_channels: Vec::new(),
        extra_voice_channels: Vec::new(),
        members: vec![
            PlanMember {
                account: "xv-b-new".to_owned(),
                via: "invite".to_owned(),
                inviter: "xv-b-old".to_owned(),
                at_ms: None,
                join_history: "all".to_owned(),
            },
            PlanMember {
                account: "xv-b-old2".to_owned(),
                via: "invite".to_owned(),
                inviter: "xv-b-old".to_owned(),
                at_ms: None,
                join_history: "all".to_owned(),
            },
        ],
        roles: Vec::new(),
        kick: None,
        leave: None,
        pins: Vec::new(),
        new_channels: Vec::new(),
    }];
    plan
}

async fn scenario_b(
    config: &Config,
    launch: &LaunchConfig,
    root: &Path,
    recorder: &mut Recorder,
) -> Result<(), String> {
    let fixture = Fixture::start(config, launch, root, "b", plan_b(config.seed), recorder).await?;
    let exec = &fixture.exec;
    let result = scenario_b_body(exec, config, recorder).await;
    fixture.finish().await;
    result
}

async fn scenario_b_body(
    exec: &Arc<Exec>,
    config: &Config,
    recorder: &mut Recorder,
) -> Result<(), String> {
    let owner = "xv-b-old-d1";
    let new = "xv-b-new-d1";
    let peer = "xv-b-old2-d1";
    exec.accounts().await;
    exec.friends_setup().await;
    let owner_id = exec
        .real_account("xv-b-old")
        .ok_or("owner account missing")?;
    let new_id = exec.real_account("xv-b-new").ok_or("new account missing")?;
    let peer_id = exec
        .real_account("xv-b-old2")
        .ok_or("peer account missing")?;
    recorder.result(
        owner,
        "owner account is ready",
        wait_ready(exec, owner, &owner_id).await,
    );
    recorder.result(
        new,
        "new account is ready",
        wait_ready(exec, new, &new_id).await,
    );
    recorder.result(
        peer,
        "old peer account is ready",
        wait_ready(exec, peer, &peer_id).await,
    );
    check_handshake(exec, recorder, &[owner, new, peer]);

    for friend in [&new_id, &peer_id] {
        recorder.result(
            owner,
            "the owner lists the invited member as an accepted friend",
            poll(exec, owner, "contacts", json!({}), PROPAGATE, |value| {
                has_contact(value, friend, "accepted")
            })
            .await,
        );
    }

    exec.spaces_setup().await;
    let space_id = exec
        .space_id("xv-b-space")
        .ok_or("the Space was not created")?;
    let expected: BTreeSet<String> = [owner_id.clone(), new_id.clone(), peer_id.clone()].into();
    for device in [owner, new, peer] {
        recorder.result(
            device,
            "the device lists the Space as joined",
            poll(exec, device, "spaces", json!({}), PROPAGATE, |value| {
                lists_space(value, &space_id)
            })
            .await,
        );
    }
    for device in [owner, new, peer] {
        recorder.result(
            device,
            "the device lists every member",
            poll(
                exec,
                device,
                "members",
                json!({ "spaceId": space_id }),
                PROPAGATE,
                |value| member_ids(value) == expected,
            )
            .await,
        );
    }

    let channels = poll(
        exec,
        owner,
        "space_channels",
        json!({ "spaceId": space_id }),
        PROPAGATE,
        |value| {
            value["channels"].as_array().is_some_and(|channels| {
                channels
                    .iter()
                    .any(|channel| channel["channelType"] == "text")
            })
        },
    )
    .await?;
    let channel_id = channels["channels"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|channel| channel["channelType"] == "text")
        .and_then(|channel| channel["channelId"].as_str())
        .ok_or("no text channel")?
        .to_owned();

    // Message sync both directions.
    let owner_nonce = nonce::item_nonce(config.seed, "xv-b-owner-message");
    let owner_text = format!("{} owner to the Space", nonce::item_marker(&owner_nonce));
    recorder.result(
        owner,
        "owner sends a channel message",
        call_retry(
            exec,
            owner,
            "send_space",
            json!({ "spaceId": space_id, "channelId": channel_id, "text": owner_text }),
            Retry::Safe,
        )
        .await,
    );
    for device in [new, peer] {
        recorder.result(
            device,
            "the device shows the owner's channel message",
            find_space(exec, device, &space_id, &channel_id, &owner_nonce).await,
        );
    }
    let new_nonce = nonce::item_nonce(config.seed, "xv-b-new-message");
    let new_text = format!("{} new to the Space", nonce::item_marker(&new_nonce));
    recorder.result(
        new,
        "new sends a channel message",
        call_retry(
            exec,
            new,
            "send_space",
            json!({ "spaceId": space_id, "channelId": channel_id, "text": new_text }),
            Retry::Safe,
        )
        .await,
    );
    for device in [owner, peer] {
        recorder.result(
            device,
            "the device shows the new member's channel message",
            find_space(exec, device, &space_id, &channel_id, &new_nonce).await,
        );
    }

    // Governance: define a role, assign it, then kick the new member.
    let role = call_retry(
        exec,
        owner,
        "define_role",
        json!({
            "spaceId": space_id,
            "name": "cross-version-reviewer",
            "permissions": ["delete_others_messages"]
        }),
        Retry::Always,
    )
    .await?;
    let role_id = role["roleId"].as_str().ok_or("roleId missing")?.to_owned();
    recorder.ok(owner, "owner defines a role", format!("roleId {role_id}"));
    recorder.result(
        owner,
        "owner assigns the role to the new member",
        call_retry(
            exec,
            owner,
            "assign_role",
            json!({ "spaceId": space_id, "roleId": role_id, "accountId": new_id }),
            Retry::Always,
        )
        .await,
    );
    for device in [owner, new] {
        recorder.result(
            device,
            "the device shows the new member's role",
            poll(
                exec,
                device,
                "members",
                json!({ "spaceId": space_id }),
                PROPAGATE,
                |value| member_holds_role(value, &new_id, &role_id),
            )
            .await,
        );
    }

    recorder.result(
        owner,
        "owner kicks the new member",
        call_retry(
            exec,
            owner,
            "kick",
            json!({ "spaceId": space_id, "accountId": new_id }),
            Retry::Always,
        )
        .await,
    );
    for device in [owner, peer] {
        recorder.result(
            device,
            "the device no longer lists the kicked account",
            poll(
                exec,
                device,
                "members",
                json!({ "spaceId": space_id }),
                PROPAGATE,
                |value| !member_ids(value).contains(&new_id),
            )
            .await,
        );
    }
    recorder.result(
        new,
        "the kicked device no longer lists the Space as joined",
        poll(exec, new, "spaces", json!({}), PROPAGATE, |value| {
            !lists_space(value, &space_id)
        })
        .await,
    );

    // The Space still works on the old side, and the kicked side does not
    // receive what was posted after its removal.
    let after_nonce = nonce::item_nonce(config.seed, "xv-b-after-kick");
    let after_text = format!("{} after the kick", nonce::item_marker(&after_nonce));
    recorder.result(
        owner,
        "owner sends after the kick",
        call_retry(
            exec,
            owner,
            "send_space",
            json!({ "spaceId": space_id, "channelId": channel_id, "text": after_text }),
            Retry::Safe,
        )
        .await,
    );
    recorder.result(
        peer,
        "the old peer shows the post-kick message",
        find_space(exec, peer, &space_id, &channel_id, &after_nonce).await,
    );
    tokio::time::sleep(Duration::from_secs(10)).await;
    let kicked_saw = call(
        exec,
        new,
        "space_find",
        json!({ "spaceId": space_id, "channelId": channel_id, "nonce": after_nonce }),
    )
    .await;
    match kicked_saw {
        Err(_) => recorder.ok(
            new,
            "the kicked device does not show the post-kick message",
            "space_find refused or did not find it",
        ),
        Ok(value) => recorder.fail(
            new,
            "the kicked device does not show the post-kick message",
            format!("it showed {}", compact(&value)),
        ),
    }
    Ok(())
}

// -- Scenario C: device pairing and device removal -------------------------

fn plan_c(seed: u64) -> Plan {
    let mut plan = empty_plan(seed);
    plan.accounts = vec![account(
        "xv-c-acct",
        "Cross Devices",
        &["xv-c-old-d1", "xv-c-new-d2"],
    )];
    plan.devices = vec![
        device("xv-c-old-d1", "xv-c-acct", 0),
        device("xv-c-new-d2", "xv-c-acct", 1),
    ];
    plan
}

async fn scenario_c(
    config: &Config,
    launch: &LaunchConfig,
    root: &Path,
    recorder: &mut Recorder,
) -> Result<(), String> {
    let fixture = Fixture::start(config, launch, root, "c", plan_c(config.seed), recorder).await?;
    let exec = &fixture.exec;
    let result = scenario_c_body(exec, recorder).await;
    fixture.finish().await;
    result
}

async fn scenario_c_body(exec: &Arc<Exec>, recorder: &mut Recorder) -> Result<(), String> {
    let old = "xv-c-old-d1";
    let new = "xv-c-new-d2";
    exec.accounts().await;
    let account_id = exec.real_account("xv-c-acct").ok_or("account missing")?;
    recorder.result(
        old,
        "the creating device is ready",
        wait_ready(exec, old, &account_id).await,
    );
    recorder.result(
        new,
        "the paired device is ready",
        wait_ready(exec, new, &account_id).await,
    );
    check_handshake(exec, recorder, &[old, new]);

    let new_info = call(exec, new, "info", json!({})).await?;
    let new_id = new_info["deviceId"]
        .as_str()
        .ok_or("paired device id missing")?
        .to_owned();
    let new_generation = new_info["deviceGeneration"]
        .as_u64()
        .ok_or("paired device generation missing")?;
    recorder.result(
        old,
        "the old side lists the paired device",
        poll(exec, old, "info", json!({}), PROPAGATE, |value| {
            value["devices"]
                .as_array()
                .into_iter()
                .flatten()
                .any(|entry| entry["deviceId"].as_str() == Some(new_id.as_str()))
        })
        .await,
    );
    for device in [old, new] {
        recorder.result(
            device,
            "the device lists both account devices as active",
            poll(exec, device, "info", json!({}), PROPAGATE, |value| {
                active_device_ids(value).len() == 2
            })
            .await,
        );
    }

    // The root, imported from the recovery words the creating device wrote
    // (the run enables the restore fixture), lets it remove the other device.
    let words_path = exec
        .fleet
        .slot(old)
        .ok_or("old slot missing")?
        .work_dir
        .join("recovery-words");
    let words = std::fs::read_to_string(&words_path)
        .map_err(|error| format!("{}: {error}", words_path.display()))?;
    recorder.result(
        old,
        "the creating device enables device administration",
        call_retry(
            exec,
            old,
            "enable_admin",
            json!({ "words": words.trim() }),
            Retry::Never,
        )
        .await,
    );
    recorder.result(
        old,
        "the old side removes the new device",
        call_retry(
            exec,
            old,
            "remove_devices",
            json!({
                "devices": [{
                    "deviceId": new_id,
                    "deviceGeneration": new_generation
                }]
            }),
            Retry::Never,
        )
        .await,
    );
    recorder.result(
        old,
        "the old side lists the removed device as revoked",
        poll(exec, old, "info", json!({}), PROPAGATE, |value| {
            value["devices"]
                .as_array()
                .into_iter()
                .flatten()
                .find(|entry| entry["deviceId"].as_str() == Some(new_id.as_str()))
                .is_some_and(|entry| entry["status"] == "revoked")
        })
        .await,
    );
    recorder.result(
        new,
        "the removed device learns it is revoked",
        poll(exec, new, "info", json!({}), PROPAGATE, |value| {
            let own = value["deviceId"].as_str();
            let listed = own.is_some_and(|id| {
                value["devices"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .find(|entry| entry["deviceId"] == id)
                    .is_some_and(|entry| entry["status"] != "active")
            });
            listed || value["network"] == "error"
        })
        .await,
    );
    recorder.result(
        old,
        "the old side still answers after the removal",
        call(exec, old, "ping", json!({})).await,
    );
    Ok(())
}

// -- Small plan and view helpers ------------------------------------------

fn empty_plan(seed: u64) -> Plan {
    Plan {
        coverage: Vec::new(),
        seed,
        activity_ms: 1_000,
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
    }
}

fn account(id: &str, display: &str, devices: &[&str]) -> PlanAccount {
    PlanAccount {
        id: id.to_owned(),
        person: id.to_owned(),
        display_name: display.to_owned(),
        devices: devices.iter().map(|device| (*device).to_owned()).collect(),
    }
}

fn device(id: &str, account: &str, index: u32) -> PlanDevice {
    PlanDevice {
        id: id.to_owned(),
        account: account.to_owned(),
        index,
        endpoint_mode: None,
    }
}

fn friendship(id: &str, requester: &str, target: &str) -> PlanFriendship {
    PlanFriendship {
        id: id.to_owned(),
        requester: requester.to_owned(),
        target: target.to_owned(),
        method: "invite".to_owned(),
        at_ms: None,
    }
}

fn check_handshake(exec: &Exec, recorder: &mut Recorder, devices: &[&str]) {
    for device in devices {
        let Some(slot) = exec.fleet.slot(device) else {
            recorder.fail(device, "the command API handshake", "no such slot");
            continue;
        };
        let version = slot.api_version();
        if crate::protocol::api_compatible(version) {
            recorder.ok(
                device,
                "the command API is compatible with the runner",
                format!(
                    "api {version} (runner {}..={})",
                    crate::protocol::MIN_API_VERSION,
                    crate::protocol::API_VERSION
                ),
            );
        } else {
            recorder.fail(
                device,
                "the command API is compatible with the runner",
                format!("api {version}"),
            );
        }
    }
}

async fn find_dm(
    exec: &Exec,
    device: &str,
    peer: &str,
    wanted: &str,
    direction: &str,
) -> Result<Value, String> {
    poll(
        exec,
        device,
        "dm_find",
        json!({ "peer": peer, "nonce": wanted }),
        PROPAGATE,
        |value| {
            value["direction"] == direction
                && value["text"]
                    .as_str()
                    .is_some_and(|text| nonce::item_of(text).as_deref() == Some(wanted))
        },
    )
    .await
}

async fn find_space(
    exec: &Exec,
    device: &str,
    space: &str,
    channel: &str,
    wanted: &str,
) -> Result<Value, String> {
    poll(
        exec,
        device,
        "space_find",
        json!({ "spaceId": space, "channelId": channel, "nonce": wanted }),
        PROPAGATE,
        |value| {
            value["text"]
                .as_str()
                .is_some_and(|text| nonce::item_of(text).as_deref() == Some(wanted))
                || value["content"]["text"]
                    .as_str()
                    .is_some_and(|text| nonce::item_of(text).as_deref() == Some(wanted))
        },
    )
    .await
}

fn has_contact(value: &Value, account: &str, state: &str) -> bool {
    value["contacts"]
        .as_array()
        .into_iter()
        .flatten()
        .any(|contact| contact["accountId"] == account && contact["state"] == state)
}

fn lists_space(value: &Value, space: &str) -> bool {
    value["spaces"]
        .as_array()
        .into_iter()
        .flatten()
        .any(|listed| listed["spaceId"] == space && listed["isMember"] == true)
}

fn member_ids(value: &Value) -> BTreeSet<String> {
    value["members"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|member| member["accountId"].as_str().map(str::to_owned))
        .collect()
}

fn member_holds_role(value: &Value, account: &str, role: &str) -> bool {
    value["members"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|member| member["accountId"] == account)
        .is_some_and(|member| {
            member["roleIds"]
                .as_array()
                .into_iter()
                .flatten()
                .any(|held| held == role)
        })
}

fn active_device_ids(value: &Value) -> BTreeSet<String> {
    value["devices"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|device| device["status"] == "active")
        .filter_map(|device| device["deviceId"].as_str().map(str::to_owned))
        .collect()
}

fn write_report(root: &Path, report: &Report) {
    let json = serde_json::to_vec_pretty(report).unwrap_or_default();
    if let Err(error) = std::fs::write(root.join("report.json"), json) {
        eprintln!(
            "yappers-swarm: {}: {error}",
            root.join("report.json").display()
        );
    }
    let mut text = format!(
        "# Cross-version suite\n\nRunner command API {} (supports {}..={}). {}\n\n",
        report.runner_api_version,
        crate::protocol::MIN_API_VERSION,
        crate::protocol::API_VERSION,
        if report.pass { "PASS" } else { "FAIL" }
    );
    for scenario in &report.scenarios {
        text.push_str(&format!(
            "## Scenario {}: {}\n\n",
            scenario.scenario,
            if scenario.pass { "PASS" } else { "FAIL" }
        ));
        for bot in &scenario.bots {
            text.push_str(&format!(
                "- `{}`: API {}, build {}, binary `{}`\n",
                bot.device,
                bot.api_version,
                bot.build_commit.as_deref().unwrap_or("pre-handshake"),
                bot.binary
            ));
        }
        text.push('\n');
        for check in &scenario.checks {
            text.push_str(&format!(
                "- {} `{}`: {} ({})\n",
                if check.pass { "PASS" } else { "FAIL" },
                check.device,
                check.description,
                check.detail.replace('\n', " ")
            ));
        }
        text.push('\n');
    }
    if let Err(error) = std::fs::write(root.join("report.md"), text) {
        eprintln!(
            "yappers-swarm: {}: {error}",
            root.join("report.md").display()
        );
    }
}

#[cfg(test)]
mod tests {
    use super::{plan_a, plan_b, plan_c, trim_main_plan};
    use crate::config::Config;

    #[test]
    fn the_scenarios_use_the_devices_the_bot_map_names() {
        let a = plan_a(7);
        assert_eq!(
            a.devices.iter().map(|d| d.id.as_str()).collect::<Vec<_>>(),
            ["xv-a-old-d1", "xv-a-new-d1"]
        );
        assert_eq!(a.friendships.len(), 1);
        let b = plan_b(7);
        assert_eq!(
            b.devices.iter().map(|d| d.id.as_str()).collect::<Vec<_>>(),
            ["xv-b-old-d1", "xv-b-new-d1", "xv-b-old2-d1"]
        );
        assert_eq!(b.friendships.len(), 2);
        assert_eq!(b.spaces.len(), 1);
        assert_eq!(b.spaces[0].members.len(), 2);
        let c = plan_c(7);
        assert_eq!(c.accounts.len(), 1);
        assert_eq!(c.accounts[0].devices.len(), 2);
        assert_eq!(c.devices.len(), 2);
    }

    #[test]
    fn the_main_plan_is_empty_in_cross_version_mode() {
        let mut config = Config::smoke();
        trim_main_plan(&mut config);
        let plan = crate::orch::plan::generate(&config);
        assert!(plan.persons.is_empty());
        assert!(plan.accounts.is_empty());
        assert!(plan.devices.is_empty());
        assert!(plan.spaces.is_empty());
        assert!(plan.dms.is_empty());
        assert!(plan.space_msgs.is_empty());
    }
}
