//! `--coverage yappers-server` (rank 66): a bot under load. A local-style bot, created in this
//! process through the shared bot host (`hub-bot-host`, as the desktop app's local bots are),
//! installs the giveaway example from `bots/examples/giveaway`, joins a Space with many members,
//! and runs concurrent reaction giveaways; one ends with winners.
//!
//! Asserts, from the bot's own sealed storage:
//! - every winner is an entrant, and every member who reacted is an entrant (no lost entries);
//! - the bot's key-value storage stays within its 1 MiB quota;
//! - the bot holds the Space lean: its join history is the newest week and it downloads no file
//!   without a mirror.
//!
//! The p95 latency from a member's `/giveaway start` to the bot's announcement is written to the
//! coverage log. Scale: `HUB_SWARM_BOT_LOAD_MEMBERS` (default 12, at most the plan's accounts)
//! and `HUB_SWARM_BOT_LOAD_GIVEAWAYS` (default 3). The bot account is on the product network
//! like a server's; `node` must be on the PATH.
use super::{call, pair, poll, spaces::space_pair_with};
use crate::orch::exec::Exec;
use hub_bot_host::bot::LocalController;
use hub_bot_host::control::{BotController, ControlCommand};
use hub_desktop_lib::headless_account::{LoadedBot, Protector};
use serde_json::{Value, json};
use std::{
    collections::BTreeSet,
    path::{Path, PathBuf},
    sync::Arc,
    time::{Duration, Instant},
};

const PASSPHRASE: &str = "swarm coverage bot passphrase";
const EMOJI: &str = "\u{1f389}";
const WAIT: Duration = Duration::from_secs(180);

fn scale(name: &str, default: usize) -> usize {
    std::env::var(name)
        .ok()
        .and_then(|v| v.parse().ok())
        .filter(|&n| n > 0)
        .unwrap_or(default)
}

fn giveaway_example() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../bots/examples/giveaway")
}

pub(super) async fn run(exec: &Exec) -> Result<(), String> {
    let (owner, member, _, member_id) = pair(exec)?;
    // Everyone else joins by join link, which a Space admits only under the open policy (the
    // default is invite-only: `ScopedJoinLinkCreateError::PolicyIsInviteOnly`).
    let (space, channel) = space_pair_with(
        exec,
        &owner,
        &member,
        &member_id,
        json!({"name":"coverage", "joinPolicy":"open"}),
    )
    .await?;
    let space_id = space.as_str().ok_or("space id")?.to_owned();
    let channel_id = channel.as_str().ok_or("channel id")?.to_owned();
    let root = exec
        .fleet
        .slot(&owner.devices[0])
        .ok_or("owner missing")?
        .data_dir
        .parent()
        .and_then(Path::parent)
        .ok_or("bots root missing")?
        .join("cov66-bots");
    let bots_dir = root.join("bots");
    std::fs::create_dir_all(&root).map_err(|e| e.to_string())?;
    let loaded = LoadedBot::open(
        &bots_dir,
        "giveaway",
        Protector::Password(PASSPHRASE),
        true,
        hub_bot_host::supervisor::Limits::default(),
        Arc::default(),
    )
    .await
    .map_err(|e| format!("bot create failed: {}", e.code))?;
    let loaded = Arc::new(loaded);
    let result = exercise(exec, &loaded, &space_id, &channel_id).await;
    loaded.close().await;
    result
}

/// The bot's last log lines (its add service notes every answer and why a
/// request was refused), for a failure's message.
async fn bot_log(bot: &LoadedBot) -> String {
    control(bot, ControlCommand::LogsTail { lines: 30 })
        .await
        .map_or_else(|error| error, |tail| tail["lines"].to_string())
}

async fn control(bot: &LoadedBot, command: ControlCommand) -> Result<Value, String> {
    LocalController(Arc::clone(&bot.bot))
        .control(command)
        .await
        .map_err(|e| format!("{}: {}", e.code, e.message))
}

