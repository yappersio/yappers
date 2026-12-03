//! The commands the seeder probe adds (`orch::coverage::seeder`, multi-account Seeder): this
//! bot hosts other accounts' seeders beside its own account, through the real inactive-runtime
//! start in Seeder mode (`swarm_hooks::start_seeder`), as the desktop host runs an account that
//! is not in use. Every seeder this process hosts shares one budget, as the host's do.
//!
//! - `seeder_start { dataDir }` starts the seeder of the closed account in `dataDir` (its own
//!   process must have quit): `{ startMs }`.
//! - `seeder_stop { dataDir }` stops it as the host does before a full open of the slot:
//!   `{ stopMs }`.
//! - `seeder_own_ops { dataDir, spaceId }`: how many operations the seeding account authored in
//!   the Space (it must never grow while it seeds).
//! - `seeder_mirrored { dataDir, spaceId }`: whether the seeder mirrors the Space.
//! - `seeder_mirror_spaces { dataDir }`: the seeder's mirror settings and what it holds, as
//!   `mirror_state` reads the bot's own (`status: [{ spaceId, heldBytes, ... }]`).
//! - `seeder_owed { dataDir, spaceId }` and `owed_rotation { spaceId }` (this bot's own
//!   account): when the Space's owed key rotation is due, `null` when none is owed.
//! - `own_ops { spaceId }`: `seeder_own_ops` for this bot's own account.
//! - `seeder_open_full { dataDir }`: stops the seeder, then opens its account in full in this
//!   process at once, as the host's swap does (the store must be free), and closes it again.
//! - `seeder_scale { count, settleMs }`: creates `count` closed accounts in this bot's work
//!   directory (once), seeds them all, and answers the process's threads and resident memory
//!   before, while they seed and after their stop, the threads one blob store runtime starts
//!   (`storeThreads`: the small fixed worker count of each store's runtime), and how long the starts
//!   and the concurrent stop took.

use std::{
    collections::HashMap,
    path::PathBuf,
    sync::{Arc, Mutex, OnceLock, PoisonError},
    time::Duration,
};

use hub_desktop_lib::swarm_hooks::{self, HostedSeeder};
use serde_json::{Value, json};

use super::{Bot, CmdError, CmdResult};
use crate::now_ms;

/// The seeders this bot hosts, by data directory, and the budget they share.
#[derive(Default)]
pub struct Seeders {
    running: Mutex<HashMap<PathBuf, HostedSeeder>>,
    budget: OnceLock<Arc<hub_app::SeederBudget>>,
}

impl Seeders {
    fn budget(&self) -> Arc<hub_app::SeederBudget> {
        Arc::clone(self.budget.get_or_init(swarm_hooks::seeder_budget))
    }

    fn take(&self, directory: &PathBuf) -> Option<HostedSeeder> {
        self.running
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(directory)
    }

    fn with<T>(
        &self,
        directory: &PathBuf,
        read: impl FnOnce(&HostedSeeder) -> T,
    ) -> Result<T, CmdError> {
        self.running
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(directory)
            .map(read)
            .ok_or_else(|| CmdError::new("seeder_not_running", directory.display().to_string()))
    }
}

/// The seeder commands; `None` for a command that is not one.
pub async fn dispatch(bot: &Arc<Bot>, cmd: &str, args: &Value) -> Option<CmdResult> {
    Some(match cmd {
        "seeder_start" => start(bot, args).await,
        "seeder_stop" => stop(bot, args).await,
        "seeder_own_ops" => own_ops(bot, args),
        "seeder_mirrored" => mirrored(bot, args),
        "seeder_mirror_spaces" => mirror_spaces(bot, args).await,
        "seeder_owed" => seeder_owed(bot, args),
        "owed_rotation" => owed(&bot.state, args),
        "own_ops" => {
            let space = string(args, "spaceId");
            space.and_then(|space| {
                swarm_hooks::own_operation_count(&bot.state, space)
                    .map(|count| json!({ "count": count }))
                    .map_err(|error| CmdError::new("own_ops", error))
            })
        }
        "seeder_open_full" => open_full(bot, args).await,
        "seeder_scale" => scale(bot, args).await,
        _ => return None,
    })
}

