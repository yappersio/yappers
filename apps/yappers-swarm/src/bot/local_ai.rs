//! The commands the local AI bot probe adds (`orch::coverage::bots_mcp_local`): this bot's
//! process hosts a desktop local bot with its MCP server, as the desktop app does
//! (`hub_desktop_lib::local_mcp`): the same engine, loopback listener and owner DMs, the owner
//! being this bot's own account. Only the native pickers and the OS keystore differ: the bot's
//! account is sealed with a test passphrase, and a file folder is granted by path.
//!
//! - `local_ai_open { name }`: creates the bot under the work directory: `{ account }`.
//! - `local_ai_join { name, invite }`: the bot joins a Space by its join link.
//! - `local_ai_friend_invite { name }`: the bot's friend invite: `{ invite }`.
//! - `local_ai_friend_accept { name }`: accepts every friend request waiting: `{ accepted }`.
//! - `local_ai_ask_consent { name, space, channel }`: posts the consent card: `{ card }`.
//! - `local_ai_consent { name, space }`: `{ state }`.
//! - `local_ai_enable`, `local_ai_rotate { name }`: `{ token, url }` (the key, shown once).
//! - `local_ai_disable { name }`, `local_ai_status { name }`: the page's status.
//! - `local_ai_set { name, switches }`: the page's switches (`local_mcp::McpSwitches`).
//! - `local_ai_folder { name, folder }`: grants a folder, as the folder picker does.
//! - `local_ai_decide { name, id, approve }`, `local_ai_audit { name, lines }`.

use std::{
    collections::BTreeMap,
    path::PathBuf,
    sync::{Arc, Mutex, OnceLock, PoisonError},
};

use hub_bot_host::{
    ai_consent::AiConsent,
    bot::LocalController,
    control::{BotController, ControlCommand, SpaceMode},
    mcp::{access::Settings, engine::McpEngine, server::ListenerStatus},
};
use hub_desktop_lib::{
    headless_account::{LoadedBot, Protector},
    local_mcp::{self, LocalMcp, McpSwitches},
};
use serde_json::{Value, json};

use super::{Bot, CmdError, CmdResult};

/// The test passphrase that seals the local bot's account (no OS keystore over SSH).
const PASSPHRASE: &str = "yappers-swarm-local-ai";

struct Local {
    dir: PathBuf,
    mcp: LocalMcp,
    bots: Mutex<BTreeMap<String, Arc<LoadedBot>>>,
}

static LOCAL: OnceLock<Local> = OnceLock::new();

fn local(bot: &Arc<Bot>) -> &'static Local {
    LOCAL.get_or_init(|| {
        let state = Arc::clone(&bot.state);
        Local {
            dir: bot.work_dir.join("local-bots"),
            mcp: LocalMcp::new(Arc::new(move || Some(Arc::clone(&state)))),
            bots: Mutex::default(),
        }
    })
}

fn string(args: &Value, key: &str) -> Result<String, CmdError> {
    args.get(key)
        .and_then(Value::as_str)
        .map(str::to_owned)
        .ok_or_else(|| CmdError::bad_args(format!("missing {key}")))
}

fn loaded(local: &Local, name: &str) -> Result<Arc<LoadedBot>, CmdError> {
    local
        .bots
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .get(name)
        .cloned()
        .ok_or_else(|| CmdError::new("local_ai_not_open", name.to_owned()))
}

fn engine(local: &Local, name: &str) -> Result<(Arc<LoadedBot>, Arc<McpEngine>), CmdError> {
    let bot = loaded(local, name)?;
    let engine = local.mcp.engine(&local.dir, name, &bot.bot);
    Ok((bot, engine))
}

fn listener(status: &ListenerStatus) -> Value {
    match status {
        ListenerStatus::Off => json!({"state": "off"}),
        ListenerStatus::Listening(address) => json!({"state": "listening", "port": address.port()}),
        ListenerStatus::Down(error) => json!({"state": "down", "error": error}),
    }
}

fn status(local: &Local, name: &str, engine: &McpEngine) -> CmdResult {
    let account = engine.active_account();
    let (access, policy) = engine
        .access()
        .local_status(account.as_deref())
        .map_err(|error| CmdError::new("local_ai_status", error.to_string()))?;
    Ok(json!({
        "enabled": access.enabled,
        "account": account,
        "tokenCreatedAtMs": access.token_created_at_ms,
        "settings": access.settings,
        "ownerPolicy": policy,
        "badge": engine.host().ai_badge(),
        "url": local.mcp.url(name),
        "listener": listener(&local.mcp.status()),
        "approvals": engine.approvals_for(account.as_deref()),
    }))
}

fn failed(code: &str) -> impl FnOnce(String) -> CmdError + '_ {
    move |message| CmdError::new(code, message)
}

/// The local AI bot commands; `None` for a command that is not one.
pub async fn dispatch(bot: &Arc<Bot>, cmd: &str, args: &Value) -> Option<CmdResult> {
    if !cmd.starts_with("local_ai_") {
        return None;
    }
    Some(run(bot, cmd, args).await)
}

