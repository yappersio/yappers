//! The orchestrator: plans the seeded scenario, spawns one bot per device,
//! drives the plan ([`exec`]), waits for convergence, verifies every view
//! ([`verify`]) and writes `target/swarm/<run-id>/` with the report.

mod bloat;
mod busy;
mod chaos;
mod coverage;
mod cross_version;
mod exec;
mod faults;
mod history;
mod hosts;
mod infra_off;
mod intensive;
mod ledger;
mod life;
mod mirror;
mod moderation;
mod observer;
mod plan;
pub(crate) mod procs;
pub mod relay_route_role;
mod report;
mod resources;
mod spam;
pub mod speed;
mod verify;
mod voice;
mod voice_policy;

use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    process::ExitCode,
    sync::{Arc, Mutex, OnceLock},
    time::{Duration, Instant},
};

use clap::{Parser, Subcommand};
use serde_json::{Value, json};

use self::{
    exec::Exec,
    ledger::{EventLog, Ledger, SharedLedger},
    procs::{Fleet, LaunchConfig},
    resources::SharedResources,
    verify::{AttachmentResults, Finding, Verification},
};
use crate::{config::Config, now_ms, share_links::ShareLinks};

#[derive(Debug, Parser)]
#[command(
    name = "yappers-swarm",
    about = "Real-network bot swarm test for Yappers: spawns headless bots, drives a seeded scenario, verifies convergence"
)]
pub struct SwarmArgs {
    /// Serve one local mailbox pair until stdin closes, without starting bots.
    #[arg(long)]
    pub serve_local_mailbox: Option<PathBuf>,
    /// Test tool: stamp a stopped client's `hub.redb` as another build wrote it, then exit.
    #[arg(long, value_name = "HUB_REDB")]
    pub write_store_stamp: Option<PathBuf>,
    /// The schema version to write with `--write-store-stamp`.
    #[arg(long, requires = "write_store_stamp")]
    pub schema_version: Option<u64>,
    /// The minimum reader version to write with `--write-store-stamp`.
    #[arg(long, requires = "write_store_stamp")]
    pub min_reader: Option<u64>,
    /// Directed coverage ranks or probe names (`join-usable`, `polls`, `seeder`, `device-remove`,
    /// `multi-device`, `expressions`, `account-switch`, `ban-invites`, `soundboard`, `yapp-gate`,
    /// `safety-words`, `link-v5`, `clock-skew`, `mailbox-cross`, `download-lifecycle`,
    /// `relay-route`, `app-live`), after normal convergence (comma separated).
    #[arg(long, value_delimiter = ',', value_parser = coverage_rank)]
    pub coverage: Vec<u8>,
    /// The small preset: about 5 people on 8 processes, a few minutes.
    /// `--spam-smoke` and `--faults` start from it anyway; `--chaos` is a
    /// preset of its own, so the two exclude each other.
    #[arg(long, conflicts_with_all = ["chaos", "bloat", "bloat_quick", "mirror_smoke"])]
    pub smoke: bool,
    /// The mirror step alone: its six dedicated bots (a Space's owner, two
    /// uploaders, the mirror, a plain member, a newcomer) beside two people
    /// on two devices; about 10 to 15 minutes. A preset of its own.
    #[arg(
        long,
        conflicts_with_all = ["spam_smoke", "faults", "chaos", "bloat", "bloat_quick"]
    )]
    pub mirror_smoke: bool,
    /// The small preset with the spammer bots on (P-SPAM-DEFENSE-2): the
    /// smoke scenario, then the spam vectors in their own phase. One preset
    /// at a time: beside `--faults` or `--chaos` one of the two would be
    /// dropped without a word, so the combination is refused.
    #[arg(long, conflicts_with_all = ["faults", "chaos"])]
    pub spam_smoke: bool,
    /// The small preset with the fault schedule on (audit assurance item
    /// AS-2): freeze, kill mid-write, partition, long offline, duplicated
    /// and delayed sends, network change, full disk, half-written files,
    /// pairing and backup faults, each with its own verdict. Refused beside
    /// `--spam-smoke` or `--chaos`.
    #[arg(long, conflicts_with = "chaos")]
    pub faults: bool,
    /// The chaos preset: 12 people on 24 devices make seeded random
    /// decisions for 35 minutes while scheduled offline/online episodes
    /// take devices and accounts away; every returning device must catch
    /// up within a deadline.
    #[arg(long, conflicts_with_all = ["bloat", "bloat_quick"])]
    pub chaos: bool,
    /// The life preset (profile `life-default`): 40 people over 30 minutes
    /// make seeded social decisions -- friends through codes and links in
    /// chats, Space and group links shared in messages, blocks, moderation,
    /// polls, voice and device churn. `--smoke --life` is the five-minute
    /// 8-person local check.
    #[arg(
        long,
        conflicts_with_all = [
            "spam_smoke",
            "faults",
            "chaos",
            "bloat",
            "bloat_quick",
            "mirror_smoke",
            "cross_version",
            "infra_off"
        ]
    )]
    pub life: bool,
    /// The intensive run: the life loop, seeded DMs with files, the coverage
    /// ranks in rotation and the governance checkpoint Space for about two
    /// hours on the real network, while network waves (latency, jitter, loss,
    /// bandwidth caps, link flaps, relay and mailbox outages, network
    /// changes, clock skew) come and go; detectors for memory, disk,
    /// slowdown, hangs, loss, corruption and recovery. `--duration 10m` is
    /// the quick check.
    #[arg(
        long,
        conflicts_with_all = [
            "smoke",
            "life",
            "spam_smoke",
            "faults",
            "chaos",
            "bloat",
            "bloat_quick",
            "mirror_smoke",
            "cross_version",
            "infra_off"
        ]
    )]
    pub intensive: bool,
    /// The busy Space: one or two crowded Spaces of 25-40 people with
    /// personalities -- conversation bursts, replies, mentions, reaction
    /// storms, threads, polls, stickers, link previews, files, a Yapp,
    /// channels made and renamed, moderation, newcomers through the link, a
    /// voice lounge of several channels people hop between and talk in turns,
    /// synthetic streams to watch, DMs, groups and calls -- while a census
    /// compares what members show. Alone, or beside `--intensive`'s waves;
    /// `--duration 10m` is the smoke.
    #[arg(
        long,
        conflicts_with_all = [
            "smoke",
            "life",
            "spam_smoke",
            "faults",
            "chaos",
            "bloat",
            "bloat_quick",
            "mirror_smoke",
            "cross_version",
            "infra_off"
        ]
    )]
    pub busy: bool,
    /// The intensive or busy run's activity window: `2h`, `90m`, `600s` or
    /// seconds (default 2h). Under 30 minutes it takes the smoke profile.
    #[arg(long, value_parser = parse_duration)]
    pub duration: Option<u64>,
    /// The bloat preset: one Space with 10 channels grows for an hour under
    /// heavy realistic use (about 5 msg/s, 30% with files up to 50 MB, each
    /// fetched by one or two members, DMs, churn, flaky links) while the
    /// owner bans a member every minute and a fresh account joins in its
    /// place; the report shows every device's Space state and disk use.
    #[arg(long, conflicts_with_all = ["spam_smoke", "faults", "bloat_quick"])]
    pub bloat: bool,
    /// The bloat scenario's own check: 5 minutes, 6 members, small files,
    /// four bans, one of each fault; well under a gigabyte.
    #[arg(long, conflicts_with_all = ["spam_smoke", "faults"])]
    pub bloat_quick: bool,
    /// The bloat profile: `heavy` (5 msg/s, the default), `light` (1 msg/s)
    /// or `quiet` (light's load per member on 8 members, 3 channels, 20
    /// minutes: one PC runs it without starving the bots of CPU).
    #[arg(long, value_parser = ["heavy", "light", "quiet"])]
    pub profile: Option<String>,
    /// Bloat: channel messages per second over the Space.
    #[arg(long)]
    pub rate: Option<f64>,
    /// Bloat: the activity window in minutes.
    #[arg(long)]
    pub duration_min: Option<u64>,
    /// Bloat: member accounts besides the owner.
    #[arg(long)]
    pub members: Option<u32>,
    /// Bloat: text channels.
    #[arg(long)]
    pub channels: Option<u32>,
    /// Bloat: seconds between bans (0: none).
    #[arg(long)]
    pub ban_every_s: Option<u64>,
    /// Bloat: share of the files drawn 20-50 MB.
    #[arg(long)]
    pub large_share: Option<f64>,
    /// Bloat: the run directory's disk budget in GB.
    #[arg(long)]
    pub disk_budget_gb: Option<f64>,
    /// Bloat: the Space's history policy.
    #[arg(long, value_parser = ["all_retained", "from_grant"])]
    pub history: Option<String>,
    /// Bloat: delete the blob stores' data files after the last measurement.
    #[arg(long)]
    pub prune_blobs: bool,
    /// Bloat: any other field of the bloat configuration, as `field=value`
    /// (a JSON value, else a plain string), e.g. `--bloat-set flaky_share=0.3`.
    #[arg(long = "bloat-set", value_name = "FIELD=VALUE")]
    pub bloat_set: Vec<String>,
    /// A JSON file merged over the preset (see docs/operations/bot-swarm.md).
    #[arg(long)]
    pub config: Option<PathBuf>,
    /// The hosts file: a JSON array of local and ssh hosts
    /// (`{ name, kind, ssh, exe, data_root, env, weight }`). Without it every
    /// bot runs on this machine.
    #[arg(long)]
    pub hosts: Option<PathBuf>,
    /// The bot build commit every host must report; defaults to
    /// HUB_SWARM_BUILD_COMMIT compiled into this orchestrator.
    #[arg(long)]
    pub build_commit: Option<String>,
    /// Overrides the configuration's seed.
    #[arg(long)]
    pub seed: Option<u64>,
    /// Overrides `network.mailbox`: `production`, `local` or `file:<path>`.
    #[arg(long)]
    pub mailbox: Option<String>,
    /// Overrides `network.mode`: `public` or `local_only`.
    #[arg(long)]
    pub network: Option<String>,
    /// Overrides `network.path_mode`: `default`, `relay` or `direct`.
    #[arg(long)]
    pub path_mode: Option<String>,
    /// Overrides `space_relay`: the public relay the `relay_route` probe pins.
    #[arg(long)]
    pub space_relay: Option<String>,
    /// Overrides `network.pkarr`: `local` (the run's own pkarr relay, the
    /// default) or `public` (the operator's).
    #[arg(long, value_parser = ["local", "public"])]
    pub pkarr: Option<String>,
    /// After setup (and whenever life mode creates a Space), the Space's
    /// owner bot makes a reusable join link that needs no approval and
    /// appends `{"space","link","owner","atS"}` to this JSON-lines file; also
    /// printed as `SHARE-LINK <space> <link>`. Opens each Space's join policy
    /// so the link works.
    #[arg(long, value_name = "PATH")]
    pub share_links: Option<PathBuf>,
    /// Prepares an account for the operator to open in the real desktop app:
    /// this folder becomes a desktop accounts root (`HUB_DATA_DIR`) whose one
    /// account, "Owner (watching)", befriends the owner-hook bots and joins
    /// every Space with its whole history, then its bot quits for good and the
    /// run prints `OBSERVER-READY <path>`. The folder must be empty or new;
    /// the bot runs on this machine with the OS keystore, as the app does.
    #[arg(long, value_name = "PATH")]
    pub observer_dir: Option<PathBuf>,
    /// Makes three random bots send a friend request to this code at setup,
    /// so the operator can accept them in the app and DM the swarm.
    #[arg(long, value_name = "CODE")]
    pub friend_code: Option<String>,
    /// Where run directories go; defaults to `target/swarm` beside the binary.
    #[arg(long)]
    pub out: Option<PathBuf>,
    /// The bot binary; defaults to `yappers-bot` beside this one.
    #[arg(long)]
    pub bot_exe: Option<PathBuf>,
    /// A JSON file giving per-device bot binaries (cross-version runs):
    /// `{"default": "path", "devices": {"xv-a-old-d1": "path"}}`. A device
    /// not named there runs `--bot-exe`.
    #[arg(long)]
    pub bot_exe_map: Option<PathBuf>,
    /// The cross-version suite: `a` (friends and DMs both directions), `b`
    /// (Space join, governance and message sync), `c` (device pairing and
    /// removal), or `all`. Uses `--mailbox local --network public` like any
    /// run; pair it with `--bot-exe-map` to put different builds on the two
    /// sides.
    #[arg(
        long,
        value_parser = ["a", "b", "c", "all"],
        conflicts_with_all = [
            "smoke",
            "spam_smoke",
            "faults",
            "chaos",
            "mirror_smoke",
            "bloat",
            "bloat_quick",
            "infra_off",
            "plan_only",
            "coverage",
            "compare_scaling"
        ]
    )]
    pub cross_version: Option<String>,
    /// Writes the configuration and the plan, then stops.
    #[arg(long)]
    pub plan_only: bool,
    /// Prints how the product's CPU per message and per receiving device
    /// changed per member between two bloat runs' `report.json` (the one
    /// with fewer members first), then stops.
    #[arg(long, num_args = 2, value_names = ["BEFORE", "AFTER"])]
    pub compare_scaling: Vec<PathBuf>,
    /// The infra-off gate (Wave R4, a v1 release gate): our relay, pkarr server and
    /// mailbox go away, and a DM, a Space message, a friend by short code, a join by link
    /// and a pairing must still work. Runs on its own, without the seeded scenario.
    #[arg(
        long,
        conflicts_with_all = ["smoke", "spam_smoke", "faults", "chaos", "mirror_smoke", "plan_only"]
    )]
    pub infra_off: bool,
    /// The file download speed probe (`speed --role seed|fetch ...`).
    #[command(subcommand)]
    pub command: Option<SwarmCommand>,
}

