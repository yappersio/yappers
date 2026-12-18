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
    access::{Grants, OwnerPolicy, Settings},
    engine::McpEngine,
    owner_dms::OwnerDms,
    scope::{Perm, Scope, Target},
    server::{Listener, ListenerStatus, Lookup},
};
use serde_json::{Value, json};
use std::{
    collections::{HashMap, HashSet},
    net::{Ipv4Addr, SocketAddr},
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex, PoisonError,
        atomic::{AtomicU64, AtomicUsize, Ordering},
    },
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

    fn state_for(&self, owner: &str) -> Result<Arc<DesktopState>, AccountError> {
        let state = self.state()?;
        if !state
            .event_account_id()
            .is_some_and(|account| encode_id(account.as_bytes()) == owner)
        {
            return Err(refused("account_unavailable"));
        }
        Ok(state)
    }

    /// The state, when the DM with `peer` is not a locked chat.
    fn unlocked(&self, owner: &str, peer: &str) -> Result<Arc<DesktopState>, AccountError> {
        let state = self.state_for(owner)?;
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

    fn friends(&self, owner: String) -> BoxFuture<'_, Result<Value, AccountError>> {
        Box::pin(async move {
            let state = self.state_for(&owner)?;
            accepted_friends(&state)
        })
    }

    fn messages(
        &self,
        owner: String,
        peer: String,
        limit: usize,
    ) -> BoxFuture<'_, Result<Value, AccountError>> {
        Box::pin(async move {
            let state = self.unlocked(&owner, &peer)?;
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
        owner: String,
        peer: String,
        text: String,
        bot: String,
        bot_name: String,
    ) -> BoxFuture<'_, Result<Value, AccountError>> {
        Box::pin(async move {
            let state = self.unlocked(&owner, &peer)?;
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
    fn my_yapps(&self, owner: String) -> BoxFuture<'_, Result<Value, AccountError>> {
        Box::pin(async move {
            let state = self.state_for(&owner)?;
            Ok(json!({ "yapps": crate::my_yapps::library(&state).1 }))
        })
    }

    #[cfg(feature = "gui")]
    fn my_yapp_bundle(
        &self,
        owner: String,
        id: String,
    ) -> BoxFuture<'_, Result<(String, Vec<u8>), AccountError>> {
        Box::pin(async move {
            let state = self.state_for(&owner)?;
            crate::my_yapps::named_bundle(&state, &id).ok_or_else(|| refused("not_found"))
        })
    }

    #[cfg(feature = "gui")]
    fn save_yapp(
        &self,
        owner: String,
        file_name: String,
        bytes: Vec<u8>,
    ) -> BoxFuture<'_, Result<Value, AccountError>> {
        Box::pin(async move {
            let state = self.state_for(&owner)?;
            let kept = crate::my_yapps::keep_made(&state, &file_name, &bytes)
                .map_err(|error| refused(error.code()))?;
            Ok(json!({ "id": kept.id, "name": kept.name }))
        })
    }
}

type Engines = Arc<Mutex<HashMap<String, Arc<McpEngine>>>>;

/// Prevent new enables during overlapping Stops, including on cancellation.
#[cfg(feature = "gui")]
pub(crate) struct StopGuard<'a>(&'a AtomicUsize);

#[cfg(feature = "gui")]
impl Drop for StopGuard<'_> {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The local bots' MCP engines and their one loopback listener.
pub struct LocalMcp {
    engines: Engines,
    listener: Listener,
    owner_dms: Arc<DesktopOwnerDms>,
    generation: AtomicU64,
    stopping: Arc<AtomicUsize>,
    #[cfg(feature = "gui")]
    pub(crate) management: tokio::sync::Mutex<()>,
    following: tokio::sync::Mutex<()>,
}

impl LocalMcp {
    #[cfg(all(test, feature = "gui"))]
    pub(crate) fn register_test_engine(&self, name: &str, engine: Arc<McpEngine>) {
        engine.attach_owner_dms(self.owner_dms.clone());
        lock(&self.engines).insert(name.to_owned(), engine);
    }

