//! Local bots (docs/bots.md, "Local bots"), as Tauri commands: bots that run inside this
//! desktop app, each its own account (sealed with the OS keystore) and script, under
//! `<root>/bots/`. They are this device's, whichever account is open. A local bot is managed
//! through [`LocalController`], with the same commands an owner sends. Desktop only.
//!
//! Only the user installs a local bot's code, and only through native dialogs the backend
//! opens: a script file comes from the system file picker ([`local_bot_script_pick`]), never a
//! path the page sends; a package is fetched and then confirmed in a system dialog
//! ([`local_bot_install`]), never by a hash the page could echo back. No owner installs code
//! on a local bot (`hub_bot_host::bot`). While a chat is locked these commands are refused
//! (`chat_lock_guard`).
use crate::account_host::AccountHost;
use crate::bot_commands::{BotCommandError, BotResult, parse_command};
use crate::headless_account::{LoadedBot, Protector};
use crate::local_mcp::{self, LocalMcp};
use hub_bot_host::bot::{self, LocalController};
use hub_bot_host::control::{BotController, ControlCommand};
use hub_bot_host::mcp::{access::Settings, engine::McpEngine, server::ListenerStatus};
use serde_json::{Value, json};
use std::sync::atomic::{AtomicBool, Ordering};
use std::{collections::HashMap, path::PathBuf, sync::Arc};
use tauri::{AppHandle, Manager, Runtime};

/// Asks the user in a system dialog over the main window, which no page input can answer.
async fn native_confirm<R: Runtime>(
    app: &AppHandle<R>,
    title: String,
    message: String,
    ok: &str,
    cancel: &str,
) -> bool {
    use tauri_plugin_dialog::{DialogExt, MessageDialogButtons, MessageDialogKind};
    let (answer, answered) = tokio::sync::oneshot::channel();
    let mut dialog = app
        .dialog()
        .message(message)
        .title(title)
        .kind(MessageDialogKind::Warning)
        .buttons(MessageDialogButtons::OkCancelCustom(
            ok.to_owned(),
            cancel.to_owned(),
        ));
    if let Some(window) = app.get_webview_window("main") {
        dialog = dialog.parent(&window);
    }
    dialog.show(move |confirmed| {
        let _ = answer.send(confirmed);
    });
    answered.await == Ok(true)
}

/// The install dialog's text: ours first, then what the package says about itself, set apart
/// and labelled as the package's own words.
pub(crate) fn install_dialog_text(shown: &Value) -> String {
    let manifest = &shown["manifest"];
    let field = |value: &Value| value.as_str().unwrap_or("").to_owned();
    let mut text = String::new();
    if let Some(warning) = shown["warning"].as_str() {
        text.push_str(&format!("Warning: {warning}\n\n"));
    }
    text.push_str(&format!(
        "This code will run on this computer with your rights.\nSource: {}\nPinned: {}\nAsks for: {}\n",
        field(&shown["source"]),
        field(&shown["pin"]),
        manifest["permissions"]
            .as_array()
            .map(|p| p.iter().filter_map(Value::as_str).collect::<Vec<_>>().join(", "))
            .filter(|p| !p.is_empty())
            .unwrap_or_else(|| "nothing".to_owned()),
    ));
    text.push_str("\n―――― From the package (its own words, not checked by Yappers) ――――\n");
    text.push_str(&format!(
        "Name: {}\nDescription: {}\nAuthor: {}\n",
        field(&manifest["name"]),
        field(&manifest["description"]),
        field(&manifest["author"]),
    ));
    text
}

/// Whether the page may send `command` to a local bot itself: installing code goes only
/// through the backend's own dialogs.
pub(crate) fn page_may_send(command: &ControlCommand) -> bool {
    !matches!(
        command,
        ControlCommand::ScriptSetFrom { .. } | ControlCommand::ScriptConfirm { .. }
    )
}

/// The local bots this app runs, by name.
#[derive(Default)]
pub struct LocalBots {
    loaded: tokio::sync::Mutex<HashMap<String, Arc<LoadedBot>>>,
    /// Terminal for this registry. Set before waiting for a bot already opening.
    closing: AtomicBool,
    /// One mirror per Space among this app's local bots.
    mirrors: Arc<hub_bot_host::mirrors::HostMirrors>,
    /// Their MCP servers for an AI agent on this machine, made on first use.
    mcp: std::sync::OnceLock<LocalMcp>,
}

fn bots_dir<R: Runtime>(app: &AppHandle<R>) -> BotResult<PathBuf> {
    app.try_state::<AccountHost>()
        .map(|host| host.root().join("bots"))
        .ok_or_else(|| BotCommandError::new("store_unavailable", ""))
}

impl LocalBots {
    fn require_open(&self) -> BotResult<()> {
        if self.closing.load(Ordering::Acquire) {
            return Err(BotCommandError::new("store_unavailable", ""));
        }
        Ok(())
    }

    /// The bot `name`, opened (and its script started when it was running) on first use.
    async fn get(&self, bots_dir: &std::path::Path, name: &str) -> BotResult<Arc<LoadedBot>> {
        self.get_with_protector(bots_dir, name, Protector::Platform)
            .await
    }

    async fn get_with_protector(
        &self,
        bots_dir: &std::path::Path,
        name: &str,
        protector: Protector<'_>,
    ) -> BotResult<Arc<LoadedBot>> {
        self.require_open()?;
        let mut loaded = self.loaded.lock().await;
        self.require_open()?;
        if let Some(bot) = loaded.get(name) {
            return Ok(Arc::clone(bot));
        }
        let bot = Arc::new(
            LoadedBot::open(
                bots_dir,
                name,
                protector,
                false,
                hub_bot_host::supervisor::Limits::default(),
                Arc::clone(&self.mirrors),
            )
            .await
            .map_err(|e| BotCommandError::new(e.code, ""))?,
        );
        loaded.insert(name.to_owned(), Arc::clone(&bot));
        // If closing began inside the open, leave the bot for the wipe
        // to drain, without handing a live handle back to the caller.
        self.require_open()?;
        Ok(bot)
    }
}

impl LocalBots {
    /// The local bots' MCP servers; the owner's DMs are those of the account open in the app.
    fn mcp<R: Runtime>(&self, app: &AppHandle<R>) -> &LocalMcp {
        self.mcp.get_or_init(|| {
            let app = app.clone();
            LocalMcp::new(Arc::new(move || {
                app.try_state::<AccountHost>()
                    .and_then(|host| host.current())
            }))
        })
    }