/// The orchestrator's subcommands.
#[derive(Clone, Debug, Subcommand)]
pub enum SwarmCommand {
    /// Measure one file's download from one to four seeders over a real network.
    Speed(speed::SpeedArgs),
    /// Prove one Space's real relay route across two machines.
    RelayRoute(relay_route_role::RoleArgs),
}

static START: OnceLock<Instant> = OnceLock::new();

/// Time since the orchestrator started, for progress lines.
#[must_use]
pub fn clock() -> String {
    let elapsed = START.get_or_init(Instant::now).elapsed().as_secs();
    format!(
        "{:02}:{:02}:{:02}",
        elapsed / 3_600,
        (elapsed / 60) % 60,
        elapsed % 60
    )
}

/// The orchestrator binary's entry point.
#[must_use]
pub fn main_entry() -> ExitCode {
    let _ = START.set(Instant::now());
    let args = SwarmArgs::parse();
    if let Some(path) = args.write_store_stamp.as_deref() {
        let password = std::env::var(crate::store_stamp::DATA_KEY_PASSWORD_ENV)
            .ok()
            .map(hub_crypto::VaultPassword::new);
        return match crate::store_stamp::write(
            path,
            args.schema_version,
            args.min_reader,
            password.as_ref(),
        ) {
            Ok(()) => ExitCode::SUCCESS,
            Err(error) => {
                eprintln!("write-store-stamp: {error}");
                ExitCode::from(2)
            }
        };
    }
    let mut builder = tokio::runtime::Builder::new_multi_thread();
    if args.serve_local_mailbox.is_some() {
        builder.worker_threads(2);
    }
    let runtime = match builder.enable_all().build() {
        Ok(runtime) => runtime,
        Err(error) => {
            eprintln!("yappers-swarm: runtime: {error}");
            return ExitCode::from(2);
        }
    };
    let code = if let Some(directory) = args.serve_local_mailbox {
        match runtime.block_on(crate::mailbox::serve(&directory)) {
            Ok(()) => ExitCode::SUCCESS,
            Err(error) => {
                eprintln!("local mailbox: {error}");
                ExitCode::from(2)
            }
        }
    } else {
        // The run's future, every phase and probe nested in it, outgrows the
        // main thread's 1 MiB stack in a debug build on Windows; it runs on a
        // thread with room, as the bot workers do.
        let (code, back) = match std::thread::Builder::new()
            .name("swarm-run".to_owned())
            .stack_size(64 * 1024 * 1024)
            .spawn(move || (runtime.block_on(run(args)), runtime))
            .map(std::thread::JoinHandle::join)
        {
            Ok(Ok(done)) => done,
            Ok(Err(_)) => return ExitCode::from(101),
            Err(error) => {
                eprintln!("yappers-swarm: run thread: {error}");
                return ExitCode::from(2);
            }
        };
        back.shutdown_timeout(Duration::from_secs(5));
        return code;
    };
    runtime.shutdown_timeout(Duration::from_secs(5));
    code
}

/// UTC `YYYYMMDD-HHMMSS` of `ms`.
fn stamp(ms: u64) -> String {
    let secs = ms / 1_000;
    let days = i64::try_from(secs / 86_400).unwrap_or(0);
    let rem = secs % 86_400;
    // Howard Hinnant's civil_from_days.
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    format!(
        "{year:04}{month:02}{day:02}-{:02}{:02}{:02}",
        rem / 3_600,
        (rem / 60) % 60,
        rem % 60
    )
}

/// What a bot built with `mem-profile` (the same build as this binary) needs
/// in its environment: no error backtraces (`RUST_LIB_BACKTRACE=0`), whose
/// capture holds std's backtrace lock while it allocates and so could hang
/// on the heap profiler's own capture. Panics still print theirs
/// (`RUST_BACKTRACE`).
fn profiled_bot_env() -> Option<(String, String)> {
    cfg!(feature = "mem-profile").then(|| ("RUST_LIB_BACKTRACE".to_owned(), "0".to_owned()))
}

fn exe_dir() -> PathBuf {
    std::env::current_exe()
        .ok()
        .and_then(|exe| exe.parent().map(Path::to_path_buf))
        .unwrap_or_else(|| PathBuf::from("."))
}

fn write_json(path: &Path, value: &impl serde::Serialize) {
    match serde_json::to_vec_pretty(value) {
        Ok(bytes) => {
            if let Err(error) = std::fs::write(path, bytes) {
                eprintln!("yappers-swarm: {}: {error}", path.display());
            }
        }
        Err(error) => eprintln!("yappers-swarm: {}: {error}", path.display()),
    }
}

/// What the run keeps for the report, also on Ctrl+C.
struct Run {
    push: Option<crate::push::RecordingGateway>,
    config: Config,
    plan: plan::Plan,
    run_id: String,
    run_dir: PathBuf,
    ledger: SharedLedger,
    resources: SharedResources,
    fleet: Arc<Fleet>,
    log: EventLog,
    hosts: hosts::Hosts,
    hosts_report: Mutex<hosts::HostsReport>,
    expected_commit: Option<String>,
    outcome: Mutex<Outcome>,
    /// The spammer bots, when `spam.enabled`.
    spam: Option<Arc<spam::Spam>>,
    /// The fault schedule, when `faults.enabled`.
    faults: Option<Arc<faults::Faults>>,
    /// The chaos episodes, when `chaos.enabled`.
    chaos: Option<Arc<chaos::Chaos>>,
    /// The moderation step, when the plan has one (`moderation.enabled`).
    moderation: Option<Arc<moderation::Moderation>>,
    /// The bloat scenario, when `bloat.enabled`.
    bloat: Option<Arc<bloat::Bloat>>,
    /// The mirror step, when `mirror.enabled`.
    mirror: Option<Arc<mirror::Mirror>>,
    /// The life loop, when `life.enabled`.
    life: Option<Arc<life::Life>>,
    /// The intensive step, when `intensive.enabled`.
    intensive: Option<Arc<intensive::Intensive>>,
    /// The busy Space, when `busy.enabled`.
    busy: Option<Arc<busy::Busy>>,
    /// The operator's account (`--observer-dir`) and what its setup did.
    observer: Option<Arc<observer::Observer>>,
    observer_result: Mutex<Option<Value>>,
}

/// A cross-version run's per-device bot binaries (`--bot-exe-map`).
#[derive(Debug, Default, serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct BotExeMap {
    #[serde(default)]
    default: Option<PathBuf>,
    #[serde(default)]
    devices: BTreeMap<String, PathBuf>,
}

fn parse_bot_exe_map(text: &str) -> Result<BotExeMap, String> {
    serde_json::from_str(text).map_err(|error| format!("invalid bot binary map: {error}"))
}

/// Reads the map; a relative path in it is relative to the map's directory.
fn load_bot_exe_map(path: &Path) -> Result<BotExeMap, String> {
    let text =
        std::fs::read_to_string(path).map_err(|error| format!("{}: {error}", path.display()))?;
    let mut map = parse_bot_exe_map(&text)?;
    let directory = path.parent().unwrap_or_else(|| Path::new("."));
    let resolve = |value: &mut PathBuf| {
        if value.is_relative() {
            *value = directory.join(&*value);
        }
    };
    if let Some(default) = &mut map.default {
        resolve(default);
    }
    for binary in map.devices.values_mut() {
        resolve(binary);
    }
    Ok(map)
}

fn require_bot_binary(path: &Path, label: &str) -> Result<(), String> {
    if path.is_file() {
        Ok(())
    } else {
        Err(format!(
            "bot binary for {label} not found: {}",
            path.display()
        ))
    }
}

#[derive(Default)]
struct Outcome {
    verification: Verification,
    converged_after_ms: Option<u64>,
    rounds: u32,
    extra: Vec<Finding>,
}

/// The coverage probes that also answer to a name; every probe stays reachable by number.
const NAMED_COVERAGE_RANKS: [(&str, u8); 56] = [
    ("join-usable", 39),
    ("polls", 40),
    ("seeder", 41),
    ("webxdc-lane", 42),
    ("app-room", 43),
    ("device-remove", 44),
    ("multi-device", 45),
    ("expressions", 46),
    ("account-switch", 47),
    ("ban-invites", 48),
    ("soundboard", 49),
    ("yapp-gate", 50),
    ("safety-words", 51),
    ("link-v5", 52),
    ("clock-skew", 53),
    ("mailbox-cross", 54),
    ("download-lifecycle", 55),
    ("relay-route", 56),
    ("app-live", 58),
    ("app-mirror", 59),
    ("app-room-window", 60),
    ("app-durability", 61),
    ("threads", 64),
    ("sticker-packs", 62),
    ("moderation-pack", 63),
    ("space-flood", 65),
    ("yappers-server", 66),
    ("dm-poke", 67),
    ("remote-control", 68),
    ("yappers-server-samples", 69),
    ("mailbox-change", 70),
    ("lifetime-stress", 71),
    ("clock-skew-grid", 72),
    ("spam-stress", 73),
    ("onboarding", 74),
    ("bot-crons", 75),
    ("covers", 76),
    ("bots-e2e", 77),
    ("link-previews", 78),
    ("space-codes", 79),
    ("space-avatar", 80),
    ("my-yapps", 81),
    ("space-admin", 82),
    ("search", 83),
    ("storage", 84),
    ("group-admin", 85),
    ("forward", 86),
    ("sticker-sources", 87),
    ("dm-reaction-sets", 88),
    ("creation-flood", 89),
    ("voice-reports", 90),
    ("bots-ai", 91),
    ("yapp-crowd", 92),
    ("cross-restore", 93),
    ("bots-mcp-local", 94),
    ("personal-sounds", 95),
];

/// `2h`, `90m`, `600s` or plain seconds.
fn parse_duration(value: &str) -> Result<u64, String> {
    let value = value.trim();
    let (number, unit) = match value.char_indices().find(|(_, c)| !c.is_ascii_digit()) {
        Some((index, _)) => value.split_at(index),
        None => (value, "s"),
    };
    let number: u64 = number
        .parse()
        .map_err(|_| format!("invalid duration `{value}` (e.g. 2h, 90m, 600s)"))?;
    let seconds = match unit {
        "s" => number,
        "m" => number * 60,
        "h" => number * 3_600,
        _ => return Err(format!("invalid duration unit in `{value}` (h, m or s)")),
    };
    if seconds < 300 {
        return Err("the intensive window needs at least 5 minutes".to_owned());
    }
    Ok(seconds)
}

fn coverage_rank(value: &str) -> Result<u8, String> {
    if let Some((_, rank)) = NAMED_COVERAGE_RANKS.iter().find(|(name, _)| *name == value) {
        return Ok(*rank);
    }
    value
        .parse()
        .map_err(|_| format!("unknown coverage rank {value}"))
}

/// Scenario steps that read local stores or live local logs and therefore
/// cannot run on a real remote host. Life mode is not one of them.
fn remote_unsupported(args: &SwarmArgs, config: &Config) -> Option<&'static str> {
    if args.cross_version.is_some() {
        Some("the cross-version suite")
    } else if args.infra_off {
        Some("the infra-off gate")
    } else if config.bloat.enabled {
        Some("the bloat scenario")
    } else if config
        .coverage
        .iter()
        .any(|rank| !coverage::REMOTE_SAFE.contains(rank))
    {
        Some("a coverage probe outside the devices across machines suite")
    } else if config.mirror.enabled {
        Some("the mirror step (set \"mirror\": {\"enabled\": false})")
    } else {
        None
    }
}

/// The relay-route probe (rank 56) needs public relays: loopback has none. The yappers-server
/// probe (rank 66) runs a bot account over the headless runtime, which reaches only the product
/// network.
fn relay_route_network_ok(config: &Config) -> Result<(), String> {
    if config.coverage.contains(&56) && config.local_only() {
        return Err("coverage rank 56 (relay-route) requires --network public".to_owned());
    }
    if config.coverage.contains(&66) && config.local_only() {
        return Err("coverage rank 66 (yappers-server) requires --network public".to_owned());
    }
    for (rank, name) in [(91, "bots-ai"), (92, "yapp-crowd"), (94, "bots-mcp-local")] {
        if config.coverage.contains(&rank) && config.local_only() {
            return Err(format!(
                "coverage rank {rank} ({name}) requires --network public"
            ));
        }
    }
    if config.coverage.contains(&69) && config.local_only() {
        return Err(
            "coverage rank 69 (yappers-server-samples) requires --network public".to_owned(),
        );
    }
    if config.coverage.contains(&77) && config.local_only() {
        return Err("coverage rank 77 (bots-e2e) requires --network public".to_owned());
    }
    Ok(())
}

/// Whether this plan's coverage ranks may run. The accepted ranks are the probes
/// `run_rank` implements, so the parser and the dispatch cannot disagree.
fn validate_coverage(config: &Config, infra_off: bool) -> Result<(), String> {
    let unsupported = config
        .coverage
        .iter()
        .filter(|rank| !coverage::implements(**rank) && **rank != 14)
        .map(u8::to_string)
        .collect::<Vec<_>>();
    if !unsupported.is_empty()
        || (config.coverage.contains(&14) && !config.bloat.enabled)
        || (config.bloat.enabled && config.coverage.iter().any(|rank| *rank != 14))
        || (infra_off && !config.coverage.is_empty())
    {
        let ranks = coverage::COVERAGE_RANKS
            .iter()
            .map(u8::to_string)
            .collect::<Vec<_>>()
            .join(",");
        let refused = if unsupported.is_empty() {
            String::new()
        } else {
            format!(
                "coverage ranks {} are not implemented; ",
                unsupported.join(",")
            )
        };
        return Err(format!(
            "{refused}implemented ranks are {ranks}; rank 14 requires bloat; infra-off is standalone"
        ));
    }
    Ok(())
}

