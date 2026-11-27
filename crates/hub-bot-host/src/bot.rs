//! One bot: its account, its host, its settings and the control commands that change them.
//!
//! A bot lives in its own folder, `<bots>/<name>/`:
//!
//! - `account/`: the bot account's store, sealed under the data-at-rest key, with its sealed
//!   key-value store (`bot-kv`) and log ring (`bot-log-*`);
//! - `package/`: the installed package, when the script came from one;
//! - `bot.json`: its settings (script, running or not, mirror file modes, owners); no secret.
//!
//! The SDKs sit at `<bots>/sdk-js` and `<bots>/sdk-py`, shared by every bot. Each bot runs its
//! own account runtime and script in the one process; what a bot costs is its account's
//! runtime and its script, never the other bots' (docs/bots.md lists the numbers).
use crate::account::BoxFuture;
use crate::account::{AccountCall, AccountError, BotAccount, MirrorFiles};
use crate::control::{BotController, ControlCommand, ControlError, MAX_LOG_LINES};
use crate::files::{private_directory, private_write};
use crate::host::BotHost;
use crate::package::{self, Source};
use crate::script::{self, ScriptConfig, ScriptSource};
use crate::supervisor::Limits;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    sync::{Arc, Mutex, PoisonError},
    time::{Duration, Instant},
};

pub const SETTINGS_FILE: &str = "bot.json";
pub const ACCOUNT_DIR: &str = "account";
pub const PACKAGE_DIR: &str = "package";
/// A fetched package waits in `<root>/.staging-<n>/`, one folder per fetch.
const STAGING_PREFIX: &str = ".staging-";
/// How long a fetched package waits for its `script_confirm`.
pub const CONFIRM_WITHIN: Duration = Duration::from_secs(10 * 60);
/// Owners one bot may have.
pub const MAX_OWNERS: usize = 8;
/// Pairing requests waiting for the operator's approval, at most.
pub const MAX_PENDING_OWNERS: usize = 8;
const MAX_SETTINGS_BYTES: u64 = 1024 * 1024;

/// An owner of the bot: the account its grant names, and when it was granted.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Owner {
    pub account: String,
    pub granted_at_ms: u64,
    /// The sequence number of the last control command taken from each of the owner's devices
    /// (hex device id): every device counts on its own. A new grant starts them over.
    #[serde(default)]
    pub last_seq: BTreeMap<String, u64>,
}

impl Owner {
    #[must_use]
    pub fn new(account: impl Into<String>, granted_at_ms: u64) -> Self {
        Self {
            account: account.into(),
            granted_at_ms,
            last_seq: BTreeMap::new(),
        }
    }
}

/// An account that proved a pairing code and waits for the operator's `bot owner approve`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PendingOwner {
    pub account: String,
    /// The words the owner's app shows for this pairing (code and redeemer).
    pub words: String,
    pub requested_at_ms: u64,
}

/// A friend request accepted while a pairing code was open, removed again unless its account
/// proves the code. Kept in the settings so a restart still removes it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PairingAccept {
    pub account: String,
    pub at_ms: u64,
}

/// `bot.json`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Settings {
    #[serde(default)]
    pub script: Option<ScriptConfig>,
    /// Whether the script should run (start/stop).
    #[serde(default)]
    pub running: bool,
    #[serde(default)]
    pub mirrors: BTreeMap<String, MirrorFiles>,
    #[serde(default)]
    pub owners: Vec<Owner>,
    /// Whether owners may install code (`script_set_from`) on this server bot: the operator's
    /// choice (`bot owner allow-install`), off by default. A local bot never allows it.
    #[serde(default)]
    pub allow_owner_install: bool,
    #[serde(default)]
    pub pending_owners: Vec<PendingOwner>,
    #[serde(default)]
    pub pairing_accepts: Vec<PairingAccept>,
}

impl Settings {
    pub fn load(root: &Path) -> Result<Self, String> {
        let path = root.join(SETTINGS_FILE);
        match std::fs::metadata(&path) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Self::default()),
            Err(e) => Err(format!("{}: {e}", path.display())),
            Ok(meta) if meta.len() > MAX_SETTINGS_BYTES => {
                Err(format!("{} is too large", path.display()))
            }
            Ok(_) => {
                let bytes = std::fs::read(&path).map_err(|e| format!("{}: {e}", path.display()))?;
                serde_json::from_slice(&bytes).map_err(|e| format!("{}: {e}", path.display()))
            }
        }
    }

    pub fn save(&self, root: &Path) -> Result<(), String> {
        let mut bytes = serde_json::to_vec_pretty(self).map_err(|e| e.to_string())?;
        bytes.push(b'\n');
        private_write(&root.join(SETTINGS_FILE), &bytes)
    }
}