    /// A whole-device wipe's share: every loaded bot closes (its script stops and its store
    /// lets go), then each bot's account keys are destroyed and its folder goes. A bot is a Space
    /// member that holds the Space's history, so a wipe that left it would leave the Space.
    /// Returns the number of accounts whose closed-store wipe succeeded.
    /// Directory removal alone does not prove the instance lock was released.
    pub(crate) async fn wipe_all(&self, bots_dir: &std::path::Path) -> usize {
        self.closing.store(true, Ordering::Release);
        let loaded: Vec<(String, Arc<LoadedBot>)> = std::mem::take(&mut *self.loaded.lock().await)
            .into_iter()
            .collect();
        if let Some(mcp) = self.mcp.get() {
            for (name, _) in &loaded {
                mcp.forget(name);
            }
            mcp.follow(bots_dir).await;
        }
        let loaded: Vec<_> = loaded.into_iter().map(|(_, bot)| bot).collect();
        for bot in loaded {
            bot.close().await;
        }
        let Ok(entries) = std::fs::read_dir(bots_dir) else {
            return 0;
        };
        let mut wiped = 0;
        for entry in entries.flatten() {
            let path = entry.path();
            let is_real_directory = entry
                .file_type()
                .is_ok_and(|kind| kind.is_dir() && !kind.is_symlink());
            if !is_real_directory {
                continue;
            }
            let account = path.join(hub_bot_host::bot::ACCOUNT_DIR);
            crate::headless_account::wait_for_bot_close(&account).await;
            if let Err(error) = hub_app::wipe_closed_data_dir(&account).await {
                #[cfg(test)]
                eprintln!("closed bot store wipe failed for {account:?}: {error:?}");
                tracing::warn!(%error, "a local bot's account could not be wiped");
            } else {
                wiped += 1;
            }
            if let Err(error) = std::fs::remove_dir_all(&path) {
                tracing::warn!(%error, "a local bot's folder could not be removed");
            }
        }
        let _ = std::fs::remove_dir(bots_dir);
        wiped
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
    bots.require_open()?;
    let mut loaded = bots.loaded.lock().await;
    bots.require_open()?;
    let bot = LoadedBot::open(
        &dir,
        &name,
        Protector::Platform,
        true,
        hub_bot_host::supervisor::Limits::default(),
        Arc::clone(&bots.mirrors),
    )
    .await
    .map_err(|e| BotCommandError::new("invalid", e.code))?;
    let account = bot.account.account_id();
    loaded.insert(name.clone(), Arc::new(bot));
    bots.require_open()?;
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

/// One control command to a local bot (the same commands an owner sends), except installing
/// code ([`page_may_send`]): that is [`local_bot_install`] and [`local_bot_script_pick`].
#[tauri::command]
pub async fn local_bot_control<R: Runtime>(
    name: String,
    command: Value,
    app: AppHandle<R>,
    bots: tauri::State<'_, LocalBots>,
) -> BotResult<Value> {
    let command = parse_command(command)?;
    if !page_may_send(&command) {
        return Err(BotCommandError::new(
            "forbidden",
            "install a local bot's code with local_bot_install or local_bot_script_pick",
        ));
    }
    let bot = bots.get(&bots_dir(&app)?, &name).await?;
    Ok(LocalController(Arc::clone(&bot.bot))
        .control(command)
        .await?)
}

/// A one-file script for a local bot, chosen in the system file picker the backend opens
/// (`.js`, `.mjs`, `.cjs` or `.py`). Answers `{set: false}` when the user cancels.
#[tauri::command]
pub async fn local_bot_script_pick<R: Runtime>(
    name: String,
    app: AppHandle<R>,
    bots: tauri::State<'_, LocalBots>,
) -> BotResult<Value> {
    use tauri_plugin_dialog::DialogExt;
    let bot = bots.get(&bots_dir(&app)?, &name).await?;
    let picker = app.clone();
    let picked = tokio::task::spawn_blocking(move || {
        picker
            .dialog()
            .file()
            .add_filter("Bot script", &["js", "mjs", "cjs", "py"])
            .blocking_pick_file()
    })
    .await
    .map_err(|_| BotCommandError::new("internal", "the file picker failed"))?;
    let Some(picked) = picked else {
        return Ok(json!({ "set": false }));
    };
    let path = picked
        .into_path()
        .map_err(|_| BotCommandError::new("invalid", "not a file on this device"))?;
    bot.bot
        .set_script_file(&path)
        .map_err(BotCommandError::from)?;
    Ok(json!({ "set": true }))
}

/// Fetches a package for a local bot (GitHub, an https zip, or a folder or zip on this
/// device), shows its summary in a system dialog, and installs it only when the user confirms
/// there. Answers `{installed: false}` when the user declines.
#[tauri::command]
pub async fn local_bot_install<R: Runtime>(
    name: String,
    source: String,
    app: AppHandle<R>,
    bots: tauri::State<'_, LocalBots>,
) -> BotResult<Value> {
    let bot = bots.get(&bots_dir(&app)?, &name).await?;
    let controller = LocalController(Arc::clone(&bot.bot));
    let shown = controller
        .control(ControlCommand::ScriptSetFrom { source })
        .await?;
    let hash = shown["hash"].as_str().unwrap_or_default().to_owned();
    let confirmed = native_confirm(
        &app,
        format!("Install this bot's code for {name}?"),
        install_dialog_text(&shown),
        "Install",
        "Cancel",
    )
    .await;
    if !confirmed {
        return Ok(json!({ "installed": false }));
    }
    let installed = controller
        .control(ControlCommand::ScriptConfirm { hash })
        .await?;
    Ok(json!({ "installed": true, "result": installed }))
}

/// Makes a pending pairing of a local bot an owner, after the user compared the words.
#[tauri::command]
pub async fn local_bot_owner_approve<R: Runtime>(
    name: String,
    account: String,
    app: AppHandle<R>,
    bots: tauri::State<'_, LocalBots>,
) -> BotResult<Value> {
    let bot = bots.get(&bots_dir(&app)?, &name).await?;
    let words = bot
        .bot
        .settings()
        .pending_owners
        .iter()
        .find(|p| p.account == account)
        .map(|p| p.words.clone())
        .ok_or_else(|| BotCommandError::new("not_found", "no pairing from that account waits"))?;
    let confirmed = native_confirm(
        &app,
        format!("Make this account an owner of {name}?"),
        format!(
            "Account: {account}\nWords of this pairing: {words}\n\nApprove only if the owner's app shows the same words. An owner manages this bot (start, stop, join Spaces); it cannot install code on it."
        ),
        "Approve",
        "Cancel",
    )
    .await;
    if !confirmed {
        return Ok(json!({ "approved": false }));
    }
    Ok(json!({ "approved": true, "text": bot.owner.approve(&account).await? }))
}

/// A pairing code for a local bot, for another device's app to enter.
#[tauri::command]
pub async fn local_bot_pair_code<R: Runtime>(
    name: String,
    app: AppHandle<R>,
    bots: tauri::State<'_, LocalBots>,
) -> BotResult<Value> {
    let bot = bots.get(&bots_dir(&app)?, &name).await?;
    let confirmed = native_confirm(
        &app,
        format!("Show a pairing code for {name}?"),
        "Whoever enters this code can ask to manage this bot; you approve them after \
         comparing words. The code works once, for 10 minutes."
            .to_owned(),
        "Show code",
        "Cancel",
    )
    .await;
    if !confirmed {
        return Ok(json!({ "shown": false }));
    }
    Ok(json!({ "shown": true, "text": bot.owner.pair_code().await? }))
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
        let mcp = bots.mcp(&app);
        if let Some(engine) = mcp.enabled().into_iter().find(|(bot, _)| *bot == name) {
            let _ = engine.1.disable().await;
        }
        mcp.forget(&name);
        mcp.follow(&dir).await;
        bot.close().await;
    }
    std::fs::remove_dir_all(dir.join(&name))
        .map_err(|e| BotCommandError::new("internal", e.to_string()))?;
    Ok(json!({}))
}

/// The MCP engine of the local bot `name` (opening the bot first).
async fn engine_of<R: Runtime>(
    app: &AppHandle<R>,
    bots: &LocalBots,
    name: &str,
) -> BotResult<(PathBuf, Arc<McpEngine>)> {
    let dir = bots_dir(app)?;
    let bot = bots.get(&dir, name).await?;
    let engine = bots.mcp(app).engine(&dir, name, &bot.bot);
    Ok((dir, engine))
}

fn listener_json(status: &ListenerStatus) -> Value {
    match status {
        ListenerStatus::Off => json!({"state": "off"}),
        ListenerStatus::Listening(address) => {
            json!({"state": "listening", "port": address.port()})
        }
        ListenerStatus::Down(error) => json!({"state": "down", "error": error}),
    }
}

/// The device-wide settings and the active account's personal access.
fn mcp_status(mcp: &LocalMcp, name: &str, engine: &McpEngine) -> BotResult<Value> {
    let account = engine.active_account();
    let (access, mut policy) = engine
        .access()
        .local_status(account.as_deref())
        .map_err(|_| BotCommandError::new("store_unavailable", ""))?;
    let mut approvals = engine.approvals_for(account.as_deref());
    let account =
        account.filter(|account| engine.active_account().as_deref() == Some(account.as_str()));
    if account.is_none() {
        policy = Default::default();
        approvals.clear();
    }
    Ok(json!({
        "enabled": access.enabled,
        "tokenCreatedAtMs": access.token_created_at_ms,
        "settings": access.settings,
        "account": account,
        "ownerPolicy": policy,
        "badge": engine.host().ai_badge(),
        "url": mcp.url(name),
        "listener": listener_json(&mcp.status()),
        "approvals": approvals,
    }))
}

/// The key as the page shows it once, with where the agent connects.
fn key_answer(mcp: &LocalMcp, name: &str, token: String, generation: u64) -> Value {
    json!({"token": token, "tokenCreatedAtMs": generation, "url": mcp.url(name), "listener": listener_json(&mcp.status())})
}

/// The MCP page of a local bot: on or off, its settings, the agent URL and what waits.
#[tauri::command]
pub async fn local_bot_mcp_status<R: Runtime>(
    name: String,
    account: Option<String>,
    app: AppHandle<R>,
    bots: tauri::State<'_, LocalBots>,
) -> BotResult<Value> {
    let (_, engine) = engine_of(&app, &bots, &name).await?;
    let status = mcp_status(bots.mcp(&app), &name, &engine)?;
    if status["account"].as_str() != account.as_deref() {
        return Err(BotCommandError::new(
            "invalid",
            "another account is open now",
        ));
    }
    Ok(status)
}

/// "Connect an AI agent": turns MCP on with a new key, answered this once, shows the AI badge
/// and opens the loopback listener. A bot's first enable starts with every permission off
/// ([`Settings::local`]).
#[tauri::command]
pub async fn local_bot_mcp_enable<R: Runtime>(
    name: String,
    app: AppHandle<R>,
    bots: tauri::State<'_, LocalBots>,
) -> BotResult<Value> {
    let mcp = bots.mcp(&app);
    let ticket = mcp.ticket().ok_or_else(stopped)?;
    let (dir, engine) = engine_of(&app, &bots, &name).await?;
    enable_local(mcp, &dir, &name, &engine, ticket).await
}

fn stopped() -> BotCommandError {
    BotCommandError::new("invalid", "AI was stopped")
}

async fn enable_local(
    mcp: &LocalMcp,
    dir: &std::path::Path,
    name: &str,
    engine: &McpEngine,
    ticket: u64,
) -> BotResult<Value> {
    let _key_change = engine.key_change().await;
    let management = mcp.management.lock().await;
    if mcp.ticket() != Some(ticket) {
        return Err(stopped());
    }
    let access = engine.access().status();
    if !access.enabled && access.token_created_at_ms == 0 {
        engine
            .access()
            .set_settings(Settings::local())
            .map_err(|e| BotCommandError::new("internal", e.to_string()))?;
    }
    let token = engine
        .issue_key()
        .map_err(|e| BotCommandError::new("invalid", e))?;
    let generation = engine.access().status().token_created_at_ms;
    if let Err(error) = local_mcp::mark(dir, name, true) {
        engine.block();
        drop(management);
        let _ = engine.disable().await;
        return Err(BotCommandError::new("internal", error.to_string()));
    }
    drop(management);
    if let Err(error) = engine.show_enabled(&token).await {
        local_mcp::mark(dir, name, false)
            .map_err(|e| BotCommandError::new("internal", e.to_string()))?;
        return Err(BotCommandError::new("invalid", error));
    }
    mcp.follow(dir).await;
    if mcp.ticket() != Some(ticket) || !engine.access().verify(&token, 0) {
        return Err(stopped());
    }
    Ok(key_answer(mcp, name, token, generation))
}

/// Replaces the key and ends the previous key's sessions.
#[tauri::command]
pub async fn local_bot_mcp_rotate<R: Runtime>(
    name: String,
    app: AppHandle<R>,
    bots: tauri::State<'_, LocalBots>,
) -> BotResult<Value> {
    let mcp = bots.mcp(&app);
    let ticket = mcp.ticket().ok_or_else(stopped)?;
    let (_, engine) = engine_of(&app, &bots, &name).await?;
    let _key_change = engine.key_change().await;
    let _management = mcp.management.lock().await;
    if mcp.ticket() != Some(ticket) {
        return Err(stopped());
    }
    let token = engine
        .rotate()
        .map_err(|e| BotCommandError::new("invalid", e))?;
    Ok(key_answer(
        mcp,
        &name,
        token,
        engine.access().status().token_created_at_ms,
    ))
}

/// Turns MCP off at once: the key stops working, waiting actions are refused, the AI badge
/// goes, and the listener closes when no other bot has MCP on.
#[tauri::command]
pub async fn local_bot_mcp_disable<R: Runtime>(
    name: String,
    app: AppHandle<R>,
    bots: tauri::State<'_, LocalBots>,
) -> BotResult<Value> {
    let mcp = bots.mcp(&app);
    let (dir, engine) = engine_of(&app, &bots, &name).await?;
    let _key_change = engine.key_change().await;
    let management = mcp.management.lock().await;
    engine.block();
    drop(management);
    mcp.follow(&dir).await;
    let drained = engine.sessions_closed().await;
    let result = revoke(&dir, &name, &engine)
        .and(drained)
        .and(engine.hide_badge().await);
    result.map_err(|e| BotCommandError::new("internal", e))?;
    Ok(Value::Null)
}

fn revoke(dir: &std::path::Path, name: &str, engine: &McpEngine) -> Result<(), String> {
    let marker = local_mcp::mark(dir, name, false).map_err(|error| error.to_string());
    marker.and(engine.persist_disabled())
}

/// Saves the page's switches; the next call of the agent follows them.
#[tauri::command]
pub async fn local_bot_mcp_set<R: Runtime>(
    name: String,
    switches: local_mcp::McpSwitches,
    app: AppHandle<R>,
    bots: tauri::State<'_, LocalBots>,
) -> BotResult<Value> {
    let (_, engine) = engine_of(&app, &bots, &name).await?;
    // Serialize the final owner check and write with account removal. Never
    // queue an edit from an outgoing page behind a switch.
    let host = app.state::<AccountHost>();
    let _slot = host
        .swap
        .try_lock()
        .map_err(|_| BotCommandError::new("account_switching", ""))?;
    finish_save(&engine, switches)
}

fn finish_save(engine: &McpEngine, switches: local_mcp::McpSwitches) -> BotResult<Value> {
    let owner = engine.active_account();
    local_mcp::save_switches(engine.access(), switches, owner.as_deref())
        .map_err(|(code, message)| BotCommandError::new(code, message))?;
    Ok(Value::Null)
}

/// Adds a folder the agent may send files from, chosen in the system folder picker the
/// backend opens; the page never names one. Answers `{added: false}` when cancelled.
#[tauri::command]
pub async fn local_bot_mcp_folder_pick<R: Runtime>(
    name: String,
    app: AppHandle<R>,
    bots: tauri::State<'_, LocalBots>,
) -> BotResult<Value> {
    use tauri_plugin_dialog::DialogExt;
    let (_, engine) = engine_of(&app, &bots, &name).await?;
    let picker = app.clone();
    let picked = tokio::task::spawn_blocking(move || picker.dialog().file().blocking_pick_folder())
        .await
        .map_err(|_| BotCommandError::new("internal", "the folder picker failed"))?;
    let Some(picked) = picked else {
        return Ok(json!({ "added": false }));
    };
    let folder = picked
        .into_path()
        .ok()
        .and_then(|path| path.canonicalize().ok())
        .filter(|path| path.is_dir())
        // Kept as the owner sees it (`C:\...`, not `\\?\C:\...`); `send_file` compares both
        // sides the platform's way.
        .map(|path| hub_bot_host::mcp::paths::simplified(&path))
        .ok_or_else(|| BotCommandError::new("invalid", "not a folder on this device"))?
        .to_string_lossy()
        .into_owned();
    finish_pick(&engine, folder)
}

fn finish_pick(engine: &McpEngine, folder: String) -> BotResult<Value> {
    engine
        .access()
        .update_settings(|settings| {
            if !settings.file_folders.contains(&folder) {
                settings.file_folders.push(folder);
            }
        })
        .map_err(|e| BotCommandError::new("internal", e.to_string()))?;
    Ok(json!({ "added": true }))
}

/// What the scope editor offers for this bot's permissions: the bot's own Spaces (channels,
/// roles) and friends (`McpEngine::directory`).
#[tauri::command]
pub async fn local_bot_mcp_directory<R: Runtime>(
    name: String,
    app: AppHandle<R>,
    bots: tauri::State<'_, LocalBots>,
) -> BotResult<Value> {
    let (_, engine) = engine_of(&app, &bots, &name).await?;
    engine
        .directory()
        .await
        .map_err(|fail| BotCommandError::new(fail.code, fail.message))
}

/// Approves (runs once, checked again) or refuses one action the agent asked for.
#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReplyDialogLabels {
    approve: String,
    cancel: String,
    recipient: String,
    draft: String,
}