    #[must_use]
    pub fn new(current: CurrentState) -> Self {
        Self {
            engines: Arc::default(),
            listener: Listener::default(),
            owner_dms: Arc::new(DesktopOwnerDms::new(current)),
            generation: AtomicU64::new(0),
            stopping: Arc::default(),
            #[cfg(feature = "gui")]
            management: tokio::sync::Mutex::new(()),
            following: tokio::sync::Mutex::new(()),
        }
    }

    /// The engine of the open local bot `name` (made on first use, reaching the app's own
    /// account through [`DesktopOwnerDms`]); a reopened bot gets a new one.
    pub fn engine(
        &self,
        dir: &Path,
        name: &str,
        bot: &Arc<hub_bot_host::bot::Bot>,
    ) -> Arc<McpEngine> {
        if let Some(engine) = lock(&self.engines).get(name)
            && Arc::ptr_eq(engine.host(), bot.host())
        {
            return Arc::clone(engine);
        }
        let engine = McpEngine::for_bot(bot);
        engine.attach_owner_dms(self.owner_dms.clone());
        let marked = marker(dir, name).is_file();
        let mut engines = lock(&self.engines);
        if let Some(held) = engines.get(name) {
            if Arc::ptr_eq(held.host(), bot.host()) {
                return held.clone();
            }
            held.block();
        }
        if self.generation.load(Ordering::SeqCst) != 0 || !marked {
            engine.block();
        }
        engines.insert(name.to_owned(), Arc::clone(&engine));
        engine
    }

    /// Forgets the engine of a bot that closed or was deleted.
    pub fn forget(&self, name: &str) {
        if let Some(engine) = lock(&self.engines).remove(name) {
            engine.block();
        }
    }

    pub(crate) fn ticket(&self) -> Option<u64> {
        let generation = self.generation.load(Ordering::SeqCst);
        (self.stopping.load(Ordering::SeqCst) == 0).then_some(generation)
    }

    #[cfg(feature = "gui")]
    pub(crate) fn begin_stop(&self) -> StopGuard<'_> {
        self.stopping.fetch_add(1, Ordering::SeqCst);
        self.generation.fetch_add(1, Ordering::SeqCst);
        StopGuard(&self.stopping)
    }

    #[cfg(feature = "gui")]
    pub(crate) fn block_all(&self) -> HashMap<String, Arc<McpEngine>> {
        let engines = lock(&self.engines).clone();
        for engine in engines.values() {
            engine.block();
        }
        engines
    }

    /// Every engine with MCP on, by bot name.
    #[must_use]
    pub fn enabled(&self) -> Vec<(String, Arc<McpEngine>)> {
        let engines = lock(&self.engines).clone();
        engines
            .into_iter()
            .filter(|(_, engine)| engine.access().enabled())
            .collect()
    }

    /// Binds the listener while a bot has MCP on, on the remembered port when it is free
    /// (else on a new free one, remembered from then on); closes it when none has.
    pub async fn follow(&self, bots_dir: &Path) -> ListenerStatus {
        let _following = self.following.lock().await;
        let wanted = self.ticket().is_some() && !self.enabled().is_empty();
        let saved = read_port(bots_dir);
        let lookup = || -> Lookup {
            let engines = Arc::clone(&self.engines);
            let stopping = Arc::clone(&self.stopping);
            Arc::new(move |name: &str| {
                if stopping.load(Ordering::SeqCst) != 0 {
                    return None;
                }
                lock(&engines).get(name).cloned()
            })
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
    create_yapp_ask_first: bool,
    owner_update: Option<OwnerUpdate>,
}

#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct OwnerUpdate {
    account: String,
    token_created_at_ms: u64,
    policy: OwnerPolicy,
    #[serde(default)]
    replace_unreadable: bool,
}

/// Whether every id a scope names is a plain lowercase hex id.
fn plain_ids(scope: &Scope) -> bool {
    let hex =
        |id: &str| !id.is_empty() && id.len() <= 128 && id.bytes().all(|b| b.is_ascii_hexdigit());
    scope
        .include
        .iter()
        .chain(&scope.exclude)
        .all(|target| match target {
            Target::AllDms | Target::AllSpaces | Target::Owner => true,
            Target::Dm { account } | Target::Person { account } => hex(account),
            Target::Space { space } => hex(space),
            Target::Channel { space, channel } => hex(space) && hex(channel),
            Target::Role { space, role } => hex(space) && hex(role),
        })
}