/// A package fetched by `script_set_from`, waiting for its confirm. It owns its staging
/// folder: dropping it removes that folder and no other.
struct Pending {
    staging: PathBuf,
    origin: Origin,
    manifest: package::Manifest,
    from: String,
    pin: String,
    hash: String,
    fetched_at: Instant,
}

impl Drop for Pending {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.staging);
    }
}

/// A staging folder no other fetch uses.
fn new_staging(root: &Path) -> PathBuf {
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    root.join(format!("{STAGING_PREFIX}{nanos:x}-{n}"))
}

fn forbidden(message: &str) -> ControlError {
    ControlError::new("forbidden", message)
}
/// The hash a `script_confirm` names: the manifest exactly as shown, its source and its pin.
pub fn manifest_hash(manifest: &package::Manifest, from: &str, pin: &str) -> String {
    let mut hasher = Sha256::new();
    hasher.update(b"yappers-bot-script-confirm-v1\n");
    hasher.update(serde_json::to_vec(manifest).unwrap_or_default());
    hasher.update(b"\n");
    hasher.update(from.as_bytes());
    hasher.update(b"\n");
    hasher.update(pin.as_bytes());
    data_encoding::HEXLOWER.encode(&hasher.finalize())
}

/// Who asks: the bot's own operator (the CLI, the desktop app that hosts a local bot) or a
/// paired owner over the control channel.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Origin {
    Local,
    Owner(String),
}

/// One running bot.
pub struct Bot {
    name: String,
    root: PathBuf,
    bots_dir: PathBuf,
    host: Arc<BotHost>,
    settings: Mutex<Settings>,
    /// A local bot (in the desktop app): it never takes code from an owner.
    local: bool,
    pending: Mutex<Option<Pending>>,
    events: Mutex<Option<tokio::task::JoinHandle<()>>>,
}

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

fn account_error(error: AccountError) -> ControlError {
    ControlError::new(error.code.clone(), error.code)
}

/// The bytes under `path`, without following links.
pub fn tree_bytes(path: &Path) -> u64 {
    let mut pending = vec![path.to_path_buf()];
    let mut bytes = 0_u64;
    while let Some(dir) = pending.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let Ok(meta) = entry.path().symlink_metadata() else {
                continue;
            };
            if meta.is_dir() {
                pending.push(entry.path());
            } else if meta.is_file() {
                bytes = bytes.saturating_add(meta.len());
            }
        }
    }
    bytes
}

