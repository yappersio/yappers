//! Coverage 91, `bots-ai` (2026-12-04): bots in a Space beyond rank 77, as a member's device
//! sees them. A owns the Space and B is a member; two bots run under `yappers-server`'s
//! headless runtime: `ai-bot` (the chess example, MCP turned on) and `plain-bot` (the echo
//! example, no MCP).
//!
//! - **Badge.** B lists `ai-bot` with the `aiOperated` field and `plain-bot` without it, both
//!   automated.
//! - **Consent.** Before A presses **Allow AI** on the consent card, every MCP read of the
//!   Space is refused (the Space is invisible, `not_found`); once allowed, the AI reads B's
//!   message; after A presses **Stop AI**, it is refused again.
//! - **Defaults.** The access settings hold a 7-day history window, public channels only and
//!   owner approval for destructive tools; with consent, a private channel the bot was granted
//!   is still refused, and deleting B's message answers `pending_approval` while B still shows
//!   the message.
//! - **Membership.** `plain-bot` leaves and `ai-bot` is kicked: both converge out of the member
//!   list on A and B.
//!
//! Needs `node` on PATH (the bots' runtime) and `--network public`, like rank 69.

use super::yappers_server_samples::{control, join, open_bot, wait_press};
use super::{call, pair, poll, spaces::space_pair_with};
use crate::orch::exec::Exec;
use hub_bot_host::{
    ai_consent::{ALLOW, AiConsent, STOP},
    control::ControlCommand,
    mcp::engine::{McpEngine, Session},
};
use hub_desktop_lib::headless_account::LoadedBot;
use serde_json::{Value, json};
use std::{
    path::Path,
    sync::Arc,
    time::{Duration, Instant},
};

const WAIT: Duration = Duration::from_secs(240);
pub(super) const TIMEOUT: Duration = Duration::from_secs(30 * 60);

fn row<'a>(members: &'a Value, account: &str) -> Option<&'a Value> {
    members["members"]
        .as_array()?
        .iter()
        .find(|row| row["accountId"] == account)
}

async fn tool(
    engine: &McpEngine,
    session: &Session,
    name: &str,
    args: Value,
) -> Result<Result<Value, String>, String> {
    engine
        .call_tool(session, name, args)
        .await
        .map(|answer| answer.map_err(|fail| fail.code))
        .map_err(|error| format!("{name}: {error:?}"))
}

