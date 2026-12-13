//! One headless Yappers device.
//!
//! The bot opens the real app core over its own data directory through
//! `hub-desktop`'s test-only `swarm_hooks` (the same `DesktopState` the
//! Tauri commands drive), starts the app's background services, and then
//! serves the JSON-lines protocol of [`crate::protocol`]: each request line
//! on stdin runs as its own task and is answered on stdout; the
//! [`watcher`] reports every item marker the device reads for the first
//! time. Everything else goes to the bot's own log file. What the watcher
//! and the commands cost the process is kept apart ([`busy`]).

mod bloat;
mod busy;
mod commands;
mod covers;
mod features;
pub use features::SPACE_LINK_PREFIX;
mod expressions;
mod faults;
mod hosted;
mod intensive;
mod local_ai;
mod mac_keychain;
mod mem_map;
#[cfg(feature = "mem-profile")]
pub mod mem_profile;
mod mirror;
mod moderation;
mod seeder;
mod soundboard;
mod spam;
mod speed;
mod threads;
mod view;
mod watcher;

use std::{
    io::{BufRead, Write},
    path::PathBuf,
    process::ExitCode,
    sync::{Arc, Mutex},
    time::Duration,
};

use clap::Parser;
use hub_desktop_lib::swarm_hooks::{self, CommandError, DesktopState, DesktopStateError};
use serde::Serialize;
use serde_json::{Value, json};
use tokio::sync::{Notify, mpsc};

use crate::{now_ms, protocol};

#[derive(Debug, Parser)]
#[command(
    name = "yappers-bot",
    about = "One headless Yappers device for the bot swarm"
)]
pub struct BotArgs {
    /// This device's name in the run (log lines and events carry it).
    #[arg(long)]
    pub name: String,
    /// The app's data directory for this device.
    #[arg(long)]
    pub data_dir: PathBuf,
    /// Scratch space for generated attachments and saved files.
    #[arg(long)]
    pub work_dir: PathBuf,
    /// The log file (appended).
    #[arg(long)]
    pub log: PathBuf,
    /// The app's resource directory (where a bundled signed mailbox catalog
    /// is found); `HUB_MAILBOX_CATALOG` takes precedence.
    #[arg(long)]
    pub resource_dir: Option<PathBuf>,
    #[arg(long, default_value_t = 4)]
    pub worker_threads: usize,
    #[arg(long, default_value = "info,mainline=error")]
    pub log_filter: String,
    /// How often the watcher rereads every conversation and channel even
    /// without an invalidation.
    #[arg(long, default_value_t = 15_000)]
    pub poll_ms: u64,
    /// Opens the app on its relay-only transport (`EndpointMode::RelayOnly`).
    #[arg(long)]
    pub relay_only: bool,
}

/// The bot binary's entry point.
#[must_use]
pub fn main_entry() -> ExitCode {
    let started = std::time::Instant::now();
    let args = BotArgs::parse();
    if let Err(error) = init_logging(&args) {
        eprintln!("yappers-bot: log file: {error}");
        return ExitCode::from(2);
    }
    install_panic_hook(args.name.clone());
    if let Err(error) = inline_mailbox_catalog(&args) {
        eprintln!("yappers-bot: {error}");
        return ExitCode::from(2);
    }
    // The in-process gateway probe builds reqwest clients, which carry no TLS provider of their own.
    let _ = rustls::crypto::ring::default_provider().install_default();
    let runtime = match tokio::runtime::Builder::new_multi_thread()
        .worker_threads(args.worker_threads.max(2))
        .thread_name("bot-worker")
        // A debug build's account and Space futures nest deep enough that a
        // tokio worker's default 2 MiB stack overflows (a release build fits).
        .thread_stack_size(8 * 1024 * 1024)
        .enable_all()
        .build()
    {
        Ok(runtime) => runtime,
        Err(error) => {
            eprintln!("yappers-bot: runtime: {error}");
            return ExitCode::from(2);
        }
    };
    #[cfg(feature = "mem-profile")]
    let profile = args.work_dir.join("mem-profile.json");
    #[cfg(feature = "mem-profile")]
    mem_profile::start(profile.clone());
    // A macOS host reached over ssh cannot use the login keychain: a dedicated keychain file,
    // when the host's env asks for one (`HUB_SWARM_MAC_KEYCHAIN`), takes the keystore's items.
    if let Err(error) = mac_keychain::prepare() {
        eprintln!("yappers-bot: mac keychain: {error}");
        return ExitCode::from(2);
    }
    // Audio lab: a headless Linux host has no OS keystore; seal the data folder's key under a
    // password instead, as yappers-server does (`HUB_SWARM_DATA_KEY_PASSWORD`).
    if let Some(password) = std::env::var_os("HUB_SWARM_DATA_KEY_PASSWORD") {
        let _ = std::fs::create_dir_all(&args.data_dir);
        let password = hub_crypto::VaultPassword::new(password.to_string_lossy().into_owned());
        if let Err(error) =
            hub_store::data_key::unlock_or_create_with_password(&args.data_dir, &password)
        {
            eprintln!("yappers-bot: data key: {error}");
            return ExitCode::from(2);
        }
    }
    let code = runtime.block_on(run(args, started));
    runtime.shutdown_timeout(Duration::from_secs(5));
    #[cfg(feature = "mem-profile")]
    mem_profile::write(&profile);
    code
}

