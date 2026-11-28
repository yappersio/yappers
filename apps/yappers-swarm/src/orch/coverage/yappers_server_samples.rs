//! `--coverage yappers-server-samples` (rank 69): the bot-hosted Yapps.
//!
//! Three bots under `yappers-server`'s headless runtime share one Space with
//! the fixture members: `boncuk-bot`, `xox-bot` and `server-vote`. A member
//! claims beads and asks for a private balance (another member's balance and a
//! forged account param are refused); two members play XOX with the bot
//! refereeing and a forged winning board is ignored; a server-wide vote runs,
//! closes and answers its result card's button with an ephemeral detail.
//!
//! The probe checks the bots' sealed key-value state and what each member's
//! device holds for the Yapp, not the rendered DOM (the app fold is covered by
//! the official-yapps tests). Scale and kind mirror rank 66's local bot host;
//! the coordinator runs the real network.

use super::{call, pair, poll, refused, spaces::space_pair};
use crate::orch::exec::Exec;
use hub_bot_host::bot::LocalController;
use hub_bot_host::control::{BotController, ControlCommand};
use hub_bot_host::kv::KvStore;
use hub_desktop_lib::headless_account::{LoadedBot, Protector};
use serde_json::{Value, json};
use std::{
    path::{Path, PathBuf},
    sync::Arc,
    time::{Duration, Instant},
};

const PASSPHRASE: &str = "swarm samples bot passphrase";
const WAIT: Duration = Duration::from_secs(240);

fn example(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join(format!("../../bots/examples/{name}"))
}

async fn control(bot: &LoadedBot, command: ControlCommand) -> Result<Value, String> {
    LocalController(Arc::clone(&bot.bot))
        .control(command)
        .await
        .map_err(|error| format!("{}: {}", error.code, error.message))
}

pub(super) async fn run(exec: &Exec) -> Result<(), String> {
    let (owner, member, owner_id, member_id) = pair(exec)?;
    let (space, channel) = space_pair(exec, &owner, &member, &member_id).await?;
    let space_id = space.as_str().ok_or("space id")?.to_owned();
    let channel_id = channel.as_str().ok_or("channel id")?.to_owned();
    let bots_dir = exec
        .fleet
        .slot(&owner.devices[0])
        .ok_or("owner missing")?
        .data_dir
        .parent()
        .and_then(Path::parent)
        .ok_or("bots root missing")?
        .join("cov69-bots")
        .join("bots");
    std::fs::create_dir_all(&bots_dir).map_err(|error| error.to_string())?;

    let boncuk = open_bot(&bots_dir, "boncuk-bot", "boncuk-bot").await?;
    let xox = open_bot(&bots_dir, "xox-bot", "xox-bot").await?;
    let vote = open_bot(&bots_dir, "server-vote", "server-vote").await?;
    let result = exercise(
        exec,
        &owner,
        &member,
        &owner_id,
        &member_id,
        &space_id,
        &channel_id,
        &[
            ("boncuk-bot", &boncuk),
            ("xox-bot", &xox),
            ("server-vote", &vote),
        ],
    )
    .await;
    boncuk.close().await;
    xox.close().await;
    vote.close().await;
    result
}

async fn open_bot(root: &Path, name: &str, source: &str) -> Result<Arc<LoadedBot>, String> {
    let loaded = LoadedBot::open(
        root,
        name,
        Protector::Password(PASSPHRASE),
        true,
        hub_bot_host::supervisor::Limits::default(),
        Arc::default(),
    )
    .await
    .map_err(|error| format!("bot {name} create failed: {}", error.code))?;
    let loaded = Arc::new(loaded);
    let shown = control(
        &loaded,
        ControlCommand::ScriptSetFrom {
            source: example(source).display().to_string(),
        },
    )
    .await?;
    let hash = shown["hash"].as_str().ok_or("no manifest hash")?.to_owned();
    control(&loaded, ControlCommand::ScriptConfirm { hash }).await?;
    Ok(loaded)
}