async fn run(bot: &Arc<Bot>, cmd: &str, args: &Value) -> CmdResult {
    let local = local(bot);
    let name = string(args, "name")?;
    match cmd {
        "local_ai_open" => {
            std::fs::create_dir_all(&local.dir)
                .map_err(|error| CmdError::new("local_ai_open", error.to_string()))?;
            let opened = LoadedBot::open(
                &local.dir,
                &name,
                Protector::Password(PASSPHRASE),
                true,
                hub_bot_host::supervisor::Limits::default(),
                Arc::default(),
            )
            .await
            .map_err(|error| CmdError::new("local_ai_open", error.code))?;
            let account = opened.account.account_id();
            local
                .bots
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .insert(name, Arc::new(opened));
            Ok(json!({ "account": account }))
        }
        "local_ai_join" => {
            let bot = loaded(local, &name)?;
            LocalController(Arc::clone(&bot.bot))
                .control(ControlCommand::JoinSpace {
                    invite: string(args, "invite")?,
                    mode: Some(SpaceMode::Standard),
                })
                .await
                .map_err(|error| CmdError::new("local_ai_join", error.message))
        }
        "local_ai_friend_invite" => {
            let bot = loaded(local, &name)?;
            bot.account
                .friend_invite()
                .await
                .map_err(|error| CmdError::new("local_ai_friend_invite", error.code))
        }
        "local_ai_friend_accept" => {
            let bot = loaded(local, &name)?;
            let listed = bot
                .account
                .friends()
                .map_err(|error| CmdError::new("local_ai_friend_accept", error.code))?;
            let mut accepted = 0;
            for friend in listed["friends"].as_array().into_iter().flatten() {
                if friend["canAccept"] == true
                    && let Some(request) = friend["requestId"].as_str()
                {
                    bot.account
                        .friend_accept(request.to_owned())
                        .await
                        .map_err(|error| CmdError::new("local_ai_friend_accept", error.code))?;
                    accepted += 1;
                }
            }
            Ok(json!({ "accepted": accepted }))
        }
        "local_ai_ask_consent" => {
            let bot = loaded(local, &name)?;
            let asked = bot
                .bot
                .host()
                .ask_ai_consent(&string(args, "space")?, Some(string(args, "channel")?))
                .await
                .map_err(|refusal| CmdError::new("local_ai_ask_consent", refusal.message))?;
            Ok(json!({ "card": asked.card }))
        }
        "local_ai_consent" => {
            let bot = loaded(local, &name)?;
            let state = bot.bot.host().ai_consent(&string(args, "space")?).await;
            Ok(json!({ "allowed": state == AiConsent::Allowed, "state": format!("{state:?}") }))
        }
        "local_ai_enable" => {
            let (_, engine) = engine(local, &name)?;
            let access = engine.access().status();
            if !access.enabled && access.token_created_at_ms == 0 {
                engine
                    .access()
                    .set_settings(Settings::local())
                    .map_err(|error| CmdError::new("local_ai_enable", error.to_string()))?;
            }
            let token = engine.enable().await.map_err(failed("local_ai_enable"))?;
            if let Err(error) = local_mcp::mark(&local.dir, &name, true) {
                let _ = engine.disable().await;
                return Err(CmdError::new("local_ai_enable", error.to_string()));
            }
            local.mcp.follow(&local.dir).await;
            Ok(json!({ "token": token, "url": local.mcp.url(&name) }))
        }
        "local_ai_rotate" => {
            let (_, engine) = engine(local, &name)?;
            let token = engine.rotate().map_err(failed("local_ai_rotate"))?;
            Ok(json!({ "token": token, "url": local.mcp.url(&name) }))
        }
        "local_ai_disable" => {
            let (_, engine) = engine(local, &name)?;
            let result = engine.disable().await;
            let marker = local_mcp::mark(&local.dir, &name, false);
            local.mcp.follow(&local.dir).await;
            result.map_err(failed("local_ai_disable"))?;
            marker.map_err(|error| CmdError::new("local_ai_disable", error.to_string()))?;
            status(local, &name, &engine)
        }
        "local_ai_status" => {
            let (_, engine) = engine(local, &name)?;
            status(local, &name, &engine)
        }
        "local_ai_set" => {
            let (_, engine) = engine(local, &name)?;
            let switches: McpSwitches = serde_json::from_value(args["switches"].clone())
                .map_err(|error| CmdError::bad_args(error.to_string()))?;
            local_mcp::save_switches(
                engine.access(),
                switches,
                engine.active_account().as_deref(),
            )
            .map_err(|(code, message)| CmdError::new(code, message.to_owned()))?;
            Ok(Value::Null)
        }
        "local_ai_folder" => {
            let (_, engine) = engine(local, &name)?;
            let folder = PathBuf::from(string(args, "folder")?)
                .canonicalize()
                .map_err(|error| CmdError::new("local_ai_folder", error.to_string()))?
                .to_string_lossy()
                .into_owned();
            engine
                .access()
                .update_settings(|settings| {
                    if !settings.file_folders.contains(&folder) {
                        settings.file_folders.push(folder);
                    }
                })
                .map_err(|error| CmdError::new("local_ai_folder", error.to_string()))?;
            Ok(json!({"added": true}))
        }
        "local_ai_decide" => {
            let (_, engine) = engine(local, &name)?;
            engine
                .decide(
                    &string(args, "id")?,
                    args["approve"].as_bool().unwrap_or(false),
                )
                .await
                .map_err(failed("local_ai_decide"))
        }
        "local_ai_audit" => {
            let (_, engine) = engine(local, &name)?;
            let lines = args["lines"].as_u64().unwrap_or(100).min(500) as usize;
            Ok(json!({ "entries": engine.activity_for(engine.active_account().as_deref(), lines) }))
        }
        other => Err(CmdError::bad_args(format!("unknown command {other}"))),
    }
}
