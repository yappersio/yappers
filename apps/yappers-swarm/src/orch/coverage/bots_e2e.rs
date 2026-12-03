//! `--coverage bots-e2e` (rank 77): chess, the AI agent's `run_command` and Spacecoin, end to
//! end on real member devices.
//!
//! Two bots run under `yappers-server`'s headless runtime in one Space with the two fixture
//! members (the owner and a member):
//!
//! 1. **Chess.** The owner types `/chess <member>`; both take a side and play two moves; the
//!    bot's kv holds them.
//! 2. **MCP `run_command`.** MCP is turned on for the chess bot, the owner presses **Allow AI**
//!    on its consent card, the member writes "@chess-bot open a chess game for me and @owner".
//!    An MCP client (the bot's real rmcp server over its stdio transport) reads the message and
//!    calls `run_command` with `/chess <owner>`: a game starts with the member as the invoker.
//!    A second run for the same message is refused `already_ran`.
//! 3. **Spacecoin under the bot.** `/coin start`; the member claims twice from the card (the
//!    second answers `cooldown`), pays the owner by card and by `/coin transfer`, is refused a
//!    purchase without coins and an admin grant; the owner grants by command; the member buys
//!    elma. Every step is checked in the bot's kv and in the state the members' devices hold.
//! 4. **Spacecoin hosted by a person.** The owner posts the Yapp (no bot); the member's claim,
//!    purchase and transfer are request updates; the owner's page is simulated by
//!    `bots/examples/spacecoin/e2e/page-host-pass.mjs` (the Yapp's own host code under node)
//!    over the owner's update log, its output written as the owner's update. A request waits
//!    while the host does not pass, a second claim answers `cooldown`, a member's forged state
//!    is ignored.
//!
//! Needs `node` on PATH (the bots' runtime) and `--network public`, like rank 69.

use super::yappers_server_samples::{
    control, join, no_raw_account, open_bot, send, update, update_log, wait_app, wait_host_call,
    wait_press,
};
use super::{call, pair, poll, spaces::space_pair_with};
use crate::orch::exec::Exec;
use hub_bot_host::account::{AccountCall, BotAccount};
use hub_bot_host::control::ControlCommand;
use hub_bot_host::kv::KvStore;
use hub_desktop_lib::headless_account::LoadedBot;
use serde_json::{Value, json};
use std::{
    path::{Path, PathBuf},
    sync::Arc,
    time::{Duration, Instant},
};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

const WAIT: Duration = Duration::from_secs(240);

pub(super) const TIMEOUT: Duration = Duration::from_secs(30 * 60);

fn spacecoin_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../bots/examples/spacecoin")
}

