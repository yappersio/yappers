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
use crate::control::{BotController, ControlCommand, ControlError, MAX_LOG_LINES, SpaceMode};
use crate::files::{private_directory, private_write};
use crate::host::BotHost;
use crate::mirrors::HostMirrors;
use crate::package::{self, Source};
use crate::script::{self, ScriptConfig, ScriptSource};
use crate::supervisor::Limits;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
    sync::{Arc, Mutex, PoisonError, Weak},
    time::{Duration, Instant},
};

pub const SETTINGS_FILE: &str = "bot.json";
pub const ACCOUNT_DIR: &str = "account";
pub const PACKAGE_DIR: &str = "package";
/// The script's own temporary folder (`TMPDIR`), owned by its user.
pub const TMP_DIR: &str = "tmp";
/// A fetched package waits in `<root>/.staging-<n>/`, one folder per fetch.
const STAGING_PREFIX: &str = ".staging-";
/// How long a fetched package waits for its `script_confirm`.
pub const CONFIRM_WITHIN: Duration = Duration::from_secs(10 * 60);
/// C3a: the longest shutdown waits for the supervisor before force-killing.
const SHUTDOWN_WAIT: Duration = Duration::from_secs(10);
/// Owners one bot may have.
pub const MAX_OWNERS: usize = 8;
/// How often a mirror waiting for its role (or for the network) is tried again.
pub const MIRROR_RETRY: Duration = Duration::from_secs(30);
/// Pairing requests waiting for the operator's approval, at most.
pub const MAX_PENDING_OWNERS: usize = 8;
/// How long a pairing waits for the operator's approval before it expires.
pub const PENDING_OWNER_FOR_MS: u64 = 10 * 60 * 1000;
const MAX_SETTINGS_BYTES: u64 = 1024 * 1024;
/// SRV-13: friend requests accepted in open pairing windows the settings keep at once. Past
/// it the oldest accept that is no owner or pending owner is dropped (its friendship goes), so
/// a flood of strangers' requests never grows `bot.json` past what [`Settings::load`] reads.
/// Each accept lives one code lifetime at most anyway; a real owner proves within seconds.
pub const MAX_PAIRING_ACCEPTS: usize = 1_024;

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
    /// The Spaces this bot mirrors (mirror mode), with their file modes; a Space it joined and
    /// is not in here is in standard mode.
    #[serde(default)]
    pub mirrors: BTreeMap<String, MirrorFiles>,
    /// A mirror's storage limit as asked (`None` inside: unlimited), applied when it turns on.
    #[serde(default)]
    pub mirror_limits: BTreeMap<String, Option<u64>>,
    #[serde(default)]
    pub owners: Vec<Owner>,
    /// Whether owners may install code (`script_set_from`) on this server bot: the operator's
    /// choice (`bot owner allow-install`), off by default. A local bot never allows it.
    #[serde(default)]
    pub allow_owner_install: bool,
    /// Who may add this bot by its add code: only its paired owners (the
    /// default), or any Space or group admin holding the room's invite right.
    #[serde(default)]
    pub add_policy: hub_core::bot_add::BotAddPolicy,
    #[serde(default)]
    pub pending_owners: Vec<PendingOwner>,
    #[serde(default)]
    pub pairing_accepts: Vec<PairingAccept>,
    /// The user this bot's script runs as (a server's `yappers-bot-<n>`), kept so a bot keeps
    /// its user and no two bots share one.
    #[serde(default)]
    pub script_user: Option<String>,
    /// The kv store's total set for this bot by its operator (`bot set --kv-limit`); `None`
    /// follows the host's default.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kv_limit: Option<KvLimit>,
}

/// A kv limit an operator set: bytes, or no limit but the disk.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum KvLimit {
    Bytes(u64),
    Unlimited,
}

impl KvLimit {
    /// `None` for unlimited, as [`crate::kv::KvStore::set_limit`] takes it.
    pub fn bytes(self) -> Option<u64> {
        match self {
            Self::Bytes(bytes) => Some(bytes),
            Self::Unlimited => None,
        }
    }
}

