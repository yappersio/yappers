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
//! 3. **Spacecoin held by the bot.** `/coin start`; the member claims twice from the card (the
//!    second answers `cooldown`), pays the owner by wallet code (asked, then confirmed with the
//!    owner's name and code) and by `/coin transfer` (answered to the member alone), is refused
//!    a purchase without coins; the member's `/coinadmin grant` is dropped by the host, the
//!    owner's lands; the member buys elma. Every answer carries the caller's own figures only;
//!    the card's updates carry no balance and name no one.
//! 4. **Spacecoin held by a person.** The owner posts the Yapp (no bot); the owner's holding
//!    page (the Yapp's own host.js under node, over the owner's update log and a ledger file)
//!    announces the key requests are sealed to. The owner's and the member's actions are request
//!    updates made by the Yapp's own code (`bots/examples/spacecoin/e2e/spacecoin-cli.mjs`, each
//!    device with its own key), their bodies sealed to the holder and padded. A request waits
//!    while the holder does not pass, a second claim answers `cooldown`, the member opens only
//!    the answers sealed to it, a member's forged answer is ignored, no update carries a
//!    balance, and no request shows its action, amount or recipient.
//!
//! Needs `node` on PATH (the bots' runtime) and `--network public`, like rank 69.

use super::yappers_server_samples::{
    control, join, no_raw_account, open_bot, send, update, update_log, wait_app, wait_host_call,
    wait_press,
};
use super::{call, pair, poll, spaces::space_pair_with};
use crate::orch::exec::Exec;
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
        last_calls: std::sync::Mutex::new(std::collections::HashMap::new()),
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
        let page_dir = root.join("cov77-page");
        std::fs::create_dir_all(&page_dir).map_err(|error| error.to_string())?;
        let hosted = ctx.spacecoin_page(&page_dir).await?;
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
    /// When each device last called each card method: a person never presses the same button
    /// twice within a method's cooldown (Spacecoin declares 500 ms), so neither does the probe.
    last_calls: std::sync::Mutex<std::collections::HashMap<(String, String), Instant>>,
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
        let key = (device.to_owned(), method.to_owned());
        let last = self
            .last_calls
            .lock()
            .map_err(|_| "pacing lock")?
            .get(&key)
            .copied();
        let wait = pace_wait(last, Instant::now());
        if !wait.is_zero() {
            tokio::time::sleep(wait).await;
        }
        let answered =
            wait_host_call(self.exec, device, instance, method, &params.to_string()).await;
        self.last_calls
            .lock()
            .map_err(|_| "pacing lock")?
            .insert(key, Instant::now());
        answered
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
        // Sent as the composer sends a picked mention: the account list and a member
        // reference over each `@name` (run_command reads the references).
        let text = format!("@chess-bot open a chess game for me and @owner {marker}");
        call(
            self.exec,
            &self.member,
            "send_space",
            json!({"spaceId": self.space, "channelId": self.channel, "text": text,
            "mentions": [bot_account, self.owner_id],
            "references": [
                member_reference(&text, "@chess-bot", bot_account)?,
                member_reference(&text, "@owner", &self.owner_id)?,
            ]}),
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

    /// Spacecoin held by the bot: members ask its methods and get only their own figures.
    async fn spacecoin_bot(&self, coin: &LoadedBot) -> Result<Value, String> {
        let kv = coin.bot.host().kv();
        // The bot names a Space by its id's first 24 characters (kv keys are at most 128 bytes).
        let short = &self.space[..24];
        let space_key = format!("sc:{short}");
        let member_key = format!("sc:{short}:a:{}", self.member_id);
        let owner_key = format!("sc:{short}:a:{}", self.owner_id);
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
        if info["spacecoin"] != 1 || info["balance"] != 0 {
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
        // A card transfer names the recipient by wallet code; the member confirms the name.
        let asked = self
            .host_call(
                &self.member,
                &instance,
                "transfer",
                json!({"to": &owner_addr[..12], "amount": 4}),
            )
            .await?;
        if asked["ok"] != true
            || !asked["to_name"].is_string()
            || asked["to_code"] != owner_addr[..12]
            || !asked["balance"].is_null()
        {
            return Err(format!("the transfer request answered {asked}"));
        }
        let paid = self
            .host_call(
                &self.member,
                &instance,
                "confirm",
                json!({"token": asked["token"]}),
            )
            .await?;
        if paid["ok"] != true || paid["balance"] != 6 {
            return Err(format!("the confirmed transfer answered {paid}"));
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
        // `/coinadmin` is the Space owner's and Admins' (the host drops a member's): the
        // member's grant of 1000 never lands, the owner's later grant of 100 does.
        self.send(
            &self.member,
            &format!("/coinadmin grant @{} 1000", self.member_id),
        )
        .await?;
        self.send(
            &self.owner,
            &format!("/coinadmin grant @{} 100", self.member_id),
        )
        .await?;
        wait_key(kv, &member_key, |held| held["balance"] == 103).await?;
        tokio::time::sleep(Duration::from_secs(5)).await;
        if kv
            .get(&member_key)
            .ok()
            .flatten()
            .map(|held| held["balance"].clone())
            != Some(json!(103))
        {
            return Err("a member's /coinadmin grant changed the ledger".into());
        }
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
        let owner_info = self
            .host_call(&self.owner, &instance, "info", json!({}))
            .await?;
        if owner_info["balance"] != 17 {
            return Err(format!("the owner's own balance is {owner_info}"));
        }
        // The card's updates carry prices, the cooldown and a few anonymous lines: never a
        // balance, an address or a name.
        for device in [&self.owner, &self.member] {
            let log = self.log(device, &message).await?;
            no_balance(&log)?;
            let published = Value::Array(
                log["updates"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .map(|update| update["payload"].clone())
                    .collect(),
            )
            .to_string();
            if published.contains(&owner_addr) || published.contains("\"a\"") {
                return Err(format!("the card's lines name a member: {published}"));
            }
            no_raw_account(
                &log["updates"],
                &[self.owner_id.as_str(), self.member_id.as_str()],
            )?;
        }
        Ok(
            json!({"member": {"balance": 53, "elma": 2}, "owner": {"balance": 17},
            "second_claim": second["code"], "poor": poor["code"]}),
        )
    }

    /// Spacecoin held by the person who posted it: the owner's device keeps the ledger (here
    /// in a file, run by the Yapp's own host.js under node); the member asks with request
    /// updates and reads only the answers sealed to it.
    async fn spacecoin_page(&self, dir: &Path) -> Result<Value, String> {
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
        let member_key = dir.join("member.key");
        let owner_key = dir.join("owner.key");
        let ledger = dir.join("ledger.json");
        // The holder opens once: it announces the key requests are sealed to.
        self.host_pass(&message, &ledger, 0).await?;
        // Then the host is away: the member's claim waits, and nothing answers it.
        self.ask(&self.member, &member_key, &message, "claim", json!({}))
            .await?;
        let member_addr = self
            .wait_sender(&message, |payload| payload["type"] == "req")
            .await?;
        // The host opens the Yapp: one pass answers the queue.
        self.host_pass(&message, &ledger, 1).await?;
        let answer = self
            .wait_answers(&self.member, &member_key, &member_addr, &message, 1)
            .await?;
        if answer[0]["balance"] != 10 {
            return Err(format!("the queued claim answered {answer:?}"));
        }
        self.ask(&self.member, &member_key, &message, "claim", json!({}))
            .await?;
        self.host_pass(&message, &ledger, 1).await?;
        let answer = self
            .wait_answers(&self.member, &member_key, &member_addr, &message, 2)
            .await?;
        if answer[1]["code"] != "cooldown" || answer[1]["balance"] != 10 {
            return Err(format!("the second claim was not refused: {answer:?}"));
        }
        self.ask(
            &self.member,
            &member_key,
            &message,
            "buy",
            json!({"item": "elma", "n": 1}),
        )
        .await?;
        self.host_pass(&message, &ledger, 1).await?;
        let answer = self
            .wait_answers(&self.member, &member_key, &member_addr, &message, 3)
            .await?;
        if answer[2]["code"] != "insufficient" {
            return Err(format!(
                "a purchase without coins was not refused: {answer:?}"
            ));
        }
        // The deployer's own actions are requests too: a claim, then a grant to the member.
        let owner_addr = self.log(&self.owner, &message).await?["deployer"]
            .as_str()
            .ok_or("deployer")?
            .to_owned();
        self.ask(&self.owner, &owner_key, &message, "claim", json!({}))
            .await?;
        self.host_pass(&message, &ledger, 1).await?;
        self.ask(
            &self.owner,
            &owner_key,
            &message,
            "grant",
            json!({"to": &member_addr[..12], "amount": 100}),
        )
        .await?;
        self.host_pass(&message, &ledger, 1).await?;
        self.ask(
            &self.member,
            &member_key,
            &message,
            "buy",
            json!({"item": "elma", "n": 2}),
        )
        .await?;
        self.ask(
            &self.member,
            &member_key,
            &message,
            "transfer",
            json!({"to": &owner_addr[..12], "amount": 7}),
        )
        .await?;
        // A member's own "answers" are never taken for the holder's.
        self.update(
            &self.member,
            &message,
            json!({"v":1,"type":"res","hk":"e2e0","answers":[{"id":"00","to": member_addr,
                "epk":"x","iv":"x","ct":"x"}]}),
        )
        .await?;
        self.host_pass(&message, &ledger, 2).await?;
        let answer = self
            .wait_answers(&self.member, &member_key, &member_addr, &message, 5)
            .await?;
        let last = &answer[4];
        // 110 - 2 * 25 - 7.
        if last["kind"] != "transfer" || last["balance"] != 53 || last["elma"] != 2 {
            return Err(format!("the member's answers are {answer:?}"));
        }
        let owner_answers = self
            .wait_answers(&self.owner, &owner_key, &owner_addr, &message, 2)
            .await?;
        if owner_answers[1]["kind"] != "grant" || owner_answers[1]["ok"] != true {
            return Err(format!("the owner's answers are {owner_answers:?}"));
        }
        for device in [&self.owner, &self.member] {
            let log = self.log(device, &message).await?;
            no_balance(&log)?;
            sealed_requests(&log)?;
        }
        Ok(json!({"member": last, "owner_grant": owner_answers[1]}))
    }

    /// A request update of `device`, made by the Yapp's own code with that device's key and
    /// sealed to the holder its log announces (it waits for the announcement to arrive).
    async fn ask(
        &self,
        device: &str,
        key: &Path,
        message: &str,
        kind: &str,
        params: Value,
    ) -> Result<(), String> {
        let deadline = Instant::now() + WAIT;
        let made = loop {
            let log = self.log(device, message).await?;
            match cli(
                "request",
                &json!({"key_file": key, "kind": kind, "params": params,
                    "deployer": log["deployer"], "updates": log["updates"]}),
            )
            .await
            {
                Ok(made) => break made,
                Err(error) if error.contains("no holder") && Instant::now() < deadline => {
                    tokio::time::sleep(Duration::from_millis(500)).await;
                }
                Err(error) => return Err(error),
            }
        };
        self.update(device, message, made["payload"].clone()).await
    }

    /// The answers `device` (the member at `addr`, its key in `key`) opens, once `count` came.
    async fn wait_answers(
        &self,
        device: &str,
        key: &Path,
        addr: &str,
        message: &str,
        count: usize,
    ) -> Result<Vec<Value>, String> {
        let deadline = Instant::now() + WAIT;
        loop {
            let log = self.log(device, message).await?;
            let opened = cli(
                "answers",
                &json!({"key_file": key, "self_addr": addr, "deployer": log["deployer"],
                    "updates": log["updates"]}),
            )
            .await?;
            let answers = opened["answers"].as_array().cloned().unwrap_or_default();
            if answers.len() >= count {
                return Ok(answers);
            }
            if Instant::now() > deadline {
                return Err(format!(
                    "{device} opened {} of {count} answers",
                    answers.len()
                ));
            }
            tokio::time::sleep(Duration::from_millis(500)).await;
        }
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

    /// One pass of the owner's holding page: waits until `pending` requests are in the owner's
    /// log, runs the Yapp's host code under node over the ledger file, writes its updates as
    /// the owner's.
    async fn host_pass(&self, message: &str, ledger: &Path, pending: u64) -> Result<(), String> {
        let deadline = Instant::now() + WAIT;
        loop {
            let log = self.log(&self.owner, message).await?;
            // A dry look first: a pass that ran too early would answer too few.
            let peek = dir_copy(ledger)?;
            let output = cli(
                "host",
                &json!({"deployer": log["deployer"], "updates": log["updates"],
                    "ledger_file": peek}),
            )
            .await?;
            if output["pending"].as_u64() >= Some(pending) {
                let output = cli(
                    "host",
                    &json!({"deployer": log["deployer"], "updates": log["updates"],
                        "ledger_file": ledger}),
                )
                .await?;
                for update in output["updates"].as_array().into_iter().flatten() {
                    self.update(&self.owner, message, update.clone()).await?;
                }
                return Ok(());
            }
            if Instant::now() > deadline {
                return Err(format!(
                    "the host never saw {pending} waiting requests: {output}"
                ));
            }
            tokio::time::sleep(Duration::from_millis(500)).await;
        }
    }
}

/// The least time between one device's calls of one card method: above the 500 ms cooldown
/// Spacecoin declares, as a person's second press of a button is.
const CALL_PACE: Duration = Duration::from_millis(700);

/// How long to wait before calling a method last called at `last`.
fn pace_wait(last: Option<Instant>, now: Instant) -> Duration {
    last.map_or(Duration::ZERO, |last| {
        CALL_PACE.saturating_sub(now.saturating_duration_since(last))
    })
}

/// A member reference over the first `name` in `text`, in UTF-16 units (as the composer sends).
fn member_reference(text: &str, name: &str, account: &str) -> Result<Value, String> {
    let at = text
        .find(name)
        .ok_or_else(|| format!("{name} is not in the message"))?;
    let start = text[..at].encode_utf16().count();
    let end = start + name.encode_utf16().count();
    Ok(json!({"start": start, "end": end, "kind": "member", "id": account}))
}

/// Every request of the card's log is sealed: an id, a key and ciphertext of one size, never the
/// action, an amount or a recipient in the clear.
fn sealed_requests(log: &Value) -> Result<(), String> {
    let requests: Vec<&Value> = log["updates"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|update| &update["payload"])
        .filter(|payload| payload["type"] == "req")
        .collect();
    let mut sizes = std::collections::BTreeSet::new();
    for payload in &requests {
        let mut keys: Vec<&str> = payload
            .as_object()
            .map(|object| object.keys().map(String::as_str).collect())
            .unwrap_or_default();
        keys.sort_unstable();
        if keys != ["ct", "epk", "id", "iv", "pk", "type", "v"] {
            return Err(format!("a request shows more than ciphertext: {payload}"));
        }
        sizes.insert(payload["ct"].as_str().map_or(0, str::len));
    }
    if requests.is_empty() || sizes.len() != 1 {
        return Err(format!(
            "{} requests in {} sizes",
            requests.len(),
            sizes.len()
        ));
    }
    Ok(())
}

/// No update of the card's log carries a balance, a member table or a ledger in the clear.
fn no_balance(log: &Value) -> Result<(), String> {
    let published = log["updates"].to_string();
    if ["\"balance\"", "\"rows\"", "\"accounts\""]
        .iter()
        .any(|field| published.contains(field))
    {
        return Err(format!("an update carries a balance: {published}"));
    }
    Ok(())
}

/// A copy of the ledger file to look at without changing it.
fn dir_copy(ledger: &Path) -> Result<PathBuf, String> {
    let peek = ledger.with_extension("peek.json");
    if ledger.exists() {
        std::fs::copy(ledger, &peek).map_err(|error| error.to_string())?;
    } else {
        let _ = std::fs::remove_file(&peek);
    }
    Ok(peek)
}

/// Runs `e2e/spacecoin-cli.mjs <command>` with `input` on stdin.
async fn cli(command: &str, input: &Value) -> Result<Value, String> {
    let script = spacecoin_dir().join("e2e/spacecoin-cli.mjs");
    let mut child = tokio::process::Command::new("node")
        .arg(&script)
        .arg(command)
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
    let output = tokio::time::timeout(Duration::from_secs(60), child.wait_with_output())
        .await
        .map_err(|_| format!("spacecoin-cli {command} timed out"))?
        .map_err(|error| error.to_string())?;
    if !output.status.success() {
        return Err(format!(
            "spacecoin-cli {command} failed: {}",
            String::from_utf8_lossy(&output.stderr)
        ));
    }
    serde_json::from_slice(&output.stdout)
        .map_err(|error| format!("spacecoin-cli {command} output: {error}"))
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

#[cfg(test)]
mod tests {
    use super::*;

    /// The asking message names the bot and the owner the way the composer does: a member
    /// reference over each `@name`, in UTF-16 units (run_command reads only references).
    /// A second call of the same method waits out the cooldown, as a person's second press does.
    #[test]
    fn a_second_call_of_a_method_waits_out_its_cooldown() {
        let now = Instant::now();
        assert_eq!(pace_wait(None, now), Duration::ZERO);
        assert!(pace_wait(Some(now), now) > Duration::from_millis(500));
        let later = now + Duration::from_millis(200);
        assert_eq!(
            pace_wait(Some(now), later),
            CALL_PACE - Duration::from_millis(200)
        );
        assert_eq!(
            pace_wait(Some(now), now + Duration::from_secs(1)),
            Duration::ZERO
        );
    }

    #[test]
    fn member_references_span_the_names_in_utf16_units() {
        let text = "\u{1F600} @chess-bot open a game for me and @owner";
        let bot = member_reference(text, "@chess-bot", "b0").unwrap();
        assert_eq!(
            bot,
            json!({"start": 3, "end": 13, "kind": "member", "id": "b0"})
        );
        let owner = member_reference(text, "@owner", "0f").unwrap();
        let units: Vec<u16> = text.encode_utf16().collect();
        let start = usize::try_from(owner["start"].as_u64().unwrap()).unwrap();
        let end = usize::try_from(owner["end"].as_u64().unwrap()).unwrap();
        assert_eq!(String::from_utf16(&units[start..end]).unwrap(), "@owner");
        assert!(member_reference(text, "@nobody", "00").is_err());
    }
}