async fn run(args: SwarmArgs) -> ExitCode {
    if let Some(command) = args.command.clone() {
        return match command {
            SwarmCommand::Speed(speed) => speed::run(speed).await,
            SwarmCommand::RelayRoute(role) => relay_route_role::run(role).await,
        };
    }
    if let [before, after] = args.compare_scaling.as_slice() {
        return compare_scaling(before, after);
    }
    if args.duration.is_some() && !args.intensive && !args.busy {
        eprintln!("yappers-swarm: --duration needs --intensive or --busy");
        return ExitCode::from(2);
    }
    let overrides = match &args.config {
        Some(path) => match std::fs::read_to_string(path)
            .map_err(|error| error.to_string())
            .and_then(|text| {
                serde_json::from_str::<Value>(&text).map_err(|error| error.to_string())
            }) {
            Ok(value) => Some(value),
            Err(error) => {
                eprintln!("yappers-swarm: {}: {error}", path.display());
                return ExitCode::from(2);
            }
        },
        None => None,
    };
    let bloat_preset = args.bloat || args.bloat_quick;
    let loaded = if bloat_preset {
        Config::merged(Config::bloat(bloat_preset_config(&args)), overrides)
    } else if args.spam_smoke {
        Config::merged(Config::spam_smoke(), overrides)
    } else if args.faults {
        Config::merged(Config::faults(), overrides)
    } else if args.chaos {
        Config::merged(Config::chaos(), overrides)
    } else if args.intensive {
        let duration = args.duration.unwrap_or(7_200);
        let mut base = Config::intensive(duration);
        if args.busy {
            base.with_busy(duration);
        }
        Config::merged(base, overrides)
    } else if args.busy {
        Config::merged(Config::busy(args.duration.unwrap_or(7_200)), overrides)
    } else if args.life {
        let base = if args.smoke {
            Config::life_smoke()
        } else {
            Config::life()
        };
        Config::merged(base, overrides)
    } else if args.mirror_smoke {
        Config::merged(Config::mirror_smoke(), overrides)
    } else {
        Config::load(args.smoke, overrides)
    };
    let mut config = match loaded {
        Ok(config) => config,
        Err(error) => {
            eprintln!("yappers-swarm: {error}");
            return ExitCode::from(2);
        }
    };
    if let Some(seed) = args.seed {
        config.seed = seed;
    }
    if args.cross_version.is_some() {
        cross_version::trim_main_plan(&mut config);
    }
    if !args.coverage.is_empty() {
        config.coverage.clone_from(&args.coverage);
    }
    config.coverage.sort_unstable();
    config.coverage.dedup();
    if let Err(message) = validate_coverage(&config, args.infra_off) {
        eprintln!("{message}");
        return ExitCode::from(2);
    }
    if let Some(mailbox) = &args.mailbox {
        config.network.mailbox.clone_from(mailbox);
    }
    if config
        .coverage
        .iter()
        .any(|rank| matches!(rank, 8 | 23 | 25))
        && config.network.mailbox != "local"
    {
        eprintln!("synthetic push requires --mailbox local");
        return ExitCode::from(2);
    }
    if let Some(network) = &args.network {
        config.network.mode.clone_from(network);
    }
    if let Some(space_relay) = &args.space_relay {
        config.space_relay.clone_from(space_relay);
    }
    if let Some(path_mode) = &args.path_mode {
        config.network.path_mode.clone_from(path_mode);
    }
    if hub_net::swarm_hooks::PathMode::parse(&config.network.path_mode).is_none() {
        eprintln!(
            "yappers-swarm: unknown network.path_mode `{}` (`default`, `relay` or `direct`)",
            config.network.path_mode
        );
        return ExitCode::from(2);
    }
    if let Err(message) = relay_route_network_ok(&config) {
        eprintln!("{message}");
        return ExitCode::from(2);
    }
    if let Some(pkarr) = &args.pkarr {
        config.network.pkarr.clone_from(pkarr);
    }
    if let Err(error) = relay_route_network_ok(&config) {
        eprintln!("yappers-swarm: {error}");
        return ExitCode::from(2);
    }
    if bloat_preset && let Err(error) = apply_bloat_flags(&args, &mut config) {
        eprintln!("yappers-swarm: {error}");
        return ExitCode::from(2);
    }
    let hosts = match &args.hosts {
        Some(path) => match hosts::Hosts::load(path) {
            Ok(hosts) => hosts,
            Err(error) => {
                eprintln!("yappers-swarm: {error}");
                return ExitCode::from(2);
            }
        },
        None => hosts::Hosts::local(),
    };
    if !config.host_pins.is_empty() && !hosts.configured() {
        eprintln!("yappers-swarm: host_pins need --hosts <file.json>");
        return ExitCode::from(2);
    }
    if let Err(error) = hosts.check_network(&config) {
        eprintln!("yappers-swarm: {error}");
        return ExitCode::from(2);
    }
    if hosts.remote()
        && !args.plan_only
        && let Some(what) = remote_unsupported(&args, &config)
    {
        eprintln!(
            "yappers-swarm: {what} cannot run across real remote hosts; run it without --hosts"
        );
        return ExitCode::from(2);
    }
    let expected_commit = args
        .build_commit
        .clone()
        .or_else(|| option_env!("HUB_SWARM_BUILD_COMMIT").map(str::to_owned));
    if hosts.remote() && !args.plan_only && expected_commit.is_none() {
        eprintln!(
            "yappers-swarm: multi-host runs need the expected bot build commit: build with \
             HUB_SWARM_BUILD_COMMIT=<git rev-parse HEAD> or pass --build-commit"
        );
        return ExitCode::from(2);
    }
    let local_pkarr = match config.local_pkarr() {
        Ok(local) => local && !config.local_only() && !hosts.remote(),
        Err(error) => {
            eprintln!("yappers-swarm: {error}");
            return ExitCode::from(2);
        }
    };
    let (mut plan, bloat_plan) = if config.bloat.enabled {
        let (plan, bloat_plan) = bloat::plan::generate(&config);
        (plan, Some(bloat_plan))
    } else {
        (plan::generate(&config), None)
    };
    // A shared link needs a join policy other than invite-only; the owner
    // opens the Space for the run, as a person sharing a link would.
    if args.share_links.is_some() || args.observer_dir.is_some() {
        for space in &mut plan.spaces {
            space.join_policy = "open".to_owned();
        }
    }
    let fault_plan = config.faults.enabled.then(|| {
        let fault_plan = faults::plan::generate(&config, &plan);
        let adjusted = faults::plan::adjust_main_plan(&mut plan, &fault_plan);
        (fault_plan, adjusted)
    });
    // The life schedule adds its unpaired spares and runs the social loop
    // after the ordinary setup; its actions stay in the life ledger.
    let mut life_plan = config
        .life
        .enabled
        .then(|| life::plan::generate(&config, &mut plan));
    if args.share_links.is_some()
        && let Some(life_plan) = &mut life_plan
    {
        // Every Space the life loop creates is shared with the operator, so
        // the product must admit a join link to it.
        for action in &mut life_plan.actions {
            if action.kind == "create_space" {
                action.method = "open".to_owned();
            }
        }
    }
    // The intensive run's governance Space has accounts of its own, added
    // after the life schedule so the life loop never acts on them.
    let intensive_plan = config.intensive.enabled.then(|| {
        intensive::governance::extend_plan(&mut plan);
        intensive::plan::generate(&config.intensive, config.seed, plan.activity_ms)
    });
    // The busy Space's people, Spaces and conversations come last, so the
    // life loop never acts on them.
    let busy_plan = config
        .busy
        .enabled
        .then(|| busy::plan::extend_plan(&config, &mut plan));
    // The chaos schedule writes its actions into the main plan.
    let chaos_plan = config
        .chaos
        .enabled
        .then(|| chaos::plan::generate(&config, &mut plan));
    let spam_plan = config
        .spam
        .enabled
        .then(|| spam::SpamPlan::generate(&config));
    let mirror_plan = config
        .mirror
        .enabled
        .then(|| mirror::plan::generate(&config));
    let mut all_devices: Vec<String> = plan
        .devices
        .iter()
        .map(|device| device.id.clone())
        .chain(spam_plan.iter().flat_map(spam::SpamPlan::devices))
        .chain(
            fault_plan
                .iter()
                .flat_map(|(fault_plan, _)| fault_plan.devices()),
        )
        .chain(
            mirror_plan
                .iter()
                .flat_map(mirror::plan::MirrorPlan::devices),
        )
        .collect();
    // The coverage probes' own devices are placed too, so a hosts file can pin them to the
    // machines the devices across machines suite names.
    for rank in &config.coverage {
        all_devices.extend(coverage::fixture_devices(&plan, *rank));
    }
    all_devices.sort();
    all_devices.dedup();
    let mut hosts = hosts;
    let mut pins = config.host_pins.clone();
    if config.coverage_spread {
        let names = hosts.names();
        for device in &all_devices {
            if !pins.contains_key(device)
                && let Some(host) = hosts::spread_pin(device, &names)
            {
                pins.insert(device.clone(), host);
            }
        }
    }
    // The busy crowd mixes the machines in every room.
    if let Some(busy_plan) = &busy_plan
        && hosts.configured()
    {
        for (device, host) in busy::plan::spread_hosts(&busy_plan.people, &hosts.names()) {
            pins.entry(device).or_insert(host);
        }
    }
    // The observer is a local bot outside the plan, its data in the operator's
    // accounts root.
    let observer = match &args.observer_dir {
        Some(root) if !args.plan_only => {
            if config.local_only() {
                eprintln!("yappers-swarm: --observer-dir needs --network public");
                return ExitCode::from(2);
            }
            let Some(local) = hosts.first_local() else {
                eprintln!("yappers-swarm: --observer-dir needs a local host in the hosts file");
                return ExitCode::from(2);
            };
            match observer::Observer::prepare(root) {
                Ok(observer) => {
                    procs::set_data_dir_override(observer::DEVICE, observer.slot_dir.clone());
                    all_devices.push(observer::DEVICE.to_owned());
                    pins.insert(observer::DEVICE.to_owned(), local);
                    if config.network.pkarr == "local" {
                        println!(
                            "observer: warning: the run's own pkarr relay is on loopback; add \
                             --pkarr public so the app finds the bots"
                        );
                    }
                    if config.network.mailbox == "local" {
                        println!(
                            "observer: warning: --mailbox local dies with the run; the account \
                             keeps working peer to peer, without its mailbox"
                        );
                    }
                    Some(observer)
                }
                Err(error) => {
                    eprintln!("yappers-swarm: {error}");
                    return ExitCode::from(2);
                }
            }
        }
        _ => None,
    };
    if let Err(error) = hosts.place(&all_devices, &pins, config.seed) {
        eprintln!("yappers-swarm: {error}");
        return ExitCode::from(2);
    }
    if all_devices.iter().any(|device| !hosts.assigned(device))
        || plan
            .devices
            .iter()
            .any(|device| !hosts.assigned(&device.id))
    {
        eprintln!("yappers-swarm: host placement missed a device");
        return ExitCode::from(2);
    }
    let started = now_ms();
    let run_id = format!(
        "{}-{}-s{}",
        stamp(started),
        if args.bloat_quick {
            "bloat-quick"
        } else if args.bloat {
            "bloat"
        } else if args.spam_smoke {
            "spam-smoke"
        } else if args.faults {
            "faults"
        } else if args.chaos {
            "chaos"
        } else if args.intensive {
            match (config.intensive.profile == "intensive-smoke", args.busy) {
                (true, true) => "intensive-busy-smoke",
                (true, false) => "intensive-smoke",
                (false, true) => "intensive-busy",
                (false, false) => "intensive",
            }
        } else if args.busy {
            config.busy.profile.as_str()
        } else if args.life {
            if args.smoke { "life-smoke" } else { "life" }
        } else if args.mirror_smoke {
            "mirror-smoke"
        } else if args.smoke {
            "smoke"
        } else if args.infra_off {
            "infra-off"
        } else {
            "full"
        },
        config.seed
    );
    hosts.set_run_id(&run_id);
    let out = args.out.clone().unwrap_or_else(|| {
        exe_dir()
            .parent()
            .map_or_else(|| PathBuf::from("swarm"), |target| target.join("swarm"))
    });
    let run_dir = out.join(&run_id);
    if let Err(error) = std::fs::create_dir_all(run_dir.join("bots")) {
        eprintln!("yappers-swarm: {}: {error}", run_dir.display());
        return ExitCode::from(2);
    }
    let share_links = match &args.share_links {
        Some(path) => match ShareLinks::open(path, started) {
            Ok(links) => Some(links),
            Err(error) => {
                eprintln!("yappers-swarm: --share-links {error}");
                return ExitCode::from(2);
            }
        },
        None => None,
    };
    if args.infra_off {
        let bot_exe = args.bot_exe.clone().unwrap_or_else(|| {
            exe_dir().join(if cfg!(windows) {
                "yappers-bot.exe"
            } else {
                "yappers-bot"
            })
        });
        return infra_off::run(&run_dir, bot_exe, config.seed).await;
    }
    write_json(&run_dir.join("config.json"), &config);
    write_json(&run_dir.join("plan.json"), &plan);
    if hosts.configured() {
        write_json(&run_dir.join("hosts.json"), &hosts);
    }
    if let Some((fault_plan, adjusted)) = &fault_plan {
        write_json(
            &run_dir.join("faults-plan.json"),
            &json!({ "faults": fault_plan, "mainPlanChanges": adjusted }),
        );
        println!(
            "faults: {} on the smoke's devices ({}), {} fault bots; {} main-plan changes",
            fault_plan.main.len(),
            fault_plan
                .main
                .iter()
                .map(|fault| fault.kind.as_str())
                .collect::<Vec<_>>()
                .join(", "),
            fault_plan.devices().len(),
            adjusted.len()
        );
    }
    if let Some(chaos_plan) = &chaos_plan {
        write_json(&run_dir.join("chaos-plan.json"), chaos_plan);
        let mut kinds: BTreeMap<&str, usize> = BTreeMap::new();
        for episode in &chaos_plan.episodes {
            *kinds.entry(episode.kind.as_str()).or_default() += 1;
        }
        println!(
            "chaos: {} episodes ({}), {} planned actions, {} main-plan changes",
            chaos_plan.episodes.len(),
            kinds
                .iter()
                .map(|(kind, count)| format!("{count} {kind}"))
                .collect::<Vec<_>>()
                .join(", "),
            chaos_plan.actions.len(),
            chaos_plan.main_plan_changes.len()
        );
        println!(
            "chaos: {} relay-only devices: {}",
            chaos_plan.relay_only.len(),
            chaos_plan.relay_only.join(", ")
        );
    }
    if let Some(life_plan) = &life_plan {
        write_json(&run_dir.join("life-plan.json"), life_plan);
        let mut kinds: BTreeMap<&str, usize> = BTreeMap::new();
        for action in &life_plan.actions {
            *kinds.entry(action.kind.as_str()).or_default() += 1;
        }
        println!(
            "life: profile `{}`, {} actions ({}), {} checkpoints, {} spares",
            config.life.profile,
            life_plan.actions.len(),
            kinds
                .iter()
                .map(|(kind, count)| format!("{count} {kind}"))
                .collect::<Vec<_>>()
                .join(", "),
            life_plan.checkpoints.len(),
            life_plan.spares.len()
        );
    }
    if let Some(intensive_plan) = &intensive_plan {
        write_json(&run_dir.join("intensive-plan.json"), intensive_plan);
        println!(
            "intensive: profile `{}`, {} waves over {} s after a {} s warm-up, coverage ranks {:?} in rotation",
            config.intensive.profile,
            intensive_plan.waves.len(),
            intensive_plan.activity_ms / 1_000,
            intensive_plan.warmup_ms / 1_000,
            config.intensive.coverage_ranks
        );
    }
    if let Some(busy_plan) = &busy_plan {
        write_json(&run_dir.join("busy-plan.json"), busy_plan);
        println!(
            "busy: profile `{}`, {} people, {} Spaces, {} channel messages and {} DMs in the plan, \
             {} voice stays; timeline {}",
            busy_plan.profile,
            busy_plan.people.len(),
            busy_plan.spaces.len(),
            busy_plan.messages,
            busy_plan.dms,
            busy_plan.stays.len(),
            busy_plan
                .counts()
                .iter()
                .map(|(kind, count)| format!("{count} {kind}"))
                .collect::<Vec<_>>()
                .join(", ")
        );
    }
    if let Some(bloat_plan) = &bloat_plan {
        write_json(&run_dir.join("bloat-plan.json"), bloat_plan);
        #[allow(clippy::cast_precision_loss)]
        let (unique, total) = (
            bloat_plan.estimate.unique_attachment_bytes as f64 / 1e9,
            bloat_plan.estimate.total_bytes as f64 / 1e9,
        );
        println!(
            "bloat: {} messages ({} with files, {unique:.1} GB unique), {} follow-ups, {} downloads, {} DMs, {} bans, {} offline periods, {} flaky drops; disk estimate {total:.1} GB",
            bloat_plan.messages.len(),
            bloat_plan.estimate.files,
            bloat_plan.followups.len(),
            bloat_plan.downloads.len(),
            bloat_plan.dms.len(),
            bloat_plan.bans.len(),
            bloat_plan.offline.len(),
            bloat_plan.flaky.len(),
        );
        for note in &bloat_plan.notes {
            println!("bloat: {note}");
        }
    }
    if let Some(mirror_plan) = &mirror_plan {
        write_json(&run_dir.join("mirror-plan.json"), mirror_plan);
        let bytes: u64 = mirror_plan.files.iter().map(|file| file.file.size).sum();
        println!(
            "mirror: {} dedicated bots, {} files ({} while the mirror is offline, {} KiB), {} history messages",
            mirror_plan.accounts.len(),
            mirror_plan.files.len(),
            mirror_plan.files.iter().filter(|file| file.offline).count(),
            bytes / 1024,
            mirror_plan.history.len()
        );
    }
    if let Some(spam_plan) = &spam_plan {
        write_json(&run_dir.join("spam-plan.json"), spam_plan);
        println!(
            "spam: {} honest and {} spammer accounts, {} planned friend requests",
            spam_plan.honest().count(),
            spam_plan.spammers.len(),
            spam_plan.requests.len()
        );
    }
    println!("run {run_id}: {}", run_dir.display());
    println!(
        "plan: {} people, {} accounts, {} devices, {} friendships, {} Spaces, {} DMs, {} channel messages, {} churn events",
        plan.persons.len(),
        plan.accounts.len(),
        plan.devices.len(),
        plan.friendships.len(),
        plan.spaces.len(),
        plan.dms.len(),
        plan.space_msgs.len(),
        plan.churn.len()
    );
    if !config.coverage.is_empty() {
        println!(
            "coverage: ranks {}",
            config
                .coverage
                .iter()
                .map(u8::to_string)
                .collect::<Vec<_>>()
                .join(",")
        );
    }
    for moderation in &plan.moderation {
        println!(
            "moderation: {} with {} probes ({} approvals, {} edits), rule by {}",
            moderation.space,
            moderation.probes.len(),
            moderation
                .probes
                .iter()
                .filter(|probe| probe.approve.is_some())
                .count(),
            moderation
                .probes
                .iter()
                .filter(|probe| probe.edit.is_some())
                .count(),
            moderation.setter
        );
    }
    if args.plan_only {
        return ExitCode::SUCCESS;
    }

    // The pkarr relay the bots name, and this process's in-process mailbox
    // with them: the run's own, before anything here binds an endpoint.
    let local_pkarr = if local_pkarr {
        match hub_net::local_pkarr::LocalPkarrRelay::start().await {
            Ok(relay) => {
                hub_net::swarm_hooks::set_pkarr_relays(vec![relay.url().clone()]);
                println!("pkarr: local relay {}", relay.url());
                Some(relay)
            }
            Err(error) => {
                eprintln!("yappers-swarm: local pkarr relay: {error}");
                return ExitCode::from(2);
            }
        }
    } else {
        None
    };

    let local_push = if config
        .coverage
        .iter()
        .any(|rank| matches!(rank, 8 | 23 | 25))
    {
        if config.network.mailbox != "local" {
            eprintln!("synthetic push requires --mailbox local");
            return ExitCode::from(2);
        }
        match crate::push::RecordingGateway::start().await {
            Ok(gateway) => Some(gateway),
            Err(error) => {
                eprintln!("{error}");
                return ExitCode::from(2);
            }
        }
    } else {
        None
    };
    // The mailbox the bots name.
    let mut local_mailbox = None;
    let catalog_file = match config.network.mailbox.as_str() {
        "production" => {
            if config.network.operator_mailbox_file.is_empty() {
                PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                    .join("../desktop/src-tauri/operator/mailbox-catalog.json")
            } else {
                PathBuf::from(&config.network.operator_mailbox_file)
            }
        }
        "local" => match crate::mailbox::start_pair(
            &run_dir.join("mailbox"),
            if config.local_only() {
                hub_net::EndpointMode::LocalOnly
            } else {
                hub_net::EndpointMode::Public
            },
            hub_net::RelayChoice::Default,
            local_push.as_ref().map(|g| format!("http://{}", g.address)),
        )
        .await
        {
            Ok((service, route)) => {
                local_mailbox = Some(service);
                route
            }
            Err(error) => {
                eprintln!("yappers-swarm: local mailbox: {error}");
                return ExitCode::from(2);
            }
        },
        other => match other.strip_prefix("file:") {
            Some(path) => PathBuf::from(path),
            None => {
                eprintln!("yappers-swarm: unknown network.mailbox `{other}`");
                return ExitCode::from(2);
            }
        },
    };
    if !catalog_file.is_file() {
        eprintln!(
            "yappers-swarm: mailbox catalog file {} not found",
            catalog_file.display()
        );
        return ExitCode::from(2);
    }
    let catalog_file = catalog_file.canonicalize().unwrap_or(catalog_file);
    println!("mailbox catalog: {}", catalog_file.display());

    let bot_map = match &args.bot_exe_map {
        Some(path) => match load_bot_exe_map(path) {
            Ok(map) => map,
            Err(error) => {
                eprintln!("yappers-swarm: {error}");
                return ExitCode::from(2);
            }
        },
        None => BotExeMap::default(),
    };
    let bot_exe = args
        .bot_exe
        .clone()
        .or_else(|| bot_map.default.clone())
        .unwrap_or_else(|| {
            exe_dir().join(if cfg!(windows) {
                "yappers-bot.exe"
            } else {
                "yappers-bot"
            })
        });
    if let Err(error) = require_bot_binary(&bot_exe, "the default devices") {
        eprintln!("yappers-swarm: {error} (cargo build -p yappers-swarm)");
        return ExitCode::from(2);
    }
    for (device, binary) in &bot_map.devices {
        if let Err(error) = require_bot_binary(binary, device) {
            eprintln!("yappers-swarm: {error}");
            return ExitCode::from(2);
        }
    }
    let mut env = vec![
        (
            "HUB_MAILBOX_CATALOG".to_owned(),
            catalog_file.display().to_string(),
        ),
        ("RUST_BACKTRACE".to_owned(), "1".to_owned()),
    ];
    if config.local_only()
        && let Some(service) = &local_mailbox
    {
        match crate::mailbox::pair_hints(service) {
            Ok(hints) => env.push((crate::mailbox::HINTS_ENV.to_owned(), hints)),
            Err(error) => {
                eprintln!("yappers-swarm: mailbox hints: {error}");
                return ExitCode::from(2);
            }
        }
    }
    env.push((
        "HUB_SWARM_MAILBOX_MODE".into(),
        config.network.mailbox.clone(),
    ));
    env.push((
        hub_net::swarm_hooks::PATH_MODE_ENV.to_owned(),
        config.network.path_mode.clone(),
    ));
    if let Some(gateway) = &local_push {
        let bytes = match std::fs::read(&catalog_file) {
            Ok(bytes) => bytes,
            Err(_) => return ExitCode::from(2),
        };
        let cap = serde_json::to_string(&gateway.capability(&bytes))
            .expect("serializable push capability");
        env.push(("HUB_SWARM_PUSH_LOCAL".into(), cap));
    }
    if config
        .coverage
        .iter()
        .any(|rank| matches!(rank, 9 | 20 | 38 | 93))
    {
        env.push(("HUB_SWARM_RESTORE_FIXTURE".into(), "1".into()));
    }
    env.extend(profiled_bot_env());
    if config.local_only() {
        env.push(("HUB_NETWORK_LOCAL_ONLY".to_owned(), "1".to_owned()));
    }
    if config.network.trace_latency {
        env.push(("HUB_TRACE_LATENCY".to_owned(), "1".to_owned()));
    }
    if let Some(relay) = &local_pkarr {
        env.push((
            hub_net::swarm_hooks::PKARR_RELAYS_ENV.to_owned(),
            relay.url().to_string(),
        ));
    }
    // Wave R1: the bots' DHT is the run's own, so no run reaches the public one.
    // Across machines the run's DHT is on loopback, so every bot uses the
    // public DHT as the app does.
    let _local_dht = if config.local_only() || hosts.remote() {
        None
    } else {
        match infra_off::start_local_dht(12) {
            Ok(testnet) => {
                env.push((
                    hub_net::swarm_hooks::DHT_BOOTSTRAP_ENV.to_owned(),
                    testnet.bootstrap.join(","),
                ));
                Some(testnet)
            }
            Err(error) => {
                eprintln!("yappers-swarm: {error}");
                return ExitCode::from(2);
            }
        }
    };
    if let Some(which) = &args.cross_version {
        // Pairing and device removal read their account's recovery words from
        // the bot's work directory (the restore fixture's own file).
        env.push(("HUB_SWARM_RESTORE_FIXTURE".to_owned(), "1".to_owned()));
        let launch = LaunchConfig {
            bot_exe,
            bot_exes: bot_map.devices,
            env,
            worker_threads: config.network.bot_worker_threads,
            log_filter: config.network.bot_log_filter.clone(),
            poll_ms: 15_000,
            relay_only: std::collections::BTreeSet::new(),
            hosts: hosts::Hosts::local(),
        };
        let code = cross_version::run(&run_dir, &config, launch, which).await;
        if let Some(service) = local_mailbox {
            let _ = tokio::time::timeout(Duration::from_secs(10), service.shutdown()).await;
        }
        if let Some(relay) = &local_pkarr {
            println!(
                "pkarr: the local relay held {} records",
                relay.record_count()
            );
        }
        return code;
    }
    let (events_sender, events) = tokio::sync::mpsc::unbounded_channel();
    let devices = plan
        .devices
        .iter()
        .map(|device| device.id.clone())
        .chain(spam_plan.iter().flat_map(spam::SpamPlan::devices))
        .chain(
            fault_plan
                .iter()
                .flat_map(|(fault_plan, _)| fault_plan.devices()),
        )
        .chain(
            mirror_plan
                .iter()
                .flat_map(mirror::plan::MirrorPlan::devices),
        )
        .chain(observer.iter().map(|_| observer::DEVICE.to_owned()))
        .map(|device| {
            let root = run_dir.join("bots").join(&device);
            (device, root)
        })
        .collect();
    let fleet = match Fleet::new(
        LaunchConfig {
            bot_exe,
            bot_exes: bot_map.devices,
            env,
            worker_threads: config.network.bot_worker_threads,
            log_filter: config.network.bot_log_filter.clone(),
            poll_ms: 15_000,
            relay_only: plan
                .devices
                .iter()
                .filter(|device| device.endpoint_mode.as_deref() == Some("relay_only"))
                .map(|device| device.id.clone())
                .collect(),
            hosts: hosts.clone(),
        },
        devices,
        events_sender,
    ) {
        Ok(fleet) => fleet,
        Err(error) => {
            eprintln!("yappers-swarm: {error}");
            return ExitCode::from(2);
        }
    };
    let log = match EventLog::create(&run_dir.join("events.jsonl")) {
        Ok(log) => log,
        Err(error) => {
            eprintln!("yappers-swarm: events.jsonl: {error}");
            return ExitCode::from(2);
        }
    };
    let ledger: SharedLedger = Arc::new(Mutex::new(Ledger {
        started_at: started,
        allow_outside_accounts: args.share_links.is_some()
            || args.friend_code.is_some()
            || args.observer_dir.is_some(),
        ..Ledger::default()
    }));
    ledger::spawn_recorder(Arc::clone(&ledger), events, log.clone());
    let resources = resources::spawn_sampler(
        Arc::clone(&fleet),
        Duration::from_secs(config.resources.sample_interval_s.max(1)),
        &run_dir.join("resources.csv"),
    );
    let spam = spam_plan.map(|spam_plan| {
        spam::Spam::new(
            config.clone(),
            spam_plan,
            Arc::clone(&fleet),
            log.clone(),
            local_mailbox
                .as_ref()
                .map(|service| Arc::clone(service.service())),
        )
    });
    let faults = fault_plan.map(|(fault_plan, _)| {
        faults::Faults::new(
            config.clone(),
            fault_plan,
            Arc::clone(&fleet),
            Arc::clone(&ledger),
            log.clone(),
        )
    });
    let chaos = chaos_plan.map(|chaos_plan| chaos::Chaos::new(config.clone(), chaos_plan));
    let moderation = (!plan.moderation.is_empty())
        .then(|| moderation::Moderation::new(config.clone(), plan.moderation.clone()));
    let mirror = mirror_plan.map(|mirror_plan| {
        mirror::Mirror::new(config.clone(), mirror_plan, Arc::clone(&fleet), log.clone())
    });
    let life_step = life_plan.map(|life_plan| life::Life::new(config.clone(), life_plan, &plan));
    let busy_owner_hooks = busy_plan
        .as_ref()
        .map(busy::plan::BusyPlan::owner_hooks)
        .unwrap_or_default();
    let busy_step = busy_plan.map(|busy_plan| busy::Busy::new(config.clone(), busy_plan));
    let intensive_step = intensive_plan.map(|intensive_plan| {
        let mut mailbox_endpoints = mailbox_endpoint_ids(&catalog_file);
        if let Some(service) = &local_mailbox {
            mailbox_endpoints.push(crate::hex(service.endpoint_addr().id.as_bytes()));
        }
        mailbox_endpoints.sort();
        mailbox_endpoints.dedup();
        intensive::Intensive::new(
            config.clone(),
            intensive_plan,
            Arc::clone(&fleet),
            Arc::clone(&ledger),
            log.clone(),
            run_dir.clone(),
            life_step.clone(),
            busy_step.clone(),
            mailbox_endpoints,
        )
    });
    let bloat = bloat_plan.map(|bloat_plan| {
        bloat::Bloat::new(
            config.clone(),
            bloat_plan,
            run_dir.clone(),
            Arc::clone(&fleet),
            Arc::clone(&ledger),
            log.clone(),
            local_mailbox
                .as_ref()
                .map(|service| Arc::clone(service.service())),
            local_mailbox
                .as_ref()
                .map(|service| crate::hex(service.endpoint_addr().id.as_bytes())),
        )
    });
    let mut hosts_report = hosts.report();
    hosts_report.expected_commit.clone_from(&expected_commit);
    let run = Arc::new(Run {
        push: local_push,
        config: config.clone(),
        plan: plan.clone(),
        run_id,
        run_dir: run_dir.clone(),
        ledger: Arc::clone(&ledger),
        resources,
        fleet: Arc::clone(&fleet),
        log: log.clone(),
        hosts,
        hosts_report: Mutex::new(hosts_report),
        expected_commit,
        outcome: Mutex::new(Outcome::default()),
        spam,
        faults,
        chaos,
        moderation,
        bloat,
        mirror,
        life: life_step,
        intensive: intensive_step,
        busy: busy_step,
        observer: observer.map(Arc::new),
        observer_result: Mutex::new(None),
    });
    let exec = Exec::new(config, plan, Arc::clone(&fleet), Arc::clone(&ledger), log);
    if let Some(links) = share_links {
        exec.install_share_links(links);
    }
    if let Some(code) = &args.friend_code {
        exec.install_friend_code(code.trim().to_owned());
        exec.set_friend_code_candidates(busy_owner_hooks);
    }
    let interrupted = tokio::select! {
        () = flow(&run, &exec) => false,
        _ = tokio::signal::ctrl_c() => {
            println!("[{}] interrupted: ending every bot", clock());
            true
        }
    };
    if interrupted {
        fleet.stop_all(false).await;
    }
    if let Some(service) = local_mailbox {
        let _ = tokio::time::timeout(Duration::from_secs(10), service.shutdown()).await;
    }
    if let Some(relay) = &local_pkarr {
        println!(
            "pkarr: the local relay held {} records",
            relay.record_count()
        );
    }
    finish(&run, interrupted)
}

