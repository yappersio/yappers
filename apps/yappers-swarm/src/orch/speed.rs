//! The file download speed probe (`yappers-swarm speed ...`).
//!
//! One Space (or one DM conversation) with one fetcher and one to four
//! seeders. The seeders post a generated file of a fixed size and hold each
//! other's copies, then the fetcher downloads it through the app's own
//! viewer path. The fetcher records the wall time to a verified file, the
//! transfer's own counters (ranges, holders, path, RTT, retries, stalls),
//! first byte, and the swarm's in-flight GET and byte window over time.
//!
//! The two roles are separate processes so they can run on two machines:
//! `--role seed` writes a portable catalog (Space id, join link, message
//! nonces and hashes) and serves until stopped; `--role fetch` reads it,
//! joins, downloads every message and writes one JSON line per run plus a
//! short summary. The DM variant hands the fetcher's friend invite through a
//! `<catalog>.fetch.json` handshake file the seed role watches for.
//!
//! Everything here is test-harness plumbing: it drives the real app core in
//! headless bots (`crate::bot`), not a product path.

use std::{
    path::{Path, PathBuf},
    process::ExitCode,
    sync::Arc,
    time::Duration,
};

use clap::Args;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::sync::mpsc;

use super::procs::{BotSlot, CallError, Fleet, FleetEvent, LaunchConfig};

const MIB: u64 = 1024 * 1024;
const DEFAULT_FILE_BYTES: u64 = 64 * MIB;
const CATALOG_VERSION: u32 = 1;

/// `yappers-swarm speed` arguments.
#[derive(Clone, Debug, Args)]
pub struct SpeedArgs {
    /// `seed` (post the file and serve it) or `fetch` (download and measure).
    #[arg(long, value_parser = ["seed", "fetch"])]
    pub role: String,
    /// A Space file (`space`) or a DM file (`dm`).
    #[arg(long, value_parser = ["space", "dm"], default_value = "space")]
    pub kind: String,
    /// The generated file's size in bytes (default 64 MiB).
    #[arg(long, default_value_t = DEFAULT_FILE_BYTES)]
    pub file_bytes: u64,
    /// Seeders to run on the seed side; all hold the file (1 to 4).
    #[arg(long, default_value_t = 1, value_parser = clap::value_parser!(u8).range(1..=4))]
    pub seeders: u8,
    /// Messages to measure; the seed role makes this many, the fetch role
    /// downloads each once (1 to 16).
    #[arg(long, default_value_t = 1, value_parser = clap::value_parser!(u8).range(1..=16))]
    pub runs: u8,
    /// Every bot opens the relay-only transport (privacy mode).
    #[arg(long)]
    pub force_relay: bool,
    /// The seed's catalog file (seed writes it; fetch reads it).
    #[arg(long)]
    pub catalog: Option<PathBuf>,
    /// `public` or `local_only`.
    #[arg(long)]
    pub network: Option<String>,
    /// `local`, `production` or `file:<route.json>`.
    #[arg(long)]
    pub mailbox: Option<String>,
    /// `local` (this machine's own relay) or `public` (the operator's).
    #[arg(long, value_parser = ["local", "public"])]
    pub pkarr: Option<String>,
    /// Where the run directory goes; defaults to `target/swarm` beside the binary.
    #[arg(long)]
    pub out: Option<PathBuf>,
    /// The bot binary; defaults to `yappers-bot` beside this one.
    #[arg(long)]
    pub bot_exe: Option<PathBuf>,
    /// Overrides the generated plan/file seed.
    #[arg(long)]
    pub seed: Option<u64>,
    /// The seed role stops after this many seconds (0: until Ctrl+C).
    #[arg(long, default_value_t = 0)]
    pub serve_seconds: u64,
}

/// A file the seed role posted and the fetch role downloads.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct CatalogMessage {
    nonce: String,
    file_name: String,
    plaintext_bytes: u64,
    sha256: String,
}

/// The portable hand-off between the two machines.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Catalog {
    version: u32,
    kind: String,
    seed: u64,
    file_bytes: u64,
    runs: u32,
    seeders: u32,
    network: String,
    relay_only: bool,
    created_at_ms: u64,
    /// Space runs.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    space_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    channel_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    invite_link: Option<String>,
    /// The account the seeders and the fetcher talk to in the DM variant.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    seeder_account_id: Option<String>,
    /// Every seeder account in the Space variant.
    #[serde(default)]
    seeder_account_ids: Vec<String>,
    #[serde(default)]
    messages: Vec<CatalogMessage>,
}

/// What the fetch role writes for the DM variant's friend request.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct FetchHandshake {
    account_id: String,
    invite: String,
}

/// One run's numbers, as the JSON line and the summary use them.
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct RunMeasurement {
    run: u32,
    file_bytes: u64,
    fetch_ms: u64,
    end_to_end_ms: u64,
    ttfb_ms: Option<u64>,
    bytes_per_second: u64,
    mb_per_second: f64,
    mbit_per_second: f64,
    holders: u32,
    ranges: u32,
    transport: String,
    rtt_ms: Option<u32>,
    mean_range_ms: u32,
    retries: u32,
    stalls: u32,
    verified: bool,
    sha256: String,
    stats_source: String,
    peak_gets: u32,
    peak_window_bytes: u64,
    mean_window_bytes: u64,
    in_flight_samples: usize,
    /// The swarm's GET count and requested-but-unreceived bytes over time.
    in_flight: Vec<Value>,
    progress_samples: usize,
    okay: bool,
}

