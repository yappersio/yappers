//! Rank 75: install a cron example bot and wait for one real tick. When the
//! `bots/examples/digest` example is absent the rank is recorded as skipped,
//! which is not a pass. A build that carries the example loads it from the
//! runtime repo root and waits for its first Space message or DM.
use super::spaces::space_pair;
use super::{call, pair, poll};
use crate::orch::exec::Exec;
use hub_bot_host::bot::LocalController;
use hub_bot_host::control::{BotController, ControlCommand};
use hub_desktop_lib::headless_account::{LoadedBot, Protector};
use serde_json::{Value, json};
use std::{
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};

pub(super) const TIMEOUT: Duration = Duration::from_secs(10 * 60);
const PASSPHRASE: &str = "swarm coverage cron passphrase";

/// The repository root, from `HUB_SWARM_REPO_ROOT` or by walking up from the
/// current directory to a directory that owns `bots/examples`.
pub(super) fn repo_root() -> Option<PathBuf> {
    if let Some(root) = std::env::var_os("HUB_SWARM_REPO_ROOT") {
        let root = PathBuf::from(root);
        if root.join("bots/examples").is_dir() || root.join("Cargo.toml").is_file() {
            return Some(root);
        }
    }
    find_repo_root(&std::env::current_dir().ok()?)
}

fn find_repo_root(start: &Path) -> Option<PathBuf> {
    let mut current = start.to_path_buf();
    loop {
        if current.join("bots/examples").is_dir() || current.join("Cargo.toml").is_file() {
            return Some(current);
        }
        if !current.pop() {
            return None;
        }
    }
}

fn digest_example() -> Option<PathBuf> {
    let source = repo_root()?.join("bots/examples/digest");
    source.is_dir().then_some(source)
}

/// Why the digest example cannot be installed, if it cannot.
pub(super) fn skip_reason() -> Option<String> {
    match digest_example() {
        Some(_) => None,
        None => Some(match repo_root() {
            Some(root) => format!(
                "bots/examples/digest is not present under {}",
                root.display()
            ),
            None => "repository root not found for bots/examples/digest".to_owned(),
        }),
    }
}

pub(super) async fn run(exec: &Exec) -> Result<(), String> {
    let Some(source) = digest_example() else {
        return Err(skip_reason().unwrap_or_else(|| "digest example missing".to_owned()));
    };
    let (owner, member, _, member_id) = pair(exec)?;
    let (space, _channel) = space_pair(exec, &owner, &member, &member_id).await?;
    let space_id = space.as_str().ok_or("space id")?.to_owned();
    let root = exec
        .fleet
        .slot(&owner.devices[0])
        .ok_or("owner missing")?
        .data_dir
        .parent()
        .and_then(Path::parent)
        .ok_or("bots root missing")?
        .join("cov75-bots");
    let bots_dir = root.join("bots");
    std::fs::create_dir_all(&root).map_err(|error| error.to_string())?;
    let loaded = LoadedBot::open(
        &bots_dir,
        "digest",
        Protector::Password(PASSPHRASE),
        true,
        hub_bot_host::supervisor::Limits::default(),
        Arc::default(),
    )
    .await
    .map_err(|error| format!("bot create failed: {}", error.code))?;
    let loaded = Arc::new(loaded);
    let result = exercise(exec, &loaded, &space_id, &source).await;
    loaded.close().await;
    result
}

async fn control(bot: &LoadedBot, command: ControlCommand) -> Result<Value, String> {
    LocalController(Arc::clone(&bot.bot))
        .control(command)
        .await
        .map_err(|error| format!("{}: {}", error.code, error.message))
}

async fn exercise(
    exec: &Exec,
    loaded: &LoadedBot,
    space: &str,
    example: &Path,
) -> Result<(), String> {
    let source = example.display().to_string();
    let shown = control(loaded, ControlCommand::ScriptSetFrom { source }).await?;
    let hash = shown["hash"].as_str().ok_or("no manifest hash")?.to_owned();
    control(loaded, ControlCommand::ScriptConfirm { hash }).await?;
    loaded
        .bot
        .set_add_policy(hub_core::bot_add::BotAddPolicy::Public)
        .map_err(|error| error.message)?;
    let codes = loaded
        .account
        .bot_add_code(hub_core::bot_add::BotAddPolicy::Public)
        .await
        .map_err(|error| error.code)?;
    let code = codes["short"].as_str().ok_or("add code")?.to_owned();
    let preview = call(
        exec,
        &exec.plan.accounts[0].devices[0],
        "bot_add_preview",
        json!({"code": code}),
    )
    .await?;
    let expected = preview["bot"].as_str().ok_or("preview bot")?.to_owned();
    let added = call(
        exec,
        &exec.plan.accounts[0].devices[0],
        "bot_add_request",
        json!({"code": code, "spaceId": space, "mode": "standard", "expectedBot": expected}),
    )
    .await?;
    if added["outcome"] != "joined" {
        return Err(format!("the digest bot did not join: {added}"));
    }
    let bot_account = loaded.account.account_id().ok_or("bot account")?;
    poll(
        exec,
        &exec.plan.accounts[0].devices[0],
        "members",
        json!({"spaceId": space}),
        |value| {
            value["members"].as_array().is_some_and(|rows| {
                rows.iter()
                    .any(|row| row["accountId"].as_str() == Some(bot_account.as_str()))
            })
        },
    )
    .await?;
    let deadline = tokio::time::Instant::now() + Duration::from_secs(120);

    loop {
        let digest = call(
            exec,
            &exec.plan.accounts[0].devices[0],
            "space_digest",
            json!({"spaceId": space, "maxPages": 2}),
        )
        .await?;
        let messages: u64 = digest["channels"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|channel| channel["messages"].as_u64())
            .sum();
        let dm = call(
            exec,
            &exec.plan.accounts[0].devices[0],
            "dm_page",
            json!({"peer": bot_account}),
        )
        .await
        .ok()
        .and_then(|page| page["messages"].as_array().map(Vec::len))
        .unwrap_or(0);
        if messages > 0 || dm > 0 {
            exec.log.write(&json!({
                "event":"coverage_75_bot_crons",
                "spaceMessages":messages,
                "botDms":dm,
            }));
            return Ok(());
        }
        if tokio::time::Instant::now() >= deadline {
            return Err(format!(
                "the digest bot produced no message in 120 s (Space {messages}, DMs {dm})"
            ));
        }
        tokio::time::sleep(Duration::from_secs(1)).await;
    }
}

#[cfg(test)]
mod tests {
    use super::find_repo_root;

    #[test]
    fn the_repo_root_is_found_from_a_runtime_directory() {
        let temp = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(temp.path().join("bots/examples")).unwrap();
        let nested = temp.path().join("apps/yappers-swarm");
        std::fs::create_dir_all(&nested).unwrap();
        assert_eq!(find_repo_root(&nested), Some(temp.path().to_path_buf()));
        let empty = tempfile::tempdir().unwrap();
        assert_eq!(find_repo_root(empty.path()), None);
    }
}