/// The scenario, end to end.
async fn flow(run: &Arc<Run>, exec: &Arc<Exec>) {
    if let Some(bloat) = &run.bloat {
        bloat.flow(exec).await;
        return;
    }
    let phase = |name: &str| ledger::lock(&run.ledger).begin_phase(name);
    phase("startup");
    // The spam population sets itself up beside the main setup phases.
    let spam_setup = run
        .spam
        .as_ref()
        .map(|spam| tokio::spawn(Arc::clone(spam).setup()));
    // So do the fault bots.
    let faults_setup = run
        .faults
        .as_ref()
        .map(|faults| tokio::spawn(Arc::clone(faults).setup()));
    // And the mirror step's.
    let mirror_setup = run
        .mirror
        .as_ref()
        .map(|mirror| tokio::spawn(Arc::clone(mirror).setup()));
    exec.start_all().await;
    if run.fleet.slots().all(|slot| !slot.is_online()) {
        println!("[{}] no bot came online; stopping", clock());
        run.outcome
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .extra
            .push(Finding {
                category: "harness".to_owned(),
                hard: true,
                device: None,
                account: None,
                item: None,
                detail: "no bot came online".to_owned(),
            });
        run.fleet.stop_all(false).await;
        return;
    }
    if run.hosts.has_ssh() {
        if let Some(expected) = &run.expected_commit
            && let Err(error) = run
                .fleet
                .preflight_commit(expected, Duration::from_secs(run.config.timeouts.startup_s))
                .await
        {
            eprintln!("yappers-swarm: build-commit preflight: {error}");
            run.outcome
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .extra
                .push(Finding {
                    category: "host_build_mismatch".to_owned(),
                    hard: true,
                    device: None,
                    account: None,
                    item: None,
                    detail: error,
                });
            run.fleet.stop_all(false).await;
            return;
        }
        if let Err(error) = run
            .fleet
            .preflight_keystore(Duration::from_secs(run.config.timeouts.startup_s))
            .await
        {
            eprintln!("yappers-swarm: keystore preflight: {error}");
            run.outcome
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .extra
                .push(Finding {
                    category: "host_keystore_unavailable".to_owned(),
                    hard: true,
                    device: None,
                    account: None,
                    item: None,
                    detail: error,
                });
            run.fleet.stop_all(false).await;
            return;
        }
        let offsets = run.fleet.clock_offsets().await;
        let commits = run.fleet.build_commits();
        let mut report = run
            .hosts_report
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        for host in &mut report.hosts {
            if let Some((offset, round_trip)) = offsets.get(&host.name) {
                host.set_clock(*offset, *round_trip);
            }
            host.set_commit(commits.get(&host.name).cloned().flatten());
        }
    }
    phase("accounts");
    exec.accounts().await;
    phase("friends");
    exec.friends_setup().await;
    phase("spaces");
    exec.spaces_setup().await;
    exec.share_plan_spaces().await;
    // The operator's account gets ready beside the activity.
    let observer_run = run.observer.as_ref().map(|observer| {
        let observer = Arc::clone(observer);
        let exec = Arc::clone(exec);
        let hooks: Vec<String> = match &run.busy {
            Some(busy) => busy.plan.owner_hooks(),
            None => run
                .plan
                .accounts
                .iter()
                .filter(|account| !run.plan.deferred_accounts.contains(&account.id))
                .take(3)
                .map(|account| account.id.clone())
                .collect(),
        };
        tokio::spawn(async move { observer.run(&exec, &hooks).await })
    });
    phase("activity");
    // The fault schedule runs beside the activity, on its own clock from
    // the same start, and may outlast it.
    let faults_run = match (&run.faults, faults_setup) {
        (Some(faults), Some(setup)) => {
            let _ = setup.await;
            Some(tokio::spawn(Arc::clone(faults).run()))
        }
        _ => None,
    };
    // So do the chaos episodes, on the activity window's clock.
    let chaos_run = run
        .chaos
        .as_ref()
        .map(|chaos| tokio::spawn(Arc::clone(chaos).run(Arc::clone(exec))));
    // And the life loop, which needs only the bots' setup to be finished.
    let life_run = run
        .life
        .as_ref()
        .map(|life| tokio::spawn(Arc::clone(life).run(Arc::clone(exec))));
    // And the busy Space's timeline.
    let busy_run = run
        .busy
        .as_ref()
        .map(|step| tokio::spawn(Arc::clone(step).run(Arc::clone(exec))));
    // And the intensive step: waves, samplers, restarts, coverage rotation.
    let intensive_run = run
        .intensive
        .as_ref()
        .map(|step| tokio::spawn(Arc::clone(step).run(Arc::clone(exec))));
    // So does the moderation step.
    let moderation_run = run
        .moderation
        .as_ref()
        .map(|moderation| tokio::spawn(Arc::clone(moderation).run(Arc::clone(exec))));
    // And the mirror step, on its own bots, once they are set up.
    let mirror_run = match (&run.mirror, mirror_setup) {
        (Some(mirror), Some(setup)) => {
            let mirror = Arc::clone(mirror);
            Some(tokio::spawn(async move {
                let _ = setup.await;
                mirror.run().await;
            }))
        }
        _ => None,
    };
    exec.activity().await;
    if let Some(faults_run) = faults_run {
        phase("faults");
        let _ = faults_run.await;
    }
    if let Some(chaos_run) = chaos_run {
        phase("chaos");
        let _ = chaos_run.await;
    }
    if let Some(life_run) = life_run {
        phase("life");
        let _ = life_run.await;
    }
    if let Some(intensive_run) = intensive_run {
        phase("intensive");
        let _ = intensive_run.await;
    }
    if let Some(busy_run) = busy_run {
        phase("busy");
        let _ = busy_run.await;
    }
    if let Some(moderation_run) = moderation_run {
        phase("moderation");
        let _ = moderation_run.await;
    }
    if let Some(mirror_run) = mirror_run {
        phase("mirror");
        let _ = mirror_run.await;
    }
    if let (Some(spam), Some(setup)) = (&run.spam, spam_setup) {
        let _ = setup.await;
        phase("spam");
        spam.run().await;
    }
    if let Some(observer_run) = observer_run {
        let outcome = observer_run
            .await
            .unwrap_or_else(|error| Err(error.to_string()));
        let value = match outcome {
            Ok(value) => value,
            Err(error) => {
                eprintln!("[{}] observer: {error}", clock());
                run.outcome
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .extra
                    .push(Finding {
                        category: "observer_failed".to_owned(),
                        hard: true,
                        device: Some(observer::DEVICE.to_owned()),
                        account: None,
                        item: None,
                        detail: error.clone(),
                    });
                json!({ "error": error })
            }
        };
        *run.observer_result
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(value);
    }
    phase("quiesce");
    let online = exec.ensure_all_online().await;
    println!(
        "[{}] quiesce: {online}/{} bots online",
        clock(),
        run.plan.devices.len()
    );
    tokio::time::sleep(Duration::from_secs(run.config.convergence.settle_s)).await;
    if let Some(life) = &run.life {
        phase("life-oracle");
        life.end_check(exec).await;
    }
    phase("convergence");
    converge(run, exec).await;
    let unfinished = exec.stop_probes();
    if unfinished > 0 {
        println!(
            "[{}] {unfinished} propagation probes never saw their change",
            clock()
        );
        run.outcome.lock().unwrap_or_else(std::sync::PoisonError::into_inner).extra.push(Finding {
            category: "propagation_unfinished".to_owned(),
            hard: false,
            device: None,
            account: None,
            item: None,
            detail: format!(
                "{unfinished} devices never showed a new device, accepted friend or joined Space by the end of convergence"
            ),
        });
    }
    if let Some(step) = &run.intensive {
        phase("intensive-end");
        step.end_check(exec).await;
    }
    phase("files");
    verify_files(run).await;
    if let Some(step) = &run.intensive {
        // After the files, so a restart never stands in a fetch's way.
        phase("intensive-restarts");
        step.final_restarts(exec).await;
    }
    phase("paths");
    let devices: Vec<String> = run.fleet.slots().map(|slot| slot.id.clone()).collect();
    let paths = coverage::paths::collect(exec, &devices, &run.config.network.path_mode).await;
    write_json(&run.run_dir.join("paths.json"), &paths.evidence);
    run.outcome
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .extra
        .extend(paths.findings(None));
    if !run.config.coverage.is_empty() {
        // Base snapshots and file checks are complete. Free its discovery
        // ports and background traffic before the independent probe fleets.
        run.fleet.stop_all(true).await;
        phase("coverage");
        let findings = coverage::run(exec, run.push.as_ref()).await;
        run.outcome
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .extra
            .extend(findings);
    }
    phase("shutdown");
    run.fleet.stop_all(true).await;
    ledger::lock(&run.ledger).end_phases();
}