fn reply_dialog_text(labels: &ReplyDialogLabels, recipient: &str, draft: &str) -> String {
    format!(
        "{}\n{recipient}\n\n―――― {} ――――\n{draft}",
        labels.recipient, labels.draft
    )
}

#[tauri::command]
pub async fn local_bot_mcp_decide<R: Runtime>(
    name: String,
    id: String,
    approve: bool,
    labels: ReplyDialogLabels,
    app: AppHandle<R>,
    bots: tauri::State<'_, LocalBots>,
) -> BotResult<Value> {
    let (_, engine) = engine_of(&app, &bots, &name).await?;
    if approve
        && let Some((recipient, draft)) = engine
            .reply_preview(&id)
            .map_err(|e| BotCommandError::new("invalid", e))?
        && !native_confirm(
            &app,
            name,
            reply_dialog_text(&labels, &recipient, &draft),
            &labels.approve,
            &labels.cancel,
        )
        .await
    {
        return Ok(json!({"approval_id": id, "state": "cancelled"}));
    }
    engine
        .decide(&id, approve)
        .await
        .map_err(|e| BotCommandError::new("invalid", e))
}

/// Activity metadata for the active account.
#[tauri::command]
pub async fn local_bot_mcp_audit<R: Runtime>(
    name: String,
    lines: u16,
    account: Option<String>,
    app: AppHandle<R>,
    bots: tauri::State<'_, LocalBots>,
) -> BotResult<Value> {
    let (_, engine) = engine_of(&app, &bots, &name).await?;
    Ok(json!({ "entries": engine.activity_for(account.as_deref(), usize::from(lines.min(500))) }))
}

