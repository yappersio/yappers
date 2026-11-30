//! Rank 75: install a cron example bot and wait for one real tick. The
//! `bots/examples/digest` example is not on master, so this build reports a
//! clean skip. A build that carries the example loads it from the same
//! directory and waits for its first Space message or DM.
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

fn digest_example() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../bots/examples/digest")
}

pub(super) async fn run(exec: &Exec) -> Result<(), String> {
    let source = digest_example();
    if !source.is_dir() {
        exec.log.write(&json!({
            "event":"coverage_skipped",
            "rank":75,
            "reason":"bots/examples/digest is not on master",
        }));
        return Ok(());
    }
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
    let result = exercise(exec, &loaded, &space_id).await;
    loaded.close().await;
    result
}

async fn control(bot: &LoadedBot, command: ControlCommand) -> Result<Value, String> {
    LocalController(Arc::clone(&bot.bot))
        .control(command)
        .await
        .map_err(|error| format!("{}: {}", error.code, error.message))
}

async fn exercise(exec: &Exec, loaded: &LoadedBot, space: &str) -> Result<(), String> {
    let source = digest_example().display().to_string();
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
