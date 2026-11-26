//! Two-machine relay-route evidence (`yappers-swarm relay-route`).
//!
//! The coverage rank 56 probe above runs both bots in one swarm on one
//! machine. This subcommand is the same check split across two machines:
//! `--role host` creates the Space, pins the public n0 relay and writes a
//! portable catalog; `--role join` reads it, joins and writes its account id
//! back. Each side trusts the Space relay, switches to Privacy mode with the
//! default relay setting, waits to home on the pin, checks its selected path
//! to the peer, exchanges one message and one small attachment each way, then
//! un-trusts the Space and proves it neither homes on nor routes through the
//! relay. Each side restores its privacy and relay settings and writes its
//! own JSONL evidence and short summary.
//!
//! Public network only. The two processes share only the catalog directory:
//! `catalog.json`, `<catalog>.join.json` (join's account and phase) and
//! `<catalog>.done` (join's final marker).

use std::{
    path::{Path, PathBuf},
    process::ExitCode,
    sync::Arc,
    time::{Duration, Instant},
};

use clap::Args;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::sync::mpsc;

use super::procs::{BotSlot, CallError, Fleet, FleetEvent, LaunchConfig};
use crate::nonce;

const FILE_BYTES: u64 = 4_096;
const CATALOG_VERSION: u32 = 1;

