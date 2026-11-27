//! Local bots (docs/bots.md, "Local bots"), as Tauri commands: bots that run inside this
//! desktop app, each its own account (sealed with the OS keystore) and script, under
//! `<root>/bots/`. They are this device's, whichever account is open. A local bot is managed
//! through [`LocalController`], with the same commands an owner sends. Desktop only.
use crate::account_host::AccountHost;
use crate::bot_commands::{BotCommandError, BotResult, parse_command};
use crate::headless_account::{LoadedBot, Protector};
use hub_bot_host::bot::{self, LocalController};
use hub_bot_host::control::{BotController, ControlCommand};
use serde_json::{Value, json};
use std::{collections::BTreeMap, path::PathBuf, sync::Arc};
use tauri::{AppHandle, Manager, Runtime};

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