impl RunMeasurement {
    /// A Space run from the bot's `speed_fetch` answer.
    fn from_space(run: u32, answer: &Value) -> Self {
        let transfer = &answer["transfer"];
        let fetch_ms = answer["fetchMs"].as_u64().unwrap_or(0);
        let bytes = answer["bytes"].as_u64().unwrap_or(0);
        let trace = answer["trace"].as_array().cloned().unwrap_or_default();
        let (peak_gets, peak_window, mean_window) = trace_window(&trace);
        let verified = answer["verified"].as_bool().unwrap_or(false);
        let complete = transfer["complete"].as_bool().unwrap_or(false);
        let expected = answer["expectedSha256"]
            .as_str()
            .is_some_and(|sha| !sha.is_empty() && Some(sha) == answer["sha256"].as_str());
        Self {
            run,
            file_bytes: bytes,
            fetch_ms,
            end_to_end_ms: answer["endToEndMs"].as_u64().unwrap_or(fetch_ms),
            ttfb_ms: answer["ttfbMs"].as_u64(),
            bytes_per_second: rate(bytes, fetch_ms),
            mb_per_second: megabytes_per_second(bytes, fetch_ms),
            mbit_per_second: megabits_per_second(bytes, fetch_ms),
            holders: u32::try_from(transfer["holders"].as_u64().unwrap_or(0)).unwrap_or(u32::MAX),
            ranges: u32::try_from(transfer["ranges"].as_u64().unwrap_or(0)).unwrap_or(u32::MAX),
            transport: transfer["transport"]
                .as_str()
                .unwrap_or("unknown")
                .to_owned(),
            rtt_ms: transfer["rttMs"]
                .as_u64()
                .and_then(|value| u32::try_from(value).ok()),
            mean_range_ms: u32::try_from(transfer["meanRangeMs"].as_u64().unwrap_or(0))
                .unwrap_or(u32::MAX),
            retries: u32::try_from(transfer["retries"].as_u64().unwrap_or(0)).unwrap_or(u32::MAX),
            stalls: u32::try_from(transfer["stalls"].as_u64().unwrap_or(0)).unwrap_or(u32::MAX),
            verified: verified && complete,
            sha256: answer["sha256"].as_str().unwrap_or_default().to_owned(),
            stats_source: "space-swarm".to_owned(),
            peak_gets,
            peak_window_bytes: peak_window,
            mean_window_bytes: mean_window,
            in_flight_samples: trace.len(),
            in_flight: trace,
            progress_samples: answer["progress"]["samples"].as_array().map_or(0, Vec::len),
            okay: verified && complete && expected,
        }
    }

    /// A DM run: the app's DM path is one whole-blob GET from one source, so
    /// the counters come from the path hook and the wall time, not the Space
    /// swarm's `AttachmentTransferStats`.
    fn from_dm(run: u32, answer: &Value) -> Self {
        let fetch_ms = answer["fetchMs"].as_u64().unwrap_or(0);
        let bytes = answer["bytes"].as_u64().unwrap_or(0);
        let path = &answer["dmPath"];
        let transport = match (
            path["direct"].as_bool().unwrap_or(false),
            path["relayed"].as_bool().unwrap_or(false),
        ) {
            (true, false) => "direct",
            (false, true) => "relay",
            (true, true) => "mixed",
            (false, false) => "unknown",
        };
        let verified = answer["verified"].as_bool().unwrap_or(false);
        let has_path =
            path["direct"].as_bool() == Some(true) || path["relayed"].as_bool() == Some(true);
        let expected = answer["expectedSha256"]
            .as_str()
            .is_some_and(|sha| !sha.is_empty() && Some(sha) == answer["sha256"].as_str());
        Self {
            run,
            file_bytes: bytes,
            fetch_ms,
            end_to_end_ms: answer["endToEndMs"].as_u64().unwrap_or(fetch_ms),
            ttfb_ms: answer["ttfbMs"].as_u64(),
            bytes_per_second: rate(bytes, fetch_ms),
            mb_per_second: megabytes_per_second(bytes, fetch_ms),
            mbit_per_second: megabits_per_second(bytes, fetch_ms),
            holders: 1,
            ranges: 1,
            transport: transport.to_owned(),
            rtt_ms: path["rttMs"]
                .as_u64()
                .and_then(|value| u32::try_from(value).ok()),
            mean_range_ms: u32::try_from(fetch_ms).unwrap_or(u32::MAX),
            retries: 0,
            stalls: 0,
            verified,
            sha256: answer["sha256"].as_str().unwrap_or_default().to_owned(),
            stats_source: "dm-path".to_owned(),
            peak_gets: 1,
            peak_window_bytes: bytes,
            mean_window_bytes: bytes,
            in_flight_samples: 0,
            in_flight: Vec::new(),
            progress_samples: answer["progress"]["samples"].as_array().map_or(0, Vec::len),
            okay: verified && has_path && expected,
        }
    }

    fn line(&self) -> String {
        format!(
            "run {}: {:.1} MiB in {:.3} s = {:.1} MB/s ({:.0} Mbit/s), TTFB {}, {} holders, {} ranges, {}, RTT {}, retries {}, stalls {}, peak {} GETs / {:.2} MiB window{}",
            self.run,
            self.file_bytes as f64 / MIB as f64,
            self.fetch_ms as f64 / 1_000.0,
            self.mb_per_second,
            self.mbit_per_second,
            self.ttfb_ms
                .map_or_else(|| "?".to_owned(), |ms| format!("{ms} ms")),
            self.holders,
            self.ranges,
            self.transport,
            self.rtt_ms
                .map_or_else(|| "?".to_owned(), |ms| format!("{ms} ms")),
            self.retries,
            self.stalls,
            self.peak_gets,
            self.peak_window_bytes as f64 / MIB as f64,
            if self.okay { "" } else { ", NOT VERIFIED" },
        )
    }
}

fn trace_window(trace: &[Value]) -> (u32, u64, u64) {
    let mut peak_gets = 0;
    let mut peak_window = 0;
    let mut sum = 0_u64;
    let mut samples = 0_u64;
    for sample in trace {
        let gets = u32::try_from(sample["gets"].as_u64().unwrap_or(0)).unwrap_or(u32::MAX);
        let window = sample["windowBytes"].as_u64().unwrap_or(0);
        peak_gets = peak_gets.max(gets);
        peak_window = peak_window.max(window);
        if gets > 0 {
            sum = sum.saturating_add(window);
            samples = samples.saturating_add(1);
        }
    }
    (
        peak_gets,
        peak_window,
        sum.checked_div(samples).unwrap_or(0),
    )
}

fn rate(bytes: u64, ms: u64) -> u64 {
    bytes
        .saturating_mul(1_000)
        .checked_div(ms.max(1))
        .unwrap_or(0)
}

fn megabytes_per_second(bytes: u64, ms: u64) -> f64 {
    bytes as f64 / 1_000_000.0 / (ms as f64 / 1_000.0).max(0.001)
}

fn megabits_per_second(bytes: u64, ms: u64) -> f64 {
    bytes as f64 * 8.0 / 1_000_000.0 / (ms as f64 / 1_000.0).max(0.001)
}

/// The middle value, or the mean of the two middle ones; `None` when empty.
fn median(values: &mut [f64]) -> Option<f64> {
    if values.is_empty() {
        return None;
    }
    values.sort_by(f64::total_cmp);
    let middle = values.len() / 2;
    if values.len().is_multiple_of(2) {
        Some((values[middle - 1] + values[middle]) / 2.0)
    } else {
        Some(values[middle])
    }
}

fn median_u64(values: &mut [u64]) -> Option<u64> {
    if values.is_empty() {
        return None;
    }
    values.sort_unstable();
    let middle = values.len() / 2;
    if values.len().is_multiple_of(2) {
        Some(values[middle - 1].midpoint(values[middle]))
    } else {
        Some(values[middle])
    }
}