/// `yappers-swarm relay-route` arguments.
#[derive(Clone, Debug, Args)]
pub struct RoleArgs {
    /// `host` (creates the Space and catalog) or `join`.
    #[arg(long, value_parser = ["host", "join"])]
    pub role: String,
    /// The shared catalog file (host writes it; join reads it).
    #[arg(long)]
    pub catalog: PathBuf,
    /// The public Space relay (default: n0's EU relay).
    #[arg(long)]
    pub space_relay: Option<String>,
    /// Must be `public`; the probe refuses `local_only`.
    #[arg(long)]
    pub network: Option<String>,
    /// `local`, `production` or `file:<route.json>`.
    #[arg(long)]
    pub mailbox: Option<String>,
    /// `local` (this machine's own relay) or `public`.
    #[arg(long, value_parser = ["local", "public"])]
    pub pkarr: Option<String>,
    /// Where the run directory goes.
    #[arg(long)]
    pub out: Option<PathBuf>,
    /// The bot binary.
    #[arg(long)]
    pub bot_exe: Option<PathBuf>,
    /// Overrides the plan/file seed.
    #[arg(long)]
    pub seed: Option<u64>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Catalog {
    version: u32,
    seed: u64,
    relay: String,
    space_id: String,
    channel_id: String,
    join_link: String,
    host_account_id: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct JoinState {
    account_id: String,
    phase: String,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct Evidence {
    check: String,
    bot: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    home_relay: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    selected_path: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    relay_url: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    peer_account_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    message: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    elapsed_ms: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    bytes: Option<u64>,
    ok: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    detail: Option<String>,
}

impl Evidence {
    fn new(check: &str, bot: &str) -> Self {
        Self {
            check: check.to_owned(),
            bot: bot.to_owned(),
            home_relay: None,
            selected_path: None,
            relay_url: None,
            peer_account_id: None,
            message: None,
            elapsed_ms: None,
            bytes: None,
            ok: true,
            detail: None,
        }
    }

    fn failed(check: &str, bot: &str, detail: impl Into<String>) -> Self {
        Self {
            detail: Some(detail.into()),
            ok: false,
            ..Self::new(check, bot)
        }
    }

    fn line(&self) -> String {
        let verdict = if self.ok { "PASS" } else { "FAIL" };
        let mut parts = vec![format!("{verdict} {}", self.check), self.bot.clone()];
        for (name, value) in [
            ("home", self.home_relay.as_ref()),
            ("path", self.selected_path.as_ref()),
            ("relay", self.relay_url.as_ref()),
            ("peer", self.peer_account_id.as_ref()),
            ("message", self.message.as_ref()),
        ] {
            if let Some(value) = value {
                parts.push(format!("{name}={value}"));
            }
        }
        if let Some(ms) = self.elapsed_ms {
            parts.push(format!("{ms} ms"));
        }
        if let Some(bytes) = self.bytes {
            parts.push(format!("{bytes} bytes"));
        }
        if let Some(detail) = &self.detail {
            parts.push(format!("({detail})"));
        }
        parts.join(" ")
    }
}

pub async fn run(args: RoleArgs) -> ExitCode {
    match run_inner(&args).await {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("relay-route: {error}");
            ExitCode::from(2)
        }
    }
}

fn network(args: &RoleArgs) -> String {
    args.network.clone().unwrap_or_else(|| "public".to_owned())
}

fn mailbox(args: &RoleArgs) -> String {
    args.mailbox.clone().unwrap_or_else(|| "local".to_owned())
}

fn pkarr(args: &RoleArgs) -> String {
    args.pkarr.clone().unwrap_or_else(|| "local".to_owned())
}

fn relay(args: &RoleArgs) -> String {
    args.space_relay
        .clone()
        .unwrap_or_else(|| crate::config::DEFAULT_SPACE_RELAY.to_owned())
}

fn out_dir(args: &RoleArgs) -> PathBuf {
    args.out.clone().unwrap_or_else(|| {
        super::exe_dir()
            .parent()
            .map_or_else(|| PathBuf::from("swarm"), |target| target.join("swarm"))
    })
}

fn bot_binary(args: &RoleArgs) -> PathBuf {
    args.bot_exe.clone().unwrap_or_else(|| {
        super::exe_dir().join(if cfg!(windows) {
            "yappers-bot.exe"
        } else {
            "yappers-bot"
        })
    })
}

fn run_id(args: &RoleArgs, seed: u64) -> String {
    format!(
        "relay-route-{}-{}-s{seed}",
        super::stamp(crate::now_ms()),
        args.role
    )
}

struct Infra {
    local_mailbox: Option<crate::mailbox::Pair>,
    local_pkarr: Option<hub_net::local_pkarr::LocalPkarrRelay>,
}

impl Infra {
    async fn shutdown(self) {
        if let Some(mailbox) = self.local_mailbox {
            let _ = tokio::time::timeout(Duration::from_secs(10), mailbox.shutdown()).await;
        }
        drop(self.local_pkarr);
    }
}

async fn start_infra(
    args: &RoleArgs,
    run_dir: &Path,
) -> Result<(Infra, Vec<(String, String)>), String> {
    if network(args) != "public" {
        return Err("relay-route requires --network public (local_only has no relays)".to_owned());
    }
    let mailbox = mailbox(args);
    let mut env = vec![
        ("RUST_BACKTRACE".to_owned(), "1".to_owned()),
        ("HUB_SWARM_MAILBOX_MODE".to_owned(), mailbox.clone()),
    ];
    let mut local_mailbox = None;
    let catalog_file = match mailbox.as_str() {
        "production" => PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../desktop/src-tauri/operator/mailbox-catalog.json"),
        "local" => {
            let (service, route) = crate::mailbox::start_pair(
                &run_dir.join("mailbox"),
                hub_net::EndpointMode::Public,
                hub_net::RelayChoice::Default,
                None,
            )
            .await?;
            local_mailbox = Some(service);
            route
        }
        other => match other.strip_prefix("file:") {
            Some(path) => PathBuf::from(path),
            None => return Err(format!("unknown --mailbox `{other}`")),
        },
    };
    if !catalog_file.is_file() {
        return Err(format!(
            "mailbox catalog file {} not found",
            catalog_file.display()
        ));
    }
    env.push((
        "HUB_MAILBOX_CATALOG".to_owned(),
        catalog_file
            .canonicalize()
            .unwrap_or(catalog_file)
            .display()
            .to_string(),
    ));
    let mut local_pkarr = None;
    if pkarr(args) == "local" {
        let relay = hub_net::local_pkarr::LocalPkarrRelay::start()
            .await
            .map_err(|error| format!("local pkarr relay: {error}"))?;
        hub_net::swarm_hooks::set_pkarr_relays(vec![relay.url().clone()]);
        env.push((
            hub_net::swarm_hooks::PKARR_RELAYS_ENV.to_owned(),
            relay.url().to_string(),
        ));
        println!("pkarr: local relay {}", relay.url());
        local_pkarr = Some(relay);
    } else {
        println!("pkarr: public (the operator's relay)");
    }
    Ok((
        Infra {
            local_mailbox,
            local_pkarr,
        },
        env,
    ))
}

fn spawn_event_log(events: mpsc::UnboundedReceiver<FleetEvent>) {
    tokio::spawn(async move {
        let mut events = events;
        while let Some(event) = events.recv().await {
            match event {
                FleetEvent::Fatal { device, error, .. } => {
                    eprintln!("relay-route: bot {device} fatal: {error}");
                }
                FleetEvent::Panic {
                    device,
                    cmd,
                    message,
                    ..
                } => eprintln!("relay-route: bot {device} panicked in {cmd}: {message}"),
                FleetEvent::Exited {
                    device,
                    expected: false,
                    code,
                    ..
                } => eprintln!("relay-route: bot {device} exited unexpectedly ({code:?})"),
                _ => {}
            }
        }
    });
}

async fn start_bot(
    args: &RoleArgs,
    run_dir: &Path,
    name: &str,
    env: Vec<(String, String)>,
) -> Result<Arc<Fleet>, String> {
    let (sender, events) = mpsc::unbounded_channel();
    let devices = vec![(name.to_owned(), run_dir.join("bots").join(name))];
    let launch = LaunchConfig {
        bot_exe: bot_binary(args),
        bot_exes: std::collections::BTreeMap::new(),
        env,
        worker_threads: 4,
        log_filter:
            "warn,hub_app=info,hub_desktop_lib=info,hub_latency=info,swarm=info,mainline=error"
                .to_owned(),
        poll_ms: 1_000,
        relay_only: std::collections::BTreeSet::new(),
        hosts: super::hosts::Hosts::local(),
    };
    let fleet = Fleet::new(launch, devices, sender)?;
    spawn_event_log(events);
    let slot = fleet.slot(name).ok_or("no bot slot")?;
    fleet.start(&slot).await?;
    if !fleet.wait_online(&slot, Duration::from_secs(180)).await {
        return Err(format!("bot {name} did not become ready"));
    }
    Ok(fleet)
}

async fn call(
    fleet: &Fleet,
    slot: &Arc<BotSlot>,
    cmd: &str,
    args: Value,
    timeout_s: u64,
) -> Result<Value, String> {
    match fleet
        .call(slot.as_ref(), cmd, args, Duration::from_secs(timeout_s))
        .await
    {
        Ok(answer) => Ok(answer.result),
        Err(CallError::App { code, detail }) => Err(format!(
            "{cmd}: {code}{}",
            detail.map_or_else(String::new, |detail| format!(": {detail}"))
        )),
        Err(error) => Err(format!("{cmd}: {}", error.code())),
    }
}

async fn poll<F, Fut, T>(timeout: Duration, mut step: F) -> Result<T, String>
where
    F: FnMut() -> Fut,
    Fut: std::future::Future<Output = Result<Option<T>, String>>,
{
    let deadline = tokio::time::Instant::now() + timeout;
    loop {
        if let Some(value) = step().await? {
            return Ok(value);
        }
        if tokio::time::Instant::now() >= deadline {
            return Err(format!("no answer within {} s", timeout.as_secs()));
        }
        tokio::time::sleep(Duration::from_secs(1)).await;
    }
}

fn write_json_atomic(path: &Path, value: &impl Serialize) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|error| error.to_string())?;
    }
    let temporary = path.with_extension("tmp");
    let bytes = serde_json::to_vec_pretty(value).map_err(|error| error.to_string())?;
    std::fs::write(&temporary, bytes).map_err(|error| error.to_string())?;
    if path.exists() {
        std::fs::remove_file(path).map_err(|error| error.to_string())?;
    }
    std::fs::rename(&temporary, path).map_err(|error| error.to_string())
}