impl Bot {
    /// Opens the bot in `root` (under `bots_dir`) over its opened `account`, applies its mirror
    /// file modes, follows its events, and starts its script when it should run. `local` is a
    /// bot in the desktop app, which never takes code from an owner.
    pub fn open(
        name: &str,
        root: &Path,
        bots_dir: &Path,
        account: Arc<dyn BotAccount>,
        limits: Limits,
        local: bool,
    ) -> Result<Arc<Self>, String> {
        let settings = Settings::load(root)?;
        crate::files::traversable_directory(root)?;
        account.set_mirror_file_modes(&settings.mirrors);
        let host = BotHost::new(name, account, limits);
        let bot = Arc::new(Self {
            name: name.to_owned(),
            root: root.to_path_buf(),
            bots_dir: bots_dir.to_path_buf(),
            host: Arc::clone(&host),
            settings: Mutex::new(settings),
            local,
            pending: Mutex::new(None),
            events: Mutex::new(None),
        });
        *lock(&bot.events) = Some(tokio::spawn(Arc::clone(&host).run_events()));
        bot.apply_running();
        Ok(bot)
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    pub fn host(&self) -> &Arc<BotHost> {
        &self.host
    }

    /// The bot's folder.
    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn settings(&self) -> Settings {
        lock(&self.settings).clone()
    }

    /// Whether this is a local bot in the desktop app.
    pub fn is_local(&self) -> bool {
        self.local
    }

    /// The operator lets owners install code on this server bot, or stops it. A local bot
    /// refuses: only its own user installs code, in the app.
    pub fn set_allow_owner_install(&self, on: bool) -> Result<(), ControlError> {
        if on && self.local {
            return Err(forbidden(
                "a local bot takes code only from its own user, in the app",
            ));
        }
        self.update(|s| s.allow_owner_install = on)
    }

    fn update(&self, change: impl FnOnce(&mut Settings)) -> Result<(), ControlError> {
        let mut settings = lock(&self.settings);
        let mut next = settings.clone();
        change(&mut next);
        next.save(&self.root)
            .map_err(|e| ControlError::new("internal", e))?;
        *settings = next;
        Ok(())
    }

    /// Starts or stops the script to match the settings.
    fn apply_running(&self) {
        let settings = lock(&self.settings).clone();
        match (&settings.script, settings.running) {
            (Some(script), true) => {
                if let Err(error) = script::write_sdks(&self.bots_dir) {
                    tracing::warn!(bot = %self.name, %error, "the bot SDKs could not be written");
                }
                self.host.start(script.spec(&self.name));
            }
            _ => self.host.stop(),
        }
    }

    /// Stops the script and the event follower, and seals the kv store and log.
    pub fn shutdown(&self) {
        self.host.stop();
        if let Some(events) = lock(&self.events).take() {
            events.abort();
        }
    }

    /// Sets a script file the operator manages (the CLI or the desktop app; never remote).
    pub fn set_script_file(&self, path: &Path) -> Result<(), ControlError> {
        let config = script::for_script_file(path).map_err(ControlError::invalid)?;
        self.update(|s| {
            s.script = Some(config);
            s.running = true;
        })?;
        let _ = std::fs::remove_dir_all(self.root.join(PACKAGE_DIR));
        self.apply_running();
        Ok(())
    }

    /// Storage use: the account's history and files, the kv store and the log.
    pub fn storage(&self) -> Value {
        let account = self.root.join(ACCOUNT_DIR);
        let files = tree_bytes(&account.join("content-blobs"));
        let kv = self.host.kv().bytes();
        let logs = self.host.logs().bytes();
        let total = tree_bytes(&account);
        json!({
            "historyBytes": total.saturating_sub(files).saturating_sub(kv).saturating_sub(logs),
            "filesBytes": files,
            "kvBytes": kv,
            "logBytes": logs,
            "packageBytes": tree_bytes(&self.root.join(PACKAGE_DIR)),
        })
    }

    async fn status(&self) -> Result<Value, ControlError> {
        let account = self
            .host
            .account()
            .call(AccountCall::Status)
            .await
            .map_err(account_error)?;
        let settings = self.settings();
        let script = settings.script.as_ref().map(|script| match &script.source {
            ScriptSource::Script { path } => json!({"kind": "script", "path": path}),
            ScriptSource::Package { from, pin } => {
                json!({"kind": "package", "from": from, "pin": pin})
            }
        });
        Ok(json!({
            "name": self.name,
            "account": account["account"],
            "spaces": account["spaces"],
            "mirrors": account["mirrors"],
            "fileModes": settings.mirrors,
            "network": account["network"],
            "script": script,
            "shouldRun": settings.running,
            "host": self.host.counters(),
            "storage": self.storage(),
            "owners": settings.owners,
        }))
    }

    /// Adds `owner` (pairing): at most [`MAX_OWNERS`]. A new grant to a current owner starts
    /// its sequence numbers over, as its app does after forgetting the bot.
    pub fn add_owner(&self, owner: Owner) -> Result<(), ControlError> {
        let mut refused = None;
        self.update(|s| {
            s.pending_owners.retain(|p| p.account != owner.account);
            if let Some(held) = s.owners.iter_mut().find(|o| o.account == owner.account) {
                held.granted_at_ms = owner.granted_at_ms;
                held.last_seq.clear();
                return;
            }
            if s.owners.len() >= MAX_OWNERS {
                refused = Some(ControlError::new(
                    "owners_full",
                    "a bot has at most 8 owners",
                ));
                return;
            }
            s.owners.push(owner);
        })?;
        refused.map_or(Ok(()), Err)
    }

    /// Whether `account` is a current owner.
    pub fn is_owner(&self, account: &str) -> bool {
        lock(&self.settings)
            .owners
            .iter()
            .any(|o| o.account == account)
    }

    /// The last control sequence number taken from `owner`'s `device`; `None` for no owner.
    pub fn owner_seq(&self, owner: &str, device: &str) -> Option<u64> {
        lock(&self.settings)
            .owners
            .iter()
            .find(|o| o.account == owner)
            .map(|o| o.last_seq.get(device).copied().unwrap_or(0))
    }

    /// Records `seq` as the last taken from `owner`'s `device`, durably, before the command
    /// runs: a replay after a restart is still refused. An owner removed meanwhile is refused
    /// (`not_owner`), so its command does not run.
    pub fn take_owner_seq(&self, owner: &str, device: &str, seq: u64) -> Result<(), ControlError> {
        let mut found = false;
        self.update(|s| {
            if let Some(entry) = s.owners.iter_mut().find(|o| o.account == owner) {
                found = true;
                let last = entry.last_seq.entry(device.to_owned()).or_insert(0);
                *last = (*last).max(seq);
            }
        })?;
        if found {
            Ok(())
        } else {
            Err(ControlError::new(
                "not_owner",
                "no longer an owner of this bot",
            ))
        }
    }

    /// Records a pairing request waiting for `bot owner approve`: the newest per account, at
    /// most [`MAX_PENDING_OWNERS`] (the oldest gives way).
    pub fn add_pending_owner(&self, pending: PendingOwner) -> Result<(), ControlError> {
        self.update(|s| {
            s.pending_owners.retain(|p| p.account != pending.account);
            if s.pending_owners.len() >= MAX_PENDING_OWNERS {
                s.pending_owners.remove(0);
            }
            s.pending_owners.push(pending);
        })
    }

    /// The operator's approval of a pending pairing: makes it an owner. `not_found` when
    /// `account` has no pairing waiting.
    pub fn approve_owner(&self, account: &str, granted_at_ms: u64) -> Result<(), ControlError> {
        if !lock(&self.settings)
            .pending_owners
            .iter()
            .any(|p| p.account == account)
        {
            return Err(ControlError::new(
                "not_found",
                "no pairing from that account waits for approval",
            ));
        }
        self.add_owner(Owner::new(account, granted_at_ms))
    }

    /// Records friend requests accepted while a pairing code was open.
    pub fn note_pairing_accept(&self, account: &str, at_ms: u64) -> Result<(), ControlError> {
        self.update(|s| {
            if !s.pairing_accepts.iter().any(|a| a.account == account) {
                s.pairing_accepts.push(PairingAccept {
                    account: account.to_owned(),
                    at_ms,
                });
            }
        })
    }

    /// Takes the pairing accepts older than `older_than_ms` ago (the caller removes the ones
    /// that never became owners or pending owners).
    pub fn take_stale_pairing_accepts(&self, cutoff_ms: u64) -> Result<Vec<String>, ControlError> {
        let mut stale = Vec::new();
        self.update(|s| {
            s.pairing_accepts.retain(|a| {
                let keep = a.at_ms > cutoff_ms;
                if !keep {
                    stale.push(a.account.clone());
                }
                keep
            });
        })?;
        Ok(stale)
    }

    /// Whether `account` waits for approval.
    pub fn is_pending_owner(&self, account: &str) -> bool {
        lock(&self.settings)
            .pending_owners
            .iter()
            .any(|p| p.account == account)
    }

    /// Whether `origin` may install code on this bot: the local operator always; an owner only
    /// on a server bot whose operator allowed it, and only from GitHub or an https zip.
    fn may_install(&self, origin: &Origin, source: Option<&str>) -> Result<(), ControlError> {
        let Origin::Owner(_) = origin else {
            return Ok(());
        };
        if self.local {
            return Err(forbidden(
                "a local bot takes code only from its own user, in the app",
            ));
        }
        // Checked before the source is parsed: an owner's source never touches this
        // machine's files or network shares.
        if let Some(source) = source
            && !(source.starts_with("github:") || source.starts_with("https://"))
        {
            return Err(forbidden(
                "an owner installs from GitHub or an https zip, never the bot machine's files",
            ));
        }
        if !lock(&self.settings).allow_owner_install {
            return Err(forbidden(
                "the operator has not allowed owners to install code on this bot",
            ));
        }
        Ok(())
    }

    async fn script_set_from(&self, source: &str, origin: &Origin) -> Result<Value, ControlError> {
        self.may_install(origin, Some(source))?;
        let parsed = Source::parse(source).map_err(ControlError::invalid)?;
        if matches!(origin, Origin::Owner(_))
            && matches!(parsed, Source::LocalDir(_) | Source::LocalZip(_))
        {
            return Err(forbidden(
                "an owner installs from GitHub or an https zip, never the bot machine's files",
            ));
        }
        let staging = new_staging(&self.root);
        let fetched = match package::fetch(&parsed, &staging).await {
            Ok(fetched) => fetched,
            Err(error) => {
                let _ = std::fs::remove_dir_all(&staging);
                return Err(ControlError::new("fetch_failed", error));
            }
        };
        let hash = manifest_hash(&fetched.manifest, source, &fetched.pin);
        let previous = self.installed_manifest();
        let mut summary = package::summary(&fetched.manifest, source, &fetched.pin);
        let warning = fetched.commit_from_any_fork.then(|| {
            format!(
                "commit {} (may be from a fork): GitHub serves any fork's commit by its sha",
                fetched.pin
            )
        });
        if let Some(warning) = &warning {
            summary = format!("{warning}\n{summary}");
        }
        let answer = json!({
            "manifest": fetched.manifest,
            "source": source,
            "pin": fetched.pin,
            "hash": hash,
            "warning": warning,
            "summary": summary,
            "changes": previous.as_ref().map(|old| package::diff(old, &fetched.manifest)),
        });
        // A fetch waiting before this one gives way; dropping it removes its own staging.
        *lock(&self.pending) = Some(Pending {
            staging,
            manifest: fetched.manifest,
            from: source.to_owned(),
            pin: fetched.pin,
            hash,
            fetched_at: Instant::now(),
            origin: origin.clone(),
        });
        Ok(answer)
    }

    /// The manifest of the installed package, if any.
    pub fn installed_manifest(&self) -> Option<package::Manifest> {
        package::read_manifest(&self.root.join(PACKAGE_DIR)).ok()
    }

    fn script_confirm(&self, hash: &str, origin: &Origin) -> Result<Value, ControlError> {
        self.may_install(origin, None)?;
        let pending = lock(&self.pending).take().ok_or_else(|| {
            ControlError::new("not_found", "no fetched script waits for a confirm")
        })?;
        if pending.origin != *origin {
            return Err(forbidden("only who fetched the script confirms it"));
        }
        if pending.fetched_at.elapsed() > CONFIRM_WITHIN {
            return Err(ControlError::new("expired", "fetch the script again"));
        }
        if pending.hash != hash {
            return Err(ControlError::new(
                "hash_mismatch",
                "the confirm names another manifest",
            ));
        }
        let target = self.root.join(PACKAGE_DIR);
        package::install(&pending.staging, &target)
            .map_err(|e| ControlError::new("internal", e))?;
        let config = script::for_package(&target, &pending.manifest, &pending.from, &pending.pin);
        self.update(|s| {
            s.script = Some(config);
            s.running = true;
        })?;
        self.apply_running();
        Ok(json!({"installed": pending.manifest.name, "pin": pending.pin}))
    }

    /// Runs one control command from `origin`. A remote owner's command must already have
    /// passed the owner and freshness checks (`crate::owner`).
    pub async fn execute(
        &self,
        command: ControlCommand,
        origin: &Origin,
    ) -> Result<Value, ControlError> {
        let account = self.host.account();
        let call = |call| async move { account.call(call).await.map_err(account_error) };
        match command {
            ControlCommand::Status => self.status().await,
            ControlCommand::LogsTail { lines } => Ok(json!({
                "lines": self.host.logs().tail(usize::from(lines.min(MAX_LOG_LINES)))
            })),
            ControlCommand::Start => {
                if lock(&self.settings).script.is_none() {
                    return Err(ControlError::new("no_script", "set a script first"));
                }
                self.update(|s| s.running = true)?;
                self.apply_running();
                Ok(json!({}))
            }
            ControlCommand::Stop => {
                self.update(|s| s.running = false)?;
                self.apply_running();
                Ok(json!({}))
            }
            ControlCommand::Restart => {
                self.host.stop();
                self.apply_running();
                Ok(json!({}))
            }
            ControlCommand::SetProfile {
                name,
                about,
                avatar_png,
            } => {
                let avatar_png = avatar_png
                    .map(|b64| {
                        data_encoding::BASE64
                            .decode(b64.as_bytes())
                            .map_err(|_| ControlError::invalid("the avatar is not base64"))
                    })
                    .transpose()?;
                call(AccountCall::SetProfile {
                    name,
                    about,
                    avatar_png,
                })
                .await
            }
            ControlCommand::JoinSpace { invite } => call(AccountCall::Join { link: invite }).await,
            ControlCommand::LeaveSpace { space } => {
                call(AccountCall::Leave {
                    space: space.clone(),
                })
                .await?;
                self.update(|s| {
                    s.mirrors.remove(&space);
                })?;
                account.set_mirror_file_modes(&lock(&self.settings).mirrors);
                Ok(json!({}))
            }
            ControlCommand::FriendAdd { code } => call(AccountCall::FriendAdd { code }).await,
            ControlCommand::FriendRemove { account: friend } => {
                call(AccountCall::FriendRemove { account: friend }).await
            }
            ControlCommand::FriendList => call(AccountCall::FriendList).await,
            ControlCommand::OwnerList => {
                let settings = lock(&self.settings);
                Ok(json!({
                    "owners": settings.owners,
                    "pending": settings.pending_owners,
                    "allowInstall": settings.allow_owner_install,
                }))
            }
            ControlCommand::OwnerRemove { account: owner } => {
                let mut found = false;
                self.update(|s| {
                    let before = s.owners.len();
                    s.owners.retain(|o| o.account != owner);
                    found = s.owners.len() != before;
                })?;
                if !found {
                    return Err(ControlError::new("not_found", "no such owner"));
                }
                Ok(json!({}))
            }
            ControlCommand::ScriptSetFrom { source } => self.script_set_from(&source, origin).await,
            ControlCommand::ScriptConfirm { hash } => self.script_confirm(&hash, origin),
            ControlCommand::ScriptRemove => {
                self.update(|s| {
                    s.script = None;
                    s.running = false;
                })?;
                self.apply_running();
                let _ = std::fs::remove_dir_all(self.root.join(PACKAGE_DIR));
                Ok(json!({}))
            }
            ControlCommand::MirrorSet {
                space,
                on,
                files,
                limit,
            } => {
                let files = files
                    .as_deref()
                    .map(MirrorFiles::parse)
                    .transpose()
                    .map_err(ControlError::invalid)?;
                let limit = limit
                    .as_deref()
                    .map(parse_limit)
                    .transpose()
                    .map_err(ControlError::invalid)?;
                call(AccountCall::SetMirror {
                    space: space.clone(),
                    enabled: on,
                    limit_bytes: limit,
                })
                .await?;
                self.update(|s| {
                    if on {
                        let entry = s.mirrors.entry(space.clone()).or_insert(MirrorFiles::All);
                        if let Some(files) = files {
                            *entry = files;
                        }
                    } else {
                        s.mirrors.remove(&space);
                    }
                })?;
                account.set_mirror_file_modes(&lock(&self.settings).mirrors);
                Ok(json!({}))
            }
        }
    }
}

/// `--limit`: bytes, with an optional K/M/G/T suffix (powers of 1024), or `unlimited`; at
/// least 1G.
pub fn parse_limit(text: &str) -> Result<Option<u64>, String> {
    if text.eq_ignore_ascii_case("unlimited") {
        return Ok(None);
    }
    let upper = text.trim().to_ascii_uppercase();
    let trimmed = upper.trim_end_matches('B');
    let (digits, unit) = match trimmed.chars().last() {
        Some('K') => (&trimmed[..trimmed.len() - 1], 1_u64 << 10),
        Some('M') => (&trimmed[..trimmed.len() - 1], 1 << 20),
        Some('G') => (&trimmed[..trimmed.len() - 1], 1 << 30),
        Some('T') => (&trimmed[..trimmed.len() - 1], 1 << 40),
        _ => (trimmed, 1),
    };
    digits
        .trim()
        .parse::<u64>()
        .ok()
        .and_then(|n| n.checked_mul(unit))
        .filter(|bytes| *bytes >= 1 << 30)
        .map(Some)
        .ok_or_else(|| format!("the limit must be at least 1G (e.g. 25G) or unlimited, not {text}"))
}

/// A bot managed in-process: the CLI, and the desktop app for its local bots.
pub struct LocalController(pub Arc<Bot>);

impl BotController for LocalController {
    fn control(&self, command: ControlCommand) -> BoxFuture<'_, Result<Value, ControlError>> {
        Box::pin(self.0.execute(command, &Origin::Local))
    }
}