/// Each settings write changes bot settings or grants the active account's personal access.
pub fn save_switches(
    access: &hub_bot_host::mcp::access::Access,
    switches: McpSwitches,
    owner: Option<&str>,
) -> Result<(), (&'static str, &'static str)> {
    let invalid_days = |days: Option<u32>| days.is_some_and(|days| days == 0 || days > 36_500);
    if let Some(update) = switches.owner_update {
        if Some(update.account.as_str()) != owner {
            return Err(("invalid", "another account is open now"));
        }
        if invalid_days(update.policy.history_days)
            || !plain_ids(&update.policy.read)
            || !plain_ids(&update.policy.reply)
        {
            return Err(("invalid", "invalid personal access settings"));
        }
        let saved = if update.replace_unreadable {
            access.replace_unreadable_owner_policy(
                &update.account,
                update.token_created_at_ms,
                update.policy,
            )
        } else {
            access.set_owner_policy(&update.account, update.token_created_at_ms, update.policy)
        };
        return saved.map_err(|_| ("invalid", "personal access settings could not be saved"));
    }
    if invalid_days(switches.history_days) {
        return Err(("invalid", "history is 1-36500 days"));
    }
    if switches.grants.owner_read.any()
        || switches.grants.owner_reply.any()
        || !Perm::ALL
            .iter()
            .all(|perm| plain_ids(switches.grants.get(*perm)))
    {
        return Err(("invalid", "a scope names ids only"));
    }
    let requested: HashSet<_> = switches.file_folders.into_iter().collect();
    access
        .update_settings(|settings: &mut Settings| {
            let mut grants = switches.grants;
            // Keep existing sealed grant data for pre-FXC records. Only the account-specific
            // document can authorize personal access.
            grants.owner_read = std::mem::take(&mut settings.grants.owner_read);
            grants.owner_reply = std::mem::take(&mut settings.grants.owner_reply);
            settings.grants = grants;
            settings.wake_mentions_only = switches.wake_mentions_only;
            settings.history_days = switches.history_days;
            settings.all_channels = switches.all_channels;
            settings.approval_destructive = switches.approval_destructive;
            settings
                .file_folders
                .retain(|folder| requested.contains(folder));
            settings.create_yapp_ask_first = switches.create_yapp_ask_first;
        })
        .map_err(|_| ("internal", "bot access settings could not be saved"))
}

/// Removes a departing account's personal grants, including from unopened bots.
/// No vault unlock, script start, or access to a linked directory is needed.
#[cfg(feature = "gui")]
pub(crate) fn remove_owner_grants(bots_dir: &Path, account: &str) -> std::io::Result<()> {
    fn directory(path: &Path) -> std::io::Result<bool> {
        match path.symlink_metadata() {
            Ok(info) => Ok(crate::account_slots::is_real_directory(&info)),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(false),
            Err(error) => Err(error),
        }
    }
    if !directory(bots_dir)? {
        return Ok(());
    }
    for entry in std::fs::read_dir(bots_dir)? {
        let entry = entry?;
        if !hub_bot_host::protocol::valid_name(&entry.file_name().to_string_lossy())
            || !directory(&entry.path())?
        {
            continue;
        }
        let dir = entry.path().join(hub_bot_host::bot::ACCOUNT_DIR);
        if directory(&dir)? {
            hub_bot_host::mcp::access::remove_owner_grant(&dir, account)?;
        }
    }
    Ok(())
}

#[cfg(any(feature = "gui", test))]
pub(crate) fn has_ai_files(root: &Path) -> std::io::Result<bool> {
    Ok(root.join(MARKER_FILE).try_exists()?
        || root
            .join(hub_bot_host::bot::ACCOUNT_DIR)
            .join(hub_bot_host::mcp::access::DOCUMENT)
            .try_exists()?)
}

/// Discovery is best-effort, but incomplete discovery must never produce a success toast.
#[cfg(any(feature = "gui", test))]
#[derive(Default)]
pub(crate) struct StopInventory {
    pub names: Vec<String>,
    pub incomplete: bool,
}