async fn join(exec: &Exec, loaded: &LoadedBot, owner: &str, space: &str) -> Result<(), String> {
    let link = call(
        exec,
        owner,
        "join_link",
        json!({"spaceId": space, "requiresApproval": false, "maxUses": 1}),
    )
    .await?;
    control(
        loaded,
        ControlCommand::JoinSpace {
            invite: link["linkText"].as_str().ok_or("join link")?.to_owned(),
            mode: Some(hub_bot_host::control::SpaceMode::Standard),
        },
    )
    .await
    .map(|_| ())
}

#[allow(clippy::too_many_arguments)]
async fn exercise(
    exec: &Exec,
    owner: &crate::orch::plan::PlanAccount,
    member: &crate::orch::plan::PlanAccount,
    owner_id: &str,
    member_id: &str,
    space: &str,
    channel: &str,
    bots: &[(&str, &Arc<LoadedBot>)],
) -> Result<(), String> {
    // Install, join and start the three bots.
    for (_, loaded) in bots {
        join(exec, loaded, &owner.devices[0], space).await?;
    }
    for (_, loaded) in bots {
        control(loaded, ControlCommand::Start).await?;
    }
    for (name, loaded) in bots {
        wait_commands(loaded, name).await?;
    }
    let accounts: Vec<String> = bots
        .iter()
        .map(|(_, bot)| bot.account.account_id().ok_or("bot account"))
        .collect::<Result<_, _>>()?;
    poll(
        exec,
        &owner.devices[0],
        "members",
        json!({"spaceId": space}),
        |value| {
            value["members"].as_array().is_some_and(|rows| {
                accounts
                    .iter()
                    .all(|account| rows.iter().any(|row| row["accountId"] == account.as_str()))
            })
        },
    )
    .await?;

    let boncuk = bots[0].1;
    let xox = bots[1].1;
    let vote = bots[2].1;

    // Boncuk: post, claim from two members, ask balances.
    send(exec, &owner.devices[0], space, channel, "/boncuk").await?;
    let boncuk_record = wait_record(boncuk.bot.host().kv(), "boncuk:", |record| {
        record["message_id"].is_string()
    })
    .await?;
    let boncuk_instance = boncuk_record["instance"]
        .as_str()
        .ok_or("boncuk instance")?
        .to_owned();
    let boncuk_message = boncuk_record["message_id"]
        .as_str()
        .ok_or("boncuk message")?
        .to_owned();
    wait_app(exec, &owner.devices[0], space, channel, &boncuk_message).await?;
    update(
        exec,
        &owner.devices[0],
        space,
        channel,
        &boncuk_message,
        json!({"v":1,"type":"claim","kind":"claim","op":"cov69-a"}),
    )
    .await?;
    wait_record(boncuk.bot.host().kv(), "boncuk:", |record| {
        record["total"].as_u64() == Some(1)
    })
    .await?;
    let balance =
        wait_host_call(exec, &owner.devices[0], &boncuk_instance, "balance", "{}").await?;
    if balance["balance"].as_u64() != Some(1) {
        return Err(format!("the caller's balance was {balance}"));
    }
    let other = wait_host_call(exec, &member.devices[0], &boncuk_instance, "balance", "{}").await?;
    if other["balance"].as_u64() != Some(0) {
        return Err(format!("another member's balance was {other}"));
    }
    let forged = refused(
        call(
            exec,
            &owner.devices[0],
            "yapp_host_call",
            json!({"instance": boncuk_instance, "method": "balance",
                "params": format!("{{\"account\":\"{member_id}\"}}")}),
        )
        .await,
    )?;
    if forged != "invalid_params" {
        return Err(format!("a forged balance param was {forged}"));
    }

    // XOX: two members play, the bot referees; a forged board is ignored.
    send(
        exec,
        &owner.devices[0],
        space,
        channel,
        &format!("/xox opponent:{member_id}"),
    )
    .await?;
    let xox_record = wait_record(xox.bot.host().kv(), "xox:", |record| {
        record["message_id"].is_string()
    })
    .await?;
    let xox_message = xox_record["message_id"]
        .as_str()
        .ok_or("xox message")?
        .to_owned();
    wait_app(exec, &owner.devices[0], space, channel, &xox_message).await?;
    update(
        exec,
        &member.devices[0],
        space,
        channel,
        &xox_message,
        json!({"v":1,"type":"join","kind":"join"}),
    )
    .await?;
    update(
        exec,
        &member.devices[0],
        space,
        channel,
        &xox_message,
        json!({"v":1,"type":"move","kind":"move","cell":0,"round":0}),
    )
    .await?;
    wait_record(xox.bot.host().kv(), "xox:", |record| {
        record["board"][0].as_str() == Some("x")
    })
    .await?;
    update(
        exec,
        &owner.devices[0],
        space,
        channel,
        &xox_message,
        json!({"v":1,"type":"move","kind":"move","cell":4,"round":0}),
    )
    .await?;
    let before = wait_record(xox.bot.host().kv(), "xox:", |record| {
        record["board"][4].as_str() == Some("o")
    })
    .await?;
    update(
        exec,
        &owner.devices[0],
        space,
        channel,
        &xox_message,
        json!({"v":1,"type":"board","kind":"board",
            "board":["x","x","x",null,null,null,null,null,null]}),
    )
    .await?;
    let after = record(xox.bot.host().kv(), "xox:").ok_or("xox record")?;
    if after["board"] != before["board"] {
        return Err(format!(
            "a forged board changed the referee's state: {after}"
        ));
    }

    // Vote: two votes, close, and the result card's button answers only its caller.
    send(
        exec,
        &owner.devices[0],
        space,
        channel,
        "/vote Lunch? | Pizza | Salad duration=5",
    )
    .await?;
    let vote_record = wait_record(vote.bot.host().kv(), "vote:", |record| {
        record["instance"].is_string()
    })
    .await?;
    let vote_instance = vote_record["instance"]
        .as_str()
        .ok_or("vote instance")?
        .to_owned();
    let vote_message = vote_record["message_id"]
        .as_str()
        .ok_or("vote message")?
        .to_owned();
    wait_app(exec, &owner.devices[0], space, channel, &vote_message).await?;
    update(
        exec,
        &owner.devices[0],
        space,
        channel,
        &vote_message,
        json!({"v":1,"type":"vote","kind":"vote","option":"o0"}),
    )
    .await?;
    update(
        exec,
        &member.devices[0],
        space,
        channel,
        &vote_message,
        json!({"v":1,"type":"vote","kind":"vote","option":"o1"}),
    )
    .await?;
    let closed = wait_record(vote.bot.host().kv(), "vote:", |record| {
        record["finished"] == true && record["result_message_id"].is_string()
    })
    .await?;
    if closed["counts"]["o0"].as_u64() != Some(1) || closed["counts"]["o1"].as_u64() != Some(1) {
        return Err(format!("the vote counts were {}", closed["counts"]));
    }
    let card = closed["result_message_id"]
        .as_str()
        .ok_or("result card")?
        .to_owned();
    let press = wait_press(
        exec,
        &owner.devices[0],
        space,
        channel,
        &card,
        &format!("vote:details:{vote_instance}"),
    )
    .await?;
    let detail = press
        .get("Ephemeral")
        .and_then(|value| value["text"].as_str())
        .ok_or_else(|| format!("the details answer was {press}"))?;
    if !detail.contains("Pizza: 1") || !detail.contains("Salad: 1") {
        return Err(format!("the details were {detail}"));
    }

    exec.log.write(&json!({
        "event": "coverage_yappers_server_samples",
        "spaceId": space,
        "bots": accounts,
        "boncuk": {"total": 1, "balance": balance["balance"]},
        "xox": {"board": before["board"]},
        "vote": {"counts": closed["counts"], "detail": detail},
        "owner": owner_id,
        "member": member_id,
    }));
    Ok(())
}

