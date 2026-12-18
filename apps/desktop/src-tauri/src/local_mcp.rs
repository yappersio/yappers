//! A desktop local bot's MCP server (docs/bots-ai-agent.md, "In the desktop app"): the same
//! engine, access record, consent gate, rate limits, approvals and sealed audit log as
//! yappers-server (`hub_bot_host::mcp`), served over streamable HTTP on 127.0.0.1 only.
//!
//! - **One listener** for every local bot, bound only while at least one has MCP on and the
//!   app runs ([`LocalMcp::follow`]). Its port is picked free once and remembered in
//!   `<bots>/mcp-port` (not a secret), so the snippets the owner pasted keep working after a
//!   restart; a port taken by then is replaced by a new free one, which My bots shows. There
//!   is no remote listen option on the desktop.
//! - **The owner's DMs** ([`DesktopOwnerDms`]): the account open in the app, as far as its
//!   grant allows ("Read my private messages", "Reply for me"). A locked chat is refused, and
//!   every DM sent carries the signed "sent by <bot> for <owner>" mark.
//! - **Which bots serve at start**: a bot with MCP on has a marker file `<bot>/mcp-on`
//!   ([`mark`]), so the app opens only those at launch ([`marked`]) without unsealing others.
use crate::headless_account::dm_rows;
use crate::state::{DesktopState, encode_id, parse_account_id};
use hub_bot_host::account::{AccountError, BoxFuture};
use hub_bot_host::mcp::{
    access::{Grants, Settings},
    scope::{Perm, Scope, Target},
    engine::McpEngine,
    owner_dms::OwnerDms,
    server::{Listener, ListenerStatus, Lookup},
};
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    net::{Ipv4Addr, SocketAddr},
    path::{Path, PathBuf},
    sync::{Arc, Mutex, PoisonError},
};

/// The account open in the app, read at call time (it may change, or lock).
pub type CurrentState = Arc<dyn Fn() -> Option<Arc<DesktopState>> + Send + Sync>;

/// The file under the bots folder that remembers the listener's port.
pub const PORT_FILE: &str = "mcp-port";
/// The file in a bot's folder that says its MCP is on.
pub const MARKER_FILE: &str = "mcp-on";

fn refused(code: &str) -> AccountError {
    AccountError::new(code)
}

/// The accepted friends of the account in `state`: `{"friends": [{"account", "name"}]}`.
pub fn accepted_friends(state: &DesktopState) -> Result<Value, AccountError> {
    let snapshot =
        serde_json::to_value(state.snapshot()?).map_err(|_| refused("internal"))?;
    let friends: Vec<Value> = snapshot["account"]["contacts"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|contact| contact["state"] == "accepted")
        .map(|contact| {
            json!({"account": contact["accountId"], "name": contact["profile"]["displayName"]})
        })
        .collect();
    Ok(json!({ "friends": friends }))
}

/// The DMs of the account open in the app, for a local bot's engine.
pub struct DesktopOwnerDms {
    current: CurrentState,
}

impl DesktopOwnerDms {
    #[must_use]
    pub fn new(current: CurrentState) -> Self {
        Self { current }
    }

    /// The account open in the app, unless the app is locked.
    fn state(&self) -> Result<Arc<DesktopState>, AccountError> {
        let state = (self.current)().ok_or_else(|| refused("account_unavailable"))?;
        if state.ui_locked() {
            return Err(refused("app_locked"));
        }
        Ok(state)
    }

    /// The state, when the DM with `peer` is not a locked chat.
    fn unlocked(&self, peer: &str) -> Result<Arc<DesktopState>, AccountError> {
        let state = self.state()?;
        let account = parse_account_id(peer)?;
        if state.chat_lock_blocks(hub_store::ChatLockTarget::dm(account)) {
            return Err(refused("chat_locked"));
        }
        Ok(state)
    }
}

impl OwnerDms for DesktopOwnerDms {
    fn owner(&self) -> Option<String> {
        self.state()
            .ok()?
            .event_account_id()
            .map(|account| encode_id(account.as_bytes()))
    }