/// The endpoint ids (hex) of a mailbox catalog's stores: each entry's
/// `serviceKey`, the store's iroh endpoint key.
fn mailbox_endpoint_ids(catalog: &Path) -> Vec<String> {
    let Ok(text) = std::fs::read_to_string(catalog) else {
        return Vec::new();
    };
    let Ok(Value::Array(entries)) = serde_json::from_str::<Value>(&text) else {
        return Vec::new();
    };
    entries
        .iter()
        .filter_map(|entry| {
            let bytes: Vec<u8> = entry["serviceKey"]
                .as_array()?
                .iter()
                .map(|byte| byte.as_u64().and_then(|byte| u8::try_from(byte).ok()))
                .collect::<Option<_>>()?;
            (bytes.len() == 32).then(|| crate::hex(&bytes))
        })
        .collect()
}

fn all_account_ids(run: &Run) -> Vec<String> {
    let ledger = ledger::lock(&run.ledger);
    ledger
        .accounts
        .values()
        .filter_map(|account| account.account_id.clone())
        .collect()
}

/// Every bot's view (the plan's devices, and the fault bots, which read
/// their conversations with each other); `save` writes them to `dumps/`.
async fn dump_all(run: &Arc<Run>, save: bool) -> BTreeMap<String, Result<Value, String>> {
    let peers = all_account_ids(run);
    let mut targets: Vec<(String, Vec<String>)> = run
        .plan
        .devices
        .iter()
        .map(|device| (device.id.clone(), peers.clone()))
        .collect();
    if let Some(faults) = &run.faults {
        let (devices, peers) = faults.bot_dump_targets();
        targets.extend(devices.into_iter().map(|device| (device, peers.clone())));
    }
    let slots = Arc::new(tokio::sync::Semaphore::new(8));
    let mut tasks = tokio::task::JoinSet::new();
    for (id, peers) in targets {
        let run = Arc::clone(run);
        let slots = Arc::clone(&slots);
        tasks.spawn(async move {
            let _slot = slots.acquire_owned().await;
            let Some(slot) = run.fleet.slot(&id) else {
                return (id, Err("no such bot".to_owned()));
            };
            let timeout = Duration::from_secs(run.config.timeouts.dump_s);
            let mut result = Err("not attempted".to_owned());
            for attempt in 0..2 {
                if attempt > 0 {
                    tokio::time::sleep(Duration::from_secs(5)).await;
                }
                if !run.fleet.wait_online(&slot, Duration::from_secs(90)).await {
                    result = Err("bot offline".to_owned());
                    continue;
                }
                let _ = run.fleet.call(&slot, "rescan", json!({}), timeout).await;
                match run
                    .fleet
                    .call(&slot, "dump", json!({ "peers": peers }), timeout)
                    .await
                {
                    Ok(answer) => {
                        result = Ok(answer.result);
                        break;
                    }
                    Err(error) => {
                        result = Err(format!(
                            "{} {}",
                            error.code(),
                            error.detail().unwrap_or_default()
                        ));
                    }
                }
            }
            (id, result)
        });
    }
    let mut dumps = BTreeMap::new();
    while let Some(joined) = tasks.join_next().await {
        if let Ok((id, result)) = joined {
            if let Ok(dump) = &result {
                history::record_dump(&mut ledger::lock(&run.ledger), &id, dump);
            }
            dumps.insert(id, result);
        }
    }
    if save {
        let directory = run.run_dir.join("dumps");
        let _ = std::fs::create_dir_all(&directory);
        for (id, dump) in &dumps {
            let value = match dump {
                Ok(value) => value.clone(),
                Err(error) => json!({ "error": error }),
            };
            if let Ok(bytes) = serde_json::to_vec(&value) {
                let _ = std::fs::write(directory.join(format!("{id}.json")), bytes);
            }
        }
    }
    dumps
}