/// Creates a bot's folder layout under `bots_dir`; refuses a name in use.
pub fn create_root(bots_dir: &Path, name: &str) -> Result<PathBuf, String> {
    if !crate::protocol::valid_name(name) {
        return Err("a bot name is 1-32 of [a-z0-9_-]".into());
    }
    private_directory(bots_dir)?;
    let root = bots_dir.join(name);
    if root.exists() {
        return Err(format!("a bot {name} exists"));
    }
    private_directory(&root)?;
    private_directory(&root.join(ACCOUNT_DIR))?;
    Settings::default().save(&root)?;
    // A script running as its own user passes through to its package; the account folder and
    // the settings stay the server user's.
    crate::files::traversable_directory(bots_dir)?;
    crate::files::traversable_directory(&root)?;
    Ok(root)
}

/// The bots under `bots_dir`, by name.
pub fn list_roots(bots_dir: &Path) -> Vec<(String, PathBuf)> {
    let mut bots: Vec<(String, PathBuf)> = std::fs::read_dir(bots_dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|entry| {
            let name = entry.file_name().to_string_lossy().into_owned();
            let path = entry.path();
            (crate::protocol::valid_name(&name) && path.join(SETTINGS_FILE).is_file())
                .then_some((name, path))
        })
        .collect();
    bots.sort();
    bots
}