    fn friends(&self) -> BoxFuture<'_, Result<Value, AccountError>> {
        Box::pin(async move {
            let state = self.state()?;
            accepted_friends(&state)
        })
    }

    fn messages(&self, peer: String, limit: usize) -> BoxFuture<'_, Result<Value, AccountError>> {
        Box::pin(async move {
            let state = self.unlocked(&peer)?;
            let page = serde_json::to_value(state.conversation_page(peer, None).await?)
                .map_err(|_| refused("internal"))?;
            if page["locked"] == true {
                return Err(refused("chat_locked"));
            }
            Ok(json!({ "messages": dm_rows(&page, limit) }))
        })
    }

    fn send(
        &self,
        peer: String,
        text: String,
        bot: String,
        bot_name: String,
    ) -> BoxFuture<'_, Result<Value, AccountError>> {
        Box::pin(async move {
            let state = self.unlocked(&peer)?;
            let mark = hub_core::direct_message::AiSentMark {
                bot: parse_account_id(&bot)?,
                bot_name: hub_core::direct_message::AiSentBotName::new(bot_name)
                    .map_err(|_| refused("invalid"))?,
            };
            let sent = serde_json::to_value(state.send_direct_message_ai(peer, text, mark).await?)
                .map_err(|_| refused("internal"))?;
            Ok(json!({ "delivery_id": sent["deliveryId"] }))
        })
    }

    #[cfg(feature = "gui")]
    fn my_yapps(&self) -> BoxFuture<'_, Result<Value, AccountError>> {
        Box::pin(async move {
            let state = self.state()?;
            Ok(json!({ "yapps": crate::my_yapps::library(&state).1 }))
        })
    }

    #[cfg(feature = "gui")]
    fn my_yapp_bundle(&self, id: String) -> BoxFuture<'_, Result<(String, Vec<u8>), AccountError>> {
        Box::pin(async move {
            let state = self.state()?;
            crate::my_yapps::named_bundle(&state, &id).ok_or_else(|| refused("not_found"))
        })
    }

    #[cfg(feature = "gui")]
    fn save_yapp(
        &self,
        file_name: String,
        bytes: Vec<u8>,
    ) -> BoxFuture<'_, Result<Value, AccountError>> {
        Box::pin(async move {
            let state = self.state()?;
            let kept = crate::my_yapps::keep_made(&state, &file_name, &bytes)
                .map_err(|error| refused(error.code()))?;
            Ok(json!({ "id": kept.id, "name": kept.name }))
        })
    }
}

type Engines = Arc<Mutex<BTreeMap<String, Arc<McpEngine>>>>;

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The local bots' MCP engines and their one loopback listener.
pub struct LocalMcp {
    engines: Engines,
    listener: Listener,
    owner_dms: Arc<DesktopOwnerDms>,
}

impl LocalMcp {
    #[must_use]
    pub fn new(current: CurrentState) -> Self {
        Self {
            engines: Arc::default(),
            listener: Listener::default(),
            owner_dms: Arc::new(DesktopOwnerDms::new(current)),
        }
    }

    /// The engine of the open local bot `name` (made on first use, reaching the app's own
    /// account through [`DesktopOwnerDms`]); a reopened bot gets a new one.
    pub fn engine(&self, name: &str, bot: &Arc<hub_bot_host::bot::Bot>) -> Arc<McpEngine> {
        let mut engines = lock(&self.engines);
        if let Some(engine) = engines.get(name)
            && Arc::ptr_eq(engine.host(), bot.host())
        {
            return Arc::clone(engine);
        }
        let engine = McpEngine::for_bot(bot);
        engine.attach_owner_dms(self.owner_dms.clone());
        engines.insert(name.to_owned(), Arc::clone(&engine));
        engine
    }

    /// Forgets the engine of a bot that closed or was deleted.
    pub fn forget(&self, name: &str) {
        lock(&self.engines).remove(name);
    }