/// Verification rounds until every view matches or the timeout ends.
async fn converge(run: &Arc<Run>, _exec: &Arc<Exec>) {
    let started = Instant::now();
    let deadline = started + Duration::from_secs(run.config.convergence.timeout_s);
    let mut rounds = 0;
    let mut dumps;
    let mut verification;
    loop {
        rounds += 1;
        dumps = dump_all(run, false).await;
        verification = {
            let ledger = ledger::lock(&run.ledger);
            verify::verify(&run.plan, &ledger, &dumps, None)
        };
        let hard = verification.hard_count();
        // The fault bots' end state, judged the same way against their own
        // ledger; the run converges once they match too.
        let bot_hard = run
            .faults
            .as_ref()
            .map_or(0, |faults| faults.verify_bots(&dumps));
        // The moderation step's checks, on the same views.
        let moderation_hard = run.moderation.as_ref().map_or(0, |moderation| {
            let ledger = ledger::lock(&run.ledger);
            moderation.verify_round(&ledger, &run.plan, &dumps)
        });
        println!(
            "[{}] convergence round {rounds}: {hard} hard findings ({} total){}{} after {}s",
            clock(),
            verification.findings.len(),
            if run.faults.is_some() {
                format!(", {bot_hard} hard on the fault bots")
            } else {
                String::new()
            },
            if run.moderation.is_some() {
                format!(", {moderation_hard} hard in moderation")
            } else {
                String::new()
            },
            started.elapsed().as_secs()
        );
        if hard == 0 && bot_hard == 0 && moderation_hard == 0 {
            let mut outcome = run
                .outcome
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            outcome.converged_after_ms =
                Some(u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX));
            break;
        }
        if Instant::now() + Duration::from_secs(run.config.convergence.poll_s) >= deadline {
            break;
        }
        tokio::time::sleep(Duration::from_secs(run.config.convergence.poll_s)).await;
    }
    // Keep the views the verdict reads.
    let directory = run.run_dir.join("dumps");
    let _ = std::fs::create_dir_all(&directory);
    for (id, dump) in &dumps {
        let value = match dump {
            Ok(value) => value.clone(),
            Err(error) => json!({ "error": error }),
        };
        if let Ok(bytes) = serde_json::to_vec(&value) {
            let _ = std::fs::write(directory.join(format!("{id}.json")), bytes);
        }
    }
    let mut outcome = run
        .outcome
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    outcome.rounds = rounds;
    outcome.verification = verification;
    drop(outcome);
    // Whether the devices that missed their catch-up deadline matched in
    // the end.
    if let Some(chaos) = &run.chaos {
        let ledger = ledger::lock(&run.ledger);
        chaos.end_check(&ledger, &dumps);
    }
    // The dumps stay for the file round's final verification.
    *DUMPS
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(dumps);
}

static DUMPS: Mutex<Option<BTreeMap<String, Result<Value, String>>>> = Mutex::new(None);

/// Fetches and hashes every expected file on every device that shows its
/// message, then verifies once more with the results.
async fn verify_files(run: &Arc<Run>) {
    let fetches = {
        let ledger = ledger::lock(&run.ledger);
        let outcome = run
            .outcome
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        verify::attachment_plan(&run.config, &ledger, &outcome.verification)
    };
    let total: usize = fetches.values().map(Vec::len).sum();
    println!(
        "[{}] fetching {total} files across {} devices",
        clock(),
        fetches.len()
    );
    let mut results: AttachmentResults = BTreeMap::new();
    let mut pending = fetches;
    for round in 0..2 {
        if pending.is_empty() {
            break;
        }
        if round > 0 {
            println!(
                "[{}] retrying {} failed fetches",
                clock(),
                pending.values().map(Vec::len).sum::<usize>()
            );
            tokio::time::sleep(Duration::from_secs(20)).await;
        }
        let slots = Arc::new(tokio::sync::Semaphore::new(6));
        let mut tasks = tokio::task::JoinSet::new();
        for (device, list) in std::mem::take(&mut pending) {
            let run = Arc::clone(run);
            let slots = Arc::clone(&slots);
            tasks.spawn(async move {
                let _slot = slots.acquire_owned().await;
                fetch_on_device(&run, &device, &list).await
            });
        }
        while let Some(joined) = tasks.join_next().await {
            let Ok(device_results) = joined else { continue };
            for (key, outcome) in device_results {
                if outcome.is_err() && round == 0 {
                    pending
                        .entry(key.0.clone())
                        .or_default()
                        .push((key.1.clone(), key.2.clone()));
                }
                results.insert(key, outcome);
            }
        }
    }
    let dumps = DUMPS
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .take()
        .unwrap_or_default();
    let verification = {
        let ledger = ledger::lock(&run.ledger);
        verify::verify(&run.plan, &ledger, &dumps, Some(&results))
    };
    let failed = results.values().filter(|outcome| outcome.is_err()).count();
    println!(
        "[{}] files: {} fetched, {failed} failed",
        clock(),
        results.len() - failed
    );
    let serializable: Vec<Value> = results
        .iter()
        .map(|((device, nonce, file), outcome)| match outcome {
            Ok((sha256, size)) => json!({ "device": device, "item": nonce, "file": file, "sha256": sha256, "size": size }),
            Err(error) => json!({ "device": device, "item": nonce, "file": file, "error": error }),
        })
        .collect();
    write_json(&run.run_dir.join("files.json"), &serializable);
    run.outcome
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .verification = verification;
}

async fn fetch_on_device(
    run: &Arc<Run>,
    device: &str,
    list: &[(String, String)],
) -> Vec<((String, String, String), Result<(String, u64), String>)> {
    let (items, keys): (Vec<Value>, Vec<(String, String, String)>) = {
        let ledger = ledger::lock(&run.ledger);
        let account = ledger
            .devices
            .get(device)
            .map(|record| record.account.clone())
            .unwrap_or_default();
        list.iter()
            .filter_map(|(item_nonce, file)| {
                let item = ledger.items.get(item_nonce)?;
                let value = if item.kind == "dm" {
                    let other = if item.from == account {
                        item.to.clone().unwrap_or_default()
                    } else {
                        item.from.clone()
                    };
                    json!({
                        "key": format!("{item_nonce}/{file}"),
                        "kind": "dm",
                        "peer": ledger.account_id(&other),
                        "nonce": item_nonce,
                        "fileName": file,
                    })
                } else {
                    let space = ledger
                        .spaces
                        .get(item.space.as_deref().unwrap_or_default())?;
                    json!({
                        "key": format!("{item_nonce}/{file}"),
                        "kind": "space",
                        "spaceId": space.space_id,
                        "channelId": item.channel,
                        "nonce": item_nonce,
                        "fileName": file,
                    })
                };
                Some((value, (device.to_owned(), item_nonce.clone(), file.clone())))
            })
            .unzip()
    };
    let mut results = Vec::new();
    let Some(slot) = run.fleet.slot(device) else {
        return results;
    };
    let timeout = Duration::from_secs(run.config.timeouts.attachment_s);
    for (chunk, chunk_keys) in items.chunks(3).zip(keys.chunks(3)) {
        if !run.fleet.wait_online(&slot, Duration::from_secs(90)).await {
            for key in chunk_keys {
                results.push((key.clone(), Err("bot offline".to_owned())));
            }
            continue;
        }
        let bot = slot.as_ref();
        let outcomes = verify_chunk(chunk, |mut request| async move {
            let budget = timeout.saturating_sub((timeout / 10).min(Duration::from_secs(5)));
            request["timeoutMs"] = json!(budget.as_millis().min(180_000));
            run.fleet
                .call(bot, "fetch_verify", json!({"items": [request]}), timeout)
                .await
                .map(|answer| answer.result)
                .map_err(|error| format!("fetch_verify: {}", error.code()))
        })
        .await;
        results.extend(chunk_keys.iter().cloned().zip(outcomes));
    }
    results
}

// Keep the bot's three-worker concurrency, with an independent reply and
// deadline for each file. A late export can only put its own key on retry.
async fn verify_chunk<F: Future<Output = Result<Value, String>>>(
    items: &[Value],
    fetch: impl Fn(Value) -> F,
) -> Vec<Result<(String, u64), String>> {
    let one = |index: usize| check_file(&items[index], fetch(items[index].clone()));
    async fn check_file(
        item: &Value,
        reply: impl Future<Output = Result<Value, String>>,
    ) -> Result<(String, u64), String> {
        let answer = reply.await?;
        let result = &answer["results"][0];
        if result["key"] != item["key"] {
            return Err("fetch_verify: missing or mismatched key".to_owned());
        }
        if result["ok"] != true {
            return Err(format!(
                "{} {}",
                result["error"].as_str().unwrap_or_default(),
                result["detail"].as_str().unwrap_or_default()
            ));
        }
        match (result["sha256"].as_str(), result["size"].as_u64()) {
            (Some(hash), Some(size)) => Ok((hash.to_owned(), size)),
            _ => Err("fetch_verify: incomplete hash result".to_owned()),
        }
    }
    match items.len() {
        1 => vec![one(0).await],
        2 => {
            let (a, b) = tokio::join!(one(0), one(1));
            vec![a, b]
        }
        3 => {
            let (a, b, c) = tokio::join!(one(0), one(1), one(2));
            vec![a, b, c]
        }
        _ => unreachable!("nonempty chunks of at most three files"),
    }
}

/// A collected remote bot log (`hosts/<host>/<device>/bot.log`), when the
/// device's own local log is not where it runs.
fn collected_bot_log(run: &Run, device: &str) -> Option<String> {
    let hosts = std::fs::read_dir(run.run_dir.join("hosts")).ok()?;
    for host in hosts.flatten() {
        let path = host.path().join(device).join("bot.log");
        if let Ok(text) = std::fs::read_to_string(path) {
            return Some(text);
        }
    }
    None
}

/// Scans the bots' logs for panics the events missed (a panic outside a
/// command task, or one that killed the process).
fn log_panics(run: &Run) -> Vec<Finding> {
    let mut findings = Vec::new();
    let reported: std::collections::BTreeSet<String> = ledger::lock(&run.ledger)
        .incidents
        .iter()
        .filter(|incident| incident.kind == "panic")
        .map(|incident| incident.device.clone())
        .collect();
    for slot in run.fleet.slots() {
        let mut text = std::fs::read_to_string(&slot.stderr).unwrap_or_default();
        if slot.host.is_ssh() {
            text.push('\n');
            text.push_str(&collected_bot_log(run, &slot.id).unwrap_or_default());
        }
        let panics: Vec<&str> = text
            .lines()
            .filter(|line| line.contains("PANIC") || line.contains("panicked at"))
            .collect();
        if panics.is_empty() || reported.contains(&slot.id) {
            continue;
        }
        findings.push(Finding {
            category: "panic_in_log".to_owned(),
            hard: true,
            device: Some(slot.id.clone()),
            account: None,
            item: None,
            detail: format!(
                "{} panic lines; first: {}",
                panics.len(),
                panics[0].chars().take(400).collect::<String>()
            ),
        });
    }
    findings
}