fn read_json<T: for<'de> Deserialize<'de>>(path: &Path) -> Result<Option<T>, String> {
    match std::fs::read_to_string(path) {
        Ok(text) => serde_json::from_str(&text)
            .map(Some)
            .map_err(|error| format!("{}: {error}", path.display())),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(format!("{}: {error}", path.display())),
    }
}

fn join_state_path(catalog: &Path) -> PathBuf {
    let mut name = catalog.file_name().map_or_else(
        || "relay-route-catalog.json".to_owned(),
        |name| name.to_string_lossy().into_owned(),
    );
    name.push_str(".join.json");
    catalog.with_file_name(name)
}

fn done_path(catalog: &Path) -> PathBuf {
    let mut name = catalog.file_name().map_or_else(
        || "relay-route-catalog.json".to_owned(),
        |name| name.to_string_lossy().into_owned(),
    );
    name.push_str(".done");
    catalog.with_file_name(name)
}

fn clear_host_markers(catalog: &Path) {
    let _ = std::fs::remove_file(join_state_path(catalog));
    let _ = std::fs::remove_file(done_path(catalog));
}

fn connected_home(value: &Value) -> Option<String> {
    value["homeRelays"]
        .as_array()?
        .iter()
        .find(|relay| relay["connected"].as_bool() == Some(true))
        .and_then(|relay| relay["url"].as_str())
        .map(str::to_owned)
}

