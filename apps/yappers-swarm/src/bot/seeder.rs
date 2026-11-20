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
//! - `seeder_scale { count, settleMs }`: creates `count` closed accounts in this bot's work
//!   directory (once), seeds them all, and answers the process's threads and resident memory
//!   before and while they seed, and how long the starts and the concurrent stop took.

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
    Ok(json!({
        "count": count,
        "before": before,
        "seeding": seeding,
        "startMs": start_ms,
        "stopMs": now_ms().saturating_sub(stopping),
    }))
}

/// This process's thread count and resident bytes, read as the light cost test reads them;
/// `null` fields where the platform does not tell.
async fn process_cost() -> Value {
    tokio::task::spawn_blocking(|| {
        #[cfg(windows)]
        {
            let script = format!(
                "$p = Get-Process -Id {}; Write-Output \"$($p.WorkingSet64) $($p.Threads.Count)\"",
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
            json!({ "rssBytes": rss, "threads": threads })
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