/// "Stop AI everywhere": every local bot's MCP goes off at once (keys void, waiting actions
/// refused, badges hidden) and the listener closes. Allowed even while the app or a chat is
/// locked: it only ends access.
#[tauri::command]
pub async fn ai_stop_everywhere<R: Runtime>(
    app: AppHandle<R>,
    bots: tauri::State<'_, LocalBots>,
) -> BotResult<Value> {
    let dir = bots_dir(&app)?;
    let mcp = bots.mcp(&app);
    stop_everywhere(&dir, mcp, &bots, || local_mcp::stop_targets(&dir)).await
}

async fn stop_everywhere(
    dir: &std::path::Path,
    mcp: &LocalMcp,
    bots: &LocalBots,
    inventory: impl FnOnce() -> local_mcp::StopInventory,
) -> BotResult<Value> {
    // Close admission and invalidate outstanding opens before the first await.
    let _stopping = mcp.begin_stop();
    let mut known = mcp.block_all();
    {
        // Synchronize only with the short key/marker commit. An enable that
        // already passed its ticket check may just have published a new key.
        let _management = mcp.management.lock().await;
        known.extend(mcp.block_all());
    }
    mcp.follow(dir).await;
    // Each drain has its own deadline. Revoke ready engines immediately, even
    // while another manager is still shutting down.
    let mut drains = tokio::task::JoinSet::new();
    for (name, engine) in &known {
        let name = name.clone();
        let engine = engine.clone();
        drains.spawn(async move { (name, engine.sessions_closed().await) });
    }
    let mut results = HashMap::new();
    while let Some(joined) = drains.join_next().await {
        if let Ok((name, drained)) = joined {
            let result = revoke(dir, &name, &known[&name]).and(drained);
            results.insert(name, result);
        }
    }
    // A cancelled or panicking drain is also a failure, never a skipped write.
    for (name, engine) in &known {
        if !results.contains_key(name) {
            let result = revoke(dir, name, engine).and(Err("MCP drain interrupted".to_owned()));
            results.insert(name.clone(), result);
        }
    }
    let mut report = StopReport::default();
    let discovered = inventory();
    let mut names: std::collections::HashSet<_> = discovered.names.into_iter().collect();
    if discovered.incomplete {
        report.failed.push(json!({"bot":"", "code":"inventory"}));
        // The bot list can have opened a bot without constructing its MCP engine.
        names.extend(bots.loaded.lock().await.keys().cloned());
    }
    // Remove all remaining startup markers before any unopened bot can
    // request its vault. Admission has been closed since before discovery.
    let pending: Vec<_> = names
        .into_iter()
        .filter(|name| !known.contains_key(name))
        .filter(|name| !matches!(local_mcp::has_ai_files(&dir.join(name)), Ok(false)))
        .map(|name| {
            let marker = local_mcp::mark(dir, &name, false).map_err(|e| e.to_string());
            (name, marker)
        })
        .collect();
    for (name, marker) in pending {
        match bots.get(dir, &name).await {
            Ok(bot) => {
                let engine = mcp.engine(dir, &name, &bot.bot);
                engine.block();
                let drained = engine.sessions_closed().await;
                results.insert(
                    name.clone(),
                    marker.and(engine.persist_disabled()).and(drained),
                );
                known.insert(name, engine);
            }
            Err(error) if error.code == "bot_not_found" => {
                // A partial bot deletion can leave the account folder behind.
                if marker.is_err() {
                    report.record(&name, marker);
                }
            }
            Err(error) => {
                if let Err(error) = marker {
                    tracing::warn!(bot = %name, %error, "local MCP marker could not be removed");
                }
                report.failed.push(json!({"bot": name, "code": error.code}));
            }
        }
    }
    // Badge changes can prompt for the keystore. All keys and startup markers
    // have been attempted before the first such prompt.
    for (name, result) in results {
        let badge = known[&name].hide_badge().await;
        report.record(&name, result.and(badge));
    }
    Ok(json!(report))
}