/// The warning and error lines of every bot log, by pattern, most frequent
/// first.
fn log_warnings(run: &Run) -> Vec<report::WarningPattern> {
    let mut patterns: BTreeMap<String, report::WarningPattern> = BTreeMap::new();
    for slot in run.fleet.slots() {
        let log = std::fs::read_to_string(&slot.log)
            .ok()
            .or_else(|| collected_bot_log(run, &slot.id));
        let Some(log) = log else {
            continue;
        };
        for line in log.lines() {
            let Some(pattern) = report::warning_pattern(line) else {
                continue;
            };
            let entry = patterns
                .entry(pattern.clone())
                .or_insert_with(|| report::WarningPattern {
                    pattern,
                    count: 0,
                    devices: Vec::new(),
                    example: line.chars().take(600).collect(),
                });
            entry.count += 1;
            if !entry.devices.contains(&slot.id) {
                entry.devices.push(slot.id.clone());
            }
        }
    }
    let mut patterns: Vec<report::WarningPattern> = patterns.into_values().collect();
    patterns.sort_by(|left, right| right.count.cmp(&left.count));
    patterns
}

/// Prints the scaling line of two bloat runs' reports.
fn compare_scaling(before: &Path, after: &Path) -> ExitCode {
    let read = |path: &Path| -> Result<bloat::angles::Scaling, String> {
        let text = std::fs::read_to_string(path)
            .map_err(|error| format!("{}: {error}", path.display()))?;
        let report: Value =
            serde_json::from_str(&text).map_err(|error| format!("{}: {error}", path.display()))?;
        bloat::angles::Scaling::from_report(&report)
            .ok_or_else(|| format!("{}: no bloat.angles.scaling", path.display()))
    };
    match (read(before), read(after)) {
        (Ok(before), Ok(after)) => {
            println!("{}", bloat::angles::scaling_slope(&before, &after));
            ExitCode::SUCCESS
        }
        (Err(error), _) | (_, Err(error)) => {
            eprintln!("yappers-swarm: {error}");
            ExitCode::from(2)
        }
    }
}

/// The bloat preset the flags name: `--bloat-quick`, or `--bloat` with its
/// `--profile`.
fn bloat_preset_config(args: &SwarmArgs) -> crate::config::BloatConfig {
    match (args.bloat_quick, args.profile.as_deref()) {
        (true, _) => crate::config::BloatConfig::quick(),
        (false, Some("light")) => crate::config::BloatConfig::light(),
        (false, Some("quiet")) => crate::config::BloatConfig::quiet(),
        (false, _) => crate::config::BloatConfig::heavy(),
    }
}

/// The bloat flags over the loaded configuration, then what follows from
/// them: the window, the convergence rounds and, on the operator's pkarr
/// relay, paced bot starts.
fn apply_bloat_flags(args: &SwarmArgs, config: &mut Config) -> Result<(), String> {
    let bloat = &mut config.bloat;
    if let Some(rate) = args.rate {
        bloat.rate_per_s = rate;
    }
    if let Some(minutes) = args.duration_min {
        bloat.duration_s = minutes * 60;
    }
    if let Some(members) = args.members {
        bloat.members = members;
    }
    if let Some(channels) = args.channels {
        bloat.channels = channels;
    }
    if let Some(every) = args.ban_every_s {
        bloat.ban_every_s = every;
    }
    if let Some(share) = args.large_share {
        bloat.large_share = share;
    }
    if let Some(budget) = args.disk_budget_gb {
        bloat.disk_budget_gb = budget;
    }
    if let Some(history) = &args.history {
        bloat.history.clone_from(history);
    }
    if args.prune_blobs {
        bloat.prune_blobs = true;
    }
    if !args.bloat_set.is_empty() {
        let mut fields = serde_json::Map::new();
        for setting in &args.bloat_set {
            let (field, value) = setting
                .split_once('=')
                .ok_or_else(|| format!("--bloat-set {setting}: expected FIELD=VALUE"))?;
            let value = serde_json::from_str::<Value>(value)
                .unwrap_or_else(|_| Value::String(value.to_owned()));
            fields.insert(field.to_owned(), value);
        }
        *config = Config::merged(
            config.clone(),
            Some(json!({ "bloat": Value::Object(fields) })),
        )?;
    }
    let bloat = &config.bloat;
    config.activity.duration_s = bloat.duration_s;
    config.convergence.timeout_s = bloat.digest_timeout_s;
    config.convergence.poll_s = bloat.digest_poll_s;
    if config.network.pkarr == "public" && !config.local_only() {
        config.activity.spawn_interval_ms = bloat.public_pkarr_spawn_interval_ms;
    }
    Ok(())
}

fn finish(run: &Arc<Run>, interrupted: bool) -> ExitCode {
    if run
        .config
        .coverage
        .iter()
        .any(|rank| matches!(rank, 9 | 20))
    {
        for slot in run.fleet.slots() {
            let _ = std::fs::remove_file(slot.work_dir.join("recovery-words"));
        }
    }
    ledger::lock(&run.ledger).end_phases();
    let mut resources = run
        .resources
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .clone();
    for slot in run.fleet.slots() {
        if !slot.is_remote() {
            resources.entry(slot.id.clone()).or_default().data_dir_bytes =
                resources::dir_size(&slot.data_dir);
        }
    }
    let mut hosts_report = run
        .hosts_report
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .clone();
    run.hosts.collect(&run.run_dir, &mut hosts_report);
    let mut outcome = run
        .outcome
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let mut extra = std::mem::take(&mut outcome.extra);
    for error in run.fleet.shutdown_errors() {
        extra.push(Finding {
            category: "remote_cleanup_failed".to_owned(),
            hard: true,
            device: None,
            account: None,
            item: None,
            detail: error,
        });
    }
    extra.extend(log_panics(run));
    // A spammer bot's own incidents go to the Spam section; they fail
    // nothing there or here.
    let spammer_incidents = run.spam.as_ref().map(|spam| {
        extra.retain(|finding| {
            !finding
                .device
                .as_deref()
                .is_some_and(|device| spam.plan.is_spammer_device(device))
        });
        let mut ledger = ledger::lock(&run.ledger);
        let (spammers, honest): (Vec<_>, Vec<_>) = std::mem::take(&mut ledger.incidents)
            .into_iter()
            .partition(|incident| spam.plan.is_spammer_device(&incident.device));
        ledger.incidents = honest;
        spammers
    });
    let devices: Vec<String> = run
        .plan
        .devices
        .iter()
        .map(|device| device.id.clone())
        .collect();
    let voice_stats = voice::load_stats(
        &run.run_dir.join("bots"),
        &run.run_dir.join("hosts"),
        &devices,
        &run.fleet.device_clock_offsets(),
    );
    let (voice_report, voice_findings) = {
        let ledger = ledger::lock(&run.ledger);
        voice::analyze(&run.config, &ledger, &voice_stats, now_ms())
    };
    extra.extend(voice_findings);
    write_json(&run.run_dir.join("voice.json"), &voice_report);
    let ledger = ledger::lock(&run.ledger);
    // The chaos episodes' findings are the run's.
    let chaos_report = run
        .chaos
        .as_ref()
        .map(|chaos| chaos::analysis::analyze(chaos, &ledger));
    if let Some(chaos_report) = &chaos_report {
        extra.extend(chaos_report.findings.iter().cloned());
    }
    // So are the faults' (`fault_not_exercised`, the fault bots' end state).
    let faults_report = run
        .faults
        .as_ref()
        .map(|faults| faults::analysis::analyze(faults, &ledger, &outcome.verification));
    if let Some(faults_report) = &faults_report {
        extra.extend(faults_report.findings.iter().cloned());
    }
    // So are the moderation step's.
    let moderation_report = run
        .moderation
        .as_ref()
        .map(|moderation| moderation::analysis::analyze(moderation, &ledger));
    if let Some(moderation_report) = &moderation_report {
        extra.extend(moderation_report.findings.iter().cloned());
    }
    // So are the mirror step's.
    let mirror_report = run
        .mirror
        .as_ref()
        .map(|step| mirror::analysis::analyze(step));
    if let Some(mirror_report) = &mirror_report {
        extra.extend(mirror_report.findings.iter().cloned());
    }
    // And the life loop's; its resource budgets are read here, where the
    // samples are complete.
    let life_report = run.life.as_ref().map(|life| {
        let snapshot = life.snapshot();
        life::analysis::analyze(life, &snapshot, &resources)
    });
    if let Some(life_report) = &life_report {
        extra.extend(life_report.findings.iter().cloned());
    }
    // The intensive step's detectors read everything else's findings first.
    let intensive_report = run.intensive.as_ref().map(|step| {
        let offsets = run.fleet.device_clock_offsets();
        let logs: BTreeMap<String, (String, i64)> = run
            .fleet
            .slots()
            .filter_map(|slot| {
                let text = if slot.is_remote() {
                    collected_bot_log(run, &slot.id)?
                } else {
                    std::fs::read_to_string(&slot.log).ok()?
                };
                Some((
                    slot.id.clone(),
                    (text, offsets.get(&slot.id).copied().unwrap_or(0)),
                ))
            })
            .collect();
        let mut others = outcome.verification.findings.clone();
        others.extend(extra.iter().cloned());
        let report = intensive::analyze(step, &ledger, &others, &logs);
        let own = report.findings.clone();
        (report, own)
    });
    if let Some((_, own)) = &intensive_report {
        extra.extend(own.iter().cloned());
    }
    // The busy Space's own findings, crashes of its bots with their logs' last lines.
    let busy_report = run.busy.as_ref().map(|step| {
        let logs: BTreeMap<String, String> = run
            .fleet
            .slots()
            .filter_map(|slot| {
                let text = if slot.is_remote() {
                    collected_bot_log(run, &slot.id)?
                } else {
                    std::fs::read_to_string(&slot.log).ok()?
                };
                Some((slot.id.clone(), text))
            })
            .collect();
        step.analyze(&ledger, &logs)
    });
    if let Some((_, findings)) = &busy_report {
        extra.extend(findings.iter().cloned());
    }
    // Bloat findings use the same totals, category map/table and finding list as every
    // other stage. Its attachment below only adds the detailed section.
    let bloat_report = run.bloat.as_ref().map(|bloat| {
        let mut report = bloat::analysis::analyze(bloat, &ledger);
        if run.config.coverage.contains(&14) {
            bloat::analysis::budgets(&mut report, &run.config.bloat, &resources);
        }
        report
    });
    if let Some(report) = &bloat_report {
        extra.extend(report.findings.iter().cloned());
    }
    let (mut pass, mut json_report, mut markdown) = report::build(&report::ReportInput {
        config: &run.config,
        plan: &run.plan,
        ledger: &ledger,
        verification: &outcome.verification,
        resources: &resources,
        converged_after_ms: outcome.converged_after_ms,
        convergence_rounds: outcome.rounds,
        run_id: &run.run_id,
        interrupted,
        extra_findings: &extra,
        warnings: &log_warnings(run),
        voice: &voice_report,
        hosts: run.hosts.configured().then_some(&hosts_report),
    });
    if let Some(spam) = &run.spam {
        let record = spam.ledger_snapshot();
        let spam_report = spam::analysis::analyze(&spam::analysis::Inputs {
            spam,
            record: &record,
            ledger: &ledger,
            spammer_incidents: spammer_incidents.unwrap_or_default(),
        });
        spam::analysis::attach(
            &spam_report,
            spam,
            &mut pass,
            &mut json_report,
            &mut markdown,
        );
        write_json(&run.run_dir.join("spam-ledger.json"), &record);
    }
    if let (Some(faults), Some(faults_report)) = (&run.faults, &faults_report) {
        faults::analysis::attach(faults_report, &mut pass, &mut json_report, &mut markdown);
        write_json(&run.run_dir.join("faults-ledger.json"), &faults.records());
        for fault in &faults_report.faults {
            println!("[{}] fault {}: {}", clock(), fault.kind, fault.verdict);
        }
    }
    if let (Some(moderation), Some(moderation_report)) = (&run.moderation, &moderation_report) {
        moderation::analysis::attach(
            moderation_report,
            &mut pass,
            &mut json_report,
            &mut markdown,
        );
        write_json(
            &run.run_dir.join("moderation-ledger.json"),
            &moderation.records(),
        );
        println!(
            "[{}] moderation: {} ({} false positives, {} false negatives, {} findings)",
            clock(),
            if moderation_report.pass {
                "PASS"
            } else {
                "FAIL"
            },
            moderation_report.false_positives,
            moderation_report.false_negatives,
            moderation_report.findings.len()
        );
    }
    if let (Some(step), Some(mirror_report)) = (&run.mirror, &mirror_report) {
        mirror::analysis::attach(mirror_report, &mut pass, &mut json_report, &mut markdown);
        write_json(&run.run_dir.join("mirror-ledger.json"), &step.record());
        println!(
            "[{}] mirror: {} ({} findings, {} hard)",
            clock(),
            if mirror_report.pass { "PASS" } else { "FAIL" },
            mirror_report.findings.len(),
            mirror_report
                .findings
                .iter()
                .filter(|finding| finding.hard)
                .count()
        );
    }
    if let (Some(step), Some(life_report)) = (&run.life, &life_report) {
        life::analysis::attach(
            life_report,
            step,
            &mut pass,
            &mut json_report,
            &mut markdown,
        );
        write_json(&run.run_dir.join("life-ledger.json"), &step.snapshot());
        println!(
            "[{}] life: {} ({} actions, {} findings, {} hard)",
            clock(),
            if life_report.pass { "PASS" } else { "FAIL" },
            life_report
                .actions
                .values()
                .map(|stats| stats.count)
                .sum::<u64>(),
            life_report.findings.len(),
            life_report
                .findings
                .iter()
                .filter(|finding| finding.hard)
                .count()
        );
    }
    if let (Some(bloat), Some(bloat_report)) = (&run.bloat, &bloat_report) {
        bloat::analysis::attach(
            bloat,
            bloat_report,
            &mut pass,
            &mut json_report,
            &mut markdown,
        );
        write_json(&run.run_dir.join("bloat-ledger.json"), &*bloat.records());
        println!(
            "[{}] bloat: {} ({} of {} live devices equal, {} findings)",
            clock(),
            if bloat_report.pass { "PASS" } else { "FAIL" },
            bloat_report.equal_devices,
            bloat_report.live_devices,
            bloat_report.findings.len()
        );
    }
    if let (Some(step), Some((intensive_report, _))) = (&run.intensive, &intensive_report) {
        intensive::attach(
            intensive_report,
            step,
            &mut pass,
            &mut json_report,
            &mut markdown,
        );
        for verdict in &intensive_report.verdicts {
            println!(
                "[{}] intensive {}: {} ({})",
                clock(),
                verdict.detector,
                verdict.verdict,
                verdict.summary
            );
        }
    }
    if let (Some(step), Some((busy_report, findings))) = (&run.busy, &busy_report) {
        write_json(&run.run_dir.join("busy.json"), busy_report);
        write_json(&run.run_dir.join("busy-ledger.json"), &*step.records());
        json_report["busy"] = busy_report.clone();
        let section = busy::Busy::markdown(busy_report, findings);
        match markdown.find("\n## Phases") {
            Some(at) => markdown.insert_str(at, &format!("\n{section}")),
            None => markdown.push_str(&section),
        }
    }
    if let (Some(chaos), Some(chaos_report)) = (&run.chaos, &chaos_report) {
        chaos::analysis::attach(chaos_report, &mut pass, &mut json_report, &mut markdown);
        write_json(&run.run_dir.join("chaos-ledger.json"), &chaos.records());
        for episode in &chaos_report.episodes {
            println!(
                "[{}] chaos {} {}: {}",
                clock(),
                episode.id,
                episode.kind,
                episode.verdict
            );
        }
    }
    if let Some(observer) = run
        .observer_result
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .clone()
    {
        write_json(&run.run_dir.join("observer.json"), &observer);
        json_report["observer"] = observer;
    }
    write_json(&run.run_dir.join("ledger.json"), &*ledger);
    let seen: BTreeMap<String, BTreeMap<String, u64>> =
        ledger
            .seen
            .iter()
            .fold(BTreeMap::new(), |mut seen, ((device, nonce), at)| {
                seen.entry(nonce.clone())
                    .or_default()
                    .insert(device.clone(), *at);
                seen
            });
    write_json(&run.run_dir.join("seen.json"), &seen);
    drop(ledger);
    write_json(&run.run_dir.join("report.json"), &json_report);
    if let Err(error) = std::fs::write(run.run_dir.join("report.md"), &markdown) {
        eprintln!("yappers-swarm: report.md: {error}");
    }
    run.log
        .write(&json!({ "at": now_ms(), "event": "done", "pass": pass }));
    let summary = &json_report["summary"];
    println!(
        "[{}] {}: {} hard findings, {} soft; report {}",
        clock(),
        summary["verdict"].as_str().unwrap_or_default(),
        summary["hardFindings"],
        summary["softFindings"],
        run.run_dir.join("report.md").display()
    );
    if interrupted {
        ExitCode::from(2)
    } else if pass {
        ExitCode::SUCCESS
    } else {
        ExitCode::from(1)
    }
}