pub(super) async fn run(exec: &Exec) -> Result<(), String> {
    let (owner, member, owner_id, member_id) = pair(exec)?;
    let (space, channel) = space_pair_with(
        exec,
        &owner,
        &member,
        &member_id,
        json!({"name":"bots-e2e", "joinPolicy":"open"}),
    )
    .await?;
    let space = space.as_str().ok_or("space id")?.to_owned();
    let channel = channel.as_str().ok_or("channel id")?.to_owned();
    let root = exec
        .fleet
        .slot(&owner.devices[0])
        .ok_or("owner missing")?
        .data_dir
        .parent()
        .and_then(Path::parent)
        .ok_or("bots root missing")?
        .join("cov77-bots")
        .join("bots");
    std::fs::create_dir_all(&root).map_err(|error| error.to_string())?;
    let chess = open_bot(&root, "chess-bot", "chess-bot").await?;
    let coin = open_bot(&root, "spacecoin", "spacecoin").await?;
    let ctx = Ctx {
        exec,
        owner: owner.devices[0].clone(),
        member: member.devices[0].clone(),
        owner_id,
        member_id,
        space,
        channel,
    };
    let result = async {
        for (bot, command) in [(&chess, "chess"), (&coin, "coin")] {
            join(exec, bot, &ctx.owner, &ctx.space).await?;
            control(bot, ControlCommand::Start).await?;
            wait_command(bot, command).await?;
        }
        let bots: Vec<String> = [&chess, &coin]
            .iter()
            .map(|bot| bot.account.account_id().ok_or("bot account"))
            .collect::<Result<_, _>>()?;
        poll(
            exec,
            &ctx.owner,
            "members",
            json!({"spaceId": ctx.space}),
            |value| {
                value["members"].as_array().is_some_and(|rows| {
                    bots.iter()
                        .all(|bot| rows.iter().any(|row| row["accountId"] == bot.as_str()))
                })
            },
        )
        .await?;
        let moves = ctx.chess(&chess).await?;
        let ai_game = ctx.run_command(&chess, &bots[0]).await?;
        let coins = ctx.spacecoin_bot(&coin).await?;
        let hosted = ctx.spacecoin_page().await?;
        exec.log.write(&json!({
            "event": "coverage_bots_e2e",
            "spaceId": ctx.space,
            "chess": {"moves": moves},
            "run_command": ai_game,
            "spacecoin_bot": coins,
            "spacecoin_page": hosted,
        }));
        Ok::<(), String>(())
    }
    .await;
    chess.close().await;
    coin.close().await;
    result
}

struct Ctx<'a> {
    exec: &'a Exec,
    owner: String,
    member: String,
    owner_id: String,
    member_id: String,
    space: String,
    channel: String,
}