/// The user a bot gets from `pool`: a never-used one first, then the one freed longest ago
/// (`freed_at`), never one another bot has (`taken`). Every bot of a host thus runs its script
/// as its own user; `None` when the pool is used up.
#[must_use]
pub fn assign_script_user(
    taken: &std::collections::BTreeSet<String>,
    pool: &[String],
    freed_at: &std::collections::BTreeMap<String, u64>,
) -> Option<String> {
    pool.iter()
        .filter(|user| !taken.contains(*user))
        .min_by_key(|user| freed_at.get(*user).map_or((0, 0), |freed| (1, *freed)))
        .cloned()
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

    /// Refuses settings `load` would refuse (SRV-13): the file on disk always opens again.
    pub fn save(&self, root: &Path) -> Result<(), String> {
        let mut bytes = serde_json::to_vec_pretty(self).map_err(|e| e.to_string())?;
        bytes.push(b'\n');
        if bytes.len() as u64 > MAX_SETTINGS_BYTES {
            return Err(format!("{SETTINGS_FILE} would be too large"));
        }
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

/// Who asks: the bot itself (its add service's own steps), its operator (the CLI, the
/// desktop app that hosts a local bot), or a paired owner over the control channel.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Origin {
    /// The bot's own steps, such as the add service joining and leaving a room it verifies.
    Local,
    /// The bot's operator: `yappers-server`'s control, the desktop app's local bots.
    Operator,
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
    /// Which bot of this process mirrors each Space: one copy per host.
    mirrors: Arc<HostMirrors>,
    /// The mirrors turned on in the account; the rest of `settings.mirrors` waits (for the
    /// Mirror Space role, say) and is tried again every [`MIRROR_RETRY`].
    active_mirrors: Mutex<BTreeSet<String>>,
    /// A bot that held a Space this one claimed while opening: it keeps mirroring until this
    /// bot's own mirror is on, then hands over.
    pending_handover: Mutex<BTreeMap<String, Arc<Bot>>>,
    mirror_task: Mutex<Option<tokio::task::JoinHandle<()>>>,
    me: Weak<Bot>,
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
    /// bot in the desktop app, which never takes code from an owner. `mirrors` is shared by
    /// every bot of this process: a Space another bot already mirrors is dropped from this
    /// bot's mirrors (one copy per host).
    pub fn open(
        name: &str,
        root: &Path,
        bots_dir: &Path,
        account: Arc<dyn BotAccount>,
        limits: Limits,
        local: bool,
        mirrors: Arc<HostMirrors>,
    ) -> Result<Arc<Self>, String> {
        let mut settings = Settings::load(root)?;
        crate::files::traversable_directory(root)?;
        let taken: Vec<String> = settings
            .mirrors
            .keys()
            .filter(|space| !mirrors.free_for(space, name))
            .cloned()
            .collect();
        for space in &taken {
            tracing::warn!(bot = %name, %space, "another bot mirrors this Space here; this one stops");
            settings.mirrors.remove(space);
            settings.mirror_limits.remove(space);
        }
        if !taken.is_empty() {
            settings.save(root)?;
        }
        account.set_mirror_file_modes(&settings.mirrors);
        let kv_limit = settings.kv_limit;
        let host = BotHost::new(name, account, limits);
        if let Some(limit) = kv_limit {
            host.kv().set_limit(limit.bytes());
        }
        let wanted: Vec<String> = settings.mirrors.keys().cloned().collect();
        let bot = Arc::new_cyclic(|me: &Weak<Self>| Self {
            name: name.to_owned(),
            root: root.to_path_buf(),
            bots_dir: bots_dir.to_path_buf(),
            host: Arc::clone(&host),
            settings: Mutex::new(settings),
            local,
            pending: Mutex::new(None),
            events: Mutex::new(None),
            mirrors: Arc::clone(&mirrors),
            active_mirrors: Mutex::new(BTreeSet::new()),
            pending_handover: Mutex::new(BTreeMap::new()),
            mirror_task: Mutex::new(None),
            me: me.clone(),
        });
        for space in &wanted {
            if let Some(previous) = mirrors.claim(space, name, Arc::downgrade(&bot)) {
                // The old holder keeps mirroring until this bot's own SetMirror succeeds;
                // `apply_mirrors` then asks it to hand over.
                lock(&bot.pending_handover).insert(space.clone(), previous);
            }
        }
        *lock(&bot.events) = Some(tokio::spawn(Arc::clone(&host).run_events()));
        let weak = Arc::downgrade(&bot);
        // Subscribe before exposing the bot. A role can land while SetMirror
        // is awaiting the account, including when no script is running.
        let mut changes = host.account().subscribe();
        let own = host.account().account_id();
        *lock(&bot.mirror_task) = Some(tokio::spawn(async move {
            loop {
                let Some(bot) = weak.upgrade() else { return };
                bot.apply_mirrors().await;
                drop(bot);
                let retry = tokio::time::sleep(MIRROR_RETRY);
                tokio::pin!(retry);
                loop {
                    tokio::select! {
                        _ = &mut retry => break,
                        change = changes.recv() => match change {
                            Ok(change) if crate::host::touches_spaces(&change, own.as_deref()) => break,
                            Ok(_) => continue,
                            Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => break,
                            Err(tokio::sync::broadcast::error::RecvError::Closed) => return,
                        }
                    }
                }
            }
        }));
        bot.apply_running();
        Ok(bot)
    }

    /// The default mode of a Space this bot joins: a server bot mirrors it, a local bot is in
    /// standard mode.
    pub fn default_space_mode(&self) -> SpaceMode {
        if self.local {
            SpaceMode::Standard
        } else {
            SpaceMode::Mirror
        }
    }

    /// Turns on, in the account, every mirror this bot wants and does not run yet.
    async fn apply_mirrors(&self) {
        let waiting: Vec<(String, Option<Option<u64>>)> = {
            let settings = lock(&self.settings);
            let active = lock(&self.active_mirrors);
            settings
                .mirrors
                .keys()
                .filter(|space| !active.contains(*space))
                .map(|space| (space.clone(), settings.mirror_limits.get(space).copied()))
                .collect()
        };
        for (space, limit) in waiting {
            let gate = self.mirrors.gate(&space);
            let _gate = gate.lock().await;
            // Another bot holds the Space: a background retry never takes it away from it.
            if self
                .mirrors
                .holder(&space)
                .is_some_and(|holder| holder != self.name)
            {
                continue;
            }
            if !lock(&self.settings).mirrors.contains_key(&space)
                || lock(&self.active_mirrors).contains(&space)
            {
                continue;
            }
            if self.enable_mirror(&space, limit).await.is_ok() {
                if self.mirrors.holder(&space).is_none() {
                    self.mirrors.claim(&space, &self.name, self.me.clone());
                }
                let previous = lock(&self.pending_handover).remove(&space);
                if self.mirrors.holder(&space).as_deref() == Some(self.name.as_str())
                    && let Some(previous) = previous
                {
                    previous.hand_over(&space).await;
                }
            }
        }
    }

    async fn enable_mirror(
        &self,
        space: &str,
        limit: Option<Option<u64>>,
    ) -> Result<(), ControlError> {
        self.host
            .account()
            .call(AccountCall::SetMirror {
                space: space.to_owned(),
                enabled: true,
                limit_bytes: limit,
            })
            .await
            .map_err(account_error)?;
        lock(&self.active_mirrors).insert(space.to_owned());
        Ok(())
    }

    /// Whether `origin` may take `space` from the bot that holds it: the operator always; an
    /// owner only when it owns both bots.
    fn may_take_mirror(&self, space: &str, origin: &Origin) -> bool {
        let Some(holder) = self.mirrors.holder(space) else {
            return true;
        };
        if holder == self.name {
            return true;
        }
        match origin {
            Origin::Local | Origin::Operator => true,
            Origin::Owner(owner) => {
                self.is_owner(owner)
                    && Settings::load(&self.bots_dir.join(&holder)).is_ok_and(|settings| {
                        settings.owners.iter().any(|held| held.account == *owner)
                    })
            }
        }
    }

    /// Mirror mode for `space`: this bot becomes the Space's mirror on this host. A bot that
    /// mirrored it hands over. Answers `{"mirror": "on"}`, or `"waiting"` with the reason
    /// while the account cannot mirror yet (the Space has not given it the Mirror Space role);
    /// it is tried again every [`MIRROR_RETRY`].
    pub async fn mirror_on(
        &self,
        space: &str,
        files: Option<MirrorFiles>,
        limit: Option<Option<u64>>,
        origin: &Origin,
    ) -> Result<Value, ControlError> {
        let gate = self.mirrors.gate(space);
        let _gate = gate.lock().await;
        if !self.may_take_mirror(space, origin) {
            return Err(forbidden(
                "another bot of this host mirrors this Space; only the operator, or an owner \
                 of both bots, may take it over",
            ));
        }
        self.update(|s| {
            let entry = s
                .mirrors
                .entry(space.to_owned())
                .or_insert(MirrorFiles::All);
            if let Some(files) = files {
                *entry = files;
            }
            if let Some(limit) = limit {
                s.mirror_limits.insert(space.to_owned(), limit);
            }
        })?;
        self.host
            .account()
            .set_mirror_file_modes(&lock(&self.settings).mirrors);
        let limit = lock(&self.settings).mirror_limits.get(space).copied();
        match self.enable_mirror(space, limit).await {
            Ok(()) => {
                // Only a bot whose own mirror is on takes the Space; until this line the old
                // holder kept mirroring it.
                if let Some(previous) = self.mirrors.claim(space, &self.name, self.me.clone()) {
                    previous.hand_over(space).await;
                }
                if self.mirrors.holder(space).as_deref() != Some(self.name.as_str()) {
                    lock(&self.active_mirrors).remove(space);
                    let _ = self
                        .host
                        .account()
                        .call(AccountCall::SetMirror {
                            space: space.to_owned(),
                            enabled: false,
                            limit_bytes: None,
                        })
                        .await;
                    return Ok(json!({
                        "mirror": "waiting",
                        "reason": "another bot of this host took the Space",
                    }));
                }
                Ok(json!({"mirror": "on"}))
            }
            Err(error) => Ok(json!({"mirror": "waiting", "reason": error.code})),
        }
    }

    /// Standard mode for `space`: this bot stops mirroring it.
    pub async fn mirror_off(&self, space: &str) -> Result<Value, ControlError> {
        let gate = self.mirrors.gate(space);
        let _gate = gate.lock().await;
        let was_active = lock(&self.active_mirrors).remove(space);
        self.update(|s| {
            s.mirrors.remove(space);
            s.mirror_limits.remove(space);
        })?;
        self.mirrors.release(space, &self.name);
        let pending = lock(&self.pending_handover).remove(space);
        self.host
            .account()
            .set_mirror_file_modes(&lock(&self.settings).mirrors);
        if was_active {
            self.host
                .account()
                .call(AccountCall::SetMirror {
                    space: space.to_owned(),
                    enabled: false,
                    limit_bytes: None,
                })
                .await
                .map_err(account_error)?;
        }
        // R7-4 residue: a bot this one displaced keeps mirroring until it is told to hand over;
        // never drop that notice and leave two mirrors.
        if let Some(previous) = pending {
            previous.hand_over(space).await;
        }
        Ok(json!({"mirror": "off"}))
    }

    /// Another bot of this host took over `space`'s mirror: this one stops mirroring it.
    async fn hand_over(&self, space: &str) {
        let was_active = lock(&self.active_mirrors).remove(space);
        let _ = self.update(|s| {
            s.mirrors.remove(space);
            s.mirror_limits.remove(space);
        });
        self.host
            .account()
            .set_mirror_file_modes(&lock(&self.settings).mirrors);
        if was_active {
            let _ = self
                .host
                .account()
                .call(AccountCall::SetMirror {
                    space: space.to_owned(),
                    enabled: false,
                    limit_bytes: None,
                })
                .await;
        }
        // If this bot had itself displaced another one while opening, that one is still the
        // real mirror until it is told too.
        let previous = lock(&self.pending_handover).remove(space);
        if let Some(previous) = previous {
            Box::pin(previous.hand_over(space)).await;
        }
        self.host.logs().append(&format!(
            "[host] another bot of this host now mirrors {space}; this one stopped"
        ));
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

    /// Records the user this bot's script runs as (a server assigns it).
    pub fn record_script_user(&self, user: &str) -> Result<(), ControlError> {
        if lock(&self.settings).script_user.as_deref() == Some(user) {
            return Ok(());
        }
        self.update(|s| s.script_user = Some(user.to_owned()))
    }

    /// The operator's `bot add-policy`: who may add this bot by its add code.
    pub fn set_add_policy(
        &self,
        policy: hub_core::bot_add::BotAddPolicy,
    ) -> Result<(), ControlError> {
        self.update(|s| s.add_policy = policy)
    }

    /// The operator lets owners install code on this server bot, or stops it. A local bot
    /// refuses: only its own user installs code, in the app.
    /// The operator sets this bot's kv limit (`None`: back to the host's default). It applies
    /// at once; a store already past a lowered limit keeps its data and takes only writes that
    /// shrink it.
    pub fn set_kv_limit(&self, limit: Option<KvLimit>) -> Result<(), ControlError> {
        self.update(|s| s.kv_limit = limit)?;
        self.host.kv().set_limit(match limit {
            Some(limit) => limit.bytes(),
            None => self.host.limits().kv_limit,
        });
        Ok(())
    }

    pub fn set_allow_owner_install(&self, on: bool) -> Result<(), ControlError> {
        if on && self.local {
            return Err(forbidden(
                "a local bot takes code only from its own user, in the app",
            ));
        }
        self.update(|s| s.allow_owner_install = on)
    }

    /// Makes `account` a paired owner, as a confirmed pairing would.
    #[cfg(test)]
    pub(crate) fn add_owner_for_test(&self, account: &str) {
        self.update(|s| {
            s.owners.push(Owner {
                account: account.to_owned(),
                granted_at_ms: 1,
                last_seq: BTreeMap::new(),
            });
        })
        .unwrap();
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
                let run_as = self.host.limits().run_as;
                let tmp = self.root.join(TMP_DIR);
                let ready = crate::files::bot_owned_directory(&tmp, run_as).and_then(|()| {
                    let package = self.root.join(PACKAGE_DIR);
                    if package.is_dir() {
                        crate::files::bot_readable_tree(&package, run_as)
                    } else {
                        Ok(())
                    }
                });
                if let Err(error) = ready {
                    // Never start a script whose folders another bot's user could read.
                    tracing::error!(bot = %self.name, %error, "the script's folders could not be given to its user");
                    self.host
                        .logs()
                        .append(&format!("[host] not started: {error}"));
                    return;
                }
                let mut spec = script.spec(&self.name);
                spec.tmp = Some(tmp);
                spec.bots_dir = Some(self.bots_dir.clone());
                spec.config_dir = self.host.limits().config_dir.clone();
                self.host.start(spec);
            }
            _ => self.host.stop(),
        }
    }

    /// Stops the script gracefully: it gets its `stop` event and grace
    /// ([`crate::supervisor::Limits::stop_grace`]); a script still there after
    /// [`SHUTDOWN_WAIT`] is killed and its temporary files are kept for the operator.
    async fn stop_script(&self) {
        // C3/C3a: wait for the supervisor's confirmation, but never forever.
        self.host.request_stop();
        if self.host.wait_stopped(SHUTDOWN_WAIT).await {
            self.host.stop();
            let _ =
                crate::files::clear_bot_tmp(&self.root.join(TMP_DIR), self.host.limits().run_as);
        } else {
            self.host.force_kill_script();
            self.host.stop_without_tmp();
            self.host.logs().append(
                "[host] the stop timed out; the script was killed and its temporary files are kept",
            );
        }
    }

    /// Stops the script and the event follower, and seals the kv store and log.
    pub async fn shutdown(&self) {
        self.stop_script().await;
        if let Some(events) = lock(&self.events).take() {
            events.abort();
        }
        if let Some(task) = lock(&self.mirror_task).take() {
            task.abort();
        }
        let spaces: Vec<String> = lock(&self.settings).mirrors.keys().cloned().collect();
        for space in spaces {
            self.mirrors.release(&space, &self.name);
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

    /// Storage use: the account's history and files, the kv store and the log. Files are the
    /// blob store's file data (`data` and its in-progress `temp`); its own databases, there
    /// from the first start whether or not anything was downloaded (two preallocated files of
    /// about a megabyte each), count with the history.
    pub fn storage(&self) -> Value {
        let account = self.root.join(ACCOUNT_DIR);
        let blobs = account.join("content-blobs");
        let files = tree_bytes(&blobs.join("data")) + tree_bytes(&blobs.join("temp"));
        let kv = self.host.kv().bytes();
        let logs = self.host.logs().bytes();
        let total = tree_bytes(&account);
        json!({
            "historyBytes": total.saturating_sub(files).saturating_sub(kv).saturating_sub(logs),
            "filesBytes": files,
            "kvBytes": kv,
            "kvLimit": self.host.kv().limit(),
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
            "mirrorModes": settings
                .mirrors
                .keys()
                .map(|space| {
                    let state = if lock(&self.active_mirrors).contains(space) {
                        "on"
                    } else {
                        "waiting"
                    };
                    (space.clone(), state)
                })
                .collect::<BTreeMap<_, _>>(),
            "network": account["network"],
            "script": script,
            "shouldRun": settings.running,
            "host": self.host.counters(),
            "storage": self.storage(),
            "crons": self.host.schedules(),
            "owners": settings.owners,
            "addPolicy": settings.add_policy.as_str(),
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

    /// Records friend requests accepted while a pairing code was open. At
    /// [`MAX_PAIRING_ACCEPTS`] the oldest accept that is no owner or pending owner is dropped
    /// and returned: the caller removes its friendship (SRV-13).
    pub fn note_pairing_accept(
        &self,
        account: &str,
        at_ms: u64,
    ) -> Result<Option<String>, ControlError> {
        let mut dropped = None;
        self.update(|s| {
            if s.pairing_accepts.iter().any(|a| a.account == account) {
                return;
            }
            if s.pairing_accepts.len() >= MAX_PAIRING_ACCEPTS {
                let kept = |candidate: &str| {
                    s.owners.iter().any(|o| o.account == candidate)
                        || s.pending_owners.iter().any(|p| p.account == candidate)
                };
                if let Some(index) = s.pairing_accepts.iter().position(|a| !kept(&a.account)) {
                    dropped = Some(s.pairing_accepts.remove(index).account);
                }
            }
            s.pairing_accepts.push(PairingAccept {
                account: account.to_owned(),
                at_ms,
            });
        })?;
        Ok(dropped)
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

    /// Takes the pairings requested at or before `cutoff_ms` that were never approved (the
    /// caller removes their friendship).
    pub fn take_expired_pending_owners(&self, cutoff_ms: u64) -> Result<Vec<String>, ControlError> {
        let mut expired = Vec::new();
        self.update(|s| {
            s.pending_owners.retain(|p| {
                let keep = p.requested_at_ms > cutoff_ms;
                if !keep {
                    expired.push(p.account.clone());
                }
                keep
            });
        })?;
        Ok(expired)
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
                self.stop_script().await;
                self.apply_running();
                Ok(json!({}))
            }
            ControlCommand::Restart => {
                self.stop_script().await;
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
            ControlCommand::JoinSpace { invite, mode } => {
                // An owner's or the operator's join takes the room over from a
                // stranger's cut-off add: the room is their choice, so the
                // cut-off watch ends and nothing leaves it later (`crate::add`).
                // An add's own join runs as `Local` and keeps its watch handling.
                // The room's lock is held across the join, so a watch's leave
                // that was already under way lands before it, never after.
                let mut invite = hub_app::ScopedJoinPreviewer::join_input(&invite);
                if hub_app::ScopedJoinPreviewer::is_space_code(&invite) {
                    let answer = call(AccountCall::ResolveJoin { input: invite }).await?;
                    invite = answer
                        .as_str()
                        .ok_or_else(|| ControlError::invalid("invalid Space code"))?
                        .to_owned();
                }
                let _claimed = match invited_space(&invite) {
                    Some(space) if matches!(origin, Origin::Owner(_) | Origin::Operator) => {
                        let scope = self.host.cut_offs().scope(&space);
                        let room_lock = self.host.cut_offs().room_lock(&space);
                        let guard = room_lock.lock_owned().await;
                        if self.host.cut_offs().claim(&space).0 {
                            self.host.release_room(&space);
                        }
                        // The guard drops before the scope that prunes its entry.
                        Some((guard, scope))
                    }
                    _ => None,
                };
                let joined = call(AccountCall::Join { link: invite }).await?;
                let space = joined["space"].as_str().unwrap_or_default().to_owned();
                let held_elsewhere = !space.is_empty()
                    && self
                        .mirrors
                        .holder(&space)
                        .is_some_and(|holder| holder != self.name);
                let mode = mode.unwrap_or_else(|| {
                    if held_elsewhere && matches!(origin, Origin::Owner(_)) {
                        SpaceMode::Standard
                    } else {
                        self.default_space_mode()
                    }
                });
                if mode == SpaceMode::Mirror && !space.is_empty() {
                    let mirror = self.mirror_on(&space, None, None, origin).await?;
                    return Ok(json!({"space": space, "mode": mode, "mirror": mirror["mirror"]}));
                }
                Ok(json!({"space": space, "mode": mode}))
            }
            ControlCommand::LeaveSpace { space } => {
                self.host.note_leaving(&space);
                call(AccountCall::Leave {
                    space: space.clone(),
                })
                .await?;
                lock(&self.active_mirrors).remove(&space);
                self.mirrors.release(&space, &self.name);
                self.update(|s| {
                    s.mirrors.remove(&space);
                    s.mirror_limits.remove(&space);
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
                    "addPolicy": settings.add_policy.as_str(),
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
                if on {
                    self.mirror_on(&space, files, limit, origin).await
                } else {
                    self.mirror_off(&space).await
                }
            }
        }
    }
}

/// `--limit`: bytes, with an optional K/M/G/T suffix (powers of 1024), or `unlimited`; at
/// least 1G.
/// A kv limit: `unlimited`, or a size of at least 1M (`64M`, `4G`, ...).
pub fn parse_kv_limit(text: &str) -> Result<KvLimit, String> {
    match parse_size(text) {
        Some(None) => Ok(KvLimit::Unlimited),
        Some(Some(bytes)) if bytes >= 1 << 20 => Ok(KvLimit::Bytes(bytes)),
        _ => Err(format!(
            "the kv limit must be at least 1M (e.g. 256M, 4G) or unlimited, not {text}"
        )),
    }
}

pub fn parse_limit(text: &str) -> Result<Option<u64>, String> {
    match parse_size(text) {
        Some(None) => Ok(None),
        Some(Some(bytes)) if bytes >= 1 << 30 => Ok(Some(bytes)),
        _ => Err(format!(
            "the limit must be at least 1G (e.g. 25G) or unlimited, not {text}"
        )),
    }
}

/// `unlimited` (`Some(None)`) or a size such as `512K`, `64M`, `25G`, `2T` (`Some(Some(n))`).
fn parse_size(text: &str) -> Option<Option<u64>> {
    if text.trim().eq_ignore_ascii_case("unlimited") {
        return Some(None);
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
        .map(Some)
}

/// A bot managed in-process: the CLI, and the desktop app for its local bots.
pub struct LocalController(pub Arc<Bot>);

impl BotController for LocalController {
    fn control(&self, command: ControlCommand) -> BoxFuture<'_, Result<Value, ControlError>> {
        Box::pin(self.0.execute(command, &Origin::Operator))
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

/// The room an invite or join link names, as its hex id.
fn invited_space(link: &str) -> Option<String> {
    let link = link.trim();
    let room = hub_app::ScopedInviteLink::parse(link)
        .map(|link| link.room_id())
        .or_else(|_| hub_app::ScopedJoinLink::parse(link).map(|link| link.room_id()))
        .ok()?;
    Some(data_encoding::HEXLOWER.encode(room.as_bytes()))
}

#[cfg(test)]
pub(crate) mod fake {
    use super::*;

    /// An account that answers every call with `{}` and records them.
    pub struct FakeAccount {
        pub dir: PathBuf,
        pub calls: Arc<Mutex<Vec<AccountCall>>>,
        pub changes: tokio::sync::broadcast::Sender<hub_app::StateInvalidation>,
        pub packets: tokio::sync::broadcast::Sender<hub_app::bot_owner::BotOwnerPacket>,
        pub yapps: tokio::sync::broadcast::Sender<hub_app::webxdc::WebxdcUpdateNotice>,
        pub interactions: tokio::sync::broadcast::Sender<hub_app::BotInteractionEvent>,
        pub declarations: Mutex<hub_app::BotHostDeclarations>,
        pub replies: Mutex<
            Vec<(
                hub_core::ids::RoomId,
                hub_core::ids::AccountId,
                hub_core::bot_interaction::BotCallId,
                hub_app::BotReplyAnswer,
            )>,
        >,
        pub host_status: Mutex<hub_app::BotHostStatus>,
        /// Turning a mirror on fails (`forbidden`), as without the Mirror Space role.
        pub fail_mirror: std::sync::atomic::AtomicBool,
        /// The account's hex id.
        pub id: Mutex<String>,
        /// What the "Add a bot" calls answer.
        pub add: Mutex<AddAnswers>,
        /// What `Spaces` answers.
        pub spaces: Mutex<Value>,
        /// What `Bans` answers.
        pub bans: Mutex<Value>,
        /// The network state `Status` reports (`full` is online).
        pub network: Mutex<&'static str>,
        /// What `Messages` answers, and how long it takes.
        pub messages: Mutex<Value>,
        pub messages_delay: Mutex<Option<std::time::Duration>>,
        /// `MembersById` rows by account (every Space alike); an account not here is no member.
        pub members: Mutex<BTreeMap<String, Value>>,
        /// The message id a `Send` answers, when set.
        pub sent: Mutex<Option<String>>,
        /// What a `MessageAround` answers, when set.
        pub around: Mutex<Option<Value>>,
        /// `Delete` fails (`forbidden`).
        pub fail_delete: std::sync::atomic::AtomicBool,
    }

    /// The answers of the "Add a bot" account calls.
    #[derive(Clone, Debug, Default)]
    pub struct AddAnswers {
        pub live: bool,
        pub member: bool,
        pub known: bool,
        pub verified: bool,
        /// The refusal a failed verification names.
        pub refusal: Option<&'static str>,
        /// The Space a join lands in (the link itself when unset).
        pub joined: Option<String>,
        pub resolved: Option<String>,
        /// How long a join takes.
        pub join_delay: Option<std::time::Duration>,
        /// How long a leave takes; it is recorded once it is done.
        pub leave_delay: Option<std::time::Duration>,
    }

    impl FakeAccount {
        pub fn new(dir: &Path) -> Arc<Self> {
            Arc::new(Self {
                dir: dir.to_path_buf(),
                calls: Arc::new(Mutex::new(Vec::new())),
                changes: tokio::sync::broadcast::channel(16).0,
                packets: tokio::sync::broadcast::channel(16).0,
                yapps: tokio::sync::broadcast::channel(16).0,
                interactions: tokio::sync::broadcast::channel(16).0,
                declarations: Mutex::new(hub_app::BotHostDeclarations::default()),
                replies: Mutex::new(Vec::new()),
                host_status: Mutex::new(hub_app::BotHostStatus::default()),
                fail_mirror: std::sync::atomic::AtomicBool::new(false),
                id: Mutex::new("ab".repeat(32)),
                add: Mutex::new(AddAnswers::default()),
                spaces: Mutex::new(json!({"spaces": [], "syncing": []})),
                bans: Mutex::new(json!({"bans": []})),
                network: Mutex::new("full"),
                messages: Mutex::new(json!({"messages": []})),
                messages_delay: Mutex::new(None),
                members: Mutex::new(BTreeMap::new()),
                sent: Mutex::new(None),
                around: Mutex::new(None),
                fail_delete: std::sync::atomic::AtomicBool::new(false),
            })
        }
    }

    impl BotAccount for FakeAccount {
        fn account_id(&self) -> Option<String> {
            Some(lock(&self.id).clone())
        }
        fn subscribe(&self) -> tokio::sync::broadcast::Receiver<hub_app::StateInvalidation> {
            self.changes.subscribe()
        }
        fn set_mirror_file_modes(&self, _modes: &BTreeMap<String, MirrorFiles>) {}
        fn data_dir(&self) -> PathBuf {
            self.dir.clone()
        }
        fn call(&self, call: AccountCall) -> BoxFuture<'_, Result<Value, AccountError>> {
            let add = lock(&self.add).clone();
            let answer = match &call {
                AccountCall::ResolveJoin { .. } => Ok(json!(add.resolved)),
                // The link names the Space it joins, unless a test says otherwise.
                AccountCall::Join { link } => {
                    Ok(json!({ "space": add.joined.clone().unwrap_or_else(|| link.clone()) }))
                }
                AccountCall::BotAddCodeLives { .. } => Ok(json!({ "live": add.live })),
                AccountCall::IsMember { .. } => Ok(json!({ "member": add.member })),
                AccountCall::BotAddRequesterKnown { .. } => Ok(json!({ "known": add.known })),
                AccountCall::VerifyBotAddRequest { .. } => {
                    Ok(json!({ "verified": add.verified, "refusal": add.refusal }))
                }
                AccountCall::BotCard => Ok(json!({
                    "name": "Helper",
                    "about": "Rolls dice",
                    "automated": true,
                    "commands": [{"name": "roll", "description": "Roll a die"}],
                })),
                AccountCall::SetMirror { enabled: true, .. }
                    if self.fail_mirror.load(std::sync::atomic::Ordering::Relaxed) =>
                {
                    Err(AccountError::new("forbidden"))
                }
                AccountCall::Spaces => Ok(lock(&self.spaces).clone()),
                AccountCall::Messages { .. } => Ok(lock(&self.messages).clone()),
                AccountCall::Bans { .. } => Ok(lock(&self.bans).clone()),
                AccountCall::Status => Ok(json!({"account": "ab", "spaces": [], "friends": [],
                    "network": {"state": *lock(&self.network)}})),
                AccountCall::MembersById { accounts, .. } if !lock(&self.members).is_empty() => {
                    let members = lock(&self.members);
                    let rows: Vec<Value> = accounts
                        .iter()
                        .filter_map(|account| members.get(account).cloned())
                        .collect();
                    Ok(json!({ "members": rows }))
                }
                AccountCall::Delete { .. }
                    if self.fail_delete.load(std::sync::atomic::Ordering::Relaxed) =>
                {
                    Err(AccountError::new("forbidden"))
                }
                AccountCall::MessageAround { .. } if lock(&self.around).is_some() => {
                    Ok(lock(&self.around).clone().unwrap_or_default())
                }
                AccountCall::Send { .. } if lock(&self.sent).is_some() => {
                    Ok(json!({ "message_id": lock(&self.sent).clone() }))
                }
                _ => Ok(json!({"account": "ab", "spaces": [], "friends": []})),
            };
            let delay = match &call {
                AccountCall::Join { .. } => add.join_delay,
                AccountCall::Messages { .. } => *lock(&self.messages_delay),
                _ => None,
            };
            if let (AccountCall::Leave { .. }, Some(delay)) = (&call, add.leave_delay) {
                // A leave once sent completes even if its caller is dropped,
                // as a real account's network call does.
                let calls = Arc::clone(&self.calls);
                let (done, finished) = tokio::sync::oneshot::channel();
                tokio::spawn(async move {
                    tokio::time::sleep(delay).await;
                    lock(&calls).push(call);
                    let _ = done.send(());
                });
                return Box::pin(async move {
                    let _ = finished.await;
                    answer
                });
            }
            lock(&self.calls).push(call);
            Box::pin(async move {
                if let Some(delay) = delay {
                    tokio::time::sleep(delay).await;
                }
                answer
            })
        }
        fn subscribe_owner_packets(
            &self,
        ) -> tokio::sync::broadcast::Receiver<hub_app::bot_owner::BotOwnerPacket> {
            self.packets.subscribe()
        }
        fn subscribe_bot_add_calls(
            &self,
        ) -> tokio::sync::mpsc::UnboundedReceiver<hub_app::BotAddCall> {
            tokio::sync::mpsc::unbounded_channel().1
        }
        fn subscribe_yapp_updates(
            &self,
        ) -> tokio::sync::broadcast::Receiver<hub_app::webxdc::WebxdcUpdateNotice> {
            self.yapps.subscribe()
        }
        fn subscribe_bot_interactions(
            &self,
        ) -> tokio::sync::broadcast::Receiver<hub_app::BotInteractionEvent> {
            self.interactions.subscribe()
        }
        fn declare_bot_host(&self, declarations: hub_app::BotHostDeclarations) {
            *lock(&self.declarations) = declarations;
        }
        fn reply_bot_interaction(
            &self,
            room_id: hub_core::ids::RoomId,
            sender: hub_core::ids::AccountId,
            call_id: hub_core::bot_interaction::BotCallId,
            answer: hub_app::BotReplyAnswer,
        ) -> Result<(), AccountError> {
            lock(&self.replies).push((room_id, sender, call_id, answer));
            Ok(())
        }
        fn bot_host_status(&self) -> hub_app::BotHostStatus {
            lock(&self.host_status).clone()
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
            Arc::default(),
        )
        .unwrap();
        (bot, account)
    }

    /// A bot `name` of a host whose bots share `mirrors`.
    fn open_host_bot(
        bots: &Path,
        name: &str,
        local: bool,
        mirrors: &Arc<HostMirrors>,
    ) -> (Arc<Bot>, Arc<fake::FakeAccount>) {
        let bot_root = if bots.join(name).exists() {
            bots.join(name)
        } else {
            create_root(bots, name).unwrap()
        };
        let account = fake::FakeAccount::new(&bot_root.join(ACCOUNT_DIR));
        let bot = Bot::open(
            name,
            &bot_root,
            bots,
            account.clone(),
            Limits::default(),
            local,
            Arc::clone(mirrors),
        )
        .unwrap();
        (bot, account)
    }

    /// C3a: a script that never reads stdin, run from this test binary.
    fn blocked_spec(bot: &Bot) -> crate::supervisor::Spec {
        crate::supervisor::Spec {
            name: bot.name().to_owned(),
            program: std::env::current_exe().unwrap().display().to_string(),
            args: vec![
                "--exact".into(),
                "supervisor::tests::fake_bot".into(),
                "--nocapture".into(),
                "--test-threads".into(),
                "1".into(),
            ],
            dir: bot.root().to_path_buf(),
            env: vec![("YAPPERS_FAKE_BOT_MODE".into(), "blocked".into())],
            tmp: Some(bot.root().join(TMP_DIR)),
            bots_dir: None,
            config_dir: None,
        }
    }

    fn mirror_calls(account: &fake::FakeAccount, space: &str) -> Vec<bool> {
        lock(&account.calls)
            .iter()
            .filter_map(|call| match call {
                AccountCall::SetMirror {
                    space: s, enabled, ..
                } if s == space => Some(*enabled),
                _ => None,
            })
            .collect()
    }

    /// C3a: a script that never reads stdin cannot keep shutdown waiting forever.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn shutdown_returns_when_the_script_stops_reading_stdin() {
        let root = tempfile::tempdir().unwrap();
        let (bot, _) = open_bot(root.path()).await;
        let tmp = bot.root().join(TMP_DIR);
        std::fs::create_dir_all(&tmp).unwrap();
        std::fs::write(tmp.join("leftover"), b"x").unwrap();
        bot.host().start(blocked_spec(&bot));
        for n in 0..1_000 {
            bot.host().dispatch(crate::events::Routed {
                space: "s".into(),
                actor: None,
                text: None,
                event: json!({
                    "event": "message",
                    "channel": "c",
                    "pad": "x".repeat(8192),
                    "n": n,
                }),
            });
        }
        tokio::time::sleep(Duration::from_millis(200)).await;
        let started = Instant::now();
        tokio::time::timeout(Duration::from_secs(10), bot.shutdown())
            .await
            .expect("shutdown returns within its deadline");
        assert!(started.elapsed() < Duration::from_secs(10));
        assert_eq!(
            std::fs::read_dir(&tmp).unwrap().count(),
            0,
            "a settled shutdown clears the temporary folder"
        );
    }

    /// One copy per host: a second bot turning a Space's mirror on takes it over.
    #[tokio::test]
    async fn a_mirror_mode_bot_takes_over_and_the_host_keeps_one_copy() {
        let root = tempfile::tempdir().unwrap();
        let bots = root.path().join("bots");
        let mirrors = Arc::new(HostMirrors::default());
        let (plain, plain_account) = open_host_bot(&bots, "mirror", false, &mirrors);
        let (bot, bot_account) = open_host_bot(&bots, "giveaway", false, &mirrors);
        plain
            .mirror_on("s1", None, None, &Origin::Local)
            .await
            .unwrap();
        assert_eq!(mirrors.holder("s1").as_deref(), Some("mirror"));
        let answer = bot
            .mirror_on("s1", None, None, &Origin::Local)
            .await
            .unwrap();
        assert_eq!(answer["mirror"], "on");
        assert_eq!(mirrors.holder("s1").as_deref(), Some("giveaway"));
        // The plain mirror handed over: it stopped, and only one account mirrors the Space.
        assert!(plain.settings().mirrors.is_empty());
        assert_eq!(mirror_calls(&plain_account, "s1"), [true, false]);
        assert_eq!(mirror_calls(&bot_account, "s1"), [true]);
        // Reopened, a bot whose settings still name a Space another bot mirrors drops it.
        plain.shutdown().await;
        let mut stale = Settings::load(plain.root()).unwrap();
        stale.mirrors.insert("s1".into(), MirrorFiles::All);
        stale.save(plain.root()).unwrap();
        let (reopened, reopened_account) = open_host_bot(&bots, "mirror", false, &mirrors);
        assert!(reopened.settings().mirrors.is_empty());
        assert!(mirror_calls(&reopened_account, "s1").is_empty());
        assert_eq!(mirrors.holder("s1").as_deref(), Some("giveaway"));
        reopened.shutdown().await;
        bot.shutdown().await;
    }

    #[tokio::test]
    async fn the_mode_switches_both_ways() {
        let root = tempfile::tempdir().unwrap();
        let mirrors = Arc::new(HostMirrors::default());
        let (bot, account) = open_host_bot(&root.path().join("bots"), "b", false, &mirrors);
        let on = ControlCommand::MirrorSet {
            space: "s1".into(),
            on: true,
            files: None,
            limit: None,
        };
        let off = ControlCommand::MirrorSet {
            space: "s1".into(),
            on: false,
            files: None,
            limit: None,
        };
        bot.execute(on.clone(), &Origin::Local).await.unwrap();
        bot.execute(off, &Origin::Local).await.unwrap();
        assert!(bot.settings().mirrors.is_empty());
        assert_eq!(mirrors.holder("s1"), None);
        bot.execute(on, &Origin::Local).await.unwrap();
        assert_eq!(mirrors.holder("s1").as_deref(), Some("b"));
        assert_eq!(mirror_calls(&account, "s1"), [true, false, true]);
        bot.shutdown().await;
    }

    /// R7-1: a takeover that cannot turn its own mirror on leaves the old holder mirroring.
    #[tokio::test]
    async fn a_failed_takeover_keeps_the_old_holder_mirroring() {
        let root = tempfile::tempdir().unwrap();
        let bots = root.path().join("bots");
        let mirrors = Arc::new(HostMirrors::default());
        let (holder, _) = open_host_bot(&bots, "holder", false, &mirrors);
        let (taker, taker_account) = open_host_bot(&bots, "taker", false, &mirrors);
        holder
            .mirror_on("s1", None, None, &Origin::Local)
            .await
            .unwrap();
        assert_eq!(mirrors.holder("s1").as_deref(), Some("holder"));
        taker_account
            .fail_mirror
            .store(true, std::sync::atomic::Ordering::Relaxed);
        let answer = taker
            .execute(
                ControlCommand::MirrorSet {
                    space: "s1".into(),
                    on: true,
                    files: None,
                    limit: None,
                },
                &Origin::Local,
            )
            .await
            .unwrap();
        assert_eq!(answer["mirror"], "waiting");
        assert_eq!(mirrors.holder("s1").as_deref(), Some("holder"));
        assert!(holder.settings().mirrors.contains_key("s1"));
        // The taker waits for its role; only the old holder is active.
        assert!(taker.settings().mirrors.contains_key("s1"));
        assert!(!lock(&taker.active_mirrors).contains("s1"));
        holder.shutdown().await;
        taker.shutdown().await;
    }

    /// R7-4 residue: mirror_off tells a pending displaced holder to hand over, never leaving
    /// two mirrors behind.
    #[tokio::test]
    async fn mirror_off_hands_over_a_pending_previous_holder() {
        let root = tempfile::tempdir().unwrap();
        let bots = root.path().join("bots");
        let mirrors = Arc::new(HostMirrors::default());
        let (holder, holder_account) = open_host_bot(&bots, "holder", false, &mirrors);
        let (pending, _) = open_host_bot(&bots, "pending", false, &mirrors);
        holder
            .mirror_on("s1", None, None, &Origin::Local)
            .await
            .unwrap();
        let previous = mirrors
            .claim("s1", "pending", Arc::downgrade(&pending))
            .unwrap();
        assert!(Arc::ptr_eq(&previous, &holder));
        lock(&pending.pending_handover).insert("s1".into(), previous);
        pending.mirror_off("s1").await.unwrap();
        assert!(holder.settings().mirrors.is_empty());
        assert_eq!(mirror_calls(&holder_account, "s1"), [true, false]);
        assert_eq!(mirrors.holder("s1"), None);
        holder.shutdown().await;
        pending.shutdown().await;
    }

    /// R7-1: an owner of only the taker may not take another bot's Space; an owner of both may.
    #[tokio::test]
    async fn only_the_operator_or_an_owner_of_both_bots_takes_a_mirror() {
        let root = tempfile::tempdir().unwrap();
        let bots = root.path().join("bots");
        let mirrors = Arc::new(HostMirrors::default());
        let (holder, _) = open_host_bot(&bots, "holder", false, &mirrors);
        let (taker, taker_account) = open_host_bot(&bots, "taker", false, &mirrors);
        holder
            .mirror_on("s1", None, None, &Origin::Local)
            .await
            .unwrap();
        let owner = "cc".repeat(32);
        taker.add_owner(Owner::new(&owner, 1)).unwrap();
        let mirror = ControlCommand::MirrorSet {
            space: "s1".into(),
            on: true,
            files: None,
            limit: None,
        };
        let refused = taker
            .execute(mirror.clone(), &Origin::Owner(owner.clone()))
            .await
            .unwrap_err();
        assert_eq!(refused.code, "forbidden");
        assert_eq!(mirrors.holder("s1").as_deref(), Some("holder"));
        // Told that the owner owns the holder too, the takeover is allowed (and needs the role).
        holder.add_owner(Owner::new(&owner, 2)).unwrap();
        taker_account
            .fail_mirror
            .store(true, std::sync::atomic::Ordering::Relaxed);
        let waiting = taker
            .execute(mirror.clone(), &Origin::Owner(owner.clone()))
            .await
            .unwrap();
        assert_eq!(waiting["mirror"], "waiting");
        assert_eq!(mirrors.holder("s1").as_deref(), Some("holder"));
        taker_account
            .fail_mirror
            .store(false, std::sync::atomic::Ordering::Relaxed);
        let on = taker.execute(mirror, &Origin::Owner(owner)).await.unwrap();
        assert_eq!(on["mirror"], "on");
        assert_eq!(mirrors.holder("s1").as_deref(), Some("taker"));
        assert!(holder.settings().mirrors.is_empty());
        holder.shutdown().await;
        taker.shutdown().await;
    }

    /// R7-1: an owner's join defaults to standard when another bot already mirrors the Space.
    #[tokio::test]
    async fn an_owners_join_defaults_to_standard_for_a_held_space() {
        let root = tempfile::tempdir().unwrap();
        let bots = root.path().join("bots");
        let mirrors = Arc::new(HostMirrors::default());
        let (holder, _) = open_host_bot(&bots, "holder", false, &mirrors);
        let (joiner, _) = open_host_bot(&bots, "joiner", false, &mirrors);
        holder
            .mirror_on("s1", None, None, &Origin::Local)
            .await
            .unwrap();
        let owner = "dd".repeat(32);
        joiner.add_owner(Owner::new(&owner, 1)).unwrap();
        let joined = joiner
            .execute(
                ControlCommand::JoinSpace {
                    invite: "s1".into(),
                    mode: None,
                },
                &Origin::Owner(owner),
            )
            .await
            .unwrap();
        assert_eq!(joined["mode"], "standard");
        assert_eq!(mirrors.holder("s1").as_deref(), Some("holder"));
        assert!(!joiner.settings().mirrors.contains_key("s1"));
        holder.shutdown().await;
        joiner.shutdown().await;
    }

    #[tokio::test]
    async fn a_join_mirrors_on_a_server_and_is_standard_for_a_local_bot() {
        let root = tempfile::tempdir().unwrap();
        let bots = root.path().join("bots");
        let mirrors = Arc::new(HostMirrors::default());
        let (server, _) = open_host_bot(&bots, "server", false, &mirrors);
        let joined = server
            .execute(
                ControlCommand::JoinSpace {
                    invite: "s1".into(),
                    mode: None,
                },
                &Origin::Local,
            )
            .await
            .unwrap();
        assert_eq!(joined["mode"], "mirror");
        assert!(server.settings().mirrors.contains_key("s1"));
        let standard = server
            .execute(
                ControlCommand::JoinSpace {
                    invite: "s2".into(),
                    mode: Some(SpaceMode::Standard),
                },
                &Origin::Local,
            )
            .await
            .unwrap();
        assert_eq!(standard["mode"], "standard");
        assert!(!server.settings().mirrors.contains_key("s2"));
        let (local, local_account) = open_host_bot(&bots, "local", true, &mirrors);
        let joined = local
            .execute(
                ControlCommand::JoinSpace {
                    invite: "s3".into(),
                    mode: None,
                },
                &Origin::Local,
            )
            .await
            .unwrap();
        assert_eq!(joined["mode"], "standard");
        assert!(mirror_calls(&local_account, "s3").is_empty());
        server.shutdown().await;
        local.shutdown().await;
    }

    /// A mirror the account cannot turn on yet (no Mirror Space role) waits and is tried again.
    #[tokio::test]
    async fn a_mirror_waiting_for_its_role_is_tried_again() {
        let root = tempfile::tempdir().unwrap();
        let mirrors = Arc::new(HostMirrors::default());
        let (bot, account) = open_host_bot(&root.path().join("bots"), "b", false, &mirrors);
        // Let the startup reconciliation finish before the failed request.
        tokio::task::yield_now().await;
        account
            .fail_mirror
            .store(true, std::sync::atomic::Ordering::Relaxed);
        let answer = bot
            .mirror_on("s1", None, None, &Origin::Local)
            .await
            .unwrap();
        assert_eq!(answer["mirror"], "waiting");
        let status = bot
            .execute(ControlCommand::Status, &Origin::Local)
            .await
            .unwrap();
        assert_eq!(status["mirrorModes"]["s1"], "waiting");
        account
            .fail_mirror
            .store(false, std::sync::atomic::Ordering::Relaxed);
        let account_id = hub_core::ids::AccountId::from_bytes([1; 32]);
        let room_id = hub_core::ids::RoomId::from_bytes([2; 32]);
        account
            .changes
            .send(hub_app::StateInvalidation {
                sequence: 1,
                account_id,
                scopes: hub_app::BoundedInvalidationScopes::try_from_scopes([
                    hub_app::StateInvalidationScope::SpaceRoles { room_id },
                ])
                .unwrap(),
            })
            .unwrap();
        tokio::time::timeout(Duration::from_secs(2), async {
            while !lock(&bot.active_mirrors).contains("s1") {
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("the permission event must wake the mirror without a command or timer");
        let status = bot
            .execute(ControlCommand::Status, &Origin::Local)
            .await
            .unwrap();
        assert_eq!(status["mirrorModes"]["s1"], "on");
        bot.shutdown().await;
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
        bot.shutdown().await;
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
        bot.shutdown().await;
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
        bot.shutdown().await;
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
        bot.shutdown().await;
    }

    /// SRV-13: strangers' friend requests accepted while a pairing code is open never grow
    /// `bot.json` past what `Settings::load` reads back: the bot always opens again.
    #[tokio::test]
    async fn a_request_flood_in_a_pairing_window_never_bricks_the_bot() {
        let dir = tempfile::tempdir().unwrap();
        let (bot, _account) = open_bot(dir.path()).await;
        let mut dropped = Vec::new();
        for n in 0..10_000u64 {
            let account = format!("{n:064x}");
            dropped.extend(bot.note_pairing_accept(&account, 1_000 + n).unwrap());
        }
        let settings = Settings::load(bot.root()).expect("bot.json still loads");
        assert_eq!(settings.pairing_accepts.len(), MAX_PAIRING_ACCEPTS);
        assert_eq!(dropped.len(), 10_000 - MAX_PAIRING_ACCEPTS);
        assert_eq!(
            dropped[0],
            format!("{:064x}", 0),
            "the oldest accept goes first"
        );
        bot.shutdown().await;
    }

    /// N1: every bot of a host gets its own script user, and keeps it.
    #[test]
    fn two_bots_get_different_script_users() {
        let pool: Vec<String> = (1..=3).map(|n| format!("yappers-bot-{n}")).collect();
        let mut taken = BTreeSet::new();
        let freed = BTreeMap::new();
        let first = assign_script_user(&taken, &pool, &freed).unwrap();
        taken.insert(first.clone());
        let second = assign_script_user(&taken, &pool, &freed).unwrap();
        assert_ne!(first, second);
        taken.insert(second);
        taken.insert(pool[2].clone());
        assert_eq!(
            assign_script_user(&taken, &pool, &freed),
            None,
            "the pool is used up"
        );
        // A bot that left frees its user for the next one.
        taken.remove(&first);
        assert_eq!(assign_script_user(&taken, &pool, &freed), Some(first));
    }

    /// R7-2: a freed user is picked least-recently-freed, after never-used users.
    #[test]
    fn the_least_recently_freed_script_user_is_chosen() {
        let pool: Vec<String> = (1..=4).map(|n| format!("yappers-bot-{n}")).collect();
        let taken = BTreeSet::from([pool[0].clone()]);
        let mut freed = BTreeMap::new();
        freed.insert(pool[1].clone(), 30);
        freed.insert(pool[2].clone(), 10);
        assert_eq!(
            assign_script_user(&taken, &pool, &freed),
            Some(pool[3].clone()),
            "a never-used user comes first"
        );
        freed.insert(pool[3].clone(), 5);
        assert_eq!(
            assign_script_user(&taken, &pool, &freed),
            Some(pool[3].clone()),
            "the oldest freed user comes next"
        );
        freed.insert(pool[3].clone(), 40);
        assert_eq!(
            assign_script_user(&taken, &pool, &freed),
            Some(pool[2].clone())
        );
    }

    /// N1: a package is readable by its bot's group only; its temporary folder is private.
    #[cfg(unix)]
    #[test]
    fn a_bots_package_and_tmp_belong_to_its_script_user() {
        use std::os::unix::fs::{MetadataExt, PermissionsExt};
        let root = tempfile::tempdir().unwrap();
        let package = root.path().join("package");
        std::fs::create_dir_all(package.join("lib")).unwrap();
        std::fs::write(package.join("lib/bot.mjs"), "").unwrap();
        // The test's own ids stand in for the bot's user: chown to them needs no privilege.
        let own = std::fs::metadata(root.path()).unwrap();
        let run_as = crate::supervisor::RunAs {
            uid: own.uid(),
            gid: own.gid(),
        };
        crate::files::bot_readable_tree(&package, Some(run_as)).unwrap();
        let file = std::fs::metadata(package.join("lib/bot.mjs")).unwrap();
        assert_eq!(file.gid(), run_as.gid);
        assert_eq!(file.permissions().mode() & 0o777, 0o640);
        assert_eq!(
            std::fs::metadata(&package).unwrap().permissions().mode() & 0o777,
            0o750
        );
        let tmp = root.path().join("tmp");
        crate::files::bot_owned_directory(&tmp, Some(run_as)).unwrap();
        let tmp = std::fs::metadata(&tmp).unwrap();
        assert_eq!((tmp.uid(), tmp.gid()), (run_as.uid, run_as.gid));
        assert_eq!(tmp.permissions().mode() & 0o777, 0o700);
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

    /// The operator's kv limit is kept in the bot's settings, applies at once and after a
    /// reopen, and `default` goes back to the host's.
    #[tokio::test]
    async fn the_kv_limit_is_set_kept_and_reset() {
        let root = tempfile::tempdir().unwrap();
        let (bot, _account) = open_bot(root.path()).await;
        assert_eq!(bot.host().kv().limit(), Some(crate::kv::DEFAULT_LIMIT));
        assert_eq!(bot.storage()["kvLimit"], crate::kv::DEFAULT_LIMIT);
        bot.set_kv_limit(Some(parse_kv_limit("4G").unwrap()))
            .unwrap();
        assert_eq!(bot.host().kv().limit(), Some(4 << 30));
        bot.set_kv_limit(Some(parse_kv_limit("unlimited").unwrap()))
            .unwrap();
        assert_eq!(bot.host().kv().limit(), None);
        assert!(bot.storage()["kvLimit"].is_null());
        bot.shutdown().await;
        drop(bot);
        let (reopened, _account) = open_bot_again(root.path()).await;
        assert_eq!(reopened.host().kv().limit(), None, "kept across a reopen");
        reopened.set_kv_limit(None).unwrap();
        assert_eq!(reopened.host().kv().limit(), Some(crate::kv::DEFAULT_LIMIT));
        reopened.shutdown().await;
        assert_eq!(parse_kv_limit("256M").unwrap(), KvLimit::Bytes(256 << 20));
        assert!(parse_kv_limit("512K").is_err());
        assert!(parse_kv_limit("lots").is_err());
    }

    async fn open_bot_again(root: &Path) -> (Arc<Bot>, Arc<fake::FakeAccount>) {
        let bots = root.join("bots");
        let bot_root = bots.join("echo");
        let account = fake::FakeAccount::new(&bot_root.join(ACCOUNT_DIR));
        let bot = Bot::open(
            "echo",
            &bot_root,
            &bots,
            account.clone(),
            Limits::default(),
            false,
            Arc::default(),
        )
        .unwrap();
        (bot, account)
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