/// The environment variable a remote bot's mailbox catalog arrives in, as the file's text:
/// the orchestrator's catalog file is on another machine (`orch::procs`).
pub const MAILBOX_CATALOG_INLINE_ENV: &str = "HUB_SWARM_MAILBOX_CATALOG_INLINE";

/// Writes an inlined mailbox catalog next to the data directory and points
/// `HUB_MAILBOX_CATALOG` at it, before any thread starts.
fn inline_mailbox_catalog(args: &BotArgs) -> Result<(), String> {
    let Ok(text) = std::env::var(MAILBOX_CATALOG_INLINE_ENV) else {
        return Ok(());
    };
    let folder = args.data_dir.parent().unwrap_or(&args.data_dir);
    std::fs::create_dir_all(folder).map_err(|error| format!("catalog folder: {error}"))?;
    let path = folder.join("mailbox-catalog.json");
    std::fs::write(&path, text).map_err(|error| format!("catalog file: {error}"))?;
    // SAFETY: called from `main_entry` before the runtime or any other thread starts, so no
    // other thread reads or writes the environment at the same time.
    unsafe {
        std::env::set_var("HUB_MAILBOX_CATALOG", &path);
        std::env::remove_var(MAILBOX_CATALOG_INLINE_ENV);
    }
    Ok(())
}

/// The path mode from the environment (`hub_net::swarm_hooks::PATH_MODE_ENV`), and the
/// sampler that keeps the path ledger's byte counts current.
fn install_path_mode() -> Result<(), String> {
    use hub_net::swarm_hooks::{PATH_MODE_ENV, PathMode, sample_paths, set_path_mode};
    let name = std::env::var(PATH_MODE_ENV).unwrap_or_default();
    let mode = PathMode::parse(&name).ok_or_else(|| format!("unknown path mode `{name}`"))?;
    set_path_mode(mode);
    tokio::spawn(async {
        loop {
            tokio::time::sleep(Duration::from_millis(500)).await;
            sample_paths();
        }
    });
    Ok(())
}

fn init_logging(args: &BotArgs) -> std::io::Result<()> {
    use tracing_subscriber::fmt::writer::MakeWriterExt;
    if let Some(parent) = args.log.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let file = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&args.log)?;
    let filter = tracing_subscriber::EnvFilter::try_new(&args.log_filter)
        .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info,mainline=error"));
    let _ = tracing_subscriber::fmt()
        .with_env_filter(filter)
        .with_writer(Mutex::new(file).and(swarm_hooks::log_writer))
        .with_ansi(false)
        .with_target(true)
        .with_thread_ids(true)
        .try_init();
    Ok(())
}

fn install_panic_hook(name: String) {
    std::panic::set_hook(Box::new(move |info| {
        let report = || {
            let backtrace = std::backtrace::Backtrace::force_capture();
            tracing::error!(target: "swarm", bot = %name, "PANIC: {info}\n{backtrace}");
            eprintln!("PANIC in bot {name}: {info}\n{backtrace}");
        };
        // The heap profiler's sampling takes std's backtrace lock too.
        #[cfg(feature = "mem-profile")]
        mem_profile::without_sampling(report);
        #[cfg(not(feature = "mem-profile"))]
        report();
    }));
}

/// The stdout side of the protocol: one JSON value per line, flushed at once.
#[derive(Clone)]
pub struct Output {
    stdout: Arc<Mutex<std::io::Stdout>>,
}

impl Output {
    fn new() -> Self {
        Self {
            stdout: Arc::new(Mutex::new(std::io::stdout())),
        }
    }

    pub fn send(&self, value: &impl Serialize) {
        let Ok(mut line) = serde_json::to_string(value) else {
            return;
        };
        line.push('\n');
        let mut stdout = self
            .stdout
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let _ = stdout.write_all(line.as_bytes());
        let _ = stdout.flush();
    }

    pub fn event(&self, value: &Value) {
        self.send(value);
    }
}