impl Ctx<'_> {
    async fn send(&self, device: &str, text: &str) -> Result<(), String> {
        send(self.exec, device, &self.space, &self.channel, text).await
    }

    async fn update(&self, device: &str, message: &str, payload: Value) -> Result<(), String> {
        update(
            self.exec,
            device,
            &self.space,
            &self.channel,
            message,
            payload,
        )
        .await
    }

    async fn log(&self, device: &str, message: &str) -> Result<Value, String> {
        update_log(self.exec, device, &self.space, &self.channel, message).await
    }

    async fn host_call(
        &self,
        device: &str,
        instance: &str,
        method: &str,
        params: Value,
    ) -> Result<Value, String> {
        wait_host_call(self.exec, device, instance, method, &params.to_string()).await
    }

    /// `/chess <member>`, both sides taken, `e2e4` and `e7e5`.
    async fn chess(&self, chess: &LoadedBot) -> Result<Value, String> {
        self.send(&self.owner, &format!("/chess {}", self.member_id))
            .await?;
        let game = wait_key_match(chess.bot.host().kv(), "chess:", |record| {
            record["message_id"].is_string()
                && record["opponent_account"] == self.member_id.as_str()
        })
        .await?;
        let message = game["message_id"]
            .as_str()
            .ok_or("chess message")?
            .to_owned();
        let instance = game["instance"]
            .as_str()
            .ok_or("chess instance")?
            .to_owned();
        for device in [&self.owner, &self.member] {
            wait_app(self.exec, device, &self.space, &self.channel, &message).await?;
        }
        self.update(
            &self.member,
            &message,
            json!({"v":1,"type":"join","kind":"join","color":"w"}),
        )
        .await?;
        self.update(
            &self.owner,
            &message,
            json!({"v":1,"type":"join","kind":"join","color":"b"}),
        )
        .await?;
        let key = format!("chess:{instance}");
        wait_key(chess.bot.host().kv(), &key, |record| {
            record["seats"]["w"].is_string() && record["seats"]["b"].is_string()
        })
        .await?;
        self.update(
            &self.member,
            &message,
            json!({"v":1,"type":"move","kind":"move","uci":"e2e4","round":0,"ply":0}),
        )
        .await?;
        wait_key(chess.bot.host().kv(), &key, |record| {
            record["moves"].as_array().is_some_and(|m| m.len() == 1)
        })
        .await?;
        self.update(
            &self.owner,
            &message,
            json!({"v":1,"type":"move","kind":"move","uci":"e7e5","round":0,"ply":1}),
        )
        .await?;
        let played = wait_key(chess.bot.host().kv(), &key, |record| {
            record["moves"] == json!(["e2e4", "e7e5"])
        })
        .await?;
        no_raw_account(
            &self.log(&self.owner, &message).await?["updates"],
            &[self.owner_id.as_str(), self.member_id.as_str()],
        )?;
        Ok(played["moves"].clone())
    }

    /// The member asks the bot in words; the AI agent runs `/chess` on the member's behalf.
    async fn run_command(&self, chess: &LoadedBot, bot_account: &str) -> Result<Value, String> {
        let engine = hub_bot_host::mcp::engine::McpEngine::for_bot(&chess.bot);
        engine
            .enable()
            .await
            .map_err(|error| format!("mcp enable: {error}"))?;
        let consent = chess
            .bot
            .host()
            .ask_ai_consent(&self.space, Some(self.channel.clone()))
            .await
            .map_err(|refusal| format!("ask consent: {}", refusal.message))?;
        wait_press(
            self.exec,
            &self.owner,
            &self.space,
            &self.channel,
            &consent.card,
            hub_bot_host::ai_consent::ALLOW,
        )
        .await?;
        let deadline = Instant::now() + WAIT;
        while chess.bot.host().ai_consent(&self.space).await
            != hub_bot_host::ai_consent::AiConsent::Allowed
        {
            if Instant::now() > deadline {
                return Err("the owner's Allow AI never took effect".into());
            }
            tokio::time::sleep(Duration::from_millis(500)).await;
        }
        let nonce = crate::nonce::item_nonce(self.exec.config.seed, "cov77-ask");
        let marker = crate::nonce::item_marker(&nonce);
        call(
            self.exec,
            &self.member,
            "send_space",
            json!({"spaceId": self.space, "channelId": self.channel,
                "text": format!("@chess-bot open a chess game for me and @owner {marker}"),
                "mentions": [bot_account, self.owner_id]}),
        )
        .await?;

        let mut mcp = Stdio::open(Arc::clone(&engine)).await?;
        let tools = mcp.request("tools/list", json!({})).await?;
        let run_tool = tools["tools"]
            .as_array()
            .and_then(|tools| tools.iter().find(|tool| tool["name"] == "run_command"))
            .ok_or("run_command is not offered")?;
        if !run_tool["description"]
            .as_str()
            .unwrap_or_default()
            .contains("/chess")
        {
            return Err(format!("run_command does not list /chess: {run_tool}"));
        }
        let deadline = Instant::now() + WAIT;
        let asking = loop {
            let read = mcp
                .tool(
                    "read_messages",
                    json!({"space": self.space, "channel": self.channel, "limit": 50}),
                )
                .await?;
            if let Some(found) = read["messages"]
                .as_array()
                .into_iter()
                .flatten()
                .find(|message| {
                    message["text"]["untrusted"]["text"]
                        .as_str()
                        .is_some_and(|text| text.contains(&marker))
                })
            {
                break found["id"].as_str().ok_or("message id")?.to_owned();
            }
            if Instant::now() > deadline {
                return Err("the asking message never reached the bot".into());
            }
            tokio::time::sleep(Duration::from_millis(500)).await;
        };
        let args = json!({"space": self.space, "channel": self.channel, "message_id": asking,
            "command": format!("/chess {}", self.owner_id)});
        let ran = mcp.tool("run_command", args.clone()).await?;
        if ran["status"] != "sent" || ran["invoker"] != self.member_id.as_str() {
            return Err(format!("run_command answered {ran}"));
        }
        let game = wait_key_match(chess.bot.host().kv(), "chess:", |record| {
            record["invoker_account"] == self.member_id.as_str()
                && record["opponent_account"] == self.owner_id.as_str()
        })
        .await?;
        let again = mcp.tool_error("run_command", args).await?;
        if again != "already_ran" {
            return Err(format!("a second run for the same message was {again}"));
        }
        drop(mcp);
        engine
            .disable()
            .await
            .map_err(|error| format!("mcp disable: {error}"))?;
        Ok(json!({"message": asking, "instance": game["instance"], "second": again}))
    }

    /// Spacecoin refereed by the bot.
    async fn spacecoin_bot(&self, coin: &LoadedBot) -> Result<Value, String> {
        let kv = coin.bot.host().kv();
        let space_key = format!("sc:{}", self.space);
        let member_key = format!("sc:{}:a:{}", self.space, self.member_id);
        let owner_key = format!("sc:{}:a:{}", self.space, self.owner_id);
        self.send(&self.owner, "/coin start").await?;
        let record = wait_key(kv, &space_key, |record| record["message_id"].is_string()).await?;
        let instance = record["instance"]
            .as_str()
            .ok_or("card instance")?
            .to_owned();
        let message = record["message_id"]
            .as_str()
            .ok_or("card message")?
            .to_owned();
        for device in [&self.owner, &self.member] {
            wait_app(self.exec, device, &self.space, &self.channel, &message).await?;
        }
        let info = self
            .host_call(&self.member, &instance, "info", json!({}))
            .await?;
        if info["spacecoin"] != 1 {
            return Err(format!("info answered {info}"));
        }
        let first = self
            .host_call(&self.member, &instance, "claim", json!({}))
            .await?;
        let second = self
            .host_call(&self.member, &instance, "claim", json!({}))
            .await?;
        if first["ok"] != true || first["balance"] != 10 {
            return Err(format!("the first claim answered {first}"));
        }
        if second["ok"] != false
            || second["code"] != "cooldown"
            || second["wait_ms"].as_u64().is_none_or(|w| w == 0)
        {
            return Err(format!("the second claim answered {second}"));
        }
        // The owner opens the card (the bot learns its card address) and claims.
        self.host_call(&self.owner, &instance, "claim", json!({}))
            .await?;
        let owner_addr = wait_key(kv, &owner_key, |held| held["addr"].is_string()).await?["addr"]
            .as_str()
            .ok_or("owner address")?
            .to_owned();
        let paid = self
            .host_call(
                &self.member,
                &instance,
                "transfer",
                json!({"to": owner_addr, "amount": 4}),
            )
            .await?;
        if paid["ok"] != true || paid["balance"] != 6 {
            return Err(format!("the card transfer answered {paid}"));
        }
        self.send(
            &self.member,
            &format!("/coin transfer @{} 3", self.owner_id),
        )
        .await?;
        wait_key(kv, &member_key, |held| held["balance"] == 3).await?;
        let poor = self
            .host_call(
                &self.member,
                &instance,
                "buy",
                json!({"item": "elma", "n": 1}),
            )
            .await?;
        if poor["ok"] != false || poor["code"] != "insufficient" {
            return Err(format!("a purchase without coins answered {poor}"));
        }
        // A member's admin command is refused; the owner's is applied.
        self.send(
            &self.member,
            &format!("/coin grant @{} 1000", self.member_id),
        )
        .await?;
        wait_bot_said(coin, &self.space, &self.channel, "Only the Space owner").await?;
        if kv
            .get(&member_key)
            .ok()
            .flatten()
            .map(|held| held["balance"].clone())
            != Some(json!(3))
        {
            return Err("a member's grant changed the ledger".into());
        }
        self.send(&self.owner, &format!("/coin grant @{} 100", self.member_id))
            .await?;
        wait_key(kv, &member_key, |held| held["balance"] == 103).await?;
        let bought = self
            .host_call(
                &self.member,
                &instance,
                "buy",
                json!({"item": "elma", "n": 2}),
            )
            .await?;
        if bought["ok"] != true || bought["balance"] != 53 || bought["elma"] != 2 {
            return Err(format!("the purchase answered {bought}"));
        }
        // What the members' devices render: the deployer's latest state.
        let member_addr = kv
            .get(&member_key)
            .ok()
            .flatten()
            .and_then(|held| held["addr"].as_str().map(str::to_owned))
            .ok_or("member address")?;
        for device in [&self.owner, &self.member] {
            let state = self
                .wait_state(device, &message, |state| {
                    state["authority"] == "bot"
                        && row(state, &member_addr).is_some_and(|r| r["b"] == 53 && r["e"] == 2)
                })
                .await?;
            if row(&state, &owner_addr).is_none_or(|r| r["b"] != 17) {
                return Err(format!("{device} shows the owner's row as {state}"));
            }
        }
        no_raw_account(
            &self.log(&self.member, &message).await?["updates"],
            &[self.owner_id.as_str(), self.member_id.as_str()],
        )?;
        Ok(
            json!({"member": {"balance": 53, "elma": 2}, "owner": {"balance": 17},
            "second_claim": second["code"], "poor": poor["code"]}),
        )
    }

    /// Spacecoin hosted by the owner's page, no bot.
    async fn spacecoin_page(&self) -> Result<Value, String> {
        let sent = call(
            self.exec,
            &self.owner,
            "webxdc_send_channel_app",
            json!({"spaceId": self.space, "channelId": self.channel}),
        )
        .await?;
        let message = sent["operationId"]
            .as_str()
            .ok_or("app message")?
            .to_owned();
        for device in [&self.owner, &self.member] {
            wait_app(self.exec, device, &self.space, &self.channel, &message).await?;
        }
        let request = |kind: &str, extra: Value| {
            let mut payload = json!({"v": 1, "type": "req", "kind": kind, "name": "Member"});
            if let (Some(map), Value::Object(extra)) = (payload.as_object_mut(), extra) {
                map.extend(extra);
            }
            payload
        };
        // The host is away: the member's claim waits.
        self.update(&self.member, &message, request("claim", json!({})))
            .await?;
        let member_addr = self
            .wait_sender(&message, |payload| payload["kind"] == "claim")
            .await?;
        let waiting = self.log(&self.member, &message).await?;
        if deployer_state(&waiting).is_some() {
            return Err("a state appeared without the host".into());
        }
        // The host opens the Yapp: one pass applies the queue.
        let state = self.host_pass(&message, 1, None).await?;
        if row(&state, &member_addr).is_none_or(|r| r["b"] != 10) {
            return Err(format!("the queued claim was not applied: {state}"));
        }
        self.update(&self.member, &message, request("claim", json!({})))
            .await?;
        let state = self.host_pass(&message, 1, None).await?;
        if row(&state, &member_addr).is_none_or(|r| r["r"]["c"] != "cooldown" || r["b"] != 10) {
            return Err(format!("the second claim was not refused: {state}"));
        }
        self.update(
            &self.member,
            &message,
            request("buy", json!({"item": "elma", "n": 1})),
        )
        .await?;
        let state = self.host_pass(&message, 1, None).await?;
        if row(&state, &member_addr).is_none_or(|r| r["r"]["c"] != "insufficient") {
            return Err(format!("a purchase without coins was not refused: {state}"));
        }
        // The deployer's own actions: claim (a row of its own), then a grant to the member.
        let owner_addr = self.log(&self.owner, &message).await?["deployer"]
            .as_str()
            .ok_or("deployer")?
            .to_owned();
        self.host_pass(&message, 0, Some(json!({"kind": "claim", "name": "Owner"})))
            .await?;
        self.host_pass(
            &message,
            0,
            Some(json!({"kind": "grant", "to": member_addr, "amount": 100})),
        )
        .await?;
        self.update(
            &self.member,
            &message,
            request("buy", json!({"item": "elma", "n": 2})),
        )
        .await?;
        self.update(
            &self.member,
            &message,
            request("transfer", json!({"to": owner_addr, "amount": 7})),
        )
        .await?;
        // A member's own "state" is never trusted.
        self.update(
            &self.member,
            &message,
            json!({"v":1,"type":"state","kind":"state","authority":"page","seq":999999,
                "rows":[{"a": member_addr, "n": "Member", "b": 999999, "e": 0, "c": 0, "s": 0}]}),
        )
        .await?;
        let state = self.host_pass(&message, 2, None).await?;
        let member_row = row(&state, &member_addr).ok_or("member row")?;
        // 110 - 2 * 25 - 7.
        if member_row["b"] != 53
            || member_row["e"] != 2
            || row(&state, &owner_addr).is_none_or(|r| r["b"] != 17)
        {
            return Err(format!("the host's state is {state}"));
        }
        let shown = self
            .wait_state(&self.member, &message, |state| {
                row(state, &member_addr).is_some_and(|r| r["b"] == 53 && r["e"] == 2)
            })
            .await?;
        Ok(json!({"member": row(&shown, &member_addr), "owner": row(&shown, &owner_addr)}))
    }

    /// The sender address of the member's newest update matching `matches`, seen on the owner.
    async fn wait_sender(
        &self,
        message: &str,
        matches: impl Fn(&Value) -> bool,
    ) -> Result<String, String> {
        let deadline = Instant::now() + WAIT;
        loop {
            let log = self.log(&self.owner, message).await?;
            let deployer = log["deployer"].as_str().unwrap_or_default();
            if let Some(addr) = log["updates"]
                .as_array()
                .into_iter()
                .flatten()
                .rev()
                .find_map(|update| {
                    (update["sender_addr"].as_str() != Some(deployer)
                        && matches(&update["payload"]))
                    .then(|| update["sender_addr"].as_str().map(str::to_owned))
                    .flatten()
                })
            {
                return Ok(addr);
            }
            if Instant::now() > deadline {
                return Err("the member's request never reached the host".into());
            }
            tokio::time::sleep(Duration::from_millis(500)).await;
        }
    }

    /// One pass of the owner's page: waits until `pending` requests are in the owner's log, runs
    /// the Yapp's host code under node, writes its state as the owner's update. Answers it.
    async fn host_pass(
        &self,
        message: &str,
        pending: u64,
        act: Option<Value>,
    ) -> Result<Value, String> {
        let deadline = Instant::now() + WAIT;
        let output = loop {
            let log = self.log(&self.owner, message).await?;
            let mut input = json!({"deployer": log["deployer"], "updates": log["updates"]});
            if let Some(act) = &act {
                input["act"] = act.clone();
            }
            let output = node_pass(&input).await?;
            if output["pending"].as_u64() >= Some(pending) {
                break output;
            }
            if Instant::now() > deadline {
                return Err(format!(
                    "the host never saw {pending} waiting requests: {output}"
                ));
            }
            tokio::time::sleep(Duration::from_millis(500)).await;
        };
        let state = output["state"].clone();
        if state.is_null() {
            return Err(format!("the host pass changed nothing: {output}"));
        }
        self.update(&self.owner, message, state.clone()).await?;
        // The next pass reads this state back from the owner's own log.
        let seq = state["seq"].clone();
        self.wait_state(&self.owner, message, |held| held["seq"] == seq)
            .await
    }

    /// The deployer's latest state on `device`, once `matches` holds.
    async fn wait_state(
        &self,
        device: &str,
        message: &str,
        matches: impl Fn(&Value) -> bool,
    ) -> Result<Value, String> {
        let deadline = Instant::now() + WAIT;
        loop {
            let log = self.log(device, message).await?;
            if let Some(state) = deployer_state(&log)
                && matches(&state)
            {
                return Ok(state);
            }
            if Instant::now() > deadline {
                return Err(format!(
                    "{device} never showed the expected state: {:?}",
                    deployer_state(&log)
                ));
            }
            tokio::time::sleep(Duration::from_millis(500)).await;
        }
    }
}

