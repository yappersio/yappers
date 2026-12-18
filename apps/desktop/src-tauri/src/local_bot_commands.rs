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
use hub_bot_host::mcp::{
    access::Settings,
    engine::McpEngine,
    server::ListenerStatus,
};
use hub_bot_host::control::{BotController, ControlCommand};
use serde_json::{Value, json};
use std::{collections::BTreeMap, path::PathBuf, sync::Arc};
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
    loaded: tokio::sync::Mutex<BTreeMap<String, Arc<LoadedBot>>>,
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
    /// The bot `name`, opened (and its script started when it was running) on first use.
    async fn get(&self, bots_dir: &std::path::Path, name: &str) -> BotResult<Arc<LoadedBot>> {
        let mut loaded = self.loaded.lock().await;
        if let Some(bot) = loaded.get(name) {
            return Ok(Arc::clone(bot));
        }
        let bot = Arc::new(
            LoadedBot::open(
                bots_dir,
                name,
                Protector::Platform,
                false,
                hub_bot_host::supervisor::Limits::default(),
                Arc::clone(&self.mirrors),
            )
            .await
            .map_err(|e| BotCommandError::new(e.code, ""))?,
        );
        loaded.insert(name.to_owned(), Arc::clone(&bot));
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
    pub(crate) async fn wipe_all(&self, bots_dir: &std::path::Path) {
        let loaded: Vec<(String, Arc<LoadedBot>)> =
            std::mem::take(&mut *self.loaded.lock().await)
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
            return;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            let is_real_directory = entry
                .file_type()
                .is_ok_and(|kind| kind.is_dir() && !kind.is_symlink());
            if !is_real_directory {
                continue;
            }
            let account = path.join(hub_bot_host::bot::ACCOUNT_DIR);
            if let Err(error) = hub_app::wipe_closed_data_dir(&account).await {
                tracing::warn!(%error, "a local bot's account could not be wiped");
            }
            if let Err(error) = std::fs::remove_dir_all(&path) {
                tracing::warn!(%error, "a local bot's folder could not be removed");
            }
        }
        let _ = std::fs::remove_dir(bots_dir);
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
fn mcp_status(mcp: &LocalMcp, name: &str, engine: &McpEngine) -> Value {
    let account = engine.active_account();
    let (access, mut policy) = engine.access().local_status(account.as_deref());
    let mut approvals = engine.approvals_for(account.as_deref());
    let account = account.filter(|account| engine.active_account().as_deref() == Some(account.as_str()));
    if account.is_none() {
        policy = Default::default();
        approvals.clear();
    }
    json!({
        "enabled": access.enabled,
        "tokenCreatedAtMs": access.token_created_at_ms,
        "settings": access.settings,
        "account": account,
        "ownerPolicy": policy,
        "badge": engine.host().ai_badge(),
        "url": mcp.url(name),
        "listener": listener_json(&mcp.status()),
        "approvals": approvals,
    })
}

/// The key as the page shows it once, with where the agent connects.
fn key_answer(mcp: &LocalMcp, name: &str, token: String) -> Value {
    json!({"token": token, "url": mcp.url(name), "listener": listener_json(&mcp.status())})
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
    let status = mcp_status(bots.mcp(&app), &name, &engine);
    if status["account"].as_str() != account.as_deref() {
        return Err(BotCommandError::new("invalid", "another account is open now"));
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
    let _management = mcp.management.lock().await;
    let (dir, engine) = engine_of(&app, &bots, &name).await?;
    let access = engine.access().status();
    if !access.enabled && access.token_created_at_ms == 0 {
        engine
            .access()
            .set_settings(Settings::local())
            .map_err(|e| BotCommandError::new("internal", e.to_string()))?;
    }
    let token = engine
        .enable()
        .await
        .map_err(|e| BotCommandError::new("invalid", e))?;
    if let Err(error) = local_mcp::mark(&dir, &name, true) {
        let _ = engine.disable().await;
        return Err(BotCommandError::new("internal", error.to_string()));
    }
    mcp.follow(&dir).await;
    Ok(key_answer(mcp, &name, token))
}

/// Replaces the key and ends the previous key's sessions.
#[tauri::command]
pub async fn local_bot_mcp_rotate<R: Runtime>(
    name: String,
    app: AppHandle<R>,
    bots: tauri::State<'_, LocalBots>,
) -> BotResult<Value> {
    let mcp = bots.mcp(&app);
    let _management = mcp.management.lock().await;
    let (_, engine) = engine_of(&app, &bots, &name).await?;
    let token = engine
        .rotate()
        .map_err(|e| BotCommandError::new("invalid", e))?;
    Ok(key_answer(mcp, &name, token))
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
    let _management = mcp.management.lock().await;
    let (dir, engine) = engine_of(&app, &bots, &name).await?;
    engine.block();
    mcp.follow(&dir).await;
    let result = revoke(&dir, &name, &engine).await;
    result.map_err(|e| BotCommandError::new("internal", e))?;
    Ok(mcp_status(mcp, &name, &engine))
}

async fn revoke(dir: &std::path::Path, name: &str, engine: &McpEngine) -> Result<(), String> {
    let marker = local_mcp::mark(dir, name, false).map_err(|error| error.to_string());
    let access = engine.persist_disabled().await;
    marker.and(access)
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
    finish_save(bots.mcp(&app), &name, &engine, switches)
}

fn finish_save(mcp: &LocalMcp, name: &str, engine: &McpEngine, switches: local_mcp::McpSwitches) -> BotResult<Value> {
    let owner = engine.active_account();
    local_mcp::save_switches(engine.access(), switches, owner.as_deref())
        .map_err(|(code, message)| BotCommandError::new(code, message))?;
    Ok(mcp_status(mcp, name, engine))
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
    finish_pick(bots.mcp(&app), &name, &engine, folder)
}

fn finish_pick(mcp: &LocalMcp, name: &str, engine: &McpEngine, folder: String) -> BotResult<Value> {
    engine
        .access()
        .update_settings(|settings| {
            if !settings.file_folders.contains(&folder) {
                settings.file_folders.push(folder);
            }
        })
        .map_err(|e| BotCommandError::new("internal", e.to_string()))?;
    Ok(json!({ "added": true, "status": mcp_status(mcp, name, engine) }))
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
        && let Some(draft) = engine.reply_preview(&id)
            .map_err(|e| BotCommandError::new("invalid", e))?
        && !native_confirm(&app, name, draft, &labels.approve, &labels.cancel).await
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
    dir: &std::path::Path, mcp: &LocalMcp, bots: &LocalBots, inventory: impl FnOnce() -> Vec<String>,
) -> BotResult<Value> {
    let _management = mcp.management.lock().await;
    mcp.block_all();
    mcp.follow(&dir).await;
    let mut stopped = Vec::new();
    let mut failed = Vec::new();
    // Every bot folder, not only the engines this run loaded (review finding 2): its access
    // record goes off (both keys void, nothing waits), its AI badge goes, its marker goes, so no
    // later start or `follow` brings an old key back.
    for name in inventory() {
        match bots.get(&dir, &name).await {
            Ok(bot) => {
                let engine = mcp.engine(&dir, &name, &bot.bot);
                engine.block();
                match revoke(&dir, &name, &engine).await {
                    Ok(()) => stopped.push(name),
                    Err(error) => {
                        tracing::warn!(bot = %name, %error, "local MCP revocation was incomplete");
                        failed.push(json!({"bot": name, "code": "internal"}));
                    }
                }
            }
            Err(error) => {
                if let Err(error) = local_mcp::mark(&dir, &name, false) {
                    tracing::warn!(bot = %name, %error, "local MCP marker could not be removed");
                }
                failed.push(json!({"bot": name, "code": error.code}));
            }
        }
    }
    Ok(json!({ "stopped": stopped, "failed": failed }))
}

/// At launch: opens the local bots that had MCP on, so their agents can connect while the app
/// runs, and binds the listener.
pub fn start_ai_bots<R: Runtime>(app: AppHandle<R>) {
    tauri::async_runtime::spawn(async move {
        let Some(bots) = app.try_state::<LocalBots>() else {
            return;
        };
        let Ok(dir) = bots_dir(&app) else {
            return;
        };
        let mcp = bots.mcp(&app);
        let _management = mcp.management.lock().await;
        for name in local_mcp::marked(&dir) {
            match bots.get(&dir, &name).await {
                Ok(bot) => {
                    let engine = mcp.engine(&dir, &name, &bot.bot);
                    sync_started(&dir, &name, &engine).await;
                }
                Err(error) => {
                    tracing::warn!(bot = %name, code = %error.code, "a local AI bot did not open");
                }
            }
        }
        bots.mcp(&app).follow(&dir).await;
    });
}

async fn sync_started(dir: &std::path::Path, name: &str, engine: &McpEngine) {
    engine.sync_badge().await;
    if !engine.access().enabled() {
        if let Err(error) = local_mcp::mark(dir, name, false) {
            tracing::warn!(bot = %name, %error, "local MCP marker could not be removed");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use hub_bot_host::mcp::access::{Access, DOCUMENT, OwnerPolicy};
    use std::path::Path;

    async fn seed(dir: &Path, bots: &LocalBots, name: &str) -> (Arc<LoadedBot>, String) {
        let bot = Arc::new(LoadedBot::open(
            dir, name, Protector::Password("disposable TEST bot"), true,
            Default::default(), bots.mirrors.clone(),
        ).await.unwrap());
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
    async fn fxc_incomplete_inventory_still_revokes_loaded_then_retries_marked() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        let bots = LocalBots::default();
        let mcp = LocalMcp::new(Arc::new(|| None));
        let (one, token) = seed(dir, &bots, "one").await;
        let (two, other) = seed(dir, &bots, "two").await;
        let engine = mcp.engine(dir, "one", &one.bot);
        // Only one engine has been registered. Simulate a failing read_dir without
        // making its known path inaccessible to the persistence phase.
        let unreadable = dir.join("one").join(bot::SETTINGS_FILE);
        let result = stop_everywhere(dir, &mcp, &bots, || local_mcp::stop_targets(&unreadable)).await.unwrap();
        assert!(!engine.access().verify(&token, 2));
        assert_ne!(result["failed"], json!([]), "an unreadable listing is not an empty inventory");
        assert_revoked(dir, "one", &token);
        let result = stop_everywhere(dir, &mcp, &bots, || local_mcp::stop_targets(dir)).await.unwrap();
        assert_eq!(result["failed"], json!([]));
        assert_revoked(dir, "one", &token);
        assert_revoked(dir, "two", &other);
        one.close().await;
        two.close().await;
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
        assert!(!engine.access().verify(&token, 2), "Stop is waiting for a bot open");
        drop(opening);
        let result = match early { Ok(r) => r, Err(_) => stop.await };
        assert_eq!(result.unwrap()["failed"], json!([]));
        assert_revoked(dir, "one", &token);
        bot.close().await;
    }

    #[tokio::test]
    async fn fxc_transient_access_failure_keeps_startup_intent_across_two_reopens() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        let bots = LocalBots::default();
        let (bot, token) = seed(dir, &bots, "one").await;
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
        for _ in 0..2 {
            assert_eq!(local_mcp::marked(dir), vec!["one"]);
            let reopened = LocalMcp::new(Arc::new(|| None)).engine(dir, "one", &bot.bot);
            assert!(reopened.access().verify(&token, 2));
        }
        bot.close().await;
    }

    struct ActiveOwner(std::sync::Mutex<String>);
    use hub_bot_host::account::{AccountError, BoxFuture};
    impl hub_bot_host::mcp::owner_dms::OwnerDms for ActiveOwner {
        fn owner(&self) -> Option<String> { Some(self.0.lock().unwrap().clone()) }
        fn friends(&self, _: String) -> BoxFuture<'_, Result<Value, AccountError>> { unreachable!() }
        fn messages(&self, _: String, _: String, _: usize) -> BoxFuture<'_, Result<Value, AccountError>> { unreachable!() }
        fn send(&self, _: String, _: String, _: String, _: String, _: String) -> BoxFuture<'_, Result<Value, AccountError>> { unreachable!() }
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
        engine.access().set_owner_policy(&b, 1, OwnerPolicy { my_yapps:true, ..Default::default() }).unwrap();
        let pick = async { finish_pick(&mcp, "one", &engine, "/TEST".into()).unwrap() };
        let switches = serde_json::from_value(json!({
            "grants": {}, "wakeMentionsOnly":true, "historyDays":7, "allChannels":false,
            "approvalDestructive":true, "fileFolders":[], "createYappAskFirst":true
        })).unwrap();
        let save = async { finish_save(&mcp, "one", &engine, switches).unwrap() };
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