#[cfg(test)]
pub(crate) mod fake {
    use super::*;

    /// An account that answers every call with `{}` and records them.
    pub struct FakeAccount {
        pub dir: PathBuf,
        pub calls: Mutex<Vec<AccountCall>>,
        pub changes: tokio::sync::broadcast::Sender<hub_app::StateInvalidation>,
        pub packets: tokio::sync::broadcast::Sender<hub_app::bot_owner::BotOwnerPacket>,
    }

    impl FakeAccount {
        pub fn new(dir: &Path) -> Arc<Self> {
            Arc::new(Self {
                dir: dir.to_path_buf(),
                calls: Mutex::new(Vec::new()),
                changes: tokio::sync::broadcast::channel(16).0,
                packets: tokio::sync::broadcast::channel(16).0,
            })
        }
    }

    impl BotAccount for FakeAccount {
        fn account_id(&self) -> Option<String> {
            Some("ab".repeat(32))
        }
        fn subscribe(&self) -> tokio::sync::broadcast::Receiver<hub_app::StateInvalidation> {
            self.changes.subscribe()
        }
        fn set_mirror_file_modes(&self, _modes: &BTreeMap<String, MirrorFiles>) {}
        fn data_dir(&self) -> PathBuf {
            self.dir.clone()
        }
        fn call(&self, call: AccountCall) -> BoxFuture<'_, Result<Value, AccountError>> {
            lock(&self.calls).push(call);
            Box::pin(async { Ok(json!({"account": "ab", "spaces": [], "friends": []})) })
        }
        fn subscribe_owner_packets(
            &self,
        ) -> tokio::sync::broadcast::Receiver<hub_app::bot_owner::BotOwnerPacket> {
            self.packets.subscribe()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn package_folder(root: &Path, permissions: &[&str]) -> PathBuf {
        let dir = root.join("src-pkg");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join(package::MANIFEST),
            json!({"v":1,"name":"echo","runtime":"node","entry":"bot.mjs","permissions":permissions})
                .to_string(),
        )
        .unwrap();
        std::fs::write(dir.join("bot.mjs"), "setInterval(() => {}, 1000)").unwrap();
        dir
    }

