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
use hub_bot_host::bot::{self, LocalController};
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
            "Cancel".to_owned(),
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
    /// A whole-device wipe's share: every loaded bot closes (its script stops and its store
    /// lets go), then each bot's account keys are destroyed and its folder goes. A bot is a Space
    /// member that holds the Space's history, so a wipe that left it would leave the Space.
    pub(crate) async fn wipe_all(&self, bots_dir: &std::path::Path) {
        let loaded: Vec<_> = std::mem::take(&mut *self.loaded.lock().await)
            .into_values()
            .collect();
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
        bot.close().await;
    }
    std::fs::remove_dir_all(dir.join(&name))
        .map_err(|e| BotCommandError::new("internal", e.to_string()))?;
    Ok(json!({}))
}

#[cfg(test)]
mod tests {
    use super::*;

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