async fn consent(bot: &LoadedBot, space: &str, want: AiConsent) -> Result<(), String> {
    let deadline = Instant::now() + WAIT;
    while bot.bot.host().ai_consent(space).await != want {
        if Instant::now() > deadline {
            return Err(format!("the Space's AI consent never became {want:?}"));
        }
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
    Ok(())
}

pub(super) async fn run(exec: &Exec) -> Result<(), String> {
    let (owner, member, _, member_id) = pair(exec)?;
    let (space, channel) = space_pair_with(
        exec,
        &owner,
        &member,
        &member_id,
        json!({"name": "bots-ai", "joinPolicy": "open"}),
    )
    .await?;
    let space = space.as_str().ok_or("space id")?.to_owned();
    let channel = channel.as_str().ok_or("channel id")?.to_owned();
    let (a, b) = (owner.devices[0].clone(), member.devices[0].clone());
    let root = exec
        .fleet
        .slot(&a)
        .ok_or("owner missing")?
        .data_dir
        .parent()
        .and_then(Path::parent)
        .ok_or("bots root missing")?
        .join(format!("cov91-bots-{}", crate::now_ms()))
        .join("bots");
    std::fs::create_dir_all(&root).map_err(|error| error.to_string())?;
    let ai = open_bot(&root, "ai-bot", "chess-bot").await?;
    let plain = open_bot(&root, "plain-bot", "echo").await?;
    let result = probe(exec, &a, &b, &space, &channel, &ai, &plain).await;
    ai.close().await;
    plain.close().await;
    result
}

async fn probe(
    exec: &Exec,
    a: &str,
    b: &str,
    space: &str,
    channel: &str,
    ai: &Arc<LoadedBot>,
    plain: &Arc<LoadedBot>,
) -> Result<(), String> {
    let mut accounts = Vec::new();
    for bot in [ai, plain] {
        join(exec, bot, a, space).await?;
        control(bot, ControlCommand::Start).await?;
        accounts.push(bot.account.account_id().ok_or("bot account")?);
    }
    let (ai_id, plain_id) = (accounts[0].clone(), accounts[1].clone());
    let engine = McpEngine::for_bot(&ai.bot);
    engine
        .enable()
        .await
        .map_err(|error| format!("mcp enable: {error}"))?;
    let session = Session::new("stdio");

    // The badge, as B's device shows the two bots.
    poll(exec, b, "members", json!({"spaceId": space}), |v| {
        row(v, &ai_id).is_some_and(|r| r["automated"] == true && r["aiOperated"] == true)
            && row(v, &plain_id).is_some_and(|r| r["automated"] == true && r["aiOperated"] != true)
    })
    .await
    .map_err(|error| format!("B does not show the AI badge on the MCP bot only: {error}"))?;

    // The defaults.
    let settings = engine.access().settings();
    if settings.history_days != Some(7)
        || settings.all_channels
        || !settings.extra_channels.is_empty()
        || !settings.approval_destructive
    {
        return Err(format!("the MCP defaults changed: {settings:?}"));
    }

    // B's message, and a private channel the bot is granted.
    let nonce = crate::nonce::item_nonce(exec.config.seed, "cov91-read");
    let marker = crate::nonce::item_marker(&nonce);
    call(
        exec,
        b,
        "send_space",
        json!({"spaceId": space, "channelId": channel, "text": format!("for the AI {marker}")}),
    )
    .await?;
    let members = call(exec, a, "members", json!({"spaceId": space})).await?;
    let ai_membership = row(&members, &ai_id)
        .and_then(|r| r["membershipOperationId"].as_str())
        .ok_or("the AI bot's membership")?
        .to_owned();
    let private = call(
        exec,
        a,
        "create_private_channel",
        json!({"spaceId": space, "name": "staff-ai",
            "members": [{"accountId": ai_id, "membershipOperationId": ai_membership}]}),
    )
    .await?;
    let private = private["channelId"]
        .as_str()
        .ok_or("private channel")?
        .to_owned();
    let read = json!({"space": space, "channel": channel, "limit": 50});

    // Refused before consent.
    match tool(&engine, &session, "read_messages", read.clone()).await? {
        Err(code) if code == "not_found" => {}
        other => return Err(format!("an MCP read before Allow AI answered {other:?}")),
    }

    // Allowed: the AI reads B's message.
    let asked = ai
        .bot
        .host()
        .ask_ai_consent(space, Some(channel.to_owned()))
        .await
        .map_err(|refusal| format!("ask consent: {}", refusal.message))?;
    wait_press(exec, a, space, channel, &asked.card, ALLOW).await?;
    consent(ai, space, AiConsent::Allowed).await?;
    let deadline = Instant::now() + WAIT;
    let message_id = loop {
        if let Ok(read) = tool(&engine, &session, "read_messages", read.clone()).await?
            && let Some(found) = read["messages"].as_array().into_iter().flatten().find(|m| {
                m["text"]["untrusted"]["text"]
                    .as_str()
                    .is_some_and(|text| text.contains(&marker))
            })
        {
            break found["id"].as_str().ok_or("message id")?.to_owned();
        }
        if Instant::now() > deadline {
            return Err("the AI never read B's message after Allow AI".into());
        }
        tokio::time::sleep(Duration::from_millis(500)).await;
    };
    let private_read = json!({"space": space, "channel": private, "limit": 10});
    if let Ok(answer) = tool(&engine, &session, "read_messages", private_read).await? {
        return Err(format!(
            "the AI read a private channel by default: {answer}"
        ));
    }
    // The bot holds its Space permissions from its own synced view of the Space:
    // right after the join, under load, that view may not show them yet and the
    // tool is refused `forbidden` without running (2026-12-05 intensive run). A
    // person's bot would be asked again; for a minute, so does the probe.
    let deadline = Instant::now() + Duration::from_secs(60);
    let deleted = loop {
        let answer = tool(
            &engine,
            &session,
            "delete_message",
            json!({"space": space, "channel": channel, "message_id": message_id}),
        )
        .await?;
        if answer.as_ref().is_err_and(|code| code == "forbidden") && Instant::now() < deadline {
            tokio::time::sleep(Duration::from_secs(2)).await;
            continue;
        }
        break answer;
    };
    match &deleted {
        Ok(answer) if answer["status"] == "pending_approval" => {}
        Ok(answer) => {
            return Err(format!("a destructive tool ran without approval: {answer}"));
        }
        Err(code) => {
            return Err(format!(
                "a destructive tool was refused ({code}) instead of waiting for the owner's approval"
            ));
        }
    }
    tokio::time::sleep(Duration::from_secs(5)).await;
    call(
        exec,
        b,
        "space_find",
        json!({"spaceId": space, "channelId": channel, "nonce": nonce}),
    )
    .await
    .map_err(|error| format!("B lost the message an unapproved delete named: {error}"))?;

    // Withdrawn: refused again.
    wait_press(exec, a, space, channel, &asked.card, STOP).await?;
    let deadline = Instant::now() + WAIT;
    while ai.bot.host().ai_consent(space).await == AiConsent::Allowed {
        if Instant::now() > deadline {
            return Err("Stop AI never took effect".into());
        }
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
    match tool(&engine, &session, "read_messages", read).await? {
        Err(code) if code == "not_found" => {}
        other => return Err(format!("an MCP read after Stop AI answered {other:?}")),
    }
    engine
        .disable()
        .await
        .map_err(|error| format!("mcp disable: {error}"))?;

    // Membership: one bot leaves, the other is kicked; both converge out for every member.
    control(
        plain,
        ControlCommand::LeaveSpace {
            space: space.to_owned(),
        },
    )
    .await?;
    call(
        exec,
        a,
        "kick",
        json!({"spaceId": space, "accountId": ai_id}),
    )
    .await?;
    for device in [a, b] {
        poll(exec, device, "members", json!({"spaceId": space}), |v| {
            v["members"].is_array() && row(v, &ai_id).is_none() && row(v, &plain_id).is_none()
        })
        .await
        .map_err(|error| format!("{device} still lists a bot that left or was kicked: {error}"))?;
    }
    exec.log.write(&json!({
        "event": "coverage_91",
        "spaceId": space,
        "aiBot": ai_id,
        "plainBot": plain_id,
    }));
    Ok(())
}