fn route_of(value: &Value) -> (String, Vec<String>) {
    let route = &value["route"];
    if route.is_null() {
        return ("none".to_owned(), Vec::new());
    }
    let direct = route["direct"].as_bool() == Some(true);
    let relay = route["relay"].as_bool() == Some(true);
    let path = match (direct, relay) {
        (true, true) => "mixed",
        (true, false) => "direct",
        (false, true) => "relay",
        (false, false) => "unknown",
    };
    let urls = route["relayUrls"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .map(str::to_owned)
        .collect();
    (path.to_owned(), urls)
}

fn any_direct_candidate(value: &Value) -> bool {
    value["route"]["directCandidate"].as_bool() == Some(true)
}

fn positive_route_ok(value: &Value, relay: &str) -> bool {
    let (path, urls) = route_of(value);
    path == "relay" && !any_direct_candidate(value) && relay_in(&urls, relay)
}

fn negative_route_ok(value: &Value, relay: &str) -> bool {
    let (path, urls) = route_of(value);
    path != "none" && !relay_in(&urls, relay)
}

fn same_relay(left: &str, right: &str) -> bool {
    match (
        left.parse::<hub_net::IrohRelayUrl>(),
        right.parse::<hub_net::IrohRelayUrl>(),
    ) {
        (Ok(left), Ok(right)) => left == right,
        _ => left == right,
    }
}

fn relay_in(urls: &[String], relay: &str) -> bool {
    urls.iter().any(|url| same_relay(url, relay))
}

async fn wait_home(fleet: &Fleet, slot: &Arc<BotSlot>, relay: &str) -> Result<Value, String> {
    poll(Duration::from_secs(180), || async {
        let value = call(fleet, slot, "relay_route", json!({}), 60).await?;
        Ok(connected_home(&value)
            .filter(|home| same_relay(home, relay))
            .map(|_| value))
    })
    .await
}

async fn wait_route(
    fleet: &Fleet,
    slot: &Arc<BotSlot>,
    peer: &str,
    relay: &str,
) -> Result<Value, String> {
    poll(Duration::from_secs(180), || async {
        let value = call(fleet, slot, "relay_route", json!({"peer":peer}), 60).await?;
        Ok(positive_route_ok(&value, relay).then_some(value))
    })
    .await
}

async fn wait_session(
    fleet: &Fleet,
    slot: &Arc<BotSlot>,
    space: &str,
    peer: &str,
) -> Result<(), String> {
    poll(Duration::from_secs(180), || async {
        let value = call(
            fleet,
            slot,
            "space_session",
            json!({"spaceId":space,"peer":peer}),
            60,
        )
        .await?;
        Ok((value["connected"] == true).then_some(()))
    })
    .await
}

async fn wait_negative_home(
    fleet: &Fleet,
    slot: &Arc<BotSlot>,
    relay: &str,
) -> Result<Value, String> {
    poll(Duration::from_secs(120), || async {
        let value = call(fleet, slot, "relay_route", json!({}), 60).await?;
        if connected_home(&value).is_some_and(|home| !same_relay(&home, relay)) {
            return Ok(Some(value));
        }
        let no_connected = value["homeRelays"].as_array().is_some_and(|rows| {
            rows.iter()
                .all(|row| row["connected"].as_bool() != Some(true))
        });
        Ok(no_connected.then_some(value))
    })
    .await
}

async fn wait_negative_route(
    fleet: &Fleet,
    slot: &Arc<BotSlot>,
    peer: &str,
    relay: &str,
) -> Result<Value, String> {
    poll(Duration::from_secs(120), || async {
        let value = call(fleet, slot, "relay_route", json!({"peer":peer}), 60).await?;
        Ok(negative_route_ok(&value, relay).then_some(value))
    })
    .await
}

async fn wait_space(fleet: &Fleet, slot: &Arc<BotSlot>, space: &str) -> Result<(), String> {
    poll(Duration::from_secs(180), || async {
        let listed = call(fleet, slot, "spaces", json!({}), 30).await?;
        Ok(listed["spaces"]
            .as_array()
            .into_iter()
            .flatten()
            .any(|entry| entry["spaceId"].as_str() == Some(space))
            .then_some(()))
    })
    .await
}

fn write_evidence(run_dir: &Path, role: &str, evidence: &[Evidence]) -> Result<(), String> {
    let jsonl = evidence
        .iter()
        .map(serde_json::to_string)
        .collect::<Result<Vec<_>, _>>()
        .map_err(|error| error.to_string())?
        .join("\n");
    std::fs::write(
        run_dir.join(format!("relay-route-{role}.jsonl")),
        jsonl + "\n",
    )
    .map_err(|error| error.to_string())?;
    let failed = evidence.iter().filter(|line| !line.ok).count();
    let mut report = format!(
        "# Relay route probe ({role})\n\n- checks: {} passed, {failed} failed\n\n",
        evidence.len() - failed
    );
    for line in evidence {
        report.push_str("- ");
        report.push_str(&line.line());
        report.push('\n');
    }
    report.push_str(if failed == 0 {
        "\nResult: PASS\n"
    } else {
        "\nResult: FAIL\n"
    });
    std::fs::write(run_dir.join(format!("relay-route-{role}.md")), report)
        .map_err(|error| error.to_string())
}

async fn create_account(fleet: &Fleet, slot: &Arc<BotSlot>, name: &str) -> Result<Value, String> {
    call(
        fleet,
        slot,
        "create_account",
        json!({"displayName":name}),
        300,
    )
    .await
}

async fn trust_privacy_home(
    fleet: &Fleet,
    slot: &Arc<BotSlot>,
    bot: &str,
    space: &str,
    relay: &str,
    evidence: &mut Vec<Evidence>,
) -> Result<Value, String> {
    poll(Duration::from_secs(180), || async {
        let pins = call(fleet, slot, "space_relays", json!({"spaceId":space}), 30).await?;
        Ok(pins["relays"]
            .as_array()
            .is_some_and(|pins| {
                relay_in(
                    &pins
                        .iter()
                        .filter_map(Value::as_str)
                        .map(str::to_owned)
                        .collect::<Vec<_>>(),
                    relay,
                )
            })
            .then_some(pins))
    })
    .await?;
    let trusted = call(
        fleet,
        slot,
        "space_relay_trust",
        json!({"spaceId":space,"relays":[relay],"trusted":true}),
        60,
    )
    .await?;
    if trusted["trust"] != "trusted" {
        return Err(format!("{bot} did not trust the Space relay: {trusted}"));
    }
    let mut line = Evidence::new("trust", bot);
    line.relay_url = Some(relay.to_owned());
    evidence.push(line);
    call(
        fleet,
        slot,
        "relay_settings",
        json!({"settings":{"choice":"default"}}),
        120,
    )
    .await?;
    let privacy = call(fleet, slot, "privacy", json!({"choice":"private"}), 120).await?;
    if privacy["applies"] != true || privacy["connectionPrivacy"] != "private" {
        return Err(format!("{bot} could not switch to Privacy mode: {privacy}"));
    }
    let mut line = Evidence::new("privacy", bot);
    line.detail = Some("relay-only".to_owned());
    evidence.push(line);
    let route = match wait_home(fleet, slot, relay).await {
        Ok(route) => route,
        Err(error) => {
            let mut line = Evidence::new("home", bot);
            line.ok = false;
            line.relay_url = Some(relay.to_owned());
            line.detail = Some(error.clone());
            evidence.push(line);
            return Err(error);
        }
    };
    let mut line = Evidence::new("home", bot);
    line.home_relay = connected_home(&route);
    line.relay_url = Some(relay.to_owned());
    evidence.push(line);
    Ok(route)
}

async fn restore(
    fleet: &Fleet,
    slot: &Arc<BotSlot>,
    bot: &str,
    privacy: &Value,
    settings: &Value,
    evidence: &mut Vec<Evidence>,
) -> Result<(), String> {
    let setting = json!({
        "choice": settings["choice"],
        "urls": settings["urls"],
        "pkarr": settings["pkarr"],
    });
    let result: Result<(), String> = async {
        call(
            fleet,
            slot,
            "relay_settings",
            json!({"settings":setting}),
            120,
        )
        .await?;
        call(
            fleet,
            slot,
            "privacy",
            json!({"choice":privacy["connectionPrivacy"]}),
            120,
        )
        .await?;
        Ok(())
    }
    .await;
    let mut line = Evidence::new("restore", bot);
    if let Err(error) = &result {
        line.ok = false;
        line.detail = Some(error.clone());
    }
    evidence.push(line);
    result
}

async fn run_inner(args: &RoleArgs) -> Result<(), String> {
    if network(args) != "public" {
        return Err("relay-route requires --network public (local_only has no relays)".to_owned());
    }
    let relay = hub_net::CustomRelays::parse(&[relay(args)])
        .map_err(|error| format!("--space-relay: {error}"))?
        .urls()
        .first()
        .cloned()
        .ok_or("--space-relay is empty")?
        .to_string();
    let seed = args.seed.unwrap_or(1);
    let run_dir = out_dir(args).join(run_id(args, seed));
    std::fs::create_dir_all(run_dir.join("bots")).map_err(|error| error.to_string())?;
    println!("relay-route {}: {}", args.role, run_dir.display());
    println!("Space relay: {relay}");
    if !bot_binary(args).is_file() {
        return Err(format!(
            "bot binary not found: {} (cargo build -p yappers-swarm)",
            bot_binary(args).display()
        ));
    }
    if args.role == "host" {
        clear_host_markers(&args.catalog);
    }
    let (infra, env) = start_infra(args, &run_dir).await?;
    let result = match args.role.as_str() {
        "host" => host(args, seed, &relay, &run_dir, env).await,
        "join" => join(args, &relay, &run_dir, env).await,
        other => Err(format!("unknown role `{other}`")),
    };
    infra.shutdown().await;
    result
}

async fn host(
    args: &RoleArgs,
    seed: u64,
    relay: &str,
    run_dir: &Path,
    env: Vec<(String, String)>,
) -> Result<(), String> {
    let name = "relay-host";
    let fleet = start_bot(args, run_dir, name, env).await?;
    let slot = fleet.slot(name).ok_or("no host slot")?;
    let mut evidence = vec![Evidence::new("relay", name)];
    evidence[0].relay_url = Some(relay.to_owned());
    let info = create_account(&fleet, &slot, "relay-host").await?;
    let host_account = info["accountId"]
        .as_str()
        .ok_or("host account id missing")?
        .to_owned();
    let created = call(
        &fleet,
        &slot,
        "create_space",
        json!({"name":"relay route","joinPolicy":"open","historyPolicy":"all_retained"}),
        120,
    )
    .await?;
    let space = created["spaceId"]
        .as_str()
        .ok_or("create_space answered no spaceId")?
        .to_owned();
    let channel = created["channels"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|channel| channel["name"].as_str() == Some("general"))
        .or_else(|| created["channels"].as_array().and_then(|rows| rows.first()))
        .and_then(|channel| channel["channelId"].as_str())
        .ok_or("Space has no text channel")?
        .to_owned();
    let link = call(
        &fleet,
        &slot,
        "join_link",
        json!({"spaceId":space,"maxUses":2}),
        60,
    )
    .await?;
    let join_link = link["linkText"]
        .as_str()
        .ok_or("join_link answered no linkText")?
        .to_owned();
    call(
        &fleet,
        &slot,
        "space_relays_set",
        json!({"spaceId":space,"relays":[relay]}),
        60,
    )
    .await?;
    let catalog = Catalog {
        version: CATALOG_VERSION,
        seed,
        relay: relay.to_owned(),
        space_id: space.clone(),
        channel_id: channel.clone(),
        join_link,
        host_account_id: host_account.clone(),
    };
    write_json_atomic(&args.catalog, &catalog)?;
    println!(
        "relay-route host: catalog {}; waiting for the join machine",
        args.catalog.display()
    );

    let state_path = join_state_path(&args.catalog);
    let join = poll(Duration::from_secs(600), || async {
        let state = read_json::<JoinState>(&state_path)?;
        Ok(state.filter(|state| state.phase == "joined" && !state.account_id.is_empty()))
    })
    .await?;
    let peer = join.account_id;

    let privacy = call(&fleet, &slot, "privacy", json!({}), 60).await?;
    let settings = call(&fleet, &slot, "relay_settings", json!({}), 60).await?;
    let result: Result<(), String> = async {
        trust_privacy_home(&fleet, &slot, name, &space, relay, &mut evidence).await?;
        wait_session(&fleet, &slot, &space, &peer).await?;
        let route = match wait_route(&fleet, &slot, &peer, relay).await {
            Ok(route) => route,
            Err(error) => {
                let mut line = Evidence::new("route", name);
                line.ok = false;
                line.peer_account_id = Some(peer.clone());
                line.relay_url = Some(relay.to_owned());
                line.detail = Some(error.clone());
                evidence.push(line);
                return Err(error);
            }
        };
        let (path, urls) = route_of(&route);
        let mut line = Evidence::new("route", name);
        line.peer_account_id = Some(peer.clone());
        line.selected_path = Some(path);
        line.relay_url = Some(urls.join(","));
        if !positive_route_ok(&route, relay) {
            line.ok = false;
            line.detail = Some(if any_direct_candidate(&route) {
                "a direct candidate path exists".to_owned()
            } else {
                "not the pinned Space relay".to_owned()
            });
            evidence.push(line);
            return Err(format!(
                "host did not route through the Space relay cleanly: {route}"
            ));
        }
        evidence.push(line);

        send_exchange(
            &fleet,
            &slot,
            name,
            seed,
            &space,
            &channel,
            0xA,
            "a",
            &mut evidence,
        )
        .await?;
        let started = Instant::now();
        let received = wait_exchange(&fleet, &slot, seed, &space, &channel, 0xB, "b").await?;
        let mut line = Evidence::new("message", name);
        line.message = received["message"].as_str().map(str::to_owned);
        line.elapsed_ms = Some(u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX));
        evidence.push(line);

        wait_join_phase(&state_path, "negative").await?;
        call(
            &fleet,
            &slot,
            "space_relay_trust",
            json!({"spaceId":space,"trusted":false}),
            60,
        )
        .await?;
        let home = match wait_negative_home(&fleet, &slot, relay).await {
            Ok(home) => home,
            Err(error) => {
                let mut line = Evidence::new("negative-home", name);
                line.ok = false;
                line.detail = Some(error.clone());
                evidence.push(line);
                return Err(error);
            }
        };
        let mut line = Evidence::new("negative-home", name);
        line.home_relay = connected_home(&home);
        line.relay_url = Some(relay.to_owned());
        evidence.push(line);
        let route = match wait_negative_route(&fleet, &slot, &peer, relay).await {
            Ok(route) => route,
            Err(error) => {
                let mut line = Evidence::new("negative-route", name);
                line.ok = false;
                line.detail = Some(error.clone());
                evidence.push(line);
                return Err(error);
            }
        };
        let (path, urls) = route_of(&route);
        let mut line = Evidence::new("negative-route", name);
        line.peer_account_id = Some(peer.clone());
        line.selected_path = Some(path);
        line.relay_url = Some(urls.join(","));
        evidence.push(line);
        Ok(())
    }
    .await;
    let restore_result = restore(&fleet, &slot, name, &privacy, &settings, &mut evidence).await;
    if let Err(error) = &result {
        evidence.push(Evidence::failed("probe", name, error.clone()));
    }
    let outcome = match (result, restore_result) {
        (Err(error), _) => Err(error),
        (_, Err(error)) => Err(format!("restore: {error}")),
        _ => Ok(()),
    };
    write_evidence(run_dir, "host", &evidence)?;
    outcome
}