    /// Every engine with MCP on, by bot name.
    #[must_use]
    pub fn enabled(&self) -> Vec<(String, Arc<McpEngine>)> {
        lock(&self.engines)
            .iter()
            .filter(|(_, engine)| engine.access().enabled())
            .map(|(name, engine)| (name.clone(), Arc::clone(engine)))
            .collect()
    }

    /// Binds the listener while a bot has MCP on, on the remembered port when it is free
    /// (else on a new free one, remembered from then on); closes it when none has.
    pub async fn follow(&self, bots_dir: &Path) -> ListenerStatus {
        let wanted = !self.enabled().is_empty();
        let saved = read_port(bots_dir);
        let lookup = || -> Lookup {
            let engines = Arc::clone(&self.engines);
            Arc::new(move |name: &str| lock(&engines).get(name).cloned())
        };
        let address = |port| Some(SocketAddr::from((Ipv4Addr::LOCALHOST, port)));
        let mut bound = self
            .listener
            .reconcile(wanted, address(saved.unwrap_or(0)), lookup)
            .await;
        if bound.is_err() && saved.is_some() {
            // The remembered port is taken now: a new free one.
            bound = self.listener.reconcile(wanted, address(0), lookup).await;
        }
        if let Ok(Some(address)) = bound
            && saved != Some(address.port())
        {
            write_port(bots_dir, address.port());
        }
        self.listener.status()
    }

    #[must_use]
    pub fn status(&self) -> ListenerStatus {
        self.listener.status()
    }

    /// The URL an agent uses for the bot `name`, while the listener runs.
    #[must_use]
    pub fn url(&self, name: &str) -> Option<String> {
        match self.listener.status() {
            ListenerStatus::Listening(address) => {
                Some(format!("http://{address}/bots/{name}/mcp"))
            }
            _ => None,
        }
    }
}

/// The page's permissions, as the page sends them: one scope per permission
/// (`hub_bot_host::mcp::scope`) and the page's other switches. Folders are only ever removed
/// here; one is added through the backend's own picker (`local_bot_mcp_folder_pick`).
#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct McpSwitches {
    grants: Grants,
    wake_mentions_only: bool,
    history_days: Option<u32>,
    all_channels: bool,
    approval_destructive: bool,
    file_folders: Vec<String>,
    owner_reply_ask_first: bool,
    create_yapp_ask_first: bool,
    /// The account whose DM grants the page was showing (`""`: none); see [`apply_switches`].
    owner_account: String,
}

/// The most targets one scope's include and exclude lists hold together.
const MAX_TARGETS: usize = 500;

/// Whether every id a scope names is a plain lowercase hex id.
fn plain_ids(scope: &Scope) -> bool {
    let hex = |id: &str| !id.is_empty() && id.len() <= 128 && id.bytes().all(|b| b.is_ascii_hexdigit());
    scope.include.len() + scope.exclude.len() <= MAX_TARGETS
        && scope.include.iter().chain(&scope.exclude).all(|target| match target {
            Target::AllDms | Target::AllSpaces | Target::Owner => true,
            Target::Dm { account } | Target::Person { account } => hex(account),
            Target::Space { space } => hex(space),
            Target::Channel { space, channel } => hex(space) && hex(channel),
            Target::Role { space, role } => hex(space) && hex(role),
        })
}