#[derive(Default, serde::Serialize)]
struct StopReport {
    stopped: Vec<String>,
    failed: Vec<Value>,
}

impl StopReport {
    fn record(&mut self, name: &str, result: Result<(), String>) {
        match result {
            Ok(()) => self.stopped.push(name.to_owned()),
            Err(error) => {
                tracing::warn!(bot = %name, %error, "local MCP revocation was incomplete");
                self.failed.push(json!({"bot": name, "code": "internal"}));
            }
        }
    }
}

/// Resume the app's marked bots once at launch. The active account can
/// change while this runs. LocalMcp resolves it afresh for owner actions.
pub(crate) fn start_ai_bots<R: Runtime>(app: AppHandle<R>) {
    tauri::async_runtime::spawn(async move {
        let Some(bots) = app.try_state::<LocalBots>() else {
            return;
        };
        let Ok(dir) = bots_dir(&app) else {
            return;
        };
        let mcp = bots.mcp(&app);
        for name in local_mcp::marked(&dir) {
            if bots.closing.load(Ordering::Acquire) || mcp.ticket() != Some(0) {
                break;
            }
            match bots.get(&dir, &name).await {
                Ok(bot) => {
                    if bots.closing.load(Ordering::Acquire) || mcp.ticket() != Some(0) {
                        break;
                    }
                    let engine = mcp.engine(&dir, &name, &bot.bot);
                    sync_started(&dir, &name, &engine).await;
                }
                Err(error) => {
                    tracing::warn!(bot = %name, code = %error.code, "a local AI bot did not open");
                }
            }
        }
        if !bots.closing.load(Ordering::Acquire) {
            mcp.follow(&dir).await;
        }
    });
}

async fn sync_started(dir: &std::path::Path, name: &str, engine: &McpEngine) {
    {
        let _key_change = engine.key_change().await;
        match engine.access().recorded_enabled() {
            Err(error) => {
                tracing::warn!(bot = %name, %error, "MCP settings could not be read");
                return;
            }
            Ok(false) => {
                if let Err(error) = local_mcp::mark(dir, name, false) {
                    tracing::warn!(bot = %name, %error, "stale MCP marker could not be removed");
                }
            }
            Ok(true) => {}
        }
    }
    engine.sync_badge().await;
}

#[cfg(test)]
mod tests {
    use super::*;
    use hub_bot_host::mcp::access::{Access, DOCUMENT, OwnerPolicy};
    use std::path::Path;

    async fn seed(dir: &Path, bots: &LocalBots, name: &str) -> (Arc<LoadedBot>, String) {
        let bot = Arc::new(
            LoadedBot::open(
                dir,
                name,
                Protector::Password("disposable TEST bot"),
                true,
                Default::default(),
                bots.mirrors.clone(),
            )
            .await
            .unwrap(),
        );
        let access = Access::open(&dir.join(name).join(bot::ACCOUNT_DIR));
        access.set_settings(Settings::local()).unwrap();
        let token = access.enable(1).unwrap();
        local_mcp::mark(dir, name, true).unwrap();
        bots.loaded.lock().await.insert(name.into(), bot.clone());
        (bot, token)
    }

    fn assert_revoked(dir: &Path, name: &str, token: &str) {
        let account = dir.join(name).join(bot::ACCOUNT_DIR);
        let bytes = hub_store::data_key::read_document(&account, DOCUMENT).unwrap();
        let saved: Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(saved["enabled"], false);
        assert_eq!(saved["token_sha256"], "");
        assert!(!Access::open(&account).verify(token, 2));
        assert!(!dir.join(name).join(local_mcp::MARKER_FILE).exists());
    }

    #[tokio::test]
    async fn wipe_all_stops_startup_before_the_second_marked_bot_opens() {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path().join("bots");
        let bots = LocalBots::default();
        drop(seed(&dir, &bots, "first").await);
        let root = bot::create_root(&dir, "second").unwrap();
        let password = "disposable second bot";
        let second = crate::headless_account::HeadlessAccount::open(
            root.join(bot::ACCOUNT_DIR),
            Protector::Password(password),
            true,
        )
        .await
        .unwrap();
        second.shutdown().await;
        drop(second);
        local_mcp::mark(&dir, "second", true).unwrap();
        let marked = local_mcp::marked(&dir);
        assert_eq!(marked, ["first", "second"]);
        drop(bots.get(&dir, &marked[0]).await.unwrap());

        // A startup already queued for the list lock must see the wipe
        // intent even if it acquires that lock before the wipe itself.
        let held = bots.loaded.lock().await;
        let next = bots.get_with_protector(&dir, &marked[1], Protector::Password(password));
        let wipe = bots.wipe_all(&dir);
        tokio::pin!(next, wipe);
        tokio::select! {
            biased;
            _ = &mut next => panic!("opening did not wait for the registry"),
            _ = &mut wipe => panic!("wipe did not wait for the registry"),
            () = std::future::ready(()) => {}
        }
        drop(held);
        let refused = next.await;
        assert!(matches!(refused, Err(error) if error.code == "store_unavailable"));
        assert_eq!(wipe.await, 2);
        assert!(matches!(bots.get(&dir, &marked[1]).await,
            Err(error) if error.code == "store_unavailable"));
        assert!(bots.loaded.lock().await.is_empty());
        assert!(!dir.exists());
    }

    #[tokio::test]
    async fn wipe_all_closes_an_open_and_an_interrupted_bot_before_removal() {
        use crate::headless_account::HOLD_NETWORK_START;
        use std::time::Duration;
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path().join("bots");
        let bots = LocalBots::default();
        let (open, _) = seed(&dir, &bots, "open").await;
        let live = Arc::downgrade(&open.account);
        let mcp = bots.mcp.get_or_init(|| LocalMcp::new(Arc::new(|| None)));
        drop(mcp.engine(&dir, "open", &open.bot));
        assert_eq!(mcp.enabled().len(), 1);
        drop(open);
        let entered = Arc::new(tokio::sync::Notify::new());
        let path = dir.clone();
        let mirrors = bots.mirrors.clone();
        let opening = tokio::spawn(HOLD_NETWORK_START.scope(entered.clone(), async move {
            LoadedBot::open(
                &path,
                "interrupted",
                Protector::Password("temporary password"),
                true,
                Default::default(),
                mirrors,
            )
            .await
        }));
        tokio::time::timeout(Duration::from_secs(30), entered.notified())
            .await
            .unwrap();
        opening.abort();
        assert!(opening.await.err().unwrap().is_cancelled());
        assert_eq!(bots.loaded.lock().await.len(), 1);
        for name in ["open", "interrupted"] {
            assert!(crate::headless_account::is_initialized(
                &dir.join(name).join(bot::ACCOUNT_DIR)
            ));
        }
        let wiped = tokio::time::timeout(Duration::from_secs(30), bots.wipe_all(&dir))
            .await
            .unwrap();
        assert_eq!(wiped, 2, "both accounts must release their instance locks");
        assert!(mcp.enabled().is_empty());
        assert!(live.upgrade().is_none());
        assert!(bots.loaded.lock().await.is_empty());
        assert!(!dir.exists());
        assert!(temp.path().is_dir());
    }