async fn send(
    exec: &Exec,
    device: &str,
    space: &str,
    channel: &str,
    text: &str,
) -> Result<(), String> {
    call(
        exec,
        device,
        "send_space",
        json!({"spaceId": space, "channelId": channel, "text": text}),
    )
    .await
    .map(|_| ())
}

async fn update(
    exec: &Exec,
    device: &str,
    space: &str,
    channel: &str,
    message: &str,
    payload: Value,
) -> Result<(), String> {
    call(
        exec,
        device,
        "webxdc_channel_update",
        json!({"spaceId": space, "channelId": channel,
            "operationId": message, "payload": payload.to_string()}),
    )
    .await
    .map(|_| ())
}

async fn wait_app(
    exec: &Exec,
    device: &str,
    space: &str,
    channel: &str,
    message: &str,
) -> Result<(), String> {
    let deadline = Instant::now() + WAIT;
    loop {
        if let Ok(value) = call(
            exec,
            device,
            "webxdc_channel_payloads",
            json!({"spaceId": space, "channelId": channel, "operationId": message}),
        )
        .await
            && value["payloads"].is_array()
        {
            return Ok(());
        }
        if Instant::now() >= deadline {
            return Err(format!("{device} never held the Yapp {message}"));
        }
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
}

async fn wait_commands(loaded: &LoadedBot, bot: &str) -> Result<(), String> {
    let command = match bot {
        "boncuk-bot" => "boncuk",
        "xox-bot" => "xox",
        _ => "vote",
    };
    let deadline = Instant::now() + WAIT;
    loop {
        let counters = loaded.bot.host().counters();
        if counters["commands"]
            .as_array()
            .is_some_and(|commands| commands.iter().any(|name| name == command))
        {
            return Ok(());
        }
        if Instant::now() >= deadline {
            return Err(format!("{bot} never registered /{command}"));
        }
        tokio::time::sleep(Duration::from_millis(300)).await;
    }
}

async fn wait_host_call(
    exec: &Exec,
    device: &str,
    instance: &str,
    method: &str,
    params: &str,
) -> Result<Value, String> {
    let deadline = Instant::now() + WAIT;
    loop {
        match call(
            exec,
            device,
            "yapp_host_call",
            json!({"instance": instance, "method": method, "params": params}),
        )
        .await
        {
            Ok(value) => return Ok(value),
            Err(code) if code == "unknown_method" || code == "host_unavailable" => {
                if Instant::now() >= deadline {
                    return Err(format!("the host call stayed {code}"));
                }
                tokio::time::sleep(Duration::from_millis(300)).await;
            }
            Err(code) => return Err(format!("the host call refused {code}")),
        }
    }
}

async fn wait_press(
    exec: &Exec,
    device: &str,
    space: &str,
    channel: &str,
    message: &str,
    custom_id: &str,
) -> Result<Value, String> {
    let deadline = Instant::now() + WAIT;
    loop {
        match call(
            exec,
            device,
            "press_bot_component",
            json!({"spaceId": space, "channelId": channel,
                "operationId": message, "customId": custom_id, "values": []}),
        )
        .await
        {
            Ok(value)
                if value
                    .get("Failed")
                    .and_then(|failed| failed["code"].as_str())
                    .is_some_and(|code| {
                        matches!(code, "unknown_method" | "host_unavailable" | "not_found")
                    }) =>
            {
                if Instant::now() >= deadline {
                    return Err(format!("the result card stayed refused: {value}"));
                }
                tokio::time::sleep(Duration::from_millis(500)).await;
            }
            Ok(value) => return Ok(value),
            Err(_) if Instant::now() < deadline => {
                tokio::time::sleep(Duration::from_millis(500)).await;
            }
            Err(error) => return Err(format!("the result card was never pressed: {error}")),
        }
    }
}

async fn wait_record(
    kv: &KvStore,
    prefix: &str,
    matches: impl Fn(&Value) -> bool,
) -> Result<Value, String> {
    let deadline = Instant::now() + WAIT;
    loop {
        if let Some(record) = record(kv, prefix)
            && matches(&record)
        {
            return Ok(record);
        }
        if Instant::now() >= deadline {
            return Err(format!("no {prefix} record matched in the bot's store"));
        }
        tokio::time::sleep(Duration::from_millis(300)).await;
    }
}

fn record(kv: &KvStore, prefix: &str) -> Option<Value> {
    all_keys(kv, prefix)
        .into_iter()
        .filter_map(|key| kv.get(&key).ok().flatten())
        .find(|value| value.is_object())
}

fn all_keys(kv: &KvStore, prefix: &str) -> Vec<String> {
    let mut keys = Vec::new();
    let mut after: Option<String> = None;
    loop {
        let (page, next) = kv.list(prefix, after.as_deref(), hub_bot_host::kv::MAX_LIST);
        keys.extend(page);
        match next {
            Some(next) => after = Some(next),
            None => return keys,
        }
    }
}