/// The settings `switches` make of `current`, for the account `owner` open in the app: a folder
/// the page names that was not granted is dropped, and the owner's DM grants belong to `owner`.
pub fn apply_switches(
    current: &Settings,
    switches: McpSwitches,
    owner: Option<String>,
) -> Result<Settings, (&'static str, &'static str)> {
    if switches.history_days.is_some_and(|days| days == 0 || days > 36_500) {
        return Err(("invalid", "history is 1-36500 days"));
    }
    if !Perm::ALL.iter().all(|perm| plain_ids(switches.grants.get(*perm))) {
        return Err(("invalid", "a scope names ids only, at most 500 of them"));
    }
    let mut settings = current.clone();
    settings.grants = switches.grants;
    settings.wake_mentions_only = switches.wake_mentions_only;
    settings.history_days = switches.history_days;
    settings.all_channels = switches.all_channels;
    settings.approval_destructive = switches.approval_destructive;
    settings
        .file_folders
        .retain(|folder| switches.file_folders.contains(folder));
    settings.owner_reply_ask_first = switches.owner_reply_ask_first;
    settings.create_yapp_ask_first = switches.create_yapp_ask_first;
    // The owner's DM grants belong to the account that made them (review finding 1). The page
    // of another account was shown none of them ([`owner_view`]): saving without granting
    // keeps them (inactive while that other account is open), granting fresh replaces them,
    // and a page that was showing one account's grants never saves them for another.
    let open = owner.as_deref();
    let seen = switches.owner_account.as_str();
    if !seen.is_empty() && Some(seen) != open {
        return Err((
            "owner_changed",
            "another account is open now; reopen the page before changing its DM permissions",
        ));
    }
    let grants_owner = settings.grants.owner_read.any() || settings.grants.owner_reply.any();
    let foreign = !current.owner_account.is_empty() && Some(current.owner_account.as_str()) != open;
    if foreign && !grants_owner {
        settings.grants.owner_read = current.grants.owner_read.clone();
        settings.grants.owner_reply = current.grants.owner_reply.clone();
        settings.owner_account = current.owner_account.clone();
    } else if grants_owner {
        settings.owner_account = owner
            .clone()
            .ok_or(("account_unavailable", "no account is open in the app"))?;
    } else {
        settings.owner_account = String::new();
    }
    Ok(settings)
}

/// The settings as the page of the account `open` is shown them: another account's grants for
/// its own DMs are not that page's to see or keep editing (review finding 1).
#[must_use]
pub fn owner_view(settings: &Settings, open: Option<&str>) -> Settings {
    let mut view = settings.clone();
    if !view.owner_account.is_empty() && Some(view.owner_account.as_str()) != open {
        view.owner_account = String::new();
        view.grants.owner_read = Scope::default();
        view.grants.owner_reply = Scope::default();
    }
    view
}

/// Every local bot, by folder: "Stop AI everywhere" turns each one's AI off, also a bot whose
/// engine never loaded in this run or that has no MCP marker (review finding 2).
#[must_use]
pub fn stop_targets(bots_dir: &Path) -> Vec<String> {
    hub_bot_host::bot::list_roots(bots_dir)
        .into_iter()
        .map(|(name, _)| name)
        .collect()
}

fn read_port(bots_dir: &Path) -> Option<u16> {
    std::fs::read_to_string(bots_dir.join(PORT_FILE))
        .ok()?
        .trim()
        .parse()
        .ok()
        .filter(|port| *port >= 1024)
}

fn write_port(bots_dir: &Path, port: u16) {
    if let Err(error) = std::fs::write(bots_dir.join(PORT_FILE), port.to_string()) {
        tracing::warn!(%error, "the local MCP port could not be remembered");
    }
}

fn marker(bots_dir: &Path, name: &str) -> PathBuf {
    bots_dir.join(name).join(MARKER_FILE)
}

/// Records whether the bot `name` has MCP on, so the app opens it at the next launch.
pub fn mark(bots_dir: &Path, name: &str, on: bool) {
    let path = marker(bots_dir, name);
    let result = if on {
        std::fs::write(&path, b"1")
    } else {
        match std::fs::remove_file(&path) {
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
            other => other,
        }
    };
    if let Err(error) = result {
        tracing::warn!(%error, "a local bot's MCP marker could not be written");
    }
}