fn string(args: &Value, key: &str) -> Result<String, CmdError> {
    args.get(key)
        .and_then(Value::as_str)
        .map(str::to_owned)
        .ok_or_else(|| CmdError::bad_args(format!("missing string `{key}`")))
}

async fn start(bot: &Bot, args: &Value) -> CmdResult {
    let directory = PathBuf::from(string(args, "dataDir")?);
    let started = now_ms();
    let seeder = swarm_hooks::start_seeder(directory.clone(), bot.seeders.budget())
        .await
        .map_err(|error| CmdError::new("seeder_start_failed", error))?;
    let previous = bot
        .seeders
        .running
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .insert(directory, seeder);
    if let Some(previous) = previous {
        previous.stop().await;
    }
    Ok(json!({ "startMs": now_ms().saturating_sub(started) }))
}

async fn stop(bot: &Bot, args: &Value) -> CmdResult {
    let directory = PathBuf::from(string(args, "dataDir")?);
    let seeder = bot
        .seeders
        .take(&directory)
        .ok_or_else(|| CmdError::new("seeder_not_running", directory.display().to_string()))?;
    let started = now_ms();
    seeder.stop().await;
    Ok(json!({ "stopMs": now_ms().saturating_sub(started) }))
}

fn own_ops(bot: &Bot, args: &Value) -> CmdResult {
    let directory = PathBuf::from(string(args, "dataDir")?);
    let space = string(args, "spaceId")?;
    let count = bot
        .seeders
        .with(&directory, |seeder| {
            swarm_hooks::own_operation_count(seeder.state(), space)
        })?
        .map_err(|error| CmdError::new("seeder_own_ops", error))?;
    Ok(json!({ "count": count }))
}

fn mirrored(bot: &Bot, args: &Value) -> CmdResult {
    let directory = PathBuf::from(string(args, "dataDir")?);
    let space = string(args, "spaceId")?;
    let mirrored = bot
        .seeders
        .with(&directory, |seeder| {
            swarm_hooks::is_mirrored(seeder.state(), &space)
        })?
        .map_err(CmdError::from)?;
    Ok(json!({ "mirrored": mirrored }))
}

async fn mirror_spaces(bot: &Bot, args: &Value) -> CmdResult {
    let directory = PathBuf::from(string(args, "dataDir")?);
    let state = bot
        .seeders
        .with(&directory, |seeder| Arc::clone(seeder.state()))?;
    super::view::to_json(&swarm_hooks::mirror_spaces(&state).await?)
}

fn owed(state: &swarm_hooks::DesktopState, args: &Value) -> CmdResult {
    let due = swarm_hooks::owed_rotation_due(state, string(args, "spaceId")?)
        .map_err(|error| CmdError::new("owed_rotation", error))?;
    Ok(json!({ "dueAtMs": due }))
}

fn seeder_owed(bot: &Bot, args: &Value) -> CmdResult {
    let directory = PathBuf::from(string(args, "dataDir")?);
    bot.seeders
        .with(&directory, |seeder| owed(seeder.state(), args))?
}