/// What a page renders: the deployer's newest `state` (highest `seq`); others' are ignored.
fn deployer_state(log: &Value) -> Option<Value> {
    let deployer = log["deployer"].as_str()?;
    log["updates"]
        .as_array()?
        .iter()
        .filter(|update| {
            update["sender_addr"].as_str() == Some(deployer) && update["payload"]["type"] == "state"
        })
        .map(|update| update["payload"].clone())
        .max_by_key(|state| state["seq"].as_u64().unwrap_or(0))
}

fn row<'a>(state: &'a Value, addr: &str) -> Option<&'a Value> {
    state["rows"]
        .as_array()?
        .iter()
        .find(|row| row["a"] == addr)
}

/// Runs `e2e/page-host-pass.mjs` with `input` on stdin.
async fn node_pass(input: &Value) -> Result<Value, String> {
    let script = spacecoin_dir().join("e2e/page-host-pass.mjs");
    let mut child = tokio::process::Command::new("node")
        .arg(&script)
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .map_err(|error| format!("node: {error}"))?;
    let mut stdin = child.stdin.take().ok_or("node stdin")?;
    stdin
        .write_all(input.to_string().as_bytes())
        .await
        .map_err(|error| error.to_string())?;
    drop(stdin);
    let output = tokio::time::timeout(Duration::from_secs(30), child.wait_with_output())
        .await
        .map_err(|_| "the page-host pass timed out".to_owned())?
        .map_err(|error| error.to_string())?;
    if !output.status.success() {
        return Err(format!(
            "the page-host pass failed: {}",
            String::from_utf8_lossy(&output.stderr)
        ));
    }
    serde_json::from_slice(&output.stdout)
        .map_err(|error| format!("page-host pass output: {error}"))
}