    async fn open_bot(root: &Path) -> (Arc<Bot>, Arc<fake::FakeAccount>) {
        let bots = root.join("bots");
        let bot_root = create_root(&bots, "echo").unwrap();
        let account = fake::FakeAccount::new(&bot_root.join(ACCOUNT_DIR));
        let bot = Bot::open(
            "echo",
            &bot_root,
            &bots,
            account.clone(),
            Limits::default(),
            false,
        )
        .unwrap();
        (bot, account)
    }

    #[tokio::test]
    async fn a_script_installs_only_after_a_confirm_naming_its_manifest() {
        let root = tempfile::tempdir().unwrap();
        let (bot, _) = open_bot(root.path()).await;
        let source = package_folder(root.path(), &["send_message"])
            .display()
            .to_string();
        let local = Origin::Local;
        // A confirm with nothing fetched installs nothing.
        assert_eq!(
            bot.execute(ControlCommand::ScriptConfirm { hash: "x".into() }, &local)
                .await
                .unwrap_err()
                .code,
            "not_found"
        );
        let fetched = bot
            .execute(
                ControlCommand::ScriptSetFrom {
                    source: source.clone(),
                },
                &local,
            )
            .await
            .unwrap();
        assert!(bot.settings().script.is_none(), "fetching installs nothing");
        assert!(!bot.root.join(PACKAGE_DIR).exists());
        // A wrong hash is refused and the fetch is spent.
        let wrong = bot
            .execute(
                ControlCommand::ScriptConfirm {
                    hash: "0".repeat(64),
                },
                &local,
            )
            .await
            .unwrap_err();
        assert_eq!(wrong.code, "hash_mismatch");
        let hash = fetched["hash"].as_str().unwrap().to_owned();
        assert_eq!(
            bot.execute(ControlCommand::ScriptConfirm { hash: hash.clone() }, &local)
                .await
                .unwrap_err()
                .code,
            "not_found"
        );
        // Fetch again, confirm with the shown hash: installed and set to run.
        let fetched = bot
            .execute(
                ControlCommand::ScriptSetFrom {
                    source: source.clone(),
                },
                &local,
            )
            .await
            .unwrap();
        assert_eq!(
            fetched["hash"],
            hash.as_str(),
            "the hash is stable for the same package"
        );
        bot.execute(ControlCommand::ScriptConfirm { hash }, &local)
            .await
            .unwrap();
        let settings = bot.settings();
        assert!(settings.running);
        assert!(matches!(
            settings.script.unwrap().source,
            ScriptSource::Package { .. }
        ));
        assert!(bot.root.join(PACKAGE_DIR).join("bot.mjs").is_file());
        bot.shutdown();
    }