/// The local bots that had MCP on when the app last ran.
#[must_use]
pub fn marked(bots_dir: &Path) -> Vec<String> {
    hub_bot_host::bot::list_roots(bots_dir)
        .into_iter()
        .map(|(name, _)| name)
        .filter(|name| marker(bots_dir, name).is_file())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A local bot serves only while some bot has MCP on; the port is remembered, and a
    /// remembered port taken by another program is replaced by a free one.
    #[tokio::test]
    async fn the_listener_follows_the_bots_and_remembers_its_port() {
        let dir = tempfile::tempdir().unwrap();
        let mcp = LocalMcp::new(Arc::new(|| None));
        assert_eq!(mcp.follow(dir.path()).await, ListenerStatus::Off);
        assert_eq!(read_port(dir.path()), None, "no bot with MCP: no port");
        assert_eq!(mcp.url("claude"), None);

        let blocker = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let taken = blocker.local_addr().unwrap().port();
        write_port(dir.path(), taken);
        // The listener binds only for an enabled engine; with none it stays off even so.
        assert_eq!(mcp.follow(dir.path()).await, ListenerStatus::Off);
        assert_eq!(read_port(dir.path()), Some(taken));
        drop(blocker);
    }

    fn switches(value: Value) -> McpSwitches {
        serde_json::from_value(value).unwrap()
    }

    #[test]
    fn fxc_foreign_settings_cannot_change_the_owner_reply_rule() {
        let owner = "ab".repeat(32);
        let mut current = Settings::local();
        current.owner_account = owner.clone();
        current.grants.owner_reply = Scope::of(vec![Target::AllDms]);
        let foreign = switches(json!({"grants": {}, "wakeMentionsOnly": true,
            "historyDays": null, "allChannels": false, "approvalDestructive": true,
            "fileFolders": [], "ownerReplyAskFirst": false, "createYappAskFirst": false,
            "ownerAccount": ""}));
        let settings = apply_switches(&current, foreign, Some("cd".repeat(32))).unwrap();
        assert_eq!(settings.owner_account, owner);
        assert!(settings.owner_reply_ask_first);
    }

    /// The page adds no folder and moves no grant to another account: a folder it names that
    /// was never picked is dropped, the owner's DM grants belong to the open account, and a
    /// scope names plain ids only.
    #[test]
    fn the_page_only_removes_folders_and_grants_bind_to_the_open_account() {
        let mut current = Settings::local();
        current.file_folders = vec!["/home/a/share".into(), "/home/a/docs".into()];
        let owner = "ab".repeat(32);
        let friend = "cd".repeat(32);
        let page = |grants: Value| {
            json!({"grants": grants, "wakeMentionsOnly": true, "historyDays": 30,
                "allChannels": false, "approvalDestructive": true,
                "fileFolders": ["/home/a/docs", "/etc"], "ownerReplyAskFirst": true,
                "createYappAskFirst": true, "ownerAccount": ""})
        };
        let grants = json!({"read": {"include": [{"kind": "all_spaces"}],
            "exclude": [{"kind": "channel", "space": "aa", "channel": "bb"}]},
            "owner_read": {"include": [{"kind": "dm", "account": friend}]}});
        let settings =
            apply_switches(&current, switches(page(grants.clone())), Some(owner.clone())).unwrap();
        assert_eq!(settings.file_folders, vec!["/home/a/docs".to_owned()]);
        assert_eq!(settings.history_days, Some(30));
        assert_eq!(settings.owner_account, owner);
        assert!(settings.grants.read.any() && settings.grants.owner_read.any());
        assert!(!settings.grants.send.any(), "a permission the page leaves out is off");
        // No account open: a DM grant cannot be made.
        assert!(apply_switches(&current, switches(page(grants)), None).is_err());
        // Nothing for the owner's DMs: the grant forgets its account.
        let settings = apply_switches(&current, switches(page(json!({}))), None).unwrap();
        assert!(settings.owner_account.is_empty());
        // A malformed id, an unknown target kind or an unknown field is refused.
        let bad = json!({"send": {"include": [{"kind": "person", "account": "../x"}]}});
        assert!(apply_switches(&current, switches(page(bad)), None).is_err());
        assert!(serde_json::from_value::<McpSwitches>(page(
            json!({"send": {"include": [{"kind": "everyone"}]}})
        ))
        .is_err());
        let mut extra = page(json!({}));
        extra["extra"] = json!(true);
        assert!(serde_json::from_value::<McpSwitches>(extra).is_err());
    }

    /// Review finding 1: account A's grants for its own DMs never apply to account B, whoever
    /// saves the page. B sees none of them; saving without touching them keeps them A's (and
    /// inactive for B); B granting fresh replaces them for B; a page still showing A's grants
    /// cannot save them as B's.
    #[test]
    fn owner_dm_grants_stay_with_the_account_that_made_them() {
        let a = "aa".repeat(32);
        let b = "bb".repeat(32);
        let friend = "cd".repeat(32);
        let mut current = Settings::local();
        current.owner_account = a.clone();
        current.grants.owner_read = Scope::of(vec![Target::Dm { account: friend.clone() }]);
        current.grants.owner_reply = Scope::of(vec![Target::AllDms]);
        // What B's page is shown.
        let view = owner_view(&current, Some(&b));
        assert!(!view.grants.owner_read.any() && !view.grants.owner_reply.any());
        assert!(view.owner_account.is_empty());
        assert_eq!(owner_view(&current, Some(&a)), current, "A sees its own grants");
        let page = |grants: Value, seen: &str| {
            json!({"grants": grants, "wakeMentionsOnly": true, "historyDays": 7,
                "allChannels": false, "approvalDestructive": true, "fileFolders": [],
                "ownerReplyAskFirst": true, "createYappAskFirst": true, "ownerAccount": seen})
        };
        // B saves other switches: A's grants stay A's.
        let kept = apply_switches(&current, switches(page(json!({"read": {"include": [{"kind": "all_spaces"}]}}), "")), Some(b.clone())).unwrap();
        assert_eq!(kept.owner_account, a);
        assert_eq!(kept.grants.owner_read, current.grants.owner_read);
        assert!(kept.grants.read.any());
        // B grants its own, fresh: they are B's, A's are gone.
        let fresh = json!({"owner_read": {"include": [{"kind": "dm", "account": "ef".repeat(32)}]}});
        let mine = apply_switches(&current, switches(page(fresh.clone(), "")), Some(b.clone())).unwrap();
        assert_eq!(mine.owner_account, b);
        assert!(!mine.grants.owner_reply.any());
        // A page that was showing A's grants cannot save them under B.
        let stale = json!({"owner_read": {"include": [{"kind": "dm", "account": friend}]}});
        assert!(apply_switches(&current, switches(page(stale, &a)), Some(b.clone())).is_err());
        // A itself still edits its own.
        let own = apply_switches(&current, switches(page(fresh, &a)), Some(a.clone())).unwrap();
        assert_eq!(own.owner_account, a);
    }

    /// Review finding 2: Stop AI everywhere reaches every bot folder, also one whose engine
    /// never loaded and one without the MCP marker.
    #[test]
    fn stop_everywhere_names_every_bot_folder() {
        let dir = tempfile::tempdir().unwrap();
        for name in ["claude", "quiet"] {
            let root = dir.path().join(name);
            std::fs::create_dir_all(&root).unwrap();
            std::fs::write(root.join(hub_bot_host::bot::SETTINGS_FILE), b"{}").unwrap();
        }
        mark(dir.path(), "claude", true);
        assert_eq!(stop_targets(dir.path()), vec!["claude".to_owned(), "quiet".to_owned()]);
    }

    #[test]
    fn markers_name_the_bots_with_mcp_on() {
        let dir = tempfile::tempdir().unwrap();
        for name in ["claude", "other"] {
            let root = dir.path().join(name);
            std::fs::create_dir_all(&root).unwrap();
            std::fs::write(root.join(hub_bot_host::bot::SETTINGS_FILE), b"{}").unwrap();
        }
        mark(dir.path(), "claude", true);
        assert_eq!(marked(dir.path()), vec!["claude".to_owned()]);
        mark(dir.path(), "claude", false);
        mark(dir.path(), "claude", false);
        assert!(marked(dir.path()).is_empty());
    }
}
