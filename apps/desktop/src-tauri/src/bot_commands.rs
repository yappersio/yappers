//! Bots in the desktop app (docs/bots.md, "Owners" and "Local bots"), as Tauri commands.
//!
//! - **My bots (owner side).** `bot_owner_*` pair the open account with a bot (either side's
//!   code), list its bots, send a paired bot a control command over the encrypted control
//!   channel ([`RemoteController`]) and unpair. The packets an owner receives are taken by
//!   `hub_app::bot_owner::OwnerBook` as they are committed; nothing here runs in the background.
//! - **Local bots.** `local_bot_*` create, run, control and delete bots that run inside this
//!   app, each its own account (sealed with the OS keystore) and script, under `<root>/bots/`.
//!   They are this device's, whichever account is open. A local bot is managed through
//!   [`LocalController`], with the same commands an owner sends.
//!
//! Every refusal is `{code, message}`; the codes are the bot protocol's and the control
//! commands' (`not_found`, `invalid`, `forbidden`, `quota`, `bot_unreachable`, ...).
use crate::account_host::{AccountHost, Active};
use crate::headless_account::{LoadedBot, Protector};
use crate::state::DesktopState;
use hub_bot_host::account::BoxFuture;
use hub_bot_host::bot::{self, LocalController};
use hub_bot_host::control::{
    BotController, ControlCommand, ControlError, OwnerLink, RemoteController,
};
use hub_core::bot_owner::{BotControlReply, BotControlRequest, BotPairCode, BotPairRole};
use hub_core::{
    bounded::BoundedBytes,
    codec::{OpaqueExtensions, encode_canonical_body},
    wire::WireVersion,
};
use hub_crypto::{EntropySource, OsEntropy};
use serde::Serialize;
use serde_json::{Value, json};
use std::{collections::BTreeMap, path::PathBuf, sync::Arc, time::Duration};
use tauri::{AppHandle, Manager, Runtime};

/// How long a control command waits for the bot's reply.
const REPLY_WITHIN: Duration = Duration::from_secs(30);
/// How long entering a bot's code waits for the bot to accept the friend request.
const ACCEPT_WITHIN: Duration = Duration::from_secs(20);

#[derive(Debug, Serialize)]
pub struct BotCommandError {
    code: String,
    message: String,
}

impl From<ControlError> for BotCommandError {
    fn from(error: ControlError) -> Self {
        Self {
            code: error.code,
            message: error.message,
        }
    }
}

impl From<crate::command_error::CommandError> for BotCommandError {
    fn from(error: crate::command_error::CommandError) -> Self {
        Self::new(error.code(), "")
    }
}

impl From<crate::state::DesktopStateError> for BotCommandError {
    fn from(error: crate::state::DesktopStateError) -> Self {
        crate::command_error::CommandError::from(error).into()
    }
}

impl BotCommandError {
    fn new(code: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            code: code.into(),
            message: message.into(),
        }
    }
}

type BotResult<T> = Result<T, BotCommandError>;

fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
}

/// A command from the page: `{"kind": "...", ...fields}` (docs/bots.md, "Control commands").
fn parse_command(command: Value) -> BotResult<ControlCommand> {
    serde_json::from_value(command).map_err(|e| BotCommandError::new("invalid", e.to_string()))
}

// ---------------------------------------------------------------------------------------------
// Owner side

/// The open account's end of the control channel.
struct AppOwnerLink {
    state: Arc<DesktopState>,
}