    #[tokio::test]
    async fn an_owner_may_not_install_from_the_bot_machines_files() {
        let root = tempfile::tempdir().unwrap();
        let (bot, _) = open_bot(root.path()).await;
        let source = package_folder(root.path(), &[]).display().to_string();
        let owner = Origin::Owner("cd".repeat(32));
        let refused = bot
            .execute(ControlCommand::ScriptSetFrom { source }, &owner)
            .await
            .unwrap_err();
        assert_eq!(refused.code, "forbidden");
        bot.shutdown();
    }

    #[tokio::test]
    async fn owners_are_capped_and_removed_and_start_needs_a_script() {
        let root = tempfile::tempdir().unwrap();
        let (bot, _) = open_bot(root.path()).await;
        for i in 0..MAX_OWNERS {
            bot.add_owner(Owner::new(format!("{i:064}"), 1)).unwrap();
        }
        let ninth = bot.add_owner(Owner::new("9".repeat(64), 1));
        assert_eq!(ninth.unwrap_err().code, "owners_full");
        assert!(bot.is_owner(&format!("{:064}", 3)));
        bot.execute(
            ControlCommand::OwnerRemove {
                account: format!("{:064}", 3),
            },
            &Origin::Local,
        )
        .await
        .unwrap();
        assert!(!bot.is_owner(&format!("{:064}", 3)));
        assert_eq!(
            bot.execute(ControlCommand::Start, &Origin::Local)
                .await
                .unwrap_err()
                .code,
            "no_script"
        );
        bot.shutdown();
    }