/// The members who take part: the plan's accounts other than the owner, up to the scale.
fn members(exec: &Exec, owner: &str) -> Vec<crate::orch::plan::PlanAccount> {
    let wanted = scale("HUB_SWARM_BOT_LOAD_MEMBERS", 12);
    exec.plan
        .accounts
        .iter()
        .filter(|a| a.id != owner)
        .take(wanted)
        .cloned()
        .collect()
}

async fn exercise(
    exec: &Exec,
    loaded: &LoadedBot,
    space: &str,
    channel: &str,
) -> Result<(), String> {
    let (owner, _, _, _) = pair(exec)?;
    let crowd = members(exec, &owner.id);
    let giveaways = scale("HUB_SWARM_BOT_LOAD_GIVEAWAYS", 3);

    // The script: the giveaway example, fetched and shown, then confirmed by its hash.
    let source = giveaway_example().display().to_string();
    let shown = control(loaded, ControlCommand::ScriptSetFrom { source }).await?;
    let hash = shown["hash"].as_str().ok_or("no manifest hash")?.to_owned();
    control(loaded, ControlCommand::ScriptConfirm { hash }).await?;

    // The crowd's join link first, before the bot's adds touch the Space.
    let crowd_link = call(
        exec,
        &owner.devices[0],
        "join_link",
        json!({"spaceId": space, "requiresApproval": false, "maxUses": crowd.len().max(1)}),
    )
    .await?;
    // The bot is added by its code: a Space admin enters it, sees the card,
    // and confirms. Standard mode is the lean storage the probe asserts.
    loaded
        .bot
        .set_add_policy(hub_core::bot_add::BotAddPolicy::Public)
        .map_err(|e| e.message)?;
    let codes = loaded
        .account
        .bot_add_code(hub_core::bot_add::BotAddPolicy::Public)
        .await
        .map_err(|e| e.code)?;
    let code = codes["short"].as_str().ok_or("add code")?.to_owned();
    let preview = call(
        exec,
        &owner.devices[0],
        "bot_add_preview",
        json!({"code": code}),
    )
    .await?;
    let expected = preview["bot"].as_str().ok_or("preview bot")?.to_owned();
    let added = call(
        exec,
        &owner.devices[0],
        "bot_add_request",
        json!({"code": code, "spaceId": space, "mode": "standard", "expectedBot": expected}),
    )
    .await;
    if added
        .as_ref()
        .map_or(true, |added| added["outcome"] != "joined")
    {
        return Err(format!(
            "the Space add by code did not join: {added:?}; the bot's log: {}",
            bot_log(loaded).await
        ));
    }
    // A group uses the same room engine: the same code adds the bot there.
    let group = call(
        exec,
        &owner.devices[0],
        "group_create",
        json!({"name": "cov66-group", "members": []}),
    )
    .await?;
    let group_id = group["group"]["groupId"]
        .as_str()
        .ok_or("group id")?
        .to_owned();
    let group_preview = call(
        exec,
        &owner.devices[0],
        "bot_add_preview",
        json!({"code": code}),
    )
    .await?;
    let group_added = call(
        exec,
        &owner.devices[0],
        "bot_add_request",
        json!({"code": code, "spaceId": group_id, "mode": "standard",
            "expectedBot": group_preview["bot"]}),
    )
    .await;
    if group_added
        .as_ref()
        .map_or(true, |added| added["outcome"] != "joined")
    {
        return Err(format!(
            "the group add by code did not join: {group_added:?}; the bot's log: {}",
            bot_log(loaded).await
        ));
    }
    for person in &crowd {
        let input = json!({"spaceId": space, "linkText": crowd_link["linkText"], "joinHistory": "last_7_days"});
        // A member already in the Space (the fixture pair) refuses a second join: fine.
        let _ = call(exec, &person.devices[0], "redeem_join_link", input).await;
    }
    let bot_account = loaded.account.account_id().ok_or("bot account")?;
    poll(
        exec,
        &owner.devices[0],
        "members",
        json!({"spaceId": space}),
        |v| {
            v["members"]
                .as_array()
                .is_some_and(|rows| rows.iter().any(|m| m["accountId"] == bot_account.as_str()))
        },
    )
    .await?;
    // A plain member, once the bot is back to owners-only: the bot refuses
    // (or the member's app already refuses to make an invite it has no right
    // to). Then the policy goes back for the rest of the probe.
    loaded
        .bot
        .set_add_policy(hub_core::bot_add::BotAddPolicy::Owners)
        .map_err(|e| e.message)?;
    match call(
        exec,
        &crowd[0].devices[0],
        "bot_add_request",
        json!({"code": code, "spaceId": space, "mode": "standard", "expectedBot": expected}),
    )
    .await
    {
        Ok(answer) if answer["outcome"] == "owners_only" => {}
        Err(_) => {}
        Ok(answer) => {
            return Err(format!(
                "a plain member's add by code was not refused: {answer}"
            ));
        }
    }
    loaded
        .bot
        .set_add_policy(hub_core::bot_add::BotAddPolicy::Public)
        .map_err(|e| e.message)?;
    control(loaded, ControlCommand::Start).await?;
    // A bot sees what happens after it started and read its channels: the giveaways start
    // once it registered `/giveaway`, which it does when its host says hello.
    let registered_by = Instant::now() + WAIT;
    while !loaded.bot.host().counters()["commands"]
        .as_array()
        .is_some_and(|commands| commands.iter().any(|name| name == "giveaway"))
    {
        if Instant::now() >= registered_by {
            return Err("the giveaway bot never registered /giveaway".into());
        }
        tokio::time::sleep(Duration::from_millis(300)).await;
    }

    // Concurrent giveaways: each started by a member, each announced by the bot.
    let kv = loaded.bot.host().kv();
    let mut started = Vec::new();
    for index in 0..giveaways {
        let starter = &crowd[index % crowd.len()];
        let prize = format!("cov66-prize-{index}");
        let sent_at = Instant::now();
        call(
            exec,
            &starter.devices[0],
            "send_space",
            json!({"spaceId": space, "channelId": channel,
                "text": format!("/giveaway start prize:{prize} duration:1h winners:2")}),
        )
        .await?;
        started.push((prize, sent_at));
    }
    let mut latencies = Vec::new();
    let mut records = Vec::new();
    for (prize, sent_at) in &started {
        let deadline = Instant::now() + WAIT;
        let record = loop {
            let found = giveaway_records(kv)
                .into_iter()
                .find(|r| r["prize"] == prize.as_str() && r["message_id"].is_string());
            if let Some(record) = found {
                break record;
            }
            if Instant::now() >= deadline {
                return Err(format!("the bot never announced {prize}"));
            }
            tokio::time::sleep(Duration::from_millis(200)).await;
        };
        latencies.push(sent_at.elapsed().as_millis() as u64);
        records.push(record);
    }

    // Entries: every member reacts to every announcement.
    let mut expected: Vec<BTreeSet<String>> = vec![BTreeSet::new(); records.len()];
    for person in &crowd {
        let Some(account) = crate::orch::ledger::lock(&exec.ledger).account_id(&person.id) else {
            continue;
        };
        for (index, record) in records.iter().enumerate() {
            // The bot's store names its announcement by its create operation id (the bot
            // protocol's `message_id`) as soon as the bot sent it; a member reacts once the
            // announcement reached it (`scoped_not_found` until then), as a person reacts to
            // what it sees.
            let deadline = Instant::now() + WAIT;
            loop {
                match call(
                    exec,
                    &person.devices[0],
                    "react_space_op",
                    json!({"spaceId": space, "channelId": channel,
                        "operationId": record["message_id"], "emoji": EMOJI}),
                )
                .await
                {
                    Ok(_) => break,
                    Err(code) if code.ends_with("not_found") && Instant::now() < deadline => {
                        tokio::time::sleep(Duration::from_millis(500)).await;
                    }
                    Err(code) => return Err(code),
                }
            }
            expected[index].insert(account.clone());
        }
    }
    for (index, record) in records.iter().enumerate() {
        let id = record["id"].as_str().ok_or("giveaway id")?;
        let deadline = Instant::now() + WAIT;
        loop {
            let entrants = entrants(kv, id);
            if expected[index].is_subset(&entrants) {
                break;
            }
            if Instant::now() >= deadline {
                let lost: Vec<_> = expected[index].difference(&entrants).collect();
                return Err(format!("giveaway {id} lost entries: {lost:?}"));
            }
            tokio::time::sleep(Duration::from_millis(500)).await;
        }
    }

    // One ends now, with winners from its entrants; the others stay open.
    let first = records[0]["id"].as_str().ok_or("giveaway id")?.to_owned();
    call(
        exec,
        &crowd[0].devices[0],
        "send_space",
        json!({"spaceId": space, "channelId": channel, "text": format!("/giveaway end id:{first}")}),
    )
    .await?;
    let deadline = Instant::now() + WAIT;
    let winners = loop {
        let state = kv
            .get(&format!("giveaway:{first}"))
            .ok()
            .flatten()
            .unwrap_or(Value::Null);
        if state["status"] == "ended" {
            break state["winners_list"].clone();
        }
        if Instant::now() >= deadline {
            return Err(format!("giveaway {first} never ended"));
        }
        tokio::time::sleep(Duration::from_millis(500)).await;
    };
    let winners: Vec<String> = winners
        .as_array()
        .ok_or("no winners list")?
        .iter()
        .filter_map(|w| w.as_str().map(str::to_owned))
        .collect();
    let pool = entrants(kv, &first);
    if winners.is_empty() || winners.iter().any(|w| !pool.contains(w)) {
        return Err(format!("winners {winners:?} are not all entrants"));
    }
    for record in &records[1..] {
        let id = record["id"].as_str().unwrap_or_default();
        let state = kv.get(&format!("giveaway:{id}")).ok().flatten();
        if state.is_none_or(|s| s["status"] != "active") {
            return Err(format!("giveaway {id} did not stay open"));
        }
    }

    // Lean storage: the kv quota, no files without a mirror, the newest week of history.
    let status = control(loaded, ControlCommand::Status).await?;
    let storage = &status["storage"];
    let kv_bytes = storage["kvBytes"].as_u64().ok_or("no kv bytes")?;
    if kv_bytes > hub_bot_host::kv::MAX_TOTAL_BYTES as u64 {
        return Err(format!("kv over quota: {kv_bytes}"));
    }
    if storage["filesBytes"].as_u64() != Some(0) {
        return Err(format!(
            "the bot downloaded files without a mirror: {storage}"
        ));
    }
    let window = loaded
        .account
        .history_window(space)
        .await
        .map_err(|e| e.code)?;
    if window != hub_desktop_lib::headless_account::BOT_JOIN_HISTORY {
        return Err(format!("the bot holds {window} of the Space"));
    }

    latencies.sort_unstable();
    let p95 = latencies[(latencies.len() * 95).div_ceil(100).saturating_sub(1)];
    exec.log.write(&json!({
        "event": "coverage_bot_load",
        "spaceId": space,
        "members": crowd.len(),
        "giveaways": records.len(),
        "commandToAnnouncementP95Ms": p95,
        "host": loaded.bot.host().counters(),
        "storage": storage,
        "winners": winners.len(),
    }));
    Ok(())
}

/// Every key with `prefix`, page by page.
fn all_keys(kv: &hub_bot_host::kv::KvStore, prefix: &str) -> Vec<String> {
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

/// Every giveaway record in the bot's storage.
fn giveaway_records(kv: &hub_bot_host::kv::KvStore) -> Vec<Value> {
    all_keys(kv, "giveaway:")
        .iter()
        .filter(|k| k.matches(':').count() == 1 && *k != "giveaway:index")
        .filter_map(|k| kv.get(k).ok().flatten())
        .collect()
}

/// The entrants of giveaway `id`, across its pages.
fn entrants(kv: &hub_bot_host::kv::KvStore, id: &str) -> BTreeSet<String> {
    let prefix = format!("giveaway:{id}:entrants:");
    all_keys(kv, &prefix)
        .iter()
        .filter_map(|k| kv.get(k).ok().flatten())
        .filter_map(|page| page.as_array().cloned())
        .flatten()
        .filter_map(|a| a.as_str().map(str::to_owned))
        .collect()
}