/// One role's entry point, called from the orchestrator's argument dispatch.
pub async fn run(args: SpeedArgs) -> ExitCode {
    let result = match args.role.as_str() {
        "seed" => seed(&args).await.map(|_| ExitCode::SUCCESS),
        "fetch" => fetch(&args).await,
        other => Err(format!("unknown speed role `{other}`")),
    };
    match result {
        Ok(code) => code,
        Err(error) => {
            eprintln!("speed: {error}");
            ExitCode::from(2)
        }
    }
}

fn run_id(role: &str, seed: u64) -> String {
    format!("speed-{}-{role}-s{seed}", super::stamp(crate::now_ms()))
}

fn out_dir(args: &SpeedArgs) -> PathBuf {
    args.out.clone().unwrap_or_else(|| {
        super::exe_dir()
            .parent()
            .map_or_else(|| PathBuf::from("swarm"), |target| target.join("swarm"))
    })
}

fn network_mode(args: &SpeedArgs) -> String {
    args.network.clone().unwrap_or_else(|| "public".to_owned())
}

fn mailbox_mode(args: &SpeedArgs) -> String {
    args.mailbox.clone().unwrap_or_else(|| "local".to_owned())
}

fn pkarr_mode(args: &SpeedArgs) -> String {
    args.pkarr.clone().unwrap_or_else(|| "local".to_owned())
}