/// A JSON-RPC client on the bot's MCP server over a stdio pipe (what `bot mcp stdio` serves).
struct Stdio {
    write: tokio::io::WriteHalf<tokio::io::DuplexStream>,
    lines: tokio::io::Lines<BufReader<tokio::io::ReadHalf<tokio::io::DuplexStream>>>,
    id: u64,
}

impl Stdio {
    async fn open(engine: Arc<hub_bot_host::mcp::engine::McpEngine>) -> Result<Self, String> {
        let (client, server) = tokio::io::duplex(1 << 20);
        let (server_read, server_write) = tokio::io::split(server);
        tokio::spawn(hub_bot_host::mcp::server::serve_io(
            engine,
            server_read,
            server_write,
            "swarm",
        ));
        let (read, write) = tokio::io::split(client);
        let mut stdio = Self {
            write,
            lines: BufReader::new(read).lines(),
            id: 0,
        };
        stdio
            .request(
                "initialize",
                json!({"protocolVersion": "2025-06-18", "capabilities": {},
                    "clientInfo": {"name": "yappers-swarm", "version": "1"}}),
            )
            .await?;
        stdio
            .line(&json!({"jsonrpc": "2.0", "method": "notifications/initialized"}))
            .await?;
        Ok(stdio)
    }

    async fn line(&mut self, value: &Value) -> Result<(), String> {
        let mut text = value.to_string();
        text.push('\n');
        self.write
            .write_all(text.as_bytes())
            .await
            .map_err(|error| error.to_string())
    }