async fn open_full(bot: &Bot, args: &Value) -> CmdResult {
    let directory = PathBuf::from(string(args, "dataDir")?);
    let seeder = bot
        .seeders
        .take(&directory)
        .ok_or_else(|| CmdError::new("seeder_not_running", directory.display().to_string()))?;
    let started = now_ms();
    seeder.stop().await;
    let stop_ms = now_ms().saturating_sub(started);
    let opened = swarm_hooks::open(directory, None)
        .await
        .map_err(|error| CmdError::new("seeder_full_open_failed", error))?;
    let open_ms = now_ms().saturating_sub(started) - stop_ms;
    let _ = opened.shutdown_network().await;
    // The account's own process opens it next: wait until this open let the store go.
    let released = Arc::downgrade(&opened);
    drop(opened);
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    while released.strong_count() > 0 && tokio::time::Instant::now() < deadline {
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    Ok(json!({
        "stopMs": stop_ms,
        "openMs": open_ms,
        "released": released.strong_count() == 0,
    }))
}

async fn scale(bot: &Bot, args: &Value) -> CmdResult {
    let count = args
        .get("count")
        .and_then(Value::as_u64)
        .ok_or_else(|| CmdError::bad_args("missing `count`"))?;
    let settle = Duration::from_millis(
        args.get("settleMs")
            .and_then(Value::as_u64)
            .unwrap_or(10_000),
    );
    let directories: Vec<PathBuf> = (0..count)
        .map(|index| bot.work_dir.join("seeder-scale").join(index.to_string()))
        .collect();
    for directory in &directories {
        if !directory.join("hub.redb").exists() {
            std::fs::create_dir_all(directory)
                .map_err(|error| CmdError::new("work_dir", error.to_string()))?;
            swarm_hooks::create_closed_account(directory.clone())
                .await
                .map_err(|error| CmdError::new("seeder_scale_account", error))?;
        }
    }
    let before = process_cost().await;
    let started = now_ms();
    let mut seeders = Vec::new();
    for directory in &directories {
        seeders.push(
            swarm_hooks::start_seeder(directory.clone(), bot.seeders.budget())
                .await
                .map_err(|error| CmdError::new("seeder_start_failed", error))?,
        );
    }
    let start_ms = now_ms().saturating_sub(started);
    tokio::time::sleep(settle).await;
    let seeding = process_cost().await;
    let stopping = now_ms();
    let mut stops = tokio::task::JoinSet::new();
    for seeder in seeders {
        stops.spawn(seeder.stop());
    }
    while stops.join_next().await.is_some() {}
    let stop_ms = now_ms().saturating_sub(stopping);
    // Every stopped seeder's store runtime ends once its last handle goes, and the blocking
    // threads its work started idle out after tokio's keep-alive: wait past both.
    tokio::time::sleep(STOP_SETTLE).await;
    Ok(json!({
        "count": count,
        "before": before,
        "seeding": seeding,
        "stopped": process_cost().await,
        "storeThreads": hub_net::blobs::BLOB_STORE_RUNTIME_WORKERS,
        "startMs": start_ms,
        "stopMs": stop_ms,
    }))
}

/// How long the scale step waits after the stops before it measures what they gave back:
/// past tokio's ten-second blocking-thread keep-alive (`Builder::thread_keep_alive`), so a
/// blocking thread a seeder's last store read started has gone (real-network rank 41: about one
/// per seeder was still idle two seconds after the stop).
const STOP_SETTLE: Duration = Duration::from_secs(11);

/// This process's thread count, resident bytes and (on Windows) committed private bytes, read as the light cost test reads them;
/// `null` fields where the platform does not tell.
async fn process_cost() -> Value {
    tokio::task::spawn_blocking(|| {
        #[cfg(windows)]
        {
            let script = format!(
                "$p = Get-Process -Id {}; Write-Output \"$($p.WorkingSet64) $($p.Threads.Count) $($p.PrivateMemorySize64)\"",
                std::process::id()
            );
            let output = std::process::Command::new("powershell")
                .args(["-NoProfile", "-Command", &script])
                .output()
                .ok();
            let text = output
                .map(|output| String::from_utf8_lossy(&output.stdout).into_owned())
                .unwrap_or_default();
            let mut parts = text.split_whitespace();
            let rss = parts.next().and_then(|value| value.parse::<u64>().ok());
            let threads = parts.next().and_then(|value| value.parse::<u64>().ok());
            // The committed private bytes beside the working set, which the OS trims and
            // refills on its own.
            let private = parts.next().and_then(|value| value.parse::<u64>().ok());
            json!({ "rssBytes": rss, "threads": threads, "privateBytes": private })
        }
        #[cfg(not(windows))]
        {
            let status = std::fs::read_to_string("/proc/self/status").unwrap_or_default();
            let field = |name: &str| {
                status
                    .lines()
                    .find_map(|line| line.strip_prefix(name))
                    .and_then(|rest| rest.split_whitespace().next())
                    .and_then(|value| value.parse::<u64>().ok())
            };
            json!({
                "rssBytes": field("VmRSS:").map(|kib| kib * 1024),
                "threads": field("Threads:"),
            })
        }
    })
    .await
    .unwrap_or(Value::Null)
}