impl OwnerLink for AppOwnerLink {
    fn send_control(
        &self,
        bot: &str,
        kind: u16,
        body: Vec<u8>,
    ) -> BoxFuture<'_, Result<BotControlReply, ControlError>> {
        let bot = bot.to_owned();
        Box::pin(async move {
            let bot_id = crate::state::parse_account_id(&bot)
                .map_err(|_| ControlError::invalid("not an account id"))?;
            let app = self.state.app();
            let seq = app
                .paired_bots()
                .take_seq(&bot)
                .map_err(|_| ControlError::new("internal", "the owner's book could not be saved"))?
                .ok_or_else(|| {
                    ControlError::new("not_paired", "this account does not own that bot")
                })?;
            let mut request_id = [0_u8; 16];
            OsEntropy
                .fill(&mut request_id)
                .map_err(|_| ControlError::new("internal", "no system randomness"))?;
            let request = BotControlRequest {
                version: WireVersion::new(),
                request_id,
                seq,
                issued_at_ms: now_ms(),
                kind,
                body: BoundedBytes::new(body)
                    .map_err(|_| ControlError::invalid("the command is too large"))?,
                ext: OpaqueExtensions::default(),
            };
            let payload = encode_canonical_body(&request)
                .map_err(|_| ControlError::invalid("the command could not be encoded"))?;
            let reply = app.bot_owner().await_reply(bot_id, request_id);
            self.state
                .send_packet(
                    bot,
                    hub_app::bot_owner::BotOwnerPacketKind::Control
                        .content_type()
                        .to_owned(),
                    payload,
                )
                .await
                .map_err(|e| {
                    ControlError::new(crate::command_error::CommandError::from(e).code(), "")
                })?;
            match tokio::time::timeout(REPLY_WITHIN, reply).await {
                Ok(Ok(reply)) => Ok(reply),
                _ => Err(ControlError::new(
                    "bot_unreachable",
                    "the bot did not answer; it may be offline",
                )),
            }
        })
    }
}

fn contacts(state: &DesktopState) -> BotResult<Vec<Value>> {
    let snapshot = serde_json::to_value(state.snapshot()?)
        .map_err(|_| BotCommandError::new("internal", ""))?;
    Ok(snapshot["account"]["contacts"]
        .as_array()
        .cloned()
        .unwrap_or_default())
}

/// Sends the proof of every entered bot code whose bot has accepted this account by now.
async fn send_due_proofs(state: &DesktopState) -> BotResult<usize> {
    let Some(own) = state.event_account_id() else {
        return Ok(0);
    };
    let accepted: Vec<String> = contacts(state)?
        .into_iter()
        .filter(|c| c["state"] == "accepted")
        .filter_map(|c| c["accountId"].as_str().map(str::to_owned))
        .collect();
    let due = state.app().bot_owner().take_due_proofs(now_ms(), |bot| {
        accepted.contains(&hub_app::bot_owner::account_hex(bot))
    });
    let sent = due.len();
    for code in due {
        let proof = hub_app::bot_owner::prove(&code, own, now_ms());
        let payload = encode_canonical_body(&proof)
            .map_err(|_| BotCommandError::new("internal", "the proof could not be encoded"))?;
        state
            .send_packet(
                hub_app::bot_owner::account_hex(code.issuer),
                hub_app::bot_owner::BotOwnerPacketKind::Pair
                    .content_type()
                    .to_owned(),
                payload,
            )
            .await?;
    }
    Ok(sent)
}

async fn friend_invite(state: &DesktopState) -> BotResult<String> {
    let snapshot = serde_json::to_value(state.prepare_friend_invite().await?)
        .map_err(|_| BotCommandError::new("internal", ""))?;
    snapshot["account"]["friendInvite"]
        .as_str()
        .map(str::to_owned)
        .ok_or_else(|| BotCommandError::new("friend_invite_unavailable", ""))
}

/// A code for a bot to enter (`yappers-server bot owner add <name> <code>`). The bot asks this
/// account for friendship; accepting that request completes the pairing.
#[tauri::command]
pub async fn bot_owner_issue_code(state: Active) -> BotResult<Value> {
    let own = state
        .event_account_id()
        .ok_or_else(|| BotCommandError::new("state_unavailable", ""))?;
    let invite = friend_invite(&state).await?;
    let code = state
        .app()
        .bot_owner()
        .issue_code(own, invite, now_ms())
        .map_err(|e| BotCommandError::new("pairing", e.to_string()))?;
    let text = code
        .encode()
        .map_err(|_| BotCommandError::new("internal", "the code could not be encoded"))?;
    Ok(json!({
        "code": text,
        "words": hub_app::bot_owner::pairing_words(&code),
        "expiresAtMs": code.expires_at_ms,
    }))
}