    async fn request(&mut self, method: &str, params: Value) -> Result<Value, String> {
        self.id += 1;
        let id = self.id;
        self.line(&json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params}))
            .await?;
        loop {
            let line = tokio::time::timeout(Duration::from_secs(60), self.lines.next_line())
                .await
                .map_err(|_| format!("MCP {method} timed out"))?
                .map_err(|error| error.to_string())?
                .ok_or("the MCP session ended")?;
            let answer: Value = serde_json::from_str(&line).map_err(|error| error.to_string())?;
            if answer["id"] != id {
                continue;
            }
            if answer["error"].is_object() {
                return Err(format!("MCP {method}: {}", answer["error"]));
            }
            return Ok(answer["result"].clone());
        }
    }

    /// A tool's structured result; a refused call is an error with its code.
    async fn tool(&mut self, name: &str, args: Value) -> Result<Value, String> {
        let result = self
            .request("tools/call", json!({"name": name, "arguments": args}))
            .await?;
        if result["isError"] == true {
            return Err(format!("{name} refused: {}", result["structuredContent"]));
        }
        Ok(result["structuredContent"].clone())
    }

    /// The code of a refused call; an error when it was not refused.
    async fn tool_error(&mut self, name: &str, args: Value) -> Result<String, String> {
        let result = self
            .request("tools/call", json!({"name": name, "arguments": args}))
            .await?;
        if result["isError"] != true {
            return Err(format!("{name} was not refused: {result}"));
        }
        Ok(result["structuredContent"]["code"]
            .as_str()
            .unwrap_or_default()
            .to_owned())
    }
}