#[cfg(test)]
mod tests {
    use clap::Parser;

    use super::{
        SwarmArgs, bloat_preset_config, parse_bot_exe_map, remote_unsupported, validate_coverage,
    };
    use crate::config::Config;
    #[tokio::test]
    async fn a_pending_export_does_not_discard_other_hashes() {
        use serde_json::json;
        let items = ["a", "b", "c"].map(|key| json!({"key": key}));
        let results = super::verify_chunk(&items, |item| async move {
            if item["key"] == "b" {
                return Err("timeout".to_owned());
            }
            Ok(json!({"results": [{"key": item["key"], "ok": true,
                "sha256": format!("hash-{}", item["key"].as_str().unwrap()), "size": 12}]}))
        })
        .await;
        assert_eq!(
            results,
            [
                Ok(("hash-a".into(), 12)),
                Err("timeout".into()),
                Ok(("hash-c".into(), 12)),
            ]
        );
    }

    fn parse(flags: &[&str]) -> Result<SwarmArgs, clap::Error> {
        SwarmArgs::try_parse_from(std::iter::once("yappers-swarm").chain(flags.iter().copied()))
    }

    #[test]
    fn the_intensive_flags_parse_a_duration_and_refuse_other_presets() {
        let args = parse(&["--intensive", "--duration", "10m"]).unwrap();
        assert!(args.intensive);
        assert_eq!(args.duration, Some(600));
        assert_eq!(super::parse_duration("2h"), Ok(7_200));
        assert_eq!(super::parse_duration("5400"), Ok(5_400));
        assert!(super::parse_duration("1m").is_err());
        assert!(super::parse_duration("10x").is_err());
        // `--duration` alone parses (the busy run takes it too); `run` refuses it without
        // `--intensive` or `--busy`.
        let alone = parse(&["--duration", "10m"]).unwrap();
        assert!(!alone.intensive && !alone.busy);
        assert_eq!(alone.duration, Some(600));
        assert!(parse(&["--busy", "--duration", "10m"]).is_ok());
        for other in ["--life", "--smoke", "--chaos", "--faults", "--bloat"] {
            assert!(parse(&["--intensive", other]).is_err(), "{other}");
        }
        let config = crate::config::Config::intensive(600);
        assert!(config.intensive.enabled && config.life.enabled);
        assert_eq!(config.activity.duration_s, 600);
    }

    #[test]
    fn life_mode_can_run_on_hosts() {
        let args = parse(&["--life"]).unwrap();
        assert_eq!(remote_unsupported(&args, &Config::life()), None);
        let mut mirror = Config::smoke();
        mirror.mirror.enabled = true;
        assert!(remote_unsupported(&args, &mirror).is_some());
    }

    #[test]
    fn every_probe_rank_passes_the_validator_and_an_unknown_rank_is_refused() {
        for rank in super::coverage::COVERAGE_RANKS {
            let config = Config {
                coverage: vec![*rank],
                ..Config::default()
            };
            assert_eq!(validate_coverage(&config, false), Ok(()), "rank {rank}");
        }
        let unknown = Config {
            coverage: vec![99],
            ..Config::default()
        };
        let message = validate_coverage(&unknown, false).expect_err("rank 99 is refused");
        assert!(message.contains("99"), "{message}");
        assert!(message.contains("not implemented"), "{message}");
        let bloat_without_rank_14 = Config {
            coverage: vec![14],
            ..Config::default()
        };
        assert!(validate_coverage(&bloat_without_rank_14, false).is_err());
        let bloat = Config {
            coverage: vec![14],
            bloat: crate::config::BloatConfig {
                enabled: true,
                ..Default::default()
            },
            ..Config::default()
        };
        assert_eq!(validate_coverage(&bloat, false), Ok(()));
    }

    #[test]
    fn the_coverage_flag_parses_every_probe_rank() {
        for rank in super::coverage::COVERAGE_RANKS {
            let value = rank.to_string();
            assert_eq!(
                parse(&["--coverage", &value]).unwrap().coverage,
                [*rank],
                "rank {rank}"
            );
        }
    }

    #[test]
    fn every_probe_name_parses_to_an_implemented_rank() {
        for (name, rank) in super::NAMED_COVERAGE_RANKS {
            assert_eq!(parse(&["--coverage", name]).unwrap().coverage, [rank]);
            assert!(super::coverage::implements(rank), "{name}");
        }
    }

    #[test]
    fn the_pkarr_flag_takes_local_or_public() {
        assert_eq!(parse(&[]).unwrap().pkarr, None);
        for value in ["local", "public"] {
            assert_eq!(
                parse(&["--pkarr", value]).unwrap().pkarr.as_deref(),
                Some(value)
            );
        }
        let error = parse(&["--pkarr", "n0"]).expect_err("refused");
        assert_eq!(error.kind(), clap::error::ErrorKind::InvalidValue);
    }

    #[test]
    fn share_links_and_friend_code_take_their_values() {
        let args = parse(&[
            "--share-links",
            "C:/runs/links.jsonl",
            "--friend-code",
            "YAPPERS:ABC",
        ])
        .unwrap();
        assert_eq!(
            args.share_links.as_deref(),
            Some(std::path::Path::new("C:/runs/links.jsonl"))
        );
        assert_eq!(args.friend_code.as_deref(), Some("YAPPERS:ABC"));
    }

    #[test]
    fn the_bot_binary_map_is_per_device_and_refuses_unknown_keys() {
        let map = parse_bot_exe_map(r#"{"default":"new.exe","devices":{"xv-a-old-d1":"old.exe"}}"#)
            .unwrap();
        assert_eq!(
            map.default.as_deref(),
            Some(std::path::Path::new("new.exe"))
        );
        assert_eq!(
            map.devices
                .get("xv-a-old-d1")
                .map(std::path::PathBuf::as_path),
            Some(std::path::Path::new("old.exe"))
        );
        assert!(parse_bot_exe_map(r#"{"bots":{"a":"b"}}"#).is_err());
    }

    #[test]
    fn the_cross_version_flag_takes_one_scenario_and_refuses_a_preset() {
        for value in ["a", "b", "c", "all"] {
            assert_eq!(
                parse(&["--cross-version", value])
                    .unwrap()
                    .cross_version
                    .as_deref(),
                Some(value)
            );
        }
        assert!(parse(&["--cross-version", "d"]).is_err());
        for preset in [
            "--smoke",
            "--faults",
            "--chaos",
            "--bloat",
            "--mirror-smoke",
        ] {
            let error = parse(&["--cross-version", "a", preset]).expect_err("refused");
            assert_eq!(error.kind(), clap::error::ErrorKind::ArgumentConflict);
        }
    }

    #[test]
    fn the_quiet_profile_keeps_lights_load_per_member_on_fewer_bots() {
        let error = parse(&["--bloat", "--profile", "loud"]).expect_err("refused");
        assert_eq!(error.kind(), clap::error::ErrorKind::InvalidValue);
        let light = bloat_preset_config(&parse(&["--bloat", "--profile", "light"]).unwrap());
        let quiet = bloat_preset_config(&parse(&["--bloat", "--profile", "quiet"]).unwrap());
        assert_eq!(quiet.profile, "quiet");
        assert!(quiet.enabled);
        assert_eq!(
            (quiet.members, quiet.channels, quiet.duration_s),
            (8, 3, 1_200)
        );
        let per_member = |rate: f64, members: u32| rate / f64::from(members);
        assert!(
            (per_member(quiet.rate_per_s, quiet.members)
                - per_member(light.rate_per_s, light.members))
            .abs()
                < 1e-12
        );
        assert!(
            (per_member(quiet.dm_rate_per_s, quiet.members)
                - per_member(light.dm_rate_per_s, light.members))
            .abs()
                < 1e-12
        );
        assert_eq!(
            quiet.ban_every_s * u64::from(quiet.members),
            light.ban_every_s * u64::from(light.members)
        );
        assert!((quiet.attach_share - light.attach_share).abs() < f64::EPSILON);
        assert_eq!(
            bloat_preset_config(&parse(&["--bloat"]).unwrap()).profile,
            "heavy"
        );
        assert_eq!(
            bloat_preset_config(&parse(&["--bloat-quick"]).unwrap()).profile,
            "quick"
        );
    }

    #[test]
    fn presets_that_would_drop_each_other_are_refused() {
        for flags in [
            &["--spam-smoke", "--faults"][..],
            &["--faults", "--spam-smoke"],
            &["--spam-smoke", "--chaos"],
            &["--faults", "--chaos"],
            &["--smoke", "--chaos"],
            &["--bloat", "--faults"],
            &["--bloat", "--chaos"],
            &["--bloat", "--smoke"],
            &["--bloat", "--bloat-quick"],
            &["--bloat-quick", "--spam-smoke"],
            &["--mirror-smoke", "--smoke"],
            &["--mirror-smoke", "--chaos"],
            &["--mirror-smoke", "--faults"],
            &["--mirror-smoke", "--spam-smoke"],
            &["--mirror-smoke", "--bloat"],
            &["--mirror-smoke", "--bloat-quick"],
            &["--infra-off", "--mirror-smoke"],
            &["--life", "--chaos"],
            &["--life", "--faults"],
            &["--life", "--bloat"],
            &["--life", "--mirror-smoke"],
        ] {
            let error = parse(flags).expect_err("refused");
            assert_eq!(
                error.kind(),
                clap::error::ErrorKind::ArgumentConflict,
                "{flags:?}"
            );
        }
        for flags in [
            &["--faults"][..],
            &["--spam-smoke"],
            &["--chaos"],
            &["--smoke"],
            &["--smoke", "--faults"],
            &["--smoke", "--spam-smoke"],
            &["--bloat"],
            &["--bloat-quick"],
            &["--mirror-smoke"],
            &["--mirror-smoke", "--seed", "7"],
            &["--life"],
            &["--smoke", "--life"],
            &["--life", "--seed", "7"],
            &["--bloat", "--profile", "light", "--rate", "1"],
            &["--bloat", "--profile", "quiet"],
            &["--compare-scaling", "a.json", "b.json"],
            &[
                "--bloat",
                "--bloat-set",
                "flaky_share=0.3",
                "--bloat-set",
                "history=from_grant",
            ],
            &[],
        ] {
            assert!(parse(flags).is_ok(), "{flags:?}");
        }
    }
}