/// Enters a bot's code (`yappers-server bot owner pair <name>`): asks the bot for friendship
/// (it accepts while its code is open), then proves the code. Answers `paired` once the bot's
/// grant arrived, else `waiting` (listing again retries the proof).
#[tauri::command]
pub async fn bot_owner_enter_code(code: String, state: Active) -> BotResult<Value> {
    let code = BotPairCode::decode(code.trim())
        .map_err(|e| BotCommandError::new("invalid", e.to_string()))?;
    if code.role != BotPairRole::BOT {
        return Err(BotCommandError::new(
            "invalid",
            "this code was made by an app, not by a bot",
        ));
    }
    let bot = hub_app::bot_owner::account_hex(code.issuer);
    let words = hub_app::bot_owner::pairing_words(&code);
    state
        .app()
        .bot_owner()
        .enter_bot_code(code.clone(), now_ms())
        .map_err(|e| BotCommandError::new("pairing", e.to_string()))?;
    state
        .request_friend(code.friend_invite.as_str().to_owned(), "Bot".to_owned())
        .await?;
    let deadline = tokio::time::Instant::now() + ACCEPT_WITHIN;
    let mut proved = false;
    while tokio::time::Instant::now() < deadline {
        if !proved && send_due_proofs(&state).await? > 0 {
            proved = true;
        }
        if state.app().paired_bots().list().contains_key(&bot) {
            return Ok(json!({ "bot": bot, "words": words, "state": "paired" }));
        }
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
    Ok(json!({ "bot": bot, "words": words, "state": "waiting" }))
}

/// The bots this account owns, and those it is pairing with.
#[tauri::command]
pub async fn bot_owner_bots(state: Active) -> BotResult<Value> {
    send_due_proofs(&state).await?;
    let names: BTreeMap<String, Value> = contacts(&state)?
        .into_iter()
        .filter_map(|c| {
            let account = c["accountId"].as_str()?.to_owned();
            Some((account, c["profile"]["displayName"].clone()))
        })
        .collect();
    let app = state.app();
    let bots: Vec<Value> = app
        .paired_bots()
        .list()
        .into_iter()
        .map(|(account, paired)| {
            json!({
                "account": account,
                "name": names.get(&account).cloned().unwrap_or(Value::Null),
                "grantedAtMs": paired.granted_at_ms,
            })
        })
        .collect();
    let pairing: Vec<String> = app
        .bot_owner()
        .pairing(now_ms())
        .into_iter()
        .map(hub_app::bot_owner::account_hex)
        .collect();
    Ok(json!({ "bots": bots, "pairing": pairing }))
}

/// One control command to a bot this account owns; answers the bot's result.
#[tauri::command]
pub async fn bot_owner_control(bot: String, command: Value, state: Active) -> BotResult<Value> {
    let command = parse_command(command)?;
    let link: Arc<dyn OwnerLink> = Arc::new(AppOwnerLink {
        state: Arc::clone(state.state()),
    });
    Ok(RemoteController::new(link, bot).control(command).await?)
}

/// Stops owning `bot`: tells it (`owner_remove` of this account, best effort) and forgets it.
#[tauri::command]
pub async fn bot_owner_unpair(bot: String, state: Active) -> BotResult<Value> {
    let bot_id = crate::state::parse_account_id(&bot)?;
    if let Some(own) = state.event_account_id() {
        let link: Arc<dyn OwnerLink> = Arc::new(AppOwnerLink {
            state: Arc::clone(state.state()),
        });
        let _ = RemoteController::new(link, bot.clone())
            .control(ControlCommand::OwnerRemove {
                account: hub_app::bot_owner::account_hex(own),
            })
            .await;
    }
    let data_dir = state.app().store().data_dir().to_path_buf();
    state
        .app()
        .bot_owner()
        .forget(&data_dir, bot_id)
        .map_err(|_| BotCommandError::new("internal", "the owner's book could not be saved"))?;
    Ok(json!({}))
}

// ---------------------------------------------------------------------------------------------
// Local bots

/// The local bots this app runs, by name.
#[derive(Default)]
pub struct LocalBots {
    loaded: tokio::sync::Mutex<BTreeMap<String, Arc<LoadedBot>>>,
}

fn bots_dir<R: Runtime>(app: &AppHandle<R>) -> BotResult<PathBuf> {
    app.try_state::<AccountHost>()
        .map(|host| host.root().join("bots"))
        .ok_or_else(|| BotCommandError::new("store_unavailable", ""))
}

impl LocalBots {
    /// The bot `name`, opened (and its script started when it was running) on first use.
    async fn get(&self, bots_dir: &std::path::Path, name: &str) -> BotResult<Arc<LoadedBot>> {
        let mut loaded = self.loaded.lock().await;
        if let Some(bot) = loaded.get(name) {
            return Ok(Arc::clone(bot));
        }
        let bot = Arc::new(
            LoadedBot::open(bots_dir, name, Protector::Platform, false)
                .await
                .map_err(|e| BotCommandError::new(e.code, ""))?,
        );
        loaded.insert(name.to_owned(), Arc::clone(&bot));
        Ok(bot)
    }
}

/// Creates a local bot: its folder, its own account, no script yet.
#[tauri::command]
pub async fn local_bot_create<R: Runtime>(
    name: String,
    app: AppHandle<R>,
    bots: tauri::State<'_, LocalBots>,
) -> BotResult<Value> {
    let dir = bots_dir(&app)?;
    let mut loaded = bots.loaded.lock().await;
    let bot = LoadedBot::open(&dir, &name, Protector::Platform, true)
        .await
        .map_err(|e| BotCommandError::new("invalid", e.code))?;
    let account = bot.account.account_id();
    loaded.insert(name.clone(), Arc::new(bot));
    Ok(json!({ "name": name, "account": account }))
}

/// Every local bot with its status (opening each the first time).
#[tauri::command]
pub async fn local_bot_list<R: Runtime>(
    app: AppHandle<R>,
    bots: tauri::State<'_, LocalBots>,
) -> BotResult<Value> {
    let dir = bots_dir(&app)?;
    let mut list = Vec::new();
    for (name, _) in bot::list_roots(&dir) {
        let status = match bots.get(&dir, &name).await {
            Ok(bot) => bot
                .bot
                .execute(ControlCommand::Status, &bot::Origin::Local)
                .await
                .unwrap_or(Value::Null),
            Err(error) => json!({ "error": error.code }),
        };
        list.push(json!({ "name": name, "status": status }));
    }
    Ok(json!({ "bots": list }))
}

/// One control command to a local bot (the same commands an owner sends; a local bot may also
/// take a script from a folder on this device).
#[tauri::command]
pub async fn local_bot_control<R: Runtime>(
    name: String,
    command: Value,
    app: AppHandle<R>,
    bots: tauri::State<'_, LocalBots>,
) -> BotResult<Value> {
    let command = parse_command(command)?;
    let bot = bots.get(&bots_dir(&app)?, &name).await?;
    Ok(LocalController(Arc::clone(&bot.bot))
        .control(command)
        .await?)
}

/// A one-file script for a local bot (`.mjs`, `.js` or `.py` on this device).
#[tauri::command]
pub async fn local_bot_script_file<R: Runtime>(
    name: String,
    path: String,
    app: AppHandle<R>,
    bots: tauri::State<'_, LocalBots>,
) -> BotResult<Value> {
    let bot = bots.get(&bots_dir(&app)?, &name).await?;
    bot.bot
        .set_script_file(std::path::Path::new(&path))
        .map_err(BotCommandError::from)?;
    Ok(json!({}))
}

/// A pairing code for a local bot, for another device's app to enter.
#[tauri::command]
pub async fn local_bot_pair_code<R: Runtime>(
    name: String,
    app: AppHandle<R>,
    bots: tauri::State<'_, LocalBots>,
) -> BotResult<Value> {
    let bot = bots.get(&bots_dir(&app)?, &name).await?;
    Ok(json!({ "text": bot.owner.pair_code().await? }))
}

/// Deletes a local bot: stops it and removes its account, script and data from this device.
#[tauri::command]
pub async fn local_bot_delete<R: Runtime>(
    name: String,
    app: AppHandle<R>,
    bots: tauri::State<'_, LocalBots>,
) -> BotResult<Value> {
    let dir = bots_dir(&app)?;
    if !hub_bot_host::protocol::valid_name(&name) || !dir.join(&name).is_dir() {
        return Err(BotCommandError::new("not_found", "no such bot"));
    }
    if let Some(bot) = bots.loaded.lock().await.remove(&name) {
        bot.close().await;
    }
    std::fs::remove_dir_all(dir.join(&name))
        .map_err(|e| BotCommandError::new("internal", e.to_string()))?;
    Ok(json!({}))
}