fn join_seed(explicit: Option<u64>, catalog_seed: u64) -> Result<u64, String> {
    match explicit {
        Some(seed) if seed != catalog_seed => Err(format!(
            "--seed {seed} conflicts with the catalog seed {catalog_seed}"
        )),
        _ => Ok(catalog_seed),
    }
}

async fn join(
    args: &RoleArgs,
    relay: &str,
    run_dir: &Path,
    env: Vec<(String, String)>,
) -> Result<(), String> {
    let catalog = poll(Duration::from_secs(600), || async {
        read_json::<Catalog>(&args.catalog)
    })
    .await?;
    if catalog.version != CATALOG_VERSION {
        return Err(format!(
            "catalog version {} is not {CATALOG_VERSION}",
            catalog.version
        ));
    }
    if !same_relay(&catalog.relay, relay) {
        return Err(format!(
            "catalog relay {} differs from --space-relay {relay}",
            catalog.relay
        ));
    }
    let seed = join_seed(args.seed, catalog.seed)?;
    let name = "relay-join";
    let fleet = start_bot(args, run_dir, name, env).await?;
    let slot = fleet.slot(name).ok_or("no join slot")?;
    let mut evidence = vec![Evidence::new("relay", name)];
    evidence[0].relay_url = Some(relay.to_owned());
    let info = create_account(&fleet, &slot, "relay-join").await?;
    let join_account = info["accountId"]
        .as_str()
        .ok_or("join account id missing")?
        .to_owned();
    let state_path = join_state_path(&args.catalog);
    call(
        &fleet,
        &slot,
        "redeem_join_link",
        json!({
            "linkText":catalog.join_link,
            "joinHistory":"all",
            "displayName":"relay-join",
        }),
        300,
    )
    .await?;
    wait_space(&fleet, &slot, &catalog.space_id).await?;
    write_json_atomic(
        &state_path,
        &JoinState {
            account_id: join_account.clone(),
            phase: "joined".to_owned(),
        },
    )?;
    println!("relay-route join: in the Space");

    let privacy = call(&fleet, &slot, "privacy", json!({}), 60).await?;
    let settings = call(&fleet, &slot, "relay_settings", json!({}), 60).await?;
    let result: Result<(), String> = async {
        trust_privacy_home(&fleet, &slot, name, &catalog.space_id, relay, &mut evidence).await?;
        wait_session(&fleet, &slot, &catalog.space_id, &catalog.host_account_id).await?;
        let route = match wait_route(&fleet, &slot, &catalog.host_account_id, relay).await {
            Ok(route) => route,
            Err(error) => {
                let mut line = Evidence::new("route", name);
                line.ok = false;
                line.peer_account_id = Some(catalog.host_account_id.clone());
                line.relay_url = Some(relay.to_owned());
                line.detail = Some(error.clone());
                evidence.push(line);
                return Err(error);
            }
        };
        let (path, urls) = route_of(&route);
        let mut line = Evidence::new("route", name);
        line.peer_account_id = Some(catalog.host_account_id.clone());
        line.selected_path = Some(path);
        line.relay_url = Some(urls.join(","));
        if !positive_route_ok(&route, relay) {
            line.ok = false;
            line.detail = Some(if any_direct_candidate(&route) {
                "a direct candidate path exists".to_owned()
            } else {
                "not the pinned Space relay".to_owned()
            });
            evidence.push(line);
            return Err(format!(
                "join did not route through the Space relay cleanly: {route}"
            ));
        }
        evidence.push(line);

        let started = Instant::now();
        let received = wait_exchange(
            &fleet,
            &slot,
            seed,
            &catalog.space_id,
            &catalog.channel_id,
            0xA,
            "a",
        )
        .await?;
        let mut line = Evidence::new("message", name);
        line.message = received["message"].as_str().map(str::to_owned);
        line.elapsed_ms = Some(u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX));
        evidence.push(line);

        send_exchange(
            &fleet,
            &slot,
            name,
            seed,
            &catalog.space_id,
            &catalog.channel_id,
            0xB,
            "b",
            &mut evidence,
        )
        .await?;
        write_json_atomic(
            &state_path,
            &JoinState {
                account_id: join_account.clone(),
                phase: "ready".to_owned(),
            },
        )?;

        call(
            &fleet,
            &slot,
            "space_relay_trust",
            json!({"spaceId":catalog.space_id,"trusted":false}),
            60,
        )
        .await?;
        let home = match wait_negative_home(&fleet, &slot, relay).await {
            Ok(home) => home,
            Err(error) => {
                let mut line = Evidence::new("negative-home", name);
                line.ok = false;
                line.detail = Some(error.clone());
                evidence.push(line);
                return Err(error);
            }
        };
        let mut line = Evidence::new("negative-home", name);
        line.home_relay = connected_home(&home);
        line.relay_url = Some(relay.to_owned());
        evidence.push(line);
        let route = match wait_negative_route(&fleet, &slot, &catalog.host_account_id, relay).await
        {
            Ok(route) => route,
            Err(error) => {
                let mut line = Evidence::new("negative-route", name);
                line.ok = false;
                line.detail = Some(error.clone());
                evidence.push(line);
                return Err(error);
            }
        };
        let (path, urls) = route_of(&route);
        let mut line = Evidence::new("negative-route", name);
        line.peer_account_id = Some(catalog.host_account_id.clone());
        line.selected_path = Some(path);
        line.relay_url = Some(urls.join(","));
        evidence.push(line);
        write_json_atomic(
            &state_path,
            &JoinState {
                account_id: join_account.clone(),
                phase: "negative".to_owned(),
            },
        )?;
        Ok(())
    }
    .await;
    let restore_result = restore(&fleet, &slot, name, &privacy, &settings, &mut evidence).await;
    if let Err(error) = &result {
        evidence.push(Evidence::failed("probe", name, error.clone()));
    }
    let outcome = match (result, restore_result) {
        (Err(error), _) => Err(error),
        (_, Err(error)) => Err(format!("restore: {error}")),
        _ => Ok(()),
    };
    write_json_atomic(
        &state_path,
        &JoinState {
            account_id: join_account,
            phase: "done".to_owned(),
        },
    )?;
    let _ = std::fs::write(done_path(&args.catalog), format!("{}\n", crate::now_ms()));
    write_evidence(run_dir, "join", &evidence)?;
    outcome
}