/// What every command handler reaches.
pub struct Bot {
    pub name: String,
    pub state: Arc<DesktopState>,
    pub out: Output,
    /// The app's data directory (the bloat scenario measures it).
    pub data_dir: PathBuf,
    pub work_dir: PathBuf,
    pub watcher: Arc<watcher::Watcher>,
    pub quit: Notify,
    /// Turns true as the bot shuts down: its timed loops end on it, so no
    /// timer is polled while the runtime shuts down.
    pub stopping: tokio::sync::watch::Sender<bool>,
    /// The synthetic audio device voice media opens on.
    pub voice: swarm_hooks::SyntheticVoice,
    /// The mirror revocations the app told (the mirror step reads them).
    pub mirror_revocations: mirror::Revocations,
    /// The other accounts' seeders this bot hosts (the seeder probe).
    pub seeders: seeder::Seeders,
    /// Other accounts this bot holds open in full beside its own (the account-switch probe).
    pub hosted: hosted::Hosted,
    /// What the harness's own work costs this process.
    pub busy: busy::Busy,
    /// What the start cost, read once at the ready event (`perf_stats`
    /// answers it).
    pub startup: std::sync::OnceLock<Value>,
}

/// A refused or failed command (see [`protocol::ErrorBody`]).
#[derive(Debug)]
pub struct CmdError {
    pub code: String,
    pub detail: Option<String>,
}

impl CmdError {
    pub fn new(code: &str, detail: impl Into<String>) -> Self {
        Self {
            code: code.to_owned(),
            detail: Some(detail.into()),
        }
    }

    pub fn bad_args(detail: impl Into<String>) -> Self {
        Self::new("bad_args", detail)
    }
}

impl From<DesktopStateError> for CmdError {
    fn from(error: DesktopStateError) -> Self {
        let detail = format!("{error:?}");
        let command = CommandError::from(error);
        let code = serde_json::to_value(&command)
            .ok()
            .and_then(|value| value.get("code").and_then(Value::as_str).map(str::to_owned))
            .unwrap_or_else(|| "unknown".to_owned());
        Self {
            code,
            detail: Some(detail),
        }
    }
}

pub type CmdResult = Result<Value, CmdError>;

async fn run(args: BotArgs, started: std::time::Instant) -> ExitCode {
    let out = Output::new();
    if let Err(error) = install_path_mode() {
        out.event(&json!({ "event": protocol::EVENT_FATAL, "error": error }));
        return ExitCode::from(3);
    }
    if let Err(error) = hub_desktop_lib::runtime_mailbox::configure_hints() {
        out.event(&json!({ "event": protocol::EVENT_FATAL, "error": error }));
        return ExitCode::from(3);
    }
    tracing::info!(target: "swarm", bot = %args.name, pid = std::process::id(), "bot starting");
    if let Err(error) = std::fs::create_dir_all(&args.work_dir) {
        out.event(
            &json!({ "event": protocol::EVENT_FATAL, "error": format!("work dir: {error}") }),
        );
        return ExitCode::from(3);
    }
    // A first start opens a data directory without a database: a fresh
    // account or a replacement; a restart reopens one.
    if let Err(error) = faults::restore_coverage(&args.data_dir) {
        out.event(&json!({"event": protocol::EVENT_FATAL, "error": error}));
        return ExitCode::from(3);
    }
    let first_start = !args.data_dir.join("hub.redb").exists();
    let opened_at = now_ms();
    let opened = if args.relay_only {
        swarm_hooks::open_relay_only(args.data_dir.clone(), args.resource_dir.clone()).await
    } else {
        swarm_hooks::open(args.data_dir.clone(), args.resource_dir.clone()).await
    };
    let state = match opened {
        Ok(state) => state,
        Err(error) => {
            tracing::error!(target: "swarm", %error, "store did not open");
            out.event(&json!({ "event": protocol::EVENT_FATAL, "error": error }));
            return ExitCode::from(3);
        }
    };
    let store_open_ms = now_ms().saturating_sub(opened_at);
    // A password-sealed account comes back from a restart locked, as the app does: the bot
    // types the password at the lock screen before its services start.
    if let Ok(password) = std::env::var("HUB_SWARM_DATA_KEY_PASSWORD") {
        match swarm_hooks::coverage::unlock_with_password(&state, password).await {
            Ok(unlocked) => tracing::info!(target: "swarm", unlocked, "app lock at start"),
            Err(error) => tracing::warn!(target: "swarm", %error, "app unlock at start failed"),
        }
    }
    let voice = swarm_hooks::SyntheticVoice::install(&state, args.work_dir.join("voice.jsonl"));
    swarm_hooks::install_soundboard_log(&state, args.work_dir.join("soundboard.jsonl"));
    let invalidations = swarm_hooks::start_services(&state);
    let bot = Arc::new(Bot {
        name: args.name.clone(),
        state,
        out: out.clone(),
        data_dir: args.data_dir.clone(),
        work_dir: args.work_dir.clone(),
        watcher: Arc::new(watcher::Watcher::new(Duration::from_millis(args.poll_ms))),
        quit: Notify::new(),
        stopping: tokio::sync::watch::Sender::new(false),
        voice,
        mirror_revocations: mirror::Revocations::default(),
        seeders: seeder::Seeders::default(),
        hosted: hosted::Hosted::default(),
        busy: busy::Busy::default(),
        startup: std::sync::OnceLock::new(),
    });
    watcher::spawn(Arc::clone(&bot), invalidations);
    mirror::spawn_revocations(&bot);
    let mut info = commands::info(&bot)
        .await
        .unwrap_or_else(|error| json!({ "error": error.code }));
    if args.relay_only {
        info["endpointMode"] = json!("relay_only");
    }
    tracing::info!(target: "swarm", open_ms = now_ms().saturating_sub(opened_at), "bot ready");
    let _ = bot.startup.set(json!({
        "firstStart": first_start,
        "wallMs": u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX),
        "storeOpenMs": store_open_ms,
        "cpuMs": crate::orch::procs::sample_process(std::process::id())
            .map(|process| process.cpu_ms),
        "paths": bloat::paths_json(),
    }));
    out.event(&json!({
        "event": protocol::EVENT_READY,
        "pid": std::process::id(),
        "openMs": now_ms().saturating_sub(opened_at),
        "info": info,
    }));

    let (lines, mut requests) = mpsc::unbounded_channel::<String>();
    std::thread::Builder::new()
        .name("bot-stdin".to_owned())
        .spawn(move || {
            let stdin = std::io::stdin();
            for line in stdin.lock().lines() {
                let Ok(line) = line else { break };
                if lines.send(line).is_err() {
                    break;
                }
            }
        })
        .ok();
    loop {
        tokio::select! {
            line = requests.recv() => match line {
                Some(line) => {
                    if !line.trim().is_empty() {
                        spawn_request(Arc::clone(&bot), line);
                    }
                }
                None => {
                    tracing::info!(target: "swarm", "stdin closed; shutting down");
                    break;
                }
            },
            () = bot.quit.notified() => {
                tracing::info!(target: "swarm", "quit requested; shutting down");
                break;
            }
        }
    }
    bot.stopping.send_replace(true);
    let shutdown =
        tokio::time::timeout(Duration::from_secs(20), bot.state.shutdown_network()).await;
    tracing::info!(
        target: "swarm",
        clean = shutdown.map(|outcome| outcome.is_clean()).ok(),
        "network shut down"
    );
    ExitCode::SUCCESS
}