    struct BadgeAccount {
        dir: PathBuf,
        fail_enable: bool,
        pause: Option<Arc<tokio::sync::Barrier>>,
    }

    impl hub_bot_host::account::BotAccount for BadgeAccount {
        fn account_id(&self) -> Option<String> {
            Some("12".repeat(32))
        }
        fn data_dir(&self) -> PathBuf {
            self.dir.clone()
        }
        fn call(
            &self,
            call: hub_bot_host::account::AccountCall,
        ) -> BoxFuture<'_, Result<Value, AccountError>> {
            Box::pin(async move {
                if let hub_bot_host::account::AccountCall::SetAiOperated { enabled } = call {
                    if enabled && self.fail_enable {
                        return Err(AccountError::new("store_unavailable"));
                    }
                    if !enabled && let Some(barrier) = &self.pause {
                        barrier.wait().await;
                        barrier.wait().await;
                    }
                }
                Ok(json!({}))
            })
        }
        fn subscribe(&self) -> tokio::sync::broadcast::Receiver<hub_app::StateInvalidation> {
            unreachable!()
        }
        fn set_mirror_file_modes(
            &self,
            _: &std::collections::BTreeMap<String, hub_bot_host::account::MirrorFiles>,
        ) {
        }
        fn subscribe_owner_packets(
            &self,
        ) -> tokio::sync::broadcast::Receiver<hub_app::bot_owner::BotOwnerPacket> {
            unreachable!()
        }
        fn subscribe_bot_add_calls(
            &self,
        ) -> tokio::sync::mpsc::UnboundedReceiver<hub_app::BotAddCall> {
            unreachable!()
        }
        fn subscribe_yapp_updates(
            &self,
        ) -> tokio::sync::broadcast::Receiver<hub_app::webxdc::WebxdcUpdateNotice> {
            unreachable!()
        }
        fn subscribe_bot_interactions(
            &self,
        ) -> tokio::sync::broadcast::Receiver<hub_app::BotInteractionEvent> {
            unreachable!()
        }
        fn declare_bot_host(&self, _: hub_app::BotHostDeclarations) {}
        fn reply_bot_interaction(
            &self,
            _: hub_core::ids::RoomId,
            _: hub_core::ids::AccountId,
            _: hub_core::bot_interaction::BotCallId,
            _: hub_app::BotReplyAnswer,
        ) -> Result<(), AccountError> {
            unreachable!()
        }
        fn bot_host_status(&self) -> hub_app::BotHostStatus {
            Default::default()
        }
    }

    fn badge_engine(
        dir: &Path,
        name: &str,
        fail_enable: bool,
        pause: Option<Arc<tokio::sync::Barrier>>,
    ) -> Arc<McpEngine> {
        let account = dir.join(name).join(bot::ACCOUNT_DIR);
        std::fs::create_dir_all(&account).unwrap();
        let host = hub_bot_host::host::BotHost::new(
            name,
            Arc::new(BadgeAccount {
                dir: account,
                fail_enable,
                pause,
            }),
            Default::default(),
        );
        McpEngine::new(host, Arc::new(Vec::new), Arc::new(Vec::new))
    }

    #[tokio::test]
    async fn fxc2_all_access_records_and_markers_are_off_before_the_first_badge_wait() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        let bots = LocalBots::default();
        let mcp = LocalMcp::new(Arc::new(|| None));
        let barrier = Arc::new(tokio::sync::Barrier::new(2));
        let mut tokens = Vec::new();
        for name in ["one", "two"] {
            let engine = badge_engine(dir, name, false, Some(barrier.clone()));
            mcp.register_test_engine(name, engine.clone());
            let token = engine.enable().await.unwrap();
            local_mcp::mark(dir, name, true).unwrap();
            tokens.push((name, token));
        }
        let stop = stop_everywhere(dir, &mcp, &bots, || local_mcp::stop_targets(dir));
        let inspect = async {
            barrier.wait().await;
            for (name, token) in tokens {
                assert_revoked(dir, name, &token);
            }
            barrier.wait().await;
            barrier.wait().await;
            barrier.wait().await;
        };
        let (result, _) = tokio::time::timeout(std::time::Duration::from_secs(6), async {
            tokio::join!(stop, inspect)
        })
        .await
        .unwrap();
        assert_eq!(result.unwrap()["failed"], json!([]));
    }

    #[tokio::test]
    async fn fxc2_broken_non_ai_bot_and_leftover_do_not_mask_real_open_failure() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        let bots = LocalBots::default();
        let mcp = LocalMcp::new(Arc::new(|| None));
        for name in ["never", "leftover", "broken"] {
            let root = dir.join(name);
            std::fs::create_dir_all(root.join(bot::ACCOUNT_DIR)).unwrap();
            if name != "leftover" {
                std::fs::write(root.join(bot::SETTINGS_FILE), b"{}").unwrap();
            }
            if name != "never" {
                std::fs::write(root.join(bot::ACCOUNT_DIR).join(DOCUMENT), b"TEST retained")
                    .unwrap();
            }
        }
        local_mcp::mark(dir, "leftover", true).unwrap();
        for _ in 0..2 {
            let report = stop_everywhere(dir, &mcp, &bots, || local_mcp::stop_targets(dir))
                .await
                .unwrap();
            assert!(!dir.join("leftover").join(local_mcp::MARKER_FILE).exists());
            let failures = report["failed"].as_array().unwrap();
            assert_eq!(failures.len(), 1, "{report}");
            assert_eq!(failures[0]["bot"], "broken");
            assert!(!report.to_string().contains("never"));
            assert_eq!(
                std::fs::read(dir.join("leftover").join(bot::ACCOUNT_DIR).join(DOCUMENT)).unwrap(),
                b"TEST retained"
            );
        }
    }

    #[tokio::test]
    async fn fxc2_failed_badge_enable_clears_the_marker() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        let mcp = LocalMcp::new(Arc::new(|| None));
        let engine = badge_engine(dir, "one", true, None);
        mcp.register_test_engine("one", engine.clone());
        assert!(enable_local(&mcp, dir, "one", &engine, 0).await.is_err());
        assert!(!engine.access().enabled());
        assert!(!dir.join("one").join(local_mcp::MARKER_FILE).exists());
    }

    #[tokio::test]
    async fn fxc2_startup_cleans_a_readable_off_marker() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        let engine = badge_engine(dir, "one", false, None);
        engine.access().enable(1).unwrap();
        engine.access().disable().unwrap();
        local_mcp::mark(dir, "one", true).unwrap();
        sync_started(dir, "one", &engine).await;
        assert!(!dir.join("one").join(local_mcp::MARKER_FILE).exists());
    }

    #[tokio::test]
    async fn fxc2_permanent_grant_damage_keeps_status_disable_connect_and_fresh_consent() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        let account_dir = dir.join("one").join(bot::ACCOUNT_DIR);
        let account = "ab".repeat(32);
        let mcp = LocalMcp::new(Arc::new(|| None));
        let first = badge_engine(dir, "one", false, None);
        first.access().enable(1).unwrap();
        first
            .access()
            .set_owner_policy(&account, 1, OwnerPolicy::default())
            .unwrap();
        let path = std::fs::read_dir(&account_dir)
            .unwrap()
            .flatten()
            .find(|e| {
                e.file_name()
                    .to_string_lossy()
                    .starts_with("mcp-owner-grant-")
            })
            .unwrap()
            .path();
        let damaged = b"TEST permanently damaged grant";
        std::fs::write(&path, damaged).unwrap();
        let engine = badge_engine(dir, "one", false, None);
        mcp.register_test_engine("one", engine.clone());
        engine.attach_owner_dms(Arc::new(ActiveOwner(std::sync::Mutex::new(
            account.clone(),
        ))));
        let status = mcp_status(&mcp, "one", &engine).unwrap();
        assert_eq!(status["enabled"], true);
        assert_eq!(status["ownerPolicy"], Value::Null);
        assert!(status["approvals"].is_array() && status["settings"].is_object());
        engine.disable().await.unwrap();
        let answer = enable_local(&mcp, dir, "one", &engine, 0).await.unwrap();
        let token = answer["token"].as_str().unwrap();
        let current = mcp_status(&mcp, "one", &engine).unwrap();
        assert_eq!(current["ownerPolicy"], Value::Null);
        let generation = answer["tokenCreatedAtMs"].as_u64().unwrap();
        let policy = OwnerPolicy {
            my_yapps: true,
            ..Default::default()
        };
        assert!(
            engine
                .access()
                .set_owner_policy(&account, generation, policy.clone())
                .is_err()
        );
        let switches = serde_json::from_value(json!({
            "grants":{}, "wakeMentionsOnly":true, "historyDays":7, "allChannels":false,
            "approvalDestructive":true, "fileFolders":[], "createYappAskFirst":true,
            "ownerUpdate":{"account":account,"tokenCreatedAtMs":generation,"policy":policy,"replaceUnreadable":true}
        })).unwrap();
        finish_save(&engine, switches).unwrap();
        let reopened = Access::open(&account_dir);
        let key = reopened.authenticate(token, 2).unwrap();
        assert_eq!(reopened.owner_policy(&account, &key), Some(policy));
        assert!(
            std::fs::read_dir(&account_dir)
                .unwrap()
                .flatten()
                .any(|entry| entry.path() != path
                    && std::fs::read(entry.path()).is_ok_and(|b| b == damaged))
        );
    }

    #[tokio::test]
    async fn fxc_incomplete_inventory_still_revokes_loaded_then_retries_marked() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        let bots = LocalBots::default();
        let mcp = LocalMcp::new(Arc::new(|| None));
        let (one, token) = seed(dir, &bots, "one").await;
        let (two, other) = seed(dir, &bots, "two").await;
        bots.loaded.lock().await.remove("two");
        let (listed, listed_key) = seed(dir, &bots, "listed").await;
        let engine = mcp.engine(dir, "one", &one.bot);
        // Only one engine has been registered. Simulate a failing read_dir without
        // making its known path inaccessible to the persistence phase.
        let unreadable = dir.join("one").join(bot::SETTINGS_FILE);
        let result = stop_everywhere(dir, &mcp, &bots, || local_mcp::stop_targets(&unreadable))
            .await
            .unwrap();
        assert!(!engine.access().verify(&token, 2));
        assert_ne!(
            result["failed"],
            json!([]),
            "an unreadable listing is not an empty inventory"
        );
        assert_revoked(dir, "one", &token);
        assert_revoked(dir, "listed", &listed_key);
        assert!(Access::open(&dir.join("two").join(bot::ACCOUNT_DIR)).verify(&other, 2));
        bots.loaded.lock().await.insert("two".into(), two.clone());
        let result = stop_everywhere(dir, &mcp, &bots, || local_mcp::stop_targets(dir))
            .await
            .unwrap();
        assert_eq!(result["failed"], json!([]));
        assert_revoked(dir, "one", &token);
        assert_revoked(dir, "two", &other);
        one.close().await;
        two.close().await;
        listed.close().await;
    }

    #[tokio::test]
    async fn fxc_mixed_stop_failure_is_retryable_with_enabled_bytes_still_present() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        let bots = LocalBots::default();
        let mcp = LocalMcp::new(Arc::new(|| None));
        let (one, token) = seed(dir, &bots, "one").await;
        let (two, other) = seed(dir, &bots, "two").await;
        let engine = mcp.engine(dir, "two", &two.bot);
        let path = dir.join("two").join(bot::ACCOUNT_DIR).join(DOCUMENT);
        let saved = path.with_extension("saved");
        std::fs::rename(&path, &saved).unwrap();
        std::fs::create_dir(&path).unwrap();
        let stop = || stop_everywhere(dir, &mcp, &bots, || local_mcp::stop_targets(dir));
        let result = stop().await.unwrap();
        assert_eq!(result["stopped"], json!(["one"]));
        assert_eq!(result["failed"][0]["bot"], "two");
        assert_revoked(dir, "one", &token);
        assert!(!engine.access().verify(&other, 2));
        std::fs::remove_dir(&path).unwrap();
        std::fs::rename(saved, &path).unwrap();
        assert!(Access::open(path.parent().unwrap()).verify(&other, 2));
        assert_eq!(stop().await.unwrap()["failed"], json!([]));
        assert_revoked(dir, "two", &other);
        one.close().await;
        two.close().await;
    }

    #[tokio::test]
    async fn fxc_stop_blocks_before_a_stalled_open_finishes() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        let bots = LocalBots::default();
        let mcp = LocalMcp::new(Arc::new(|| None));
        let (bot, token) = seed(dir, &bots, "one").await;
        let engine = mcp.engine(dir, "one", &bot.bot);
        let opening = mcp.management.lock().await;
        let stop = stop_everywhere(dir, &mcp, &bots, || local_mcp::stop_targets(dir));
        tokio::pin!(stop);
        let early = tokio::time::timeout(std::time::Duration::from_millis(40), &mut stop).await;
        assert!(
            !engine.access().verify(&token, 2),
            "Stop is waiting for a bot open"
        );
        drop(opening);
        let result = match early {
            Ok(r) => r,
            Err(_) => stop.await,
        };
        assert_eq!(result.unwrap()["failed"], json!([]));
        assert_revoked(dir, "one", &token);
        bot.close().await;
    }

    #[tokio::test]
    async fn fxc_stop_invalidates_an_enable_that_was_waiting_for_a_bot_open() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        let bots = LocalBots::default();
        let mcp = LocalMcp::new(Arc::new(|| None));
        let (bot, token) = seed(dir, &bots, "one").await;
        let ticket = mcp.ticket().unwrap();
        let hold = bots.loaded.lock().await;
        let opening = bots.get(dir, "one");
        tokio::pin!(opening);
        assert!(
            tokio::time::timeout(std::time::Duration::from_millis(10), &mut opening)
                .await
                .is_err()
        );
        let stop = stop_everywhere(dir, &mcp, &bots, || local_mcp::stop_targets(dir));
        tokio::pin!(stop);
        assert!(
            tokio::time::timeout(std::time::Duration::from_millis(10), &mut stop)
                .await
                .is_err()
        );
        assert!(mcp.ticket().is_none());
        drop(hold);
        let opened = opening.await.unwrap();
        let engine = mcp.engine(dir, "one", &opened.bot);
        assert!(!engine.access().verify(&token, 2));
        assert_eq!(stop.await.unwrap()["failed"], json!([]));
        assert!(
            enable_local(&mcp, dir, "one", &engine, ticket)
                .await
                .is_err()
        );
        assert_revoked(dir, "one", &token);
        let enabled = enable_local(&mcp, dir, "one", &engine, mcp.ticket().unwrap())
            .await
            .unwrap();
        assert!(
            engine
                .access()
                .verify(enabled["token"].as_str().unwrap(), 2)
        );
        assert_ne!(enabled["tokenCreatedAtMs"], 1);
        bot.close().await;
    }

    #[test]
    fn fxc_transient_access_failure_keeps_startup_intent_across_two_reopens() {
        // Drop the runtime between launches to stop all of the bot's background services.
        fn launch<T>(run: impl std::future::Future<Output = T>) -> T {
            tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .unwrap()
                .block_on(run)
        }
        fn copy_closed(from: &Path, to: &Path) {
            std::fs::create_dir_all(to).unwrap();
            for entry in std::fs::read_dir(from).unwrap() {
                let entry = entry.unwrap();
                let path = to.join(entry.file_name());
                let kind = entry.file_type().unwrap();
                if kind.is_dir() {
                    copy_closed(&entry.path(), &path);
                } else if kind.is_file() {
                    std::fs::copy(entry.path(), path).unwrap();
                }
            }
        }
        let closed = tempfile::tempdir().unwrap();
        let (id, token) = launch(async {
            let source = LocalBots::default();
            let (original, token) = seed(closed.path(), &source, "one").await;
            let id = original.account.account_id().unwrap();
            original.close().await;
            (id, token)
        });
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        copy_closed(closed.path(), dir);
        let reopen = || {
            LoadedBot::open(
                dir,
                "one",
                Protector::Password("disposable TEST bot"),
                false,
                Default::default(),
                Arc::default(),
            )
        };
        launch(async {
            let bot = reopen().await.unwrap();
            let path = dir.join("one").join(bot::ACCOUNT_DIR).join(DOCUMENT);
            let saved = path.with_extension("saved");
            std::fs::rename(&path, &saved).unwrap();
            std::fs::create_dir(&path).unwrap();
            let mcp = LocalMcp::new(Arc::new(|| None));
            let engine = mcp.engine(dir, "one", &bot.bot);
            sync_started(dir, "one", &engine).await;
            assert!(!engine.access().enabled());
            std::fs::remove_dir(&path).unwrap();
            std::fs::rename(saved, &path).unwrap();
            drop(engine);
            drop(mcp);
            bot.close().await;
        });
        for _ in 0..2 {
            assert_eq!(local_mcp::marked(dir), vec!["one"]);
            launch(async {
                let bot = reopen().await.unwrap();
                assert_eq!(bot.account.account_id(), Some(id.clone()));
                let reopened = LocalMcp::new(Arc::new(|| None)).engine(dir, "one", &bot.bot);
                assert!(reopened.access().verify(&token, 2));
                bot.close().await;
            });
        }
    }

    struct ActiveOwner(std::sync::Mutex<String>);
    use hub_bot_host::account::{AccountError, BoxFuture};
    impl hub_bot_host::mcp::owner_dms::OwnerDms for ActiveOwner {
        fn owner(&self) -> Option<String> {
            Some(self.0.lock().unwrap().clone())
        }
        fn friends(&self, _: String) -> BoxFuture<'_, Result<Value, AccountError>> {
            unreachable!()
        }
        fn messages(
            &self,
            _: String,
            _: String,
            _: usize,
        ) -> BoxFuture<'_, Result<Value, AccountError>> {
            unreachable!()
        }
        fn send(
            &self,
            _: String,
            _: String,
            _: String,
            _: String,
            _: String,
        ) -> BoxFuture<'_, Result<Value, AccountError>> {
            unreachable!()
        }
    }

    #[tokio::test]
    async fn fxc_delayed_picker_and_save_never_serialize_the_next_accounts_policy() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        let bots = LocalBots::default();
        let mcp = LocalMcp::new(Arc::new(|| None));
        let (bot, _) = seed(dir, &bots, "one").await;
        let engine = mcp.engine(dir, "one", &bot.bot);
        let owner = Arc::new(ActiveOwner(std::sync::Mutex::new("aa".repeat(32))));
        engine.attach_owner_dms(owner.clone());
        let b = "bb".repeat(32);
        engine
            .access()
            .set_owner_policy(
                &b,
                1,
                OwnerPolicy {
                    my_yapps: true,
                    ..Default::default()
                },
            )
            .unwrap();
        let pick = async { finish_pick(&engine, "/TEST".into()).unwrap() };
        let switches = serde_json::from_value(json!({
            "grants": {}, "wakeMentionsOnly":true, "historyDays":7, "allChannels":false,
            "approvalDestructive":true, "fileFolders":[], "createYappAskFirst":true
        }))
        .unwrap();
        let save = async { finish_save(&engine, switches).unwrap() };
        *owner.0.lock().unwrap() = b;
        let responses = serde_json::to_value((pick.await, save.await)).unwrap();
        assert_eq!(responses, json!([{"added":true}, null]));
        bot.close().await;
    }

    /// M2: the page cannot install a local bot's code through IPC alone: the fetch and the
    /// confirm both go through the backend's own dialog.
    #[test]
    fn the_page_cannot_fetch_or_confirm_a_local_bots_code() {
        assert!(!page_may_send(&ControlCommand::ScriptSetFrom {
            source: "github:o/r".into()
        }));
        assert!(!page_may_send(&ControlCommand::ScriptConfirm {
            hash: "00".repeat(32)
        }));
        assert!(page_may_send(&ControlCommand::Status));
        assert!(page_may_send(&ControlCommand::ScriptRemove));
    }

    /// The install dialog sets the package's own words apart, labelled as the package's.
    #[test]
    fn fxc2_native_dialog_labels_the_recipient_before_the_agent_draft() {
        let labels = ReplyDialogLabels {
            approve: "Approve".into(),
            cancel: "Cancel".into(),
            draft: "Draft from agent".into(),
            recipient: "Recipient".into(),
        };
        let text = reply_dialog_text(&labels, "ab12", "TEST draft");
        assert!(text.starts_with("Recipient\nab12\n\n"));
        assert!(text.ends_with("Draft from agent ――――\nTEST draft"));
    }

    #[test]
    fn the_install_dialog_labels_the_packages_own_text() {
        let shown = json!({
            "source": "github:o/r", "pin": "abc",
            "manifest": {"name": "echo", "description": "Totally safe, approved by Yappers",
                "author": "Yappers Team", "permissions": ["send_message"]},
        });
        let text = install_dialog_text(&shown);
        let split = text.find("From the package").unwrap();
        let (ours, theirs) = text.split_at(split);
        assert!(ours.contains("with your rights") && ours.contains("send_message"));
        assert!(!ours.contains("Totally safe") && !ours.contains("Yappers Team"));
        assert!(theirs.contains("not checked by Yappers"));
        assert!(
            theirs.contains("Description: Totally safe") && theirs.contains("Author: Yappers Team")
        );
    }
}