/// The nonce and file of one direction.
fn item(seed: u64, side: u8, tag: &str) -> (String, String, u64) {
    let nonce = nonce::item_nonce(seed, &format!("relay-route-role-{tag}"));
    let file_seed = seed ^ u64::from(side);
    (nonce, format!("relay-route-{tag}.bin"), file_seed)
}

#[allow(clippy::too_many_arguments)]
async fn send_exchange(
    fleet: &Fleet,
    slot: &Arc<BotSlot>,
    _bot: &str,
    seed: u64,
    space: &str,
    channel: &str,
    side: u8,
    tag: &str,
    evidence: &mut Vec<Evidence>,
) -> Result<(), String> {
    let (item_nonce, file_name, file_seed) = item(seed, side, tag);
    let started = Instant::now();
    let sent = call(
        fleet,
        slot,
        "send_space_files",
        json!({"spaceId":space,"channelId":channel,
               "text":format!("relay route {tag} {}", nonce::item_marker(&item_nonce)),
               "files":[{"name":file_name,"size":FILE_BYTES,"seed":file_seed}]}),
        300,
    )
    .await?;
    let sha = sent["files"][0]["sha256"]
        .as_str()
        .ok_or("send_space_files answered no sha256")?
        .to_owned();
    let expected = crate::files::random_sha256(file_seed, FILE_BYTES);
    if sha != expected {
        return Err(format!("{tag} file hash {sha} is not {expected}"));
    }
    let mut line = Evidence::new("sent-file", _bot);
    line.message = Some(item_nonce);
    line.bytes = Some(FILE_BYTES);
    line.elapsed_ms = Some(u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX));
    evidence.push(line);
    Ok(())
}