fn spawn_request(bot: Arc<Bot>, line: String) {
    tokio::spawn(async move {
        let started_ms = now_ms();
        let request: protocol::Request = match serde_json::from_str(&line) {
            Ok(request) => request,
            Err(error) => {
                tracing::warn!(target: "swarm", %error, "unparsable request line");
                return;
            }
        };
        let id = request.id;
        let cmd = request.cmd.clone();
        let task = tokio::spawn({
            let bot = Arc::clone(&bot);
            async move {
                let name = busy::command(&request.cmd);
                let dispatched = commands::dispatch(&bot, &request.cmd, request.args);
                bot.busy.timed(&name, dispatched).await
            }
        });
        let result = match task.await {
            Ok(result) => result,
            Err(error) => {
                let message = if error.is_panic() {
                    let payload = error.into_panic();
                    payload
                        .downcast_ref::<&str>()
                        .map(|text| (*text).to_owned())
                        .or_else(|| payload.downcast_ref::<String>().cloned())
                        .unwrap_or_else(|| "non-string panic".to_owned())
                } else {
                    "cancelled".to_owned()
                };
                bot.out.event(&json!({
                    "event": protocol::EVENT_PANIC,
                    "cmd": cmd,
                    "message": message,
                }));
                Err(CmdError::new("panic", message))
            }
        };
        let finished_ms = now_ms();
        let response = match result {
            Ok(value) => {
                tracing::info!(target: "swarm", id, cmd = %cmd, ms = finished_ms - started_ms, "ok");
                protocol::Response {
                    id,
                    ok: true,
                    result: Some(value),
                    error: None,
                    started_ms,
                    finished_ms,
                }
            }
            Err(error) => {
                tracing::warn!(
                    target: "swarm",
                    id,
                    cmd = %cmd,
                    ms = finished_ms - started_ms,
                    code = %error.code,
                    detail = ?error.detail,
                    "failed"
                );
                protocol::Response {
                    id,
                    ok: false,
                    result: None,
                    error: Some(protocol::ErrorBody {
                        code: error.code,
                        detail: error.detail,
                    }),
                    started_ms,
                    finished_ms,
                }
            }
        };
        bot.out.send(&response);
    });
}