async fn wait_command(loaded: &LoadedBot, command: &str) -> Result<(), String> {
    let deadline = Instant::now() + WAIT;
    loop {
        if loaded.bot.host().counters()["commands"]
            .as_array()
            .is_some_and(|commands| commands.iter().any(|name| name == command))
        {
            return Ok(());
        }
        if Instant::now() >= deadline {
            return Err(format!("the bot never registered /{command}"));
        }
        tokio::time::sleep(Duration::from_millis(300)).await;
    }
}

/// The value at `key` once `matches` holds.
async fn wait_key(
    kv: &KvStore,
    key: &str,
    matches: impl Fn(&Value) -> bool,
) -> Result<Value, String> {
    let deadline = Instant::now() + WAIT;
    loop {
        if let Some(value) = kv.get(key).ok().flatten()
            && matches(&value)
        {
            return Ok(value);
        }
        if Instant::now() >= deadline {
            return Err(format!(
                "{key} never matched: {:?}",
                kv.get(key).ok().flatten()
            ));
        }
        tokio::time::sleep(Duration::from_millis(300)).await;
    }
}

/// The first value under `prefix` for which `matches` holds.
async fn wait_key_match(
    kv: &KvStore,
    prefix: &str,
    matches: impl Fn(&Value) -> bool,
) -> Result<Value, String> {
    let deadline = Instant::now() + WAIT;
    loop {
        for key in super::yappers_server_samples::all_keys(kv, prefix) {
            if let Some(value) = kv.get(&key).ok().flatten()
                && matches(&value)
            {
                return Ok(value);
            }
        }
        if Instant::now() >= deadline {
            return Err(format!("no {prefix} value matched"));
        }
        tokio::time::sleep(Duration::from_millis(300)).await;
    }
}

/// Waits until the bot's own account sent a message containing `needle` in the channel.
async fn wait_bot_said(
    bot: &LoadedBot,
    space: &str,
    channel: &str,
    needle: &str,
) -> Result<(), String> {
    let deadline = Instant::now() + WAIT;
    loop {
        if let Ok(page) = bot
            .account
            .call(AccountCall::Messages {
                space: space.to_owned(),
                channel: channel.to_owned(),
                thread: None,
                limit: 50,
            })
            .await
            && page["messages"]
                .as_array()
                .into_iter()
                .flatten()
                .any(|message| {
                    message["authorAccountId"].as_str() == bot.account.account_id().as_deref()
                        && message["content"]["text"]
                            .as_str()
                            .is_some_and(|text| text.contains(needle))
                })
        {
            return Ok(());
        }
        if Instant::now() >= deadline {
            return Err(format!("the bot never said {needle:?}"));
        }
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
}