async fn wait_exchange(
    fleet: &Fleet,
    slot: &Arc<BotSlot>,
    seed: u64,
    space: &str,
    channel: &str,
    side: u8,
    tag: &str,
) -> Result<Value, String> {
    let (item_nonce, file_name, file_seed) = item(seed, side, tag);
    poll(Duration::from_secs(300), || async {
        let found = call(
            fleet,
            slot,
            "space_find",
            json!({"spaceId":space,"channelId":channel,"nonce":item_nonce}),
            30,
        )
        .await;
        Ok(found
            .ok()
            .filter(|value| value["content"]["kind"] == "available"))
    })
    .await?;
    let fetched = call(
        fleet,
        slot,
        "fetch_verify",
        json!({"items":[{
            "key":format!("relay-route-role-{tag}"),
            "kind":"space",
            "spaceId":space,
            "channelId":channel,
            "nonce":item_nonce,
            "fileName":file_name,
            "messageWaitMs":180_000,
            "timeoutMs":300_000
        }]}),
        360,
    )
    .await?;
    let result = &fetched["results"][0];
    let expected = crate::files::random_sha256(file_seed, FILE_BYTES);
    if result["ok"] != true || result["sha256"].as_str() != Some(expected.as_str()) {
        return Err(format!("{tag} file did not verify: {result}"));
    }
    Ok(json!({"message":item_nonce, "bytes":FILE_BYTES}))
}