#[cfg(any(feature = "gui", test))]
pub(crate) fn stop_targets(bots_dir: &Path) -> StopInventory {
    let mut found = StopInventory::default();
    let Ok(entries) = std::fs::read_dir(bots_dir) else {
        found.incomplete = true;
        return found;
    };
    for entry in entries {
        let Ok(entry) = entry else {
            found.incomplete = true;
            continue;
        };
        let name = entry.file_name().to_string_lossy().into_owned();
        if !hub_bot_host::protocol::valid_name(&name) {
            continue;
        }
        match entry.file_type() {
            Ok(kind) if kind.is_dir() => {}
            Ok(kind) if kind.is_file() => continue,
            _ => {
                found.incomplete = true;
                continue;
            }
        }
        match has_ai_files(&entry.path()) {
            Ok(false) => {}
            Ok(true) => found.names.push(name),
            Err(_) => {
                found.incomplete = true;
                found.names.push(name);
            }
        }
    }
    found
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
pub fn mark(bots_dir: &Path, name: &str, on: bool) -> std::io::Result<()> {
    let path = marker(bots_dir, name);
    if on {
        std::fs::write(&path, b"1")
    } else {
        match std::fs::remove_file(&path) {
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
            other => other,
        }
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

    fn page(grants: Value) -> Value {
        json!({"grants": grants, "wakeMentionsOnly": true, "historyDays": null,
            "allChannels": false, "approvalDestructive": true,
            "fileFolders": ["/home/a/docs", "/etc"], "createYappAskFirst": false})
    }

    #[test]
    fn fxc_foreign_settings_cannot_change_the_owner_reply_rule() {
        use hub_bot_host::mcp::access::Access;
        let dir = tempfile::tempdir().unwrap();
        let access = Access::open(dir.path());
        let a = "ab".repeat(32);
        let b = "cd".repeat(32);
        let token = access.enable(1).unwrap();
        let credential = access.authenticate(&token, 2).unwrap();
        let policy = OwnerPolicy {
            reply: Scope::of(vec![Target::AllDms]),
            ..OwnerPolicy::default()
        };
        let mut personal = page(json!({}));
        personal["ownerUpdate"] = json!({"account": a, "tokenCreatedAtMs": 1, "policy": policy});
        save_switches(&access, switches(personal.clone()), Some(&a)).unwrap();

        save_switches(&access, switches(page(json!({}))), Some(&b)).unwrap();
        assert_eq!(access.settings().history_days, None);
        assert_eq!(
            access.local_status(Some(&b)).unwrap().1,
            Some(OwnerPolicy::default())
        );
        personal["ownerUpdate"]["policy"]["replyAskFirst"] = json!(false);
        personal["ownerUpdate"]["policy"]["historyDays"] = Value::Null;
        assert!(save_switches(&access, switches(personal.clone()), Some(&b)).is_err());
        assert!(save_switches(&access, switches(personal.clone()), None).is_err());
        assert_eq!(access.owner_policy(&a, &credential), Some(policy.clone()));

        personal["ownerUpdate"]["account"] = json!(b);
        save_switches(&access, switches(personal.clone()), Some(&b)).unwrap();
        assert_eq!(access.owner_policy(&a, &credential), Some(policy));
        assert!(
            !access
                .local_status(Some(&b))
                .unwrap()
                .1
                .unwrap()
                .reply_ask_first
        );
        assert_eq!(
            access
                .local_status(Some(&b))
                .unwrap()
                .1
                .unwrap()
                .history_days,
            None
        );

        access.rotate(1).unwrap();
        assert!(save_switches(&access, switches(personal), Some(&b)).is_err());
    }

    #[test]
    fn fxc_owner_can_exclude_the_501st_dm_and_retain_folders_in_order() {
        use hub_bot_host::mcp::access::Access;
        let dir = tempfile::tempdir().unwrap();
        let access = Access::open(dir.path());
        let owner = "ab".repeat(32);
        let token = access.enable(1).unwrap();
        for n in [512, 1024] {
            let folders: Vec<_> = (0..n).map(|i| format!("/test/{i}")).collect();
            access
                .update_settings(|s| s.file_folders = folders.clone())
                .unwrap();
            let mut update = page(json!({}));
            update["fileFolders"] = json!(folders.iter().rev().step_by(2).collect::<Vec<_>>());
            save_switches(&access, switches(update.clone()), None).unwrap();
            assert_eq!(
                access.settings().file_folders,
                folders.into_iter().skip(1).step_by(2).collect::<Vec<_>>()
            );
            let mut policy = OwnerPolicy {
                read: Scope::of(vec![Target::AllDms]),
                ..OwnerPolicy::default()
            };
            policy.read.exclude = (0..n)
                .map(|i| Target::Dm {
                    account: format!("{i:064x}"),
                })
                .collect();
            update["ownerUpdate"] = json!({"account":owner,"tokenCreatedAtMs":1,"policy":policy});
            save_switches(&access, switches(update), Some(&owner)).unwrap();
            let saved = Access::open(dir.path())
                .owner_policy(&owner, &access.authenticate(&token, 2).unwrap())
                .unwrap();
            assert_eq!(saved.read.exclude[500], policy.read.exclude[500]);
            assert_eq!(saved, policy);
        }
    }

    #[test]
    fn the_page_only_removes_folders_and_accepts_typed_scopes() {
        use hub_bot_host::mcp::access::Access;
        let dir = tempfile::tempdir().unwrap();
        let access = Access::open(dir.path());
        access
            .update_settings(|settings| {
                settings.file_folders = vec!["/home/a/share".into(), "/home/a/docs".into()];
            })
            .unwrap();
        let grants = json!({"read": {"include": [{"kind": "all_spaces"}],
            "exclude": [{"kind": "channel", "space": "aa", "channel": "bb"}]}});
        save_switches(&access, switches(page(grants)), None).unwrap();
        let settings = access.settings();
        assert_eq!(settings.file_folders, vec!["/home/a/docs".to_owned()]);
        assert!(settings.grants.read.any());
        assert!(!settings.grants.send.any());

        let detached_grant = json!({"owner_read": {"include": [{"kind": "all_dms"}]}});
        assert!(save_switches(&access, switches(page(detached_grant)), None).is_err());
        let bad = json!({"send": {"include": [{"kind": "person", "account": "../x"}]}});
        assert!(save_switches(&access, switches(page(bad)), None).is_err());
        assert!(
            serde_json::from_value::<McpSwitches>(page(
                json!({"send": {"include": [{"kind": "everyone"}]}})
            ))
            .is_err()
        );
        let mut extra = page(json!({}));
        extra["extra"] = json!(true);
        assert!(serde_json::from_value::<McpSwitches>(extra).is_err());
    }

    /// A marker or access record is enough. Ordinary bot settings alone are not.
    #[test]
    fn stop_targets_only_folders_with_ai_state() {
        let dir = tempfile::tempdir().unwrap();
        for name in ["claude", "quiet", "never"] {
            let root = dir.path().join(name);
            std::fs::create_dir_all(&root).unwrap();
            std::fs::write(root.join(hub_bot_host::bot::SETTINGS_FILE), b"{}").unwrap();
        }
        mark(dir.path(), "claude", true).unwrap();
        let quiet = dir
            .path()
            .join("quiet")
            .join(hub_bot_host::bot::ACCOUNT_DIR);
        std::fs::create_dir_all(&quiet).unwrap();
        std::fs::write(quiet.join(hub_bot_host::mcp::access::DOCUMENT), b"TEST").unwrap();
        let inventory = stop_targets(dir.path());
        assert!(!inventory.incomplete);
        assert_eq!(
            inventory.names.into_iter().collect::<HashSet<_>>(),
            HashSet::from(["claude".to_owned(), "quiet".to_owned()])
        );
    }

    #[test]
    fn markers_name_the_bots_with_mcp_on() {
        let dir = tempfile::tempdir().unwrap();
        for name in ["claude", "other"] {
            let root = dir.path().join(name);
            std::fs::create_dir_all(&root).unwrap();
            std::fs::write(root.join(hub_bot_host::bot::SETTINGS_FILE), b"{}").unwrap();
        }
        mark(dir.path(), "claude", true).unwrap();
        assert_eq!(marked(dir.path()), vec!["claude".to_owned()]);
        mark(dir.path(), "claude", false).unwrap();
        mark(dir.path(), "claude", false).unwrap();
        assert!(marked(dir.path()).is_empty());
    }
}