fn validate_args(args: &SpeedArgs) -> Result<(), String> {
    if !matches!(network_mode(args).as_str(), "public" | "local_only") {
        return Err(format!(
            "unknown --network `{}` (`public` or `local_only`)",
            network_mode(args)
        ));
    }
    if args.kind == "dm" && args.seeders != 1 {
        return Err("the DM variant takes exactly one seeder".to_owned());
    }
    if args.file_bytes == 0 {
        return Err("--file-bytes must be greater than zero".to_owned());
    }
    if args.force_relay && network_mode(args) == "local_only" {
        return Err("--force-relay needs --network public (local-only has no relay)".to_owned());
    }
    Ok(())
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
    args: &SpeedArgs,
    run_dir: &Path,
) -> Result<(Infra, Vec<(String, String)>), String> {
    let local_only = network_mode(args) == "local_only";
    let mailbox = mailbox_mode(args);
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
                if local_only {
                    hub_net::EndpointMode::LocalOnly
                } else {
                    hub_net::EndpointMode::Public
                },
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
    let catalog_file = catalog_file.canonicalize().unwrap_or(catalog_file);
    env.push((
        "HUB_MAILBOX_CATALOG".to_owned(),
        catalog_file.display().to_string(),
    ));

    if local_only {
        env.push(("HUB_NETWORK_LOCAL_ONLY".to_owned(), "1".to_owned()));
        if let Some(service) = &local_mailbox {
            env.push((
                crate::mailbox::HINTS_ENV.to_owned(),
                crate::mailbox::pair_hints(service)?,
            ));
        }
    }

    let mut local_pkarr = None;
    if !local_only && pkarr_mode(args) == "local" {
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
    } else if !local_only {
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

fn bot_binary(args: &SpeedArgs) -> PathBuf {
    args.bot_exe.clone().unwrap_or_else(|| {
        super::exe_dir().join(if cfg!(windows) {
            "yappers-bot.exe"
        } else {
            "yappers-bot"
        })
    })
}

fn launch_config(args: &SpeedArgs, env: Vec<(String, String)>, devices: &[String]) -> LaunchConfig {
    LaunchConfig {
        bot_exe: bot_binary(args),
        bot_exes: std::collections::BTreeMap::new(),
        env,
        worker_threads: 4,
        log_filter:
            "warn,hub_app=info,hub_desktop_lib=info,hub_latency=info,swarm=info,mainline=error"
                .to_owned(),
        poll_ms: 1_000,
        relay_only: if args.force_relay {
            devices.iter().cloned().collect()
        } else {
            std::collections::BTreeSet::new()
        },
        hosts: super::hosts::Hosts::local(),
    }
}

fn spawn_event_log(events: mpsc::UnboundedReceiver<FleetEvent>) {
    tokio::spawn(async move {
        let mut events = events;
        while let Some(event) = events.recv().await {
            match event {
                FleetEvent::Fatal { device, error, .. } => {
                    eprintln!("speed: bot {device} fatal: {error}");
                }
                FleetEvent::Panic {
                    device,
                    cmd,
                    message,
                    ..
                } => eprintln!("speed: bot {device} panicked in {cmd}: {message}"),
                FleetEvent::Exited {
                    device,
                    expected: false,
                    code,
                    ..
                } => eprintln!("speed: bot {device} exited unexpectedly ({code:?})"),
                _ => {}
            }
        }
    });
}

async fn start_bots(
    args: &SpeedArgs,
    run_dir: &Path,
    names: &[String],
    env: Vec<(String, String)>,
) -> Result<Arc<Fleet>, String> {
    let (sender, events) = mpsc::unbounded_channel();
    let devices = names
        .iter()
        .map(|name| (name.clone(), run_dir.join("bots").join(name)))
        .collect();
    let fleet = Fleet::new(launch_config(args, env, names), devices, sender)?;
    spawn_event_log(events);
    for name in names {
        let slot = fleet
            .slot(name)
            .ok_or_else(|| format!("no bot slot for {name}"))?;
        fleet.start(&slot).await?;
        if !fleet.wait_online(&slot, Duration::from_secs(180)).await {
            return Err(format!("bot {name} did not become ready"));
        }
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

fn slot(fleet: &Fleet, name: &str) -> Result<Arc<BotSlot>, String> {
    fleet
        .slot(name)
        .ok_or_else(|| format!("no bot slot for {name}"))
}

async fn create_account(fleet: &Fleet, name: &str, display: &str) -> Result<Value, String> {
    let slot = slot(fleet, name)?;
    call(
        fleet,
        &slot,
        "create_account",
        json!({ "displayName": display }),
        300,
    )
    .await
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

async fn wait_space(
    fleet: &Fleet,
    name: &str,
    space: &str,
    timeout: Duration,
) -> Result<(), String> {
    let slot = slot(fleet, name)?;
    poll(timeout, || async {
        let listed = call(fleet, &slot, "spaces", json!({}), 30).await?;
        let found = listed["spaces"]
            .as_array()
            .into_iter()
            .flatten()
            .any(|entry| entry["spaceId"].as_str() == Some(space));
        Ok(found.then_some(()))
    })
    .await
}

async fn wait_space_message(
    fleet: &Fleet,
    name: &str,
    space: &str,
    channel: &str,
    nonce: &str,
    timeout: Duration,
) -> Result<(), String> {
    let slot = slot(fleet, name)?;
    poll(timeout, || async {
        let found = fleet
            .call(
                &slot,
                "space_find",
                json!({ "spaceId": space, "channelId": channel, "nonce": nonce }),
                Duration::from_secs(30),
            )
            .await;
        Ok(match found {
            Ok(answer) if answer.result["createOperationId"].is_string() => Some(()),
            Ok(_) | Err(_) => None,
        })
    })
    .await
}

async fn wait_dm(
    fleet: &Fleet,
    name: &str,
    peer: &str,
    nonce: &str,
    timeout: Duration,
) -> Result<(), String> {
    let slot = slot(fleet, name)?;
    poll(timeout, || async {
        let found = fleet
            .call(
                &slot,
                "dm_find",
                json!({ "peer": peer, "nonce": nonce }),
                Duration::from_secs(30),
            )
            .await;
        Ok(match found {
            Ok(answer) if answer.result["deliveryId"].is_string() => Some(()),
            Ok(_) | Err(_) => None,
        })
    })
    .await
}

fn catalog_path(args: &SpeedArgs, run_dir: &Path) -> PathBuf {
    args.catalog
        .clone()
        .unwrap_or_else(|| run_dir.join("speed-catalog.json"))
}

fn read_catalog(path: &Path) -> Result<Catalog, String> {
    let text = std::fs::read_to_string(path)
        .map_err(|error| format!("catalog {}: {error}", path.display()))?;
    let catalog: Catalog = serde_json::from_str(&text)
        .map_err(|error| format!("catalog {}: {error}", path.display()))?;
    if catalog.version != CATALOG_VERSION {
        return Err(format!(
            "catalog version {} is not {CATALOG_VERSION}",
            catalog.version
        ));
    }
    Ok(catalog)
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

fn fetch_handshake_path(catalog: &Path) -> PathBuf {
    let mut name = catalog.file_name().map_or_else(
        || "speed-catalog.json".to_owned(),
        |name| name.to_string_lossy().into_owned(),
    );
    name.push_str(".fetch.json");
    catalog.with_file_name(name)
}

fn done_path(catalog: &Path) -> PathBuf {
    catalog.with_extension("done")
}

/// A re-run with a fixed catalog path must not inherit last run's markers.
fn clear_seed_markers(catalog: &Path, kind: &str) {
    let _ = std::fs::remove_file(done_path(catalog));
    if kind == "dm" {
        let _ = std::fs::remove_file(fetch_handshake_path(catalog));
    }
}

/// The report may not print the seed's network values as if the fetch used
/// them: both roles must have run the same network and relay-only choice.
fn fetch_settings_match(catalog: &Catalog, network: &str, force_relay: bool) -> Result<(), String> {
    if catalog.network != network {
        return Err(format!(
            "catalog was seeded with network `{}`, fetch uses `{network}`",
            catalog.network
        ));
    }
    if catalog.relay_only != force_relay {
        return Err(format!(
            "catalog was seeded with relay_only={}, fetch uses {force_relay}",
            catalog.relay_only
        ));
    }
    Ok(())
}

async fn seed(args: &SpeedArgs) -> Result<(), String> {
    validate_args(args)?;
    let seed = args.seed.unwrap_or(1);
    let run_dir = out_dir(args).join(run_id("seed", seed));
    std::fs::create_dir_all(run_dir.join("bots")).map_err(|error| error.to_string())?;
    let catalog_path = catalog_path(args, &run_dir);
    println!("speed seed: {}", run_dir.display());
    println!("catalog: {}", catalog_path.display());
    clear_seed_markers(&catalog_path, &args.kind);
    if !bot_binary(args).is_file() {
        return Err(format!(
            "bot binary not found: {} (cargo build -p yappers-swarm)",
            bot_binary(args).display()
        ));
    }
    let (infra, env) = start_infra(args, &run_dir).await?;
    let result = if args.kind == "dm" {
        seed_dm(args, seed, &run_dir, &catalog_path, env).await
    } else {
        seed_space(args, seed, &run_dir, &catalog_path, env).await
    };
    infra.shutdown().await;
    result
}

async fn seed_space(
    args: &SpeedArgs,
    seed: u64,
    run_dir: &Path,
    catalog_path: &Path,
    env: Vec<(String, String)>,
) -> Result<(), String> {
    let names = device_names(args.seeders);
    let fleet = start_bots(args, run_dir, &names, env).await?;
    let accounts = create_seed_accounts(&fleet, &names).await?;
    let owner = &accounts[0];

    let created = call(
        &fleet,
        &slot(&fleet, &names[0])?,
        "create_space",
        json!({
            "name": "Speed probe",
            "historyPolicy": "all_retained",
            "joinPolicy": "open",
        }),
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
        .or_else(|| {
            created["channels"]
                .as_array()
                .and_then(|channels| channels.first())
        })
        .and_then(|channel| channel["channelId"].as_str())
        .ok_or("the Space has no text channel")?
        .to_owned();
    wait_space(&fleet, &names[0], &space, Duration::from_secs(60)).await?;

    let link = call(
        &fleet,
        &slot(&fleet, &names[0])?,
        "join_link",
        json!({ "spaceId": space, "maxUses": u32::from(args.seeders) + 2 }),
        60,
    )
    .await?;
    let invite_link = link["linkText"]
        .as_str()
        .ok_or("join_link answered no linkText")?
        .to_owned();

    for (index, name) in names.iter().enumerate().skip(1) {
        call(
            &fleet,
            &slot(&fleet, name)?,
            "redeem_join_link",
            json!({
                "linkText": invite_link,
                "joinHistory": "all",
                "displayName": format!("speed-seed-{}", index + 1),
            }),
            180,
        )
        .await?;
        wait_space(&fleet, name, &space, Duration::from_secs(180)).await?;
        println!("speed seed: {} joined the Space", name);
    }

    let mut messages = Vec::new();
    for run in 0..u32::from(args.runs) {
        let file_name = format!("speed-{seed}-{run}.bin");
        let nonce = crate::nonce::item_nonce(seed, &format!("speed-space-{run}"));
        let file_seed = seed.wrapping_add(u64::from(run) + 1);
        let sent = call(
            &fleet,
            &slot(&fleet, &names[0])?,
            "send_space_files",
            json!({
                "spaceId": space,
                "channelId": channel,
                "text": format!("speed probe {run} [n:{nonce}]"),
                "files": [{
                    "name": file_name,
                    "size": args.file_bytes,
                    "seed": file_seed,
                }],
            }),
            600,
        )
        .await?;
        let file = sent["files"]
            .as_array()
            .and_then(|files| files.first())
            .ok_or("send_space_files answered no file")?;
        let sha256 = file["sha256"]
            .as_str()
            .ok_or("send_space_files answered no sha256")?
            .to_owned();
        let plaintext_bytes = file["size"].as_u64().unwrap_or(args.file_bytes);
        println!(
            "speed seed: posted run {run} ({:.1} MiB)",
            plaintext_bytes as f64 / MIB as f64
        );

        for name in names.iter().skip(1) {
            let fetched = call(
                &fleet,
                &slot(&fleet, name)?,
                "fetch_verify",
                json!({
                    "items": [{
                        "key": format!("speed-{run}"),
                        "kind": "space",
                        "spaceId": space,
                        "channelId": channel,
                        "nonce": nonce,
                        "fileName": file_name,
                        "messageWaitMs": 180_000,
                        "timeoutMs": 600_000,
                    }],
                }),
                600,
            )
            .await?;
            let result = fetched["results"]
                .as_array()
                .and_then(|results| results.first())
                .ok_or("fetch_verify answered no result")?;
            if result["ok"] != true || result["sha256"].as_str() != Some(sha256.as_str()) {
                return Err(format!("{name} did not hold run {run} correctly: {result}"));
            }
            println!("speed seed: {name} holds run {run}");
        }
        messages.push(CatalogMessage {
            nonce,
            file_name,
            plaintext_bytes,
            sha256,
        });
    }

    let catalog = Catalog {
        version: CATALOG_VERSION,
        kind: "space".to_owned(),
        seed,
        file_bytes: args.file_bytes,
        runs: u32::from(args.runs),
        seeders: u32::from(args.seeders),
        network: network_mode(args),
        relay_only: args.force_relay,
        created_at_ms: crate::now_ms(),
        space_id: Some(space),
        channel_id: Some(channel),
        invite_link: Some(invite_link),
        seeder_account_id: Some(owner.account_id.clone()),
        seeder_account_ids: accounts
            .iter()
            .map(|account| account.account_id.clone())
            .collect(),
        messages,
    };
    write_json_atomic(catalog_path, &catalog)?;
    write_json_atomic(&run_dir.join("seed.json"), &catalog)?;
    println!(
        "speed seed: ready, {} files held by {} seeders; {}",
        catalog.runs,
        catalog.seeders,
        if args.serve_seconds == 0 {
            "Ctrl+C to stop".to_owned()
        } else {
            format!("serving for {} s", args.serve_seconds)
        }
    );
    serve(args, catalog_path).await
}

async fn seed_dm(
    args: &SpeedArgs,
    seed: u64,
    run_dir: &Path,
    catalog_path: &Path,
    env: Vec<(String, String)>,
) -> Result<(), String> {
    let names = device_names(1);
    let fleet = start_bots(args, run_dir, &names, env).await?;
    let accounts = create_seed_accounts(&fleet, &names).await?;
    let owner = &accounts[0];
    let initial = Catalog {
        version: CATALOG_VERSION,
        kind: "dm".to_owned(),
        seed,
        file_bytes: args.file_bytes,
        runs: u32::from(args.runs),
        seeders: 1,
        network: network_mode(args),
        relay_only: args.force_relay,
        created_at_ms: crate::now_ms(),
        space_id: None,
        channel_id: None,
        invite_link: None,
        seeder_account_id: Some(owner.account_id.clone()),
        seeder_account_ids: vec![owner.account_id.clone()],
        messages: Vec::new(),
    };
    write_json_atomic(catalog_path, &initial)?;

    let handshake_path = fetch_handshake_path(catalog_path);
    println!(
        "speed seed: waiting for the fetcher's handshake at {}",
        handshake_path.display()
    );
    let handshake: FetchHandshake = poll(Duration::from_secs(600), || async {
        match std::fs::read_to_string(&handshake_path) {
            Ok(text) => serde_json::from_str(&text)
                .map(Some)
                .map_err(|error| format!("handshake: {error}")),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(error) => Err(format!("handshake: {error}")),
        }
    })
    .await?;
    println!("speed seed: friend invite for {}", handshake.account_id);
    call(
        &fleet,
        &slot(&fleet, &names[0])?,
        "request_friend",
        json!({
            "kind": "invite",
            "code": handshake.invite,
            "displayName": "speed-seed",
        }),
        120,
    )
    .await?;
    let peer = handshake.account_id;
    let name = names[0].clone();
    poll(Duration::from_secs(180), || async {
        let contacts = call(&fleet, &slot(&fleet, &name)?, "contacts", json!({}), 30).await?;
        let accepted = contacts["contacts"]
            .as_array()
            .into_iter()
            .flatten()
            .any(|contact| {
                contact["accountId"].as_str() == Some(peer.as_str())
                    && contact["state"].as_str() == Some("accepted")
            });
        Ok(accepted.then_some(()))
    })
    .await?;

    let mut messages = Vec::new();
    for run in 0..u32::from(args.runs) {
        let file_name = format!("speed-{seed}-dm-{run}.bin");
        let nonce = crate::nonce::item_nonce(seed, &format!("speed-dm-{run}"));
        let file_seed = seed.wrapping_add(u64::from(run) + 1);
        let sent = call(
            &fleet,
            &slot(&fleet, &names[0])?,
            "send_dm_files",
            json!({
                "peer": peer,
                "text": format!("speed probe DM {run} [n:{nonce}]"),
                "files": [{
                    "name": file_name,
                    "size": args.file_bytes,
                    "seed": file_seed,
                }],
            }),
            600,
        )
        .await?;
        let file = sent["files"]
            .as_array()
            .and_then(|files| files.first())
            .ok_or("send_dm_files answered no file")?;
        messages.push(CatalogMessage {
            nonce,
            file_name,
            plaintext_bytes: file["size"].as_u64().unwrap_or(args.file_bytes),
            sha256: file["sha256"]
                .as_str()
                .ok_or("send_dm_files answered no sha256")?
                .to_owned(),
        });
        println!("speed seed: sent DM run {run}");
    }

    let catalog = Catalog {
        messages,
        ..initial
    };
    write_json_atomic(catalog_path, &catalog)?;
    write_json_atomic(&run_dir.join("seed.json"), &catalog)?;
    println!(
        "speed seed: ready, {} DM files sent; {}",
        catalog.runs,
        if args.serve_seconds == 0 {
            "Ctrl+C to stop".to_owned()
        } else {
            format!("serving for {} s", args.serve_seconds)
        }
    );
    serve(args, catalog_path).await
}

async fn serve(args: &SpeedArgs, catalog: &Path) -> Result<(), String> {
    let done = done_path(catalog);
    let mut tick = tokio::time::interval(Duration::from_secs(1));
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    let deadline = (args.serve_seconds > 0)
        .then(|| tokio::time::Instant::now() + Duration::from_secs(args.serve_seconds));
    loop {
        tokio::select! {
            _ = tick.tick() => {
                if done.exists() {
                    println!("speed seed: the fetcher wrote {}", done.display());
                    return Ok(());
                }
                if deadline.is_some_and(|deadline| tokio::time::Instant::now() >= deadline) {
                    return Ok(());
                }
            }
            result = tokio::signal::ctrl_c() => {
                return result.map_err(|error| error.to_string());
            }
        }
    }
}

fn device_names(seeders: u8) -> Vec<String> {
    (1..=seeders)
        .map(|index| format!("speed-seed-{index}"))
        .collect()
}

struct Account {
    account_id: String,
}

async fn create_seed_accounts(fleet: &Fleet, names: &[String]) -> Result<Vec<Account>, String> {
    let mut accounts = Vec::new();
    for (index, name) in names.iter().enumerate() {
        let info = create_account(fleet, name, &format!("speed-seed-{}", index + 1)).await?;
        accounts.push(Account {
            account_id: info["accountId"]
                .as_str()
                .ok_or_else(|| format!("{name} has no accountId"))?
                .to_owned(),
        });
        println!("speed seed: {name} ready");
    }
    Ok(accounts)
}

async fn fetch(args: &SpeedArgs) -> Result<ExitCode, String> {
    validate_args(args)?;
    let Some(catalog_path) = args.catalog.clone() else {
        return Err("--catalog is required for --role fetch".to_owned());
    };
    let catalog = read_catalog(&catalog_path)?;
    if catalog.kind != args.kind {
        return Err(format!(
            "catalog is for `{}` but --kind is `{}`",
            catalog.kind, args.kind
        ));
    }
    if catalog.runs < u32::from(args.runs) {
        return Err(format!(
            "catalog holds {} messages, --runs asks for {}",
            catalog.runs, args.runs
        ));
    }
    fetch_settings_match(&catalog, &network_mode(args), args.force_relay)?;
    let seed = args.seed.unwrap_or(catalog.seed);
    let run_dir = out_dir(args).join(run_id("fetch", seed));
    std::fs::create_dir_all(run_dir.join("bots")).map_err(|error| error.to_string())?;
    println!("speed fetch: {}", run_dir.display());
    if !bot_binary(args).is_file() {
        return Err(format!(
            "bot binary not found: {} (cargo build -p yappers-swarm)",
            bot_binary(args).display()
        ));
    }
    let (infra, env) = start_infra(args, &run_dir).await?;
    let result = if catalog.kind == "dm" {
        fetch_dm(args, &catalog, &catalog_path, &run_dir, env).await
    } else {
        fetch_space(args, &catalog, &run_dir, env).await
    };
    infra.shutdown().await;
    if result.is_ok() {
        let _ = std::fs::write(
            done_path(&catalog_path),
            format!("finished {} at {}\n", run_dir.display(), crate::now_ms()),
        );
    }
    result
}

async fn fetch_space(
    args: &SpeedArgs,
    catalog: &Catalog,
    run_dir: &Path,
    env: Vec<(String, String)>,
) -> Result<ExitCode, String> {
    let names = vec!["speed-fetch".to_owned()];
    let fleet = start_bots(args, run_dir, &names, env).await?;
    let info = create_account(&fleet, &names[0], "speed-fetch").await?;
    println!(
        "speed fetch: account {}",
        info["accountId"].as_str().unwrap_or("?")
    );
    let space = catalog
        .space_id
        .as_deref()
        .ok_or("catalog has no spaceId")?;
    let channel = catalog
        .channel_id
        .as_deref()
        .ok_or("catalog has no channelId")?;
    let invite = catalog
        .invite_link
        .as_deref()
        .ok_or("catalog has no inviteLink")?;
    call(
        &fleet,
        &slot(&fleet, &names[0])?,
        "redeem_join_link",
        json!({
            "linkText": invite,
            "joinHistory": "all",
            "displayName": "speed-fetch",
        }),
        300,
    )
    .await?;
    wait_space(&fleet, &names[0], space, Duration::from_secs(300)).await?;
    println!("speed fetch: joined the Space");
    // Warm-up: ask for a live session with every seeder before the clock
    // starts, so the swarm sees all holders, not only the one whose session
    // happened to come up first.
    for account in &catalog.seeder_account_ids {
        let _ = poll(Duration::from_secs(60), || async {
            let connected = call(
                &fleet,
                &slot(&fleet, &names[0])?,
                "space_session",
                json!({ "spaceId": space, "peer": account }),
                60,
            )
            .await?;
            Ok((connected["connected"].as_bool() == Some(true)).then_some(()))
        })
        .await;
    }
    println!(
        "speed fetch: sessions with {} seeder(s)",
        catalog.seeder_account_ids.len()
    );

    let mut runs = Vec::new();
    for (index, message) in catalog
        .messages
        .iter()
        .take(usize::from(args.runs))
        .enumerate()
    {
        let run = u32::try_from(index).unwrap_or(u32::MAX) + 1;
        wait_space_message(
            &fleet,
            &names[0],
            space,
            channel,
            &message.nonce,
            Duration::from_secs(300),
        )
        .await?;
        let answer = call(
            &fleet,
            &slot(&fleet, &names[0])?,
            "speed_fetch",
            json!({
                "kind": "space",
                "spaceId": space,
                "channelId": channel,
                "nonce": message.nonce,
                "fileName": message.file_name,
                "expectedSha256": message.sha256,
                "timeoutMs": 600_000,
            }),
            700,
        )
        .await?;
        let measurement = RunMeasurement::from_space(run, &answer);
        println!("{}", measurement.line());
        runs.push(measurement);
    }
    write_fetch_report(catalog, run_dir, &runs, "space")
}

async fn fetch_dm(
    args: &SpeedArgs,
    catalog: &Catalog,
    catalog_path: &Path,
    run_dir: &Path,
    env: Vec<(String, String)>,
) -> Result<ExitCode, String> {
    let names = vec!["speed-fetch".to_owned()];
    let fleet = start_bots(args, run_dir, &names, env).await?;
    let info = create_account(&fleet, &names[0], "speed-fetch").await?;
    let account_id = info["accountId"]
        .as_str()
        .ok_or("the fetcher has no accountId")?
        .to_owned();
    let invite = call(
        &fleet,
        &slot(&fleet, &names[0])?,
        "friend_code",
        json!({ "kind": "invite" }),
        60,
    )
    .await?;
    let invite = invite["code"]
        .as_str()
        .ok_or("friend_code answered no code")?
        .to_owned();
    write_json_atomic(
        &fetch_handshake_path(catalog_path),
        &FetchHandshake {
            account_id: account_id.clone(),
            invite,
        },
    )?;
    let peer = catalog
        .seeder_account_id
        .as_deref()
        .ok_or("catalog has no seederAccountId")?;
    println!("speed fetch: waiting for {peer}'s friend request");
    poll(Duration::from_secs(300), || async {
        let contacts = call(&fleet, &slot(&fleet, &names[0])?, "contacts", json!({}), 30).await?;
        let pending = contacts["contacts"]
            .as_array()
            .into_iter()
            .flatten()
            .any(|contact| {
                contact["accountId"].as_str() == Some(peer)
                    && contact["state"].as_str() == Some("pending")
                    && contact["canAccept"].as_bool() == Some(true)
            });
        Ok(pending.then_some(()))
    })
    .await?;
    call(
        &fleet,
        &slot(&fleet, &names[0])?,
        "accept_friend",
        json!({ "peer": peer }),
        120,
    )
    .await?;
    println!("speed fetch: friends with the seeder");

    let catalog = poll(Duration::from_secs(600), || async {
        let current = match read_catalog(catalog_path) {
            Ok(current) => current,
            Err(_) => return Ok(None),
        };
        Ok((current.messages.len() >= usize::from(args.runs)).then_some(current))
    })
    .await?;

    let mut runs = Vec::new();
    for (index, message) in catalog
        .messages
        .iter()
        .take(usize::from(args.runs))
        .enumerate()
    {
        let run = u32::try_from(index).unwrap_or(u32::MAX) + 1;
        wait_dm(
            &fleet,
            &names[0],
            peer,
            &message.nonce,
            Duration::from_secs(300),
        )
        .await?;
        let answer = call(
            &fleet,
            &slot(&fleet, &names[0])?,
            "speed_fetch",
            json!({
                "kind": "dm",
                "peer": peer,
                "nonce": message.nonce,
                "fileName": message.file_name,
                "expectedSha256": message.sha256,
                "timeoutMs": 600_000,
            }),
            700,
        )
        .await?;
        let measurement = RunMeasurement::from_dm(run, &answer);
        println!("{}", measurement.line());
        runs.push(measurement);
    }
    write_fetch_report(&catalog, run_dir, &runs, "dm")
}

fn write_fetch_report(
    catalog: &Catalog,
    run_dir: &Path,
    runs: &[RunMeasurement],
    kind: &str,
) -> Result<ExitCode, String> {
    let mut throughputs: Vec<f64> = runs.iter().map(|run| run.mb_per_second).collect();
    let throughput_median = median(&mut throughputs);
    let mut walls: Vec<u64> = runs.iter().map(|run| run.fetch_ms).collect();
    let wall_median = median_u64(&mut walls);
    let mut ttfb: Vec<u64> = runs.iter().filter_map(|run| run.ttfb_ms).collect();
    let ttfb_median = median_u64(&mut ttfb);
    let peak_gets = runs.iter().map(|run| run.peak_gets).max().unwrap_or(0);
    let peak_window = runs
        .iter()
        .map(|run| run.peak_window_bytes)
        .max()
        .unwrap_or(0);
    let all_ok = !runs.is_empty() && runs.iter().all(|run| run.okay);

    let lines: Vec<String> = runs.iter().map(RunMeasurement::line).collect();
    let mut report = String::new();
    report.push_str(&format!("# Speed probe ({kind})\n\n"));
    report.push_str(&format!(
        "- file: {:.1} MiB, {} run(s), {} seeder(s)\n",
        catalog.file_bytes as f64 / MIB as f64,
        runs.len(),
        catalog.seeders
    ));
    report.push_str(&format!(
        "- network: {}, relay-only: {}\n",
        catalog.network, catalog.relay_only
    ));
    report.push_str(&format!(
        "- median: {:.1} MB/s ({:.0} Mbit/s), wall {}, TTFB {}\n",
        throughput_median.unwrap_or(0.0),
        throughput_median.unwrap_or(0.0) * 8.0,
        wall_median.map_or_else(
            || "?".to_owned(),
            |ms| format!("{:.3} s", ms as f64 / 1_000.0)
        ),
        ttfb_median.map_or_else(|| "?".to_owned(), |ms| format!("{ms} ms")),
    ));
    report.push_str(&format!(
        "- peak in flight: {peak_gets} GET(s), {:.2} MiB window\n\n",
        peak_window as f64 / MIB as f64
    ));
    for line in &lines {
        report.push_str("- ");
        report.push_str(line);
        report.push('\n');
    }
    report.push('\n');
    report.push_str(&format!(
        "Result: {}\n",
        if all_ok {
            "PASS"
        } else {
            "FAIL (a file did not verify)"
        }
    ));

    let mut runs_jsonl = String::new();
    for run in runs {
        runs_jsonl
            .push_str(&serde_json::to_string(run).map_err(|error| format!("runs.jsonl: {error}"))?);
        runs_jsonl.push('\n');
    }
    std::fs::write(run_dir.join("runs.jsonl"), runs_jsonl).map_err(|error| error.to_string())?;
    write_json_atomic(
        &run_dir.join("summary.json"),
        &json!({
            "kind": kind,
            "network": catalog.network,
            "relayOnly": catalog.relay_only,
            "fileBytes": catalog.file_bytes,
            "seeders": catalog.seeders,
            "medianMbPerSecond": throughput_median,
            "medianWallMs": wall_median,
            "medianTtfbMs": ttfb_median,
            "peakGets": peak_gets,
            "peakWindowBytes": peak_window,
            "pass": all_ok,
            "runs": runs,
        }),
    )?;
    std::fs::write(run_dir.join("report.md"), report).map_err(|error| error.to_string())?;
    println!();
    println!(
        "speed fetch: {} run(s), median {:.1} MB/s, peak {peak_gets} GET(s) in flight; {}",
        runs.len(),
        throughput_median.unwrap_or(0.0),
        if all_ok { "PASS" } else { "FAIL" }
    );
    println!("speed fetch: {}", run_dir.display());
    if all_ok {
        Ok(ExitCode::SUCCESS)
    } else {
        Ok(ExitCode::from(1))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn answer() -> Value {
        json!({
            "fetchMs": 2_000,
            "endToEndMs": 2_100,
            "ttfbMs": 25,
            "bytes": 16 * MIB,
            "sha256": "abc",
            "expectedSha256": "abc",
            "verified": true,
            "progress": { "samples": [{ "ms": 50, "bytes": 1024 }] },
            "transfer": {
                "holders": 2,
                "ranges": 5,
                "transport": "direct",
                "rttMs": 3,
                "meanRangeMs": 300,
                "retries": 1,
                "stalls": 0,
                "complete": true
            },
            "trace": [
                { "elapsedMs": 0, "gets": 1, "windowBytes": MIB },
                { "elapsedMs": 100, "gets": 4, "windowBytes": 4 * MIB },
                { "elapsedMs": 900, "gets": 2, "windowBytes": 2 * MIB }
            ]
        })
    }

    #[test]
    fn a_space_run_reports_its_rate_and_window() {
        let run = RunMeasurement::from_space(1, &answer());
        assert_eq!(run.holders, 2);
        assert_eq!(run.ranges, 5);
        assert_eq!(run.peak_gets, 4);
        assert_eq!(run.peak_window_bytes, 4 * MIB);
        assert_eq!(run.in_flight.len(), 3);
        assert!(run.okay);
        assert!((run.mb_per_second - megabytes_per_second(16 * MIB, 2_000)).abs() < 0.001);
        assert!((run.mbit_per_second - megabits_per_second(16 * MIB, 2_000)).abs() < 0.001);
        let line = run.line();
        assert!(line.contains("8.4 MB/s"), "{line}");
        assert!(line.contains("4 GETs"), "{line}");
        let json = serde_json::to_string(&run).unwrap();
        assert!(!json.contains('\n'), "one JSON line");
        assert!(json.contains("\"peakGets\":4"), "{json}");
    }

    #[test]
    fn a_dm_run_takes_its_path_from_the_dm_hook() {
        let run = RunMeasurement::from_dm(
            1,
            &json!({
                "fetchMs": 4_000,
                "endToEndMs": 4_050,
                "ttfbMs": 30,
                "bytes": 8 * MIB,
                "sha256": "def",
                "expectedSha256": "def",
                "verified": true,
                "progress": { "samples": [] },
                "dmPath": { "direct": false, "relayed": true, "rttMs": 60 }
            }),
        );
        assert_eq!(run.transport, "relay");
        assert_eq!(run.rtt_ms, Some(60));
        assert_eq!(run.holders, 1);
        assert!(run.okay);
        assert!((run.mb_per_second - megabytes_per_second(8 * MIB, 4_000)).abs() < 0.001);
        assert!(run.line().contains("relay"));
    }

    #[test]
    fn a_run_without_an_expected_sha_is_not_okay() {
        let mut answer = answer();
        answer["expectedSha256"] = Value::Null;
        let run = RunMeasurement::from_space(1, &answer);
        assert!(!run.okay, "an unverified hash fails closed");
    }

    #[test]
    fn a_dm_run_without_a_network_path_is_not_okay() {
        let run = RunMeasurement::from_dm(
            1,
            &json!({
                "fetchMs": 1,
                "endToEndMs": 1,
                "ttfbMs": null,
                "bytes": 8 * MIB,
                "sha256": "def",
                "expectedSha256": "def",
                "verified": true,
                "progress": { "samples": [] },
                "dmPath": null
            }),
        );
        assert_eq!(run.transport, "unknown");
        assert!(!run.okay, "a cached DM file has no network path");
    }

    #[test]
    fn the_median_is_the_middle_value() {
        assert_eq!(median(&mut []), None);
        assert_eq!(median(&mut [3.0]), Some(3.0));
        assert_eq!(median(&mut [3.0, 1.0, 2.0]), Some(2.0));
        assert_eq!(median(&mut [1.0, 2.0, 3.0, 4.0]), Some(2.5));
        assert_eq!(median_u64(&mut [3, 1, 2]), Some(2));
        assert_eq!(median_u64(&mut [1, 2, 3, 4]), Some(2));
    }

    #[test]
    fn the_fetch_settings_must_match_the_seed_catalog() {
        let catalog = Catalog {
            version: CATALOG_VERSION,
            kind: "space".to_owned(),
            seed: 7,
            file_bytes: 1024,
            runs: 1,
            seeders: 1,
            network: "public".to_owned(),
            relay_only: true,
            created_at_ms: 1,
            space_id: Some("space".to_owned()),
            channel_id: Some("channel".to_owned()),
            invite_link: Some("link".to_owned()),
            seeder_account_id: Some("account".to_owned()),
            seeder_account_ids: vec!["account".to_owned()],
            messages: Vec::new(),
        };
        assert_eq!(fetch_settings_match(&catalog, "public", true), Ok(()));
        assert!(fetch_settings_match(&catalog, "local_only", true).is_err());
        assert!(fetch_settings_match(&catalog, "public", false).is_err());
    }

    #[test]
    fn a_seed_start_clears_last_runs_done_and_dm_handshake() {
        let directory = tempfile::tempdir().unwrap();
        let catalog = directory.path().join("speed-catalog.json");
        std::fs::write(&catalog, b"catalog").unwrap();
        std::fs::write(done_path(&catalog), b"old done").unwrap();
        std::fs::write(fetch_handshake_path(&catalog), b"old fetch").unwrap();
        clear_seed_markers(&catalog, "dm");
        assert!(!done_path(&catalog).exists());
        assert!(!fetch_handshake_path(&catalog).exists());
        std::fs::write(done_path(&catalog), b"old done").unwrap();
        clear_seed_markers(&catalog, "space");
        assert!(!done_path(&catalog).exists());
    }

    #[test]
    fn a_catalog_round_trips() {
        let catalog = Catalog {
            version: CATALOG_VERSION,
            kind: "space".to_owned(),
            seed: 7,
            file_bytes: 1024,
            runs: 1,
            seeders: 2,
            network: "local_only".to_owned(),
            relay_only: false,
            created_at_ms: 1,
            space_id: Some("space".to_owned()),
            channel_id: Some("channel".to_owned()),
            invite_link: Some("link".to_owned()),
            seeder_account_id: Some("account".to_owned()),
            seeder_account_ids: vec!["account".to_owned()],
            messages: vec![CatalogMessage {
                nonce: "0123456789ab".to_owned(),
                file_name: "file.bin".to_owned(),
                plaintext_bytes: 1024,
                sha256: "hash".to_owned(),
            }],
        };
        let text = serde_json::to_string(&catalog).unwrap();
        let parsed: Catalog = serde_json::from_str(&text).unwrap();
        assert_eq!(parsed.messages.len(), 1);
        assert_eq!(parsed.messages[0].sha256, "hash");
        assert_eq!(parsed.seeders, 2);
    }
}