async fn wait_join_phase(path: &Path, phase: &str) -> Result<(), String> {
    poll(Duration::from_secs(300), || async {
        let state = read_json::<JoinState>(path)?;
        Ok(state.filter(|state| state.phase == phase).map(|_| ()))
    })
    .await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn evidence_is_one_json_line_with_its_route_fields() {
        let mut line = Evidence::new("route", "relay-host");
        line.home_relay = Some("https://euc1-1.relay.n0.iroh.link/".to_owned());
        line.selected_path = Some("relay".to_owned());
        line.relay_url = Some("https://euc1-1.relay.n0.iroh.link/".to_owned());
        line.peer_account_id = Some("aa".repeat(32));
        line.message = Some("0123456789ab".to_owned());
        line.elapsed_ms = Some(42);
        let text = serde_json::to_string(&line).unwrap();
        assert!(!text.contains('\n'));
        let value: Value = serde_json::from_str(&text).unwrap();
        assert_eq!(value["selectedPath"], "relay");
        assert_eq!(value["relayUrl"], "https://euc1-1.relay.n0.iroh.link/");
        assert!(line.line().contains("PASS route"));
    }

    #[test]
    fn a_failed_evidence_line_says_why() {
        let line = Evidence::failed("home", "relay-join", "did not home");
        assert!(!line.ok);
        assert!(line.line().starts_with("FAIL home"));
    }

    #[test]
    fn the_directional_item_is_deterministic_and_side_specific() {
        let (nonce_a, file_a, seed_a) = item(7, 0xA, "a");
        let (nonce_b, file_b, seed_b) = item(7, 0xB, "b");
        assert_eq!(nonce_a, nonce::item_nonce(7, "relay-route-role-a"));
        assert_ne!(seed_a, seed_b);
        assert_ne!(file_a, file_b);
        assert_eq!(nonce_b.len(), 12);
    }

    #[test]
    fn the_join_uses_the_catalog_seed_and_refuses_a_conflict() {
        assert_eq!(join_seed(None, 42), Ok(42));
        assert_eq!(join_seed(Some(42), 42), Ok(42));
        let error = join_seed(Some(1), 42).expect_err("a conflict is refused");
        assert!(error.contains("42"), "{error}");
    }

    #[test]
    fn a_host_start_clears_last_runs_join_state_and_done() {
        let directory = tempfile::tempdir().unwrap();
        let catalog = directory.path().join("relay-route-catalog.json");
        std::fs::write(&catalog, b"catalog").unwrap();
        std::fs::write(join_state_path(&catalog), b"old join").unwrap();
        std::fs::write(done_path(&catalog), b"old done").unwrap();
        clear_host_markers(&catalog);
        assert!(!join_state_path(&catalog).exists());
        assert!(!done_path(&catalog).exists());
    }

    #[test]
    fn a_negative_route_needs_a_live_non_pinned_route() {
        let pin = "https://euc1-1.relay.n0.iroh.link/";
        assert!(!negative_route_ok(&json!({"route": null}), pin));
        assert!(negative_route_ok(
            &json!({"route": {"direct": true, "relay": false, "relayUrls": []}}),
            pin
        ));
        assert!(!negative_route_ok(
            &json!({"route": {"direct": false, "relay": true,
                "relayUrls": ["https://euc1-1.relay.n0.iroh.link/"]}}),
            pin
        ));
        assert!(negative_route_ok(
            &json!({"route": {"direct": false, "relay": true,
                "relayUrls": ["https://use1-1.relay.n0.iroh.link/"]}}),
            pin
        ));
    }

    #[test]
    fn a_positive_route_rejects_a_direct_candidate() {
        let pin = "https://euc1-1.relay.n0.iroh.link/";
        assert!(positive_route_ok(
            &json!({"route": {"direct": false, "relay": true,
                "directCandidate": false,
                "relayUrls": [pin]}}),
            pin
        ));
        assert!(!positive_route_ok(
            &json!({"route": {"direct": false, "relay": true,
                "directCandidate": true,
                "relayUrls": [pin]}}),
            pin
        ));
    }
}