    #[tokio::test]
    async fn mirror_and_space_commands_reach_the_account_and_the_settings() {
        let root = tempfile::tempdir().unwrap();
        let (bot, account) = open_bot(root.path()).await;
        bot.execute(
            ControlCommand::MirrorSet {
                space: "aa".into(),
                on: true,
                files: Some("recent:3".into()),
                limit: Some("2G".into()),
            },
            &Origin::Local,
        )
        .await
        .unwrap();
        assert_eq!(
            bot.settings().mirrors["aa"],
            MirrorFiles::Recent { days: 3 }
        );
        bot.execute(
            ControlCommand::LeaveSpace { space: "aa".into() },
            &Origin::Local,
        )
        .await
        .unwrap();
        assert!(bot.settings().mirrors.is_empty());
        let calls = lock(&account.calls).clone();
        assert!(calls.contains(&AccountCall::SetMirror {
            space: "aa".into(),
            enabled: true,
            limit_bytes: Some(Some(2 << 30)),
        }));
        assert!(calls.contains(&AccountCall::Leave { space: "aa".into() }));
        let status = bot
            .execute(ControlCommand::Status, &Origin::Local)
            .await
            .unwrap();
        assert_eq!(status["name"], "echo");
        assert!(status["storage"]["kvBytes"].is_u64());
        bot.shutdown();
    }

    #[test]
    fn limits_parse() {
        assert_eq!(parse_limit("unlimited").unwrap(), None);
        assert_eq!(parse_limit("25G").unwrap(), Some(25 << 30));
        assert_eq!(parse_limit("2TB").unwrap(), Some(2 << 40));
        assert_eq!(parse_limit("1073741824").unwrap(), Some(1 << 30));
        assert!(parse_limit("512M").is_err());
        assert!(parse_limit("lots").is_err());
    }

    #[test]
    fn folders_are_created_once_and_listed() {
        let root = tempfile::tempdir().unwrap();
        let bots = root.path().join("bots");
        create_root(&bots, "echo").unwrap();
        create_root(&bots, "dice").unwrap();
        assert!(create_root(&bots, "echo").is_err());
        assert!(create_root(&bots, "Bad Name").is_err());
        std::fs::create_dir_all(bots.join("sdk-js")).unwrap();
        let names: Vec<String> = list_roots(&bots).into_iter().map(|(n, _)| n).collect();
        assert_eq!(names, ["dice", "echo"]);
    }

    #[test]
    fn settings_round_trip() {
        let root = tempfile::tempdir().unwrap();
        let mut settings = Settings {
            running: true,
            ..Settings::default()
        };
        settings
            .mirrors
            .insert("aa".into(), MirrorFiles::Recent { days: 3 });
        settings.owners.push(Owner {
            account: "bb".into(),
            granted_at_ms: 5,
            last_seq: BTreeMap::from([("cc".to_owned(), 3)]),
        });
        settings.save(root.path()).unwrap();
        assert_eq!(Settings::load(root.path()).unwrap(), settings);
        std::fs::write(root.path().join(SETTINGS_FILE), b"{").unwrap();
        assert!(Settings::load(root.path()).is_err());
    }

    #[test]
    fn the_confirm_hash_binds_manifest_source_and_pin() {
        let manifest: package::Manifest = serde_json::from_value(json!({
            "v": 1, "name": "echo", "runtime": "node", "entry": "bot.mjs"
        }))
        .unwrap();
        let hash = manifest_hash(&manifest, "github:o/r", "abc");
        assert_eq!(hash.len(), 64);
        assert_ne!(hash, manifest_hash(&manifest, "github:o/r", "abd"));
        assert_ne!(hash, manifest_hash(&manifest, "github:o/x", "abc"));
        let mut other = manifest.clone();
        other.permissions.push("kick".into());
        assert_ne!(hash, manifest_hash(&other, "github:o/r", "abc"));
    }
}
