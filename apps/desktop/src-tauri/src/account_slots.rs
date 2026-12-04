//! Account slots: the accounts root, its durable registry and the push route
//! snapshot.
//!
//! An accounts root `R` holds `accounts.json`, one complete data directory per
//! slot under `accounts/<slot>/`, and the mobile-only `push-routes.json`:
//!
//! ```text
//! R/
//!   accounts.json
//!   .hub.startup.lock
//!   .yappers-last-install
//!   push-routes.json
//!   accounts/
//!     <slot>/
//!     <slot>.moved-<stamp>/
//! ```
//!
//! A slot is 8 random bytes from the OS as 16 lowercase hex characters. It is
//! never derived from an account id, a key or a name, and it exists before its
//! account does. The registry is the only account list the host trusts; a
//! missing or unreadable one is rebuilt from the slot directories and logged.
//! Nothing here opens a store or talks to the platform.
//!
//! The registry also decides the startup picker: `autoOpen` names at most one
//! slot to open directly, and `unreadCount` is the badge the picker shows
//! without opening another account's store.

use std::{
    fs, io,
    path::{Path, PathBuf},
};

use hub_crypto::{EntropyError, EntropySource, OsEntropy};
use serde::{Deserialize, Serialize};

use crate::state::settings_file::{read_settings_file, write_settings_file};

/// The registry file directly under the accounts root.
pub const ACCOUNTS_FILE: &str = "accounts.json";
/// The directory holding one complete data directory per account.
pub const ACCOUNTS_DIRECTORY: &str = "accounts";
/// The mobile-only route snapshot the host writes for external push tooling. The
/// routed lookup itself is answered by the Rust host from the registry, not read
/// back from this file.
pub const PUSH_ROUTES_FILE: &str = "push-routes.json";
/// The registry schema version this build writes: baseline 1 (FC-17). A higher
/// version is a newer app's registry and is refused as "update the app", never rebuilt.
pub const REGISTRY_VERSION: u32 = 1;
/// Random bytes in a slot: 8, written as 16 lowercase hex characters.
pub const SLOT_BYTES: usize = 8;
/// Random bytes in a push route: 8, written as 16 lowercase hex characters.
pub const PUSH_ROUTE_BYTES: usize = 8;
/// The local name shown in the switcher, after trimming.
pub const MAX_LABEL_CHARS: usize = 32;
/// The cached profile display name, which the host refreshes while active.
pub const MAX_DISPLAY_NAME_CHARS: usize = 64;
/// The longest startup failure code the registry remembers.
pub const MAX_FAILURE_CODE_CHARS: usize = 64;
/// The optional switcher avatar in the slot's own directory.
pub const SWITCHER_AVATAR_FILE: &str = "switcher-avatar.png";
/// The largest switcher avatar accepted, already re-encoded.
pub const MAX_SWITCHER_AVATAR_BYTES: u64 = 16 * 1024;

/// The files a new-layout accounts root may hold beside `accounts/`.
const ROOT_FILES: &[&str] = &[
    ACCOUNTS_FILE,
    PUSH_ROUTES_FILE,
    "accounts.json.tmp",
    "push-routes.json.tmp",
    ".hub.startup.lock",
    ".yappers-last-install",
    ".start-fresh-confirmed",
    // A managed "Recover data": the next start moves the folder aside and leaves the request
    // the salvage screen reads.
    ".recover-data-confirmed",
    // A whole-device wipe committed but not finished; the start sweep consumes it.
    "accounts.wipe",
    // A wipe could not move the WebView profile before its window opened; the
    // next pre-window step retries it.
    "webview-profile.pending",
    // Slots whose page storage a wipe still owes a purge; the page reads it at boot.
    crate::web_storage_purge::WEB_STORAGE_PURGE_FILE,
    "web-storage-purge.json.tmp",
    // Each slot's page-storage namespace after a purge the page could not finish.
    crate::web_storage_purge::WEB_STORAGE_EPOCH_FILE,
    "web-storage-epochs.json.tmp",
    crate::web_storage_purge::WEB_STORAGE_EPOCH_FLOOR_FILE,
    "web-storage-epoch-floor.json.tmp",
    // The device-wide signed-catalog rollback floor, beside the accounts it covers.
    crate::state::STICKER_CATALOG_FLOOR_FILE,
];

/// What an accounts root holds before any store opens.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AccountLayout {
    /// Empty, or only the root files a first start creates: make a new slot.
    Fresh,
    /// `accounts.json` or `accounts/` exists: the new layout.
    Accounts,
    /// A pre-multi-account data directory at the root: Start fresh is needed.
    Legacy,
}

/// A slot id: 8 random bytes as 16 lowercase hex characters. Only text
/// [`is_slot_id`] accepts can build one, so `..`, separators and every other
/// string never reach a path or a registry lookup.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct SlotId(String);

impl SlotId {
    /// The id in `value`, or [`AccountSlotsError::UnknownSlot`] for anything
    /// that is not 16 lowercase hex characters.
    pub fn parse(value: &str) -> Result<Self, AccountSlotsError> {
        if is_slot_id(value) {
            Ok(Self(value.to_owned()))
        } else {
            Err(AccountSlotsError::UnknownSlot)
        }
    }

    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// What an account does while it is not the one in use (multi-account Seeder). A slot the app
/// password seals runs nothing whatever this says ([`crate::light_runtime::slot_is_eligible`]).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum WhileInactive {
    /// Nothing runs; push only.
    Off,
    /// The light runtime: DM and call ingress, the mailbox poll and notices.
    #[default]
    Light,
    /// The light runtime plus serving: Spaces, files, backups and the account's other devices.
    Seeder,
}

impl WhileInactive {
    /// The mode `value` names, as the page sends it.
    #[must_use]
    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "off" => Some(Self::Off),
            "light" => Some(Self::Light),
            "seeder" => Some(Self::Seeder),
            _ => None,
        }
    }
}

/// One account's registry entry, in display order.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AccountEntry {
    pub slot: String,
    /// The person's local name; empty means show `display_name`.
    pub label: String,
    /// A cache the host refreshes while this slot is active and ready.
    pub display_name: Option<String>,
    /// A cache the host refreshes while this slot is active and ready.
    pub account_id: Option<String>,
    pub created_at_ms: u64,
    pub last_active_at_ms: u64,
    /// The startup failure code of this slot's last open.
    pub last_failure: Option<String>,
    pub push_route: String,
    pub push_enabled: bool,
    pub push_waiting: bool,
    /// The one slot the app opens at the next start without showing the picker.
    pub auto_open: bool,
    /// New activity the host knows without opening the store: the picker's badge.
    pub unread_count: u32,
    /// What the account does while it is not the one in use.
    pub while_inactive: WhileInactive,
}

/// The whole registry, written durably through `state/settings_file.rs`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AccountRegistry {
    pub version: u32,
    pub active: String,
    pub accounts: Vec<AccountEntry>,
}

/// One entry of `push-routes.json`; the host writes it for external push tooling
/// and answers routed lookups from the registry.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PushRouteEntry {
    pub route: String,
    pub slot: String,
    pub label: String,
    pub notify: bool,
}

/// Why a registry or a requested change is invalid.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum RegistryError {
    #[error("unsupported account registry version")]
    UnsupportedVersion,
    #[error("account registry is empty")]
    Empty,
    #[error("account registry has an invalid active slot")]
    ActiveSlot,
    #[error("account registry has an invalid slot")]
    Slot,
    #[error("account registry repeats a slot")]
    DuplicateSlot,
    #[error("account registry has an invalid push route")]
    PushRoute,
    #[error("account registry repeats a push route")]
    DuplicatePushRoute,
    #[error("account registry has an invalid label")]
    Label,
    #[error("account registry has an invalid account id")]
    AccountId,
    #[error("account registry has an invalid display name")]
    DisplayName,
    #[error("account registry has an invalid failure code")]
    FailureCode,
    #[error("account registry marks more than one slot to open at start")]
    AutoOpen,
}

/// What the registry and slot layout operations can fail with.
#[derive(Debug, thiserror::Error)]
pub enum AccountSlotsError {
    #[error("the data directory holds a pre-multi-account store")]
    LegacyLayout,
    /// A newer app wrote the registry in a version this build does not read. The slot
    /// directories still hold every account; updating the app reads the registry.
    #[error("accounts.json was written by a newer app; update the app")]
    NeedsNewerApp,
    #[error("account slot is unknown")]
    UnknownSlot,
    #[error("account slot is active")]
    ActiveSlot,
    #[error("account label is invalid")]
    LabelInvalid,
    #[error(transparent)]
    Registry(#[from] RegistryError),
    #[error("account slots {operation} failed for {path}: {source}")]
    Io {
        operation: &'static str,
        path: PathBuf,
        #[source]
        source: io::Error,
    },
    #[error("operating-system entropy is unavailable")]
    Entropy,
}

/// The accounts root, its validated registry and the layout helpers.
pub struct AccountSlots {
    root: PathBuf,
    registry: AccountRegistry,
}

impl AccountSlots {
    /// Reads the layout and registry, repairs what is missing, and creates a
    /// first slot when the root is fresh. A legacy root is refused; the caller
    /// maps that to `store_schema_reset_required`.
    pub fn open(root: &Path, now_ms: u64) -> Result<Self, AccountSlotsError> {
        if inspect_layout(root)? == AccountLayout::Legacy {
            return Err(AccountSlotsError::LegacyLayout);
        }
        fs::create_dir_all(root)
            .map_err(|source| io_error("create the accounts root", root, source))?;
        let accounts_dir = root.join(ACCOUNTS_DIRECTORY);
        fs::create_dir_all(&accounts_dir)
            .map_err(|source| io_error("create the accounts directory", &accounts_dir, source))?;
        let directories = slot_directories(&accounts_dir)?;
        let path = registry_path(root);
        let loaded = match read_settings_file::<AccountRegistry>(&path) {
            Ok(Some(registry)) if registry.version > REGISTRY_VERSION => {
                return Err(AccountSlotsError::NeedsNewerApp);
            }
            Ok(Some(registry)) => match registry.validate() {
                Ok(()) => Some(registry),
                Err(error) => {
                    tracing::warn!(%error, "accounts registry is invalid; rebuilding it");
                    None
                }
            },
            Ok(None) => None,
            Err(crate::state::settings_file::SettingsFileError::NeedsNewerApp { .. }) => {
                return Err(AccountSlotsError::NeedsNewerApp);
            }
            Err(error) => {
                tracing::warn!(%error, "accounts registry is unreadable; rebuilding it");
                None
            }
        };
        let rebuilding = loaded.is_none();
        let mut registry = loaded.clone().unwrap_or(AccountRegistry {
            version: REGISTRY_VERSION,
            active: String::new(),
            accounts: Vec::new(),
        });
        let mut changed = rebuilding;
        changed |= reconcile(&mut registry, &accounts_dir, &directories, rebuilding)?;
        if registry.accounts.is_empty() {
            let entry = new_entry(create_slot_directory(&accounts_dir)?, now_ms)?;
            registry.accounts.push(entry);
            changed = true;
        }
        if !registry
            .accounts
            .iter()
            .any(|entry| entry.slot == registry.active)
        {
            registry.active = registry.accounts[0].slot.clone();
            changed = true;
        }
        registry.validate()?;
        if changed {
            write_registry(root, &registry)?;
        }
        Ok(Self {
            root: root.to_path_buf(),
            registry,
        })
    }

    #[must_use]
    pub fn root(&self) -> &Path {
        &self.root
    }

    #[must_use]
    pub fn accounts_dir(&self) -> PathBuf {
        self.root.join(ACCOUNTS_DIRECTORY)
    }

    #[must_use]
    pub fn registry(&self) -> &AccountRegistry {
        &self.registry
    }

    #[must_use]
    pub fn accounts(&self) -> &[AccountEntry] {
        &self.registry.accounts
    }

    #[must_use]
    pub fn active(&self) -> &AccountEntry {
        self.registry
            .accounts
            .iter()
            .find(|entry| entry.slot == self.registry.active)
            .expect("a validated registry names an existing active slot")
    }

    #[must_use]
    pub fn entry(&self, slot: &SlotId) -> Option<&AccountEntry> {
        self.registry
            .accounts
            .iter()
            .find(|entry| entry.slot == slot.as_str())
    }

    #[must_use]
    pub fn slot_dir(&self, slot: &SlotId) -> PathBuf {
        self.accounts_dir().join(slot.as_str())
    }

    #[must_use]
    pub fn avatar_path(&self, slot: &SlotId) -> PathBuf {
        self.slot_dir(slot).join(SWITCHER_AVATAR_FILE)
    }

    /// Whether the slot has a cached switcher avatar within its size bound.
    #[must_use]
    pub fn has_avatar(&self, slot: &SlotId) -> bool {
        fs::metadata(self.avatar_path(slot))
            .is_ok_and(|metadata| metadata.is_file() && metadata.len() <= MAX_SWITCHER_AVATAR_BYTES)
    }

    /// Creates a new empty slot and appends it to the registry. It does not
    /// become active; the swap commits that after the old account is down.
    pub fn create_slot(&mut self, now_ms: u64) -> Result<AccountEntry, AccountSlotsError> {
        let entry = new_entry(create_slot_directory(&self.accounts_dir())?, now_ms)?;
        self.registry.accounts.push(entry.clone());
        self.write()?;
        Ok(entry)
    }

    /// Commits the active choice durably: the previous account records when it
    /// was last used, and the new one stops waiting for a wake. A refused write
    /// restores the whole previous registry, so memory never names a slot the
    /// file does not.
    pub fn set_active(&mut self, slot: &SlotId, now_ms: u64) -> Result<(), AccountSlotsError> {
        let previous = self.registry.clone();
        if self.entry(slot).is_none() {
            return Err(AccountSlotsError::UnknownSlot);
        }
        if previous.active != slot.as_str()
            && let Some(entry) = self
                .registry
                .accounts
                .iter_mut()
                .find(|entry| entry.slot == previous.active)
        {
            entry.last_active_at_ms = now_ms;
        }
        self.registry.active = slot.as_str().to_owned();
        if let Some(entry) = self
            .registry
            .accounts
            .iter_mut()
            .find(|entry| entry.slot == slot.as_str())
        {
            entry.push_waiting = false;
            entry.unread_count = 0;
        }
        if let Err(error) = self.write() {
            self.registry = previous;
            return Err(error);
        }
        Ok(())
    }

    /// Records what `slot` does while it is not the one in use; the host's reconcile then starts
    /// or stops its runtime.
    pub fn set_while_inactive(
        &mut self,
        slot: &SlotId,
        mode: WhileInactive,
    ) -> Result<(), AccountSlotsError> {
        let entry = self
            .registry
            .accounts
            .iter_mut()
            .find(|entry| entry.slot == slot.as_str())
            .ok_or(AccountSlotsError::UnknownSlot)?;
        if entry.while_inactive == mode {
            return Ok(());
        }
        entry.while_inactive = mode;
        self.write()
    }

    /// Marks the one slot the next start opens directly, or clears the mark. At most one
    /// slot carries it: enabling one clears every other.
    pub fn set_auto_open(&mut self, slot: &SlotId, enabled: bool) -> Result<(), AccountSlotsError> {
        if self.entry(slot).is_none() {
            return Err(AccountSlotsError::UnknownSlot);
        }
        for entry in &mut self.registry.accounts {
            entry.auto_open = enabled && entry.slot == slot.as_str();
        }
        self.write()
    }

    /// Records the unread badge the host can show without opening this slot's store.
    pub fn set_unread_count(&mut self, slot: &SlotId, count: u32) -> Result<(), AccountSlotsError> {
        let entry = self
            .registry
            .accounts
            .iter_mut()
            .find(|entry| entry.slot == slot.as_str())
            .ok_or(AccountSlotsError::UnknownSlot)?;
        if entry.unread_count == count {
            return Ok(());
        }
        entry.unread_count = count;
        self.write()
    }

    /// Marks a routed wake: the slot waits for its person and its badge gains the wake.
    pub fn mark_push_wake(&mut self, slot: &SlotId) -> Result<(), AccountSlotsError> {
        self.mark_activity(slot, 1)
    }

    /// Adds new activity a light runtime observed: the slot waits for its person and its badge
    /// gains `count`, so a batch is one durable write rather than one per message.
    pub fn mark_light_activity(
        &mut self,
        slot: &SlotId,
        count: u32,
    ) -> Result<(), AccountSlotsError> {
        self.mark_activity(slot, count)
    }

    fn mark_activity(&mut self, slot: &SlotId, count: u32) -> Result<(), AccountSlotsError> {
        let entry = self
            .registry
            .accounts
            .iter_mut()
            .find(|entry| entry.slot == slot.as_str())
            .ok_or(AccountSlotsError::UnknownSlot)?;
        entry.push_waiting = true;
        entry.unread_count = entry.unread_count.saturating_add(count);
        self.write()
    }

    /// The slot the next start opens directly: the single `autoOpen` slot, else the only
    /// slot that holds an account, else, when no slot holds one, the never-onboarded slot
    /// (the active one first), so a fresh install or a first launch cut short resumes its
    /// onboarding instead of listing an unnamed account; else none (the picker).
    #[must_use]
    pub fn startup_slot(&self) -> Option<SlotId> {
        let marked = self
            .registry
            .accounts
            .iter()
            .filter(|entry| entry.auto_open)
            .collect::<Vec<_>>();
        if let [entry] = marked.as_slice() {
            return SlotId::parse(&entry.slot).ok();
        }
        let ready = self
            .registry
            .accounts
            .iter()
            .filter(|entry| entry.account_id.is_some())
            .collect::<Vec<_>>();
        match ready.as_slice() {
            [entry] => SlotId::parse(&entry.slot).ok(),
            [] => self
                .registry
                .accounts
                .iter()
                .find(|entry| entry.slot == self.registry.active)
                .or_else(|| self.registry.accounts.first())
                .and_then(|entry| SlotId::parse(&entry.slot).ok()),
            _ => None,
        }
    }

    /// Renames a slot for this device. The label is trimmed and must be at
    /// most [`MAX_LABEL_CHARS`] characters with no control characters.
    pub fn rename(&mut self, slot: &SlotId, label: &str) -> Result<(), AccountSlotsError> {
        let label = label.trim();
        validate_label(label)?;
        let entry = self
            .registry
            .accounts
            .iter_mut()
            .find(|entry| entry.slot == slot.as_str())
            .ok_or(AccountSlotsError::UnknownSlot)?;
        entry.label = label.to_owned();
        self.write()
    }

    /// Records what an open of `slot` found: its identity cache, its display
    /// name and its last failure code (`None` after a good open).
    pub fn record_open(
        &mut self,
        slot: &SlotId,
        account_id: Option<&str>,
        display_name: Option<&str>,
        failure: Option<&str>,
    ) -> Result<(), AccountSlotsError> {
        validate_account_id(account_id)?;
        validate_display_name(display_name)?;
        validate_failure_code(failure)?;
        let entry = self
            .registry
            .accounts
            .iter_mut()
            .find(|entry| entry.slot == slot.as_str())
            .ok_or(AccountSlotsError::UnknownSlot)?;
        entry.account_id = account_id.map(str::to_owned);
        entry.display_name = display_name.map(str::to_owned);
        entry.last_failure = failure.map(str::to_owned);
        self.write()
    }

    /// Records this slot's push choice.
    pub fn set_push_enabled(
        &mut self,
        slot: &SlotId,
        enabled: bool,
    ) -> Result<(), AccountSlotsError> {
        let entry = self
            .registry
            .accounts
            .iter_mut()
            .find(|entry| entry.slot == slot.as_str())
            .ok_or(AccountSlotsError::UnknownSlot)?;
        entry.push_enabled = enabled;
        self.write()
    }

    /// Drops the slots a start sweep finished wiping. When the active slot is
    /// one of them, the first remaining slot takes its place; with none left,
    /// a new empty slot is created. One durable write.
    pub fn finish_start_sweep(
        &mut self,
        wiped: &[SlotId],
        now_ms: u64,
    ) -> Result<SlotId, AccountSlotsError> {
        let before = self.registry.accounts.len();
        self.registry
            .accounts
            .retain(|entry| !wiped.iter().any(|slot| entry.slot == slot.as_str()));
        let mut changed = self.registry.accounts.len() != before;
        if changed
            && !self
                .registry
                .accounts
                .iter()
                .any(|entry| entry.slot == self.registry.active)
        {
            self.registry.active = self
                .registry
                .accounts
                .first()
                .map(|entry| entry.slot.clone())
                .unwrap_or_default();
        }
        if self.registry.accounts.is_empty() {
            let entry = new_entry(create_slot_directory(&self.accounts_dir())?, now_ms)?;
            self.registry.active = entry.slot.clone();
            self.registry.accounts.push(entry);
            changed = true;
        }
        if changed {
            self.write()?;
        }
        SlotId::parse(&self.registry.active)
    }

    /// Forgets a non-active slot in the registry. Its directory is wiped by
    /// the caller, after the registry no longer opens it.
    pub fn remove_inactive(&mut self, slot: &SlotId) -> Result<AccountEntry, AccountSlotsError> {
        if slot.as_str() == self.registry.active {
            return Err(AccountSlotsError::ActiveSlot);
        }
        let index = self
            .registry
            .accounts
            .iter()
            .position(|entry| entry.slot == slot.as_str())
            .ok_or(AccountSlotsError::UnknownSlot)?;
        let entry = self.registry.accounts.remove(index);
        self.write()?;
        Ok(entry)
    }

    /// The real slot-named directories under `accounts/` that the registry
    /// does not name: what a removal cut short between dropping the entry and
    /// wiping leaves behind. Pure logic; a start passes each path to
    /// `hub_app::wipe_closed_data_dir` before any store opens.
    pub fn unlisted_slot_dirs(&self) -> Result<Vec<PathBuf>, AccountSlotsError> {
        let accounts_dir = self.accounts_dir();
        Ok(slot_directories(&accounts_dir)?
            .into_iter()
            .filter(|slot| {
                !self
                    .registry
                    .accounts
                    .iter()
                    .any(|entry| &entry.slot == slot)
            })
            .map(|slot| accounts_dir.join(slot))
            .collect())
    }

    /// The native route list. Every slot keeps its route; `notify` is its push
    /// choice, so "some slot has push on" is any `notify` in this list.
    #[must_use]
    pub fn push_routes(&self) -> Vec<PushRouteEntry> {
        self.registry
            .accounts
            .iter()
            .map(|entry| PushRouteEntry {
                route: entry.push_route.clone(),
                slot: entry.slot.clone(),
                // Native notices may appear on a locked screen: the local label only, never
                // the account's display name.
                label: entry.label.clone(),
                notify: entry.push_enabled,
            })
            .collect()
    }

    /// Rewrites the `push-routes.json` snapshot external push tooling reads.
    pub fn write_push_routes(&self) -> Result<(), AccountSlotsError> {
        let path = self.root.join(PUSH_ROUTES_FILE);
        write_settings_file(&path, &self.push_routes())
            .map_err(|source| io_error("write push routes", &path, source))
    }

    fn write(&self) -> Result<(), AccountSlotsError> {
        write_registry(&self.root, &self.registry)
    }
}

impl AccountRegistry {
    /// The schema and the values the host depends on: one active slot, unique
    /// slots and routes, bounded names, codes and identity strings.
    pub fn validate(&self) -> Result<(), RegistryError> {
        if self.version != REGISTRY_VERSION {
            return Err(RegistryError::UnsupportedVersion);
        }
        if self.accounts.is_empty() {
            return Err(RegistryError::Empty);
        }
        let mut slots = std::collections::BTreeSet::new();
        let mut routes = std::collections::BTreeSet::new();
        let mut auto_open = 0;
        for entry in &self.accounts {
            if !is_slot_id(&entry.slot) {
                return Err(RegistryError::Slot);
            }
            if !slots.insert(entry.slot.as_str()) {
                return Err(RegistryError::DuplicateSlot);
            }
            if entry.auto_open {
                auto_open += 1;
            }
            if !is_slot_id(&entry.push_route) {
                return Err(RegistryError::PushRoute);
            }
            if !routes.insert(entry.push_route.as_str()) {
                return Err(RegistryError::DuplicatePushRoute);
            }
            validate_label(&entry.label).map_err(|_| RegistryError::Label)?;
            validate_display_name(entry.display_name.as_deref())
                .map_err(|_| RegistryError::DisplayName)?;
            validate_account_id(entry.account_id.as_deref())
                .map_err(|_| RegistryError::AccountId)?;
            validate_failure_code(entry.last_failure.as_deref())
                .map_err(|_| RegistryError::FailureCode)?;
        }
        if !self.accounts.iter().any(|entry| entry.slot == self.active) {
            return Err(RegistryError::ActiveSlot);
        }
        if auto_open > 1 {
            return Err(RegistryError::AutoOpen);
        }
        Ok(())
    }
}

/// Classifies the root without changing it.
pub fn inspect_layout(root: &Path) -> Result<AccountLayout, AccountSlotsError> {
    let entries = match fs::read_dir(root) {
        Ok(entries) => entries,
        Err(source) if source.kind() == io::ErrorKind::NotFound => {
            return Ok(AccountLayout::Fresh);
        }
        Err(source) => return Err(io_error("read the accounts root", root, source)),
    };
    let mut new_layout = false;
    let mut legacy = false;
    for entry in entries {
        let entry = entry.map_err(|source| io_error("read the accounts root", root, source))?;
        let Some(name) = entry.file_name().to_str().map(str::to_owned) else {
            legacy = true;
            continue;
        };
        if name == ACCOUNTS_FILE || name == ACCOUNTS_DIRECTORY {
            new_layout = true;
        } else if !ROOT_FILES.contains(&name.as_str()) {
            legacy = true;
        }
    }
    if new_layout {
        Ok(AccountLayout::Accounts)
    } else if legacy {
        Ok(AccountLayout::Legacy)
    } else {
        Ok(AccountLayout::Fresh)
    }
}

/// Generates a slot id from the OS: 8 random bytes, never a key or an id.
pub fn generate_slot_id() -> Result<String, AccountSlotsError> {
    generate_slot_id_with(&mut OsEntropy)
}

fn generate_slot_id_with(entropy: &mut impl EntropySource) -> Result<String, AccountSlotsError> {
    random_hex::<SLOT_BYTES>(entropy)
}

/// Generates a push route from the OS: 8 random bytes, never a key or an id.
pub fn generate_push_route() -> Result<String, AccountSlotsError> {
    generate_push_route_with(&mut OsEntropy)
}

fn generate_push_route_with(entropy: &mut impl EntropySource) -> Result<String, AccountSlotsError> {
    random_hex::<PUSH_ROUTE_BYTES>(entropy)
}

fn random_hex<const N: usize>(
    entropy: &mut impl EntropySource,
) -> Result<String, AccountSlotsError> {
    let mut bytes = [0_u8; N];
    entropy.fill(&mut bytes).map_err(|error: EntropyError| {
        tracing::warn!(%error, "account slot entropy is unavailable");
        AccountSlotsError::Entropy
    })?;
    Ok(data_encoding::HEXLOWER.encode(&bytes))
}

/// Whether `value` is a slot or route: 16 lowercase hex characters.
#[must_use]
pub fn is_slot_id(value: &str) -> bool {
    value.len() == SLOT_BYTES * 2
        && value
            .bytes()
            .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
}

fn registry_path(root: &Path) -> PathBuf {
    root.join(ACCOUNTS_FILE)
}

fn write_registry(root: &Path, registry: &AccountRegistry) -> Result<(), AccountSlotsError> {
    let path = registry_path(root);
    write_settings_file(&path, registry)
        .map_err(|source| io_error("write the accounts registry", &path, source))
}

fn new_entry(slot: String, created_at_ms: u64) -> Result<AccountEntry, AccountSlotsError> {
    Ok(AccountEntry {
        slot,
        label: String::new(),
        display_name: None,
        account_id: None,
        created_at_ms,
        last_active_at_ms: 0,
        last_failure: None,
        push_route: generate_push_route()?,
        push_enabled: false,
        push_waiting: false,
        auto_open: false,
        unread_count: 0,
        while_inactive: WhileInactive::default(),
    })
}

fn create_slot_directory(accounts_dir: &Path) -> Result<String, AccountSlotsError> {
    for _ in 0..16 {
        let slot = generate_slot_id()?;
        let directory = accounts_dir.join(&slot);
        match fs::create_dir(&directory) {
            Ok(()) => return Ok(slot),
            Err(source) if source.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(source) => return Err(io_error("create an account slot", &directory, source)),
        }
    }
    Err(io_error(
        "create an account slot",
        accounts_dir,
        io::Error::new(io::ErrorKind::AlreadyExists, "no free slot id"),
    ))
}

fn slot_directories(accounts_dir: &Path) -> Result<Vec<String>, AccountSlotsError> {
    let entries = match fs::read_dir(accounts_dir) {
        Ok(entries) => entries,
        Err(source) if source.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(source) => {
            return Err(io_error(
                "read the accounts directory",
                accounts_dir,
                source,
            ));
        }
    };
    let mut slots = Vec::new();
    for entry in entries {
        let entry = entry
            .map_err(|source| io_error("read the accounts directory", accounts_dir, source))?;
        let Some(slot) = entry.file_name().to_str().map(str::to_owned) else {
            continue;
        };
        if !is_slot_id(&slot) {
            continue;
        }
        let metadata = fs::symlink_metadata(entry.path())
            .map_err(|source| io_error("read an account slot", &entry.path(), source))?;
        if is_real_directory(&metadata) {
            slots.push(slot);
        }
    }
    slots.sort();
    slots.dedup();
    Ok(slots)
}

/// Brings the registry in line with the directories: the active slot's missing
/// directory is recreated empty, and an inactive slot whose directory is gone
/// is dropped. Only a rebuild adopts directories the registry did not name,
/// and never one whose removal wipe is pending: that stays unlisted for the
/// start sweep. A valid registry ignores an extra one, so a removal crash
/// cannot resurrect it.
fn reconcile(
    registry: &mut AccountRegistry,
    accounts_dir: &Path,
    directories: &[String],
    adopt_unknown: bool,
) -> Result<bool, AccountSlotsError> {
    let mut changed = false;
    let active = registry.active.clone();
    registry.accounts.retain(|entry| {
        if entry.slot == active || directories.iter().any(|slot| slot == &entry.slot) {
            true
        } else {
            tracing::warn!(slot = %entry.slot, "dropping an account slot whose directory is gone");
            changed = true;
            false
        }
    });
    if !active.is_empty() && !registry.accounts.iter().any(|entry| entry.slot == active) {
        // A recreated active slot keeps the age its entry had; there is none
        // here, so it is new to the registry and keeps the rebuild's 0.
        let entry = new_entry(active.clone(), 0)?;
        registry.accounts.push(entry);
        changed = true;
    }
    if !active.is_empty() {
        let directory = accounts_dir.join(&active);
        match fs::symlink_metadata(&directory) {
            Ok(metadata) if is_real_directory(&metadata) => {}
            Ok(_) => {
                // A file, symlink or junction where the active slot should be
                // must not stop every start. Leave it alone (nothing real is
                // there to wipe), drop the entry, and start another account.
                tracing::warn!(
                    slot = %active,
                    path = %directory.display(),
                    "the active account slot is not a real directory; dropping it"
                );
                let next = registry
                    .accounts
                    .iter()
                    .position(|entry| entry.slot == active);
                registry.accounts.retain(|entry| entry.slot != active);
                if let Some(next) = next
                    && !registry.accounts.is_empty()
                {
                    registry.active = registry.accounts[next % registry.accounts.len()]
                        .slot
                        .clone();
                }
                changed = true;
            }
            Err(source) if source.kind() == io::ErrorKind::NotFound => {
                fs::create_dir(&directory).map_err(|source| {
                    io_error("recreate the active account slot", &directory, source)
                })?;
                changed = true;
            }
            Err(source) => {
                return Err(io_error("read the active account slot", &directory, source));
            }
        }
    }
    if adopt_unknown {
        for slot in directories {
            if registry.accounts.iter().any(|entry| &entry.slot == slot) {
                continue;
            }
            if hub_app::wipe_pending(&accounts_dir.join(slot)) {
                tracing::warn!(
                    slot = %slot,
                    "not adopting an account slot whose removal wipe is pending"
                );
                continue;
            }
            // A slot adopted from its directory has no known age: it keeps 0.
            let entry = new_entry(slot.clone(), 0)?;
            registry.accounts.push(entry);
            changed = true;
        }
    }
    Ok(changed)
}

fn validate_label(label: &str) -> Result<(), AccountSlotsError> {
    if label != label.trim()
        || label.chars().count() > MAX_LABEL_CHARS
        || label.chars().any(char::is_control)
    {
        return Err(AccountSlotsError::LabelInvalid);
    }
    Ok(())
}

fn validate_display_name(display_name: Option<&str>) -> Result<(), AccountSlotsError> {
    if display_name.is_some_and(|name| {
        name.chars().count() > MAX_DISPLAY_NAME_CHARS || name.chars().any(char::is_control)
    }) {
        return Err(AccountSlotsError::Registry(RegistryError::DisplayName));
    }
    Ok(())
}

fn validate_account_id(account_id: Option<&str>) -> Result<(), AccountSlotsError> {
    if account_id.is_some_and(|account_id| {
        account_id.len() != 64
            || !account_id
                .bytes()
                .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
    }) {
        return Err(AccountSlotsError::Registry(RegistryError::AccountId));
    }
    Ok(())
}

fn validate_failure_code(failure: Option<&str>) -> Result<(), AccountSlotsError> {
    if failure.is_some_and(|failure| {
        failure.is_empty()
            || failure.chars().count() > MAX_FAILURE_CODE_CHARS
            || !failure
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_')
    }) {
        return Err(AccountSlotsError::Registry(RegistryError::FailureCode));
    }
    Ok(())
}

pub(crate) fn is_real_directory(metadata: &fs::Metadata) -> bool {
    let file_type = metadata.file_type();
    #[cfg(windows)]
    {
        use std::os::windows::fs::FileTypeExt;
        file_type.is_dir() && !file_type.is_symlink() && !file_type.is_symlink_dir()
    }
    #[cfg(not(windows))]
    {
        file_type.is_dir() && !file_type.is_symlink()
    }
}

fn io_error(operation: &'static str, path: &Path, source: io::Error) -> AccountSlotsError {
    AccountSlotsError::Io {
        operation,
        path: path.to_path_buf(),
        source,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct PatternEntropy(u8);

    impl EntropySource for PatternEntropy {
        fn fill(&mut self, output: &mut [u8]) -> Result<(), EntropyError> {
            for byte in output {
                *byte = self.0;
                self.0 = self.0.wrapping_add(1);
            }
            Ok(())
        }
    }

    fn entry(slot: &str, route: &str) -> AccountEntry {
        AccountEntry {
            slot: slot.to_owned(),
            label: String::new(),
            display_name: None,
            account_id: None,
            created_at_ms: 0,
            last_active_at_ms: 0,
            last_failure: None,
            push_route: route.to_owned(),
            push_enabled: false,
            push_waiting: false,
            auto_open: false,
            unread_count: 0,
            while_inactive: WhileInactive::default(),
        }
    }

    fn registry(active: &str, entries: Vec<AccountEntry>) -> AccountRegistry {
        AccountRegistry {
            version: REGISTRY_VERSION,
            active: active.to_owned(),
            accounts: entries,
        }
    }

    fn slot(value: &str) -> SlotId {
        SlotId::parse(value).unwrap()
    }

    /// P8: slot and route generation takes only the entropy it is given.
    #[test]
    fn slot_and_route_generation_uses_only_the_entropy_given() {
        assert_eq!(
            generate_slot_id_with(&mut PatternEntropy(0)).unwrap(),
            "0001020304050607"
        );
        assert_eq!(
            generate_slot_id_with(&mut PatternEntropy(0xf8)).unwrap(),
            "f8f9fafbfcfdfeff"
        );
        assert_eq!(
            generate_push_route_with(&mut PatternEntropy(0x10)).unwrap(),
            "1011121314151617"
        );
        assert_ne!(
            generate_slot_id_with(&mut PatternEntropy(0)).unwrap(),
            generate_slot_id_with(&mut PatternEntropy(1)).unwrap()
        );
    }

    /// Item 2: only 16 lowercase hex characters build a slot, so page text
    /// such as `..` or a separator can never reach a path or registry lookup.
    #[test]
    fn only_slot_id_text_builds_a_slot() {
        for bad in [
            "..",
            "../x",
            "a/b",
            "a\\b",
            "/tmp/x",
            "C:\\x",
            "000102030405060",
            "00010203040506070",
            "000102030405060A",
            "",
        ] {
            assert!(
                matches!(SlotId::parse(bad), Err(AccountSlotsError::UnknownSlot)),
                "{bad:?} must not build a slot"
            );
        }

        let root = tempfile::tempdir().unwrap();
        let slots = AccountSlots::open(root.path(), 0).unwrap();
        let valid = slot(&slots.active().slot);
        assert_eq!(valid.as_str(), slots.active().slot);
        assert!(slots.slot_dir(&valid).starts_with(slots.accounts_dir()));
    }

    /// Item 3: a slot created now records when, and a slot a rebuild adopts
    /// from its directory has no known age.
    #[test]
    fn a_created_slot_records_its_creation_time_and_a_rebuilt_one_keeps_zero() {
        let root = tempfile::tempdir().unwrap();
        let mut slots = AccountSlots::open(root.path(), 1_800_000_000_000).unwrap();
        assert_eq!(slots.active().created_at_ms, 1_800_000_000_000);
        let created = slots.create_slot(1_800_000_001_000).unwrap();
        assert_eq!(created.created_at_ms, 1_800_000_001_000);
        assert_eq!(
            slots.entry(&slot(&created.slot)).unwrap().created_at_ms,
            1_800_000_001_000
        );

        let rebuilt_root = tempfile::tempdir().unwrap();
        fs::create_dir_all(
            rebuilt_root
                .path()
                .join(ACCOUNTS_DIRECTORY)
                .join("0001020304050607"),
        )
        .unwrap();
        let rebuilt = AccountSlots::open(rebuilt_root.path(), 1_800_000_002_000).unwrap();
        assert_eq!(rebuilt.active().slot, "0001020304050607");
        assert_eq!(rebuilt.active().created_at_ms, 0);
    }

    /// Item 4: a directory a removal left behind is listed for the start
    /// sweep, and a valid registry never adopts it again.
    #[test]
    fn an_unlisted_slot_left_by_a_cut_short_removal_is_listed_and_never_adopted() {
        let root = tempfile::tempdir().unwrap();
        let mut slots = AccountSlots::open(root.path(), 0).unwrap();
        let kept = slots.active().slot.clone();
        let removed = slots.create_slot(0).unwrap().slot;
        slots.remove_inactive(&slot(&removed)).unwrap();
        let left = slots.slot_dir(&slot(&removed));
        fs::write(left.join("deadhand.wipe"), b"HUBWIPE1").unwrap();

        assert_eq!(slots.unlisted_slot_dirs().unwrap(), vec![left.clone()]);

        let reopened = AccountSlots::open(root.path(), 0).unwrap();
        assert!(reopened.entry(&slot(&removed)).is_none());
        assert_eq!(reopened.accounts().len(), 1);
        assert_eq!(reopened.active().slot, kept);
        assert_eq!(reopened.unlisted_slot_dirs().unwrap(), vec![left]);
    }

    /// M-1: a rebuild never adopts a slot a removal left between dropping its
    /// registry entry and wiping it; it stays unlisted for the start sweep.
    #[test]
    fn a_rebuild_leaves_a_slot_with_a_pending_wipe_unlisted() {
        for marker in ["deadhand.wipe", "deadhand.wipe-incomplete"] {
            let root = tempfile::tempdir().unwrap();
            let accounts = root.path().join(ACCOUNTS_DIRECTORY);
            let kept = accounts.join("0001020304050607");
            let pending = accounts.join("1011121314151617");
            fs::create_dir_all(&kept).unwrap();
            fs::create_dir_all(&pending).unwrap();
            fs::write(pending.join(marker), b"HUBWIPE1").unwrap();

            let slots = AccountSlots::open(root.path(), 0).unwrap();
            assert_eq!(slots.accounts().len(), 1, "{marker}");
            assert_eq!(slots.active().slot, "0001020304050607", "{marker}");
            assert_eq!(
                slots.unlisted_slot_dirs().unwrap(),
                vec![pending.clone()],
                "{marker}"
            );
        }
    }

    #[cfg(unix)]
    #[test]
    fn an_unlisted_slot_symlink_is_never_listed() {
        let root = tempfile::tempdir().unwrap();
        let slots = AccountSlots::open(root.path(), 0).unwrap();
        let outside = tempfile::tempdir().unwrap();
        std::os::unix::fs::symlink(
            outside.path(),
            slots.accounts_dir().join("1011121314151617"),
        )
        .unwrap();

        assert!(slots.unlisted_slot_dirs().unwrap().is_empty());
    }

    #[cfg(windows)]
    #[test]
    fn an_unlisted_slot_junction_is_never_listed() {
        let root = tempfile::tempdir().unwrap();
        let slots = AccountSlots::open(root.path(), 0).unwrap();
        let outside = tempfile::tempdir().unwrap();
        let junction = slots.accounts_dir().join("1011121314151617");
        let created = std::process::Command::new("cmd")
            .args(["/C", "mklink", "/J"])
            .arg(&junction)
            .arg(outside.path())
            .output()
            .unwrap();
        assert!(created.status.success());

        assert!(slots.unlisted_slot_dirs().unwrap().is_empty());
        fs::remove_dir(&junction).unwrap();
    }

    /// Multi-account Seeder: every account starts at Light, never Seeder; the choice is kept per
    /// account, written as the page names it, and an unknown slot or mode is refused.
    #[test]
    fn the_while_inactive_mode_starts_at_light_and_persists_per_account() {
        let root = tempfile::tempdir().unwrap();
        let mut slots = AccountSlots::open(root.path(), 0).unwrap();
        let first = slot(&slots.accounts()[0].slot);
        let second = slot(&slots.create_slot(1).unwrap().slot);
        assert_eq!(
            slots.entry(&first).unwrap().while_inactive,
            WhileInactive::Light
        );
        slots
            .set_while_inactive(&second, WhileInactive::Seeder)
            .unwrap();
        let reopened = AccountSlots::open(root.path(), 0).unwrap();
        assert_eq!(
            reopened.entry(&first).unwrap().while_inactive,
            WhileInactive::Light
        );
        assert_eq!(
            reopened.entry(&second).unwrap().while_inactive,
            WhileInactive::Seeder
        );
        assert!(matches!(
            slots.set_while_inactive(&slot("ffffffffffffffff"), WhileInactive::Off),
            Err(AccountSlotsError::UnknownSlot)
        ));
        assert_eq!(WhileInactive::parse("seeder"), Some(WhileInactive::Seeder));
        assert_eq!(WhileInactive::parse("full"), None);
    }

    /// P8: the registry schema denies unknown fields and bounded values.
    #[test]
    fn the_registry_schema_is_strict_and_bounded() {
        let valid = registry(
            "0001020304050607",
            vec![entry("0001020304050607", "1011121314151617")],
        );
        valid.validate().unwrap();
        let encoded = serde_json::to_string(&valid).unwrap();
        assert_eq!(
            serde_json::from_str::<AccountRegistry>(&encoded).unwrap(),
            valid
        );

        for unknown in [
            encoded.replace("{", "{\"extra\":1,"),
            encoded.replace(
                "\"slot\":\"0001020304050607\"",
                "\"slot\":\"0001020304050607\",\"extra\":1",
            ),
        ] {
            assert!(serde_json::from_str::<AccountRegistry>(&unknown).is_err());
        }

        let mut wrong_version = valid.clone();
        wrong_version.version = REGISTRY_VERSION + 1;
        assert_eq!(
            wrong_version.validate(),
            Err(RegistryError::UnsupportedVersion)
        );

        let mut bad_slot = valid.clone();
        bad_slot.accounts[0].slot = "000102030405060G".to_owned();
        assert_eq!(bad_slot.validate(), Err(RegistryError::Slot));

        let mut bad_route = valid.clone();
        bad_route.accounts[0].push_route = "short".to_owned();
        assert_eq!(bad_route.validate(), Err(RegistryError::PushRoute));

        let mut duplicate_slot = valid.clone();
        duplicate_slot
            .accounts
            .push(entry("0001020304050607", "2021222324252627"));
        assert_eq!(duplicate_slot.validate(), Err(RegistryError::DuplicateSlot));

        let mut duplicate_route = valid.clone();
        duplicate_route
            .accounts
            .push(entry("3031323334353637", "1011121314151617"));
        assert_eq!(
            duplicate_route.validate(),
            Err(RegistryError::DuplicatePushRoute)
        );

        let mut long_label = valid.clone();
        long_label.accounts[0].label = "x".repeat(MAX_LABEL_CHARS + 1);
        assert_eq!(long_label.validate(), Err(RegistryError::Label));

        let mut control_label = valid.clone();
        control_label.accounts[0].label = "two\nlines".to_owned();
        assert_eq!(control_label.validate(), Err(RegistryError::Label));

        let mut long_name = valid.clone();
        long_name.accounts[0].display_name = Some("x".repeat(MAX_DISPLAY_NAME_CHARS + 1));
        assert_eq!(long_name.validate(), Err(RegistryError::DisplayName));

        let mut bad_account = valid.clone();
        bad_account.accounts[0].account_id = Some("xyz".to_owned());
        assert_eq!(bad_account.validate(), Err(RegistryError::AccountId));

        let mut bad_failure = valid;
        bad_failure.accounts[0].last_failure = Some("not a code".to_owned());
        assert_eq!(bad_failure.validate(), Err(RegistryError::FailureCode));
    }

    #[test]
    fn the_root_layout_is_classified_before_anything_opens() {
        let root = tempfile::tempdir().unwrap();
        assert_eq!(inspect_layout(root.path()).unwrap(), AccountLayout::Fresh);
        fs::write(root.path().join(".hub.startup.lock"), b"").unwrap();
        assert_eq!(inspect_layout(root.path()).unwrap(), AccountLayout::Fresh);
        fs::write(root.path().join(".recover-data-confirmed"), b"").unwrap();
        assert_eq!(
            inspect_layout(root.path()).unwrap(),
            AccountLayout::Fresh,
            "a managed recover marker is a known root file, not old data"
        );
        fs::remove_file(root.path().join(".recover-data-confirmed")).unwrap();
        fs::write(root.path().join("web-storage-purge.json"), b"[]").unwrap();
        assert_eq!(
            inspect_layout(root.path()).unwrap(),
            AccountLayout::Fresh,
            "a pending page storage purge is a known root file, not old data"
        );
        fs::remove_file(root.path().join("web-storage-purge.json")).unwrap();
        fs::write(
            root.path().join(crate::state::STICKER_CATALOG_FLOOR_FILE),
            b"{}",
        )
        .unwrap();
        assert_eq!(
            inspect_layout(root.path()).unwrap(),
            AccountLayout::Fresh,
            "the sticker catalog floor is a known root file, not old data"
        );
        fs::remove_file(root.path().join(crate::state::STICKER_CATALOG_FLOOR_FILE)).unwrap();
        fs::write(root.path().join("hub.redb"), b"old store").unwrap();
        assert_eq!(inspect_layout(root.path()).unwrap(), AccountLayout::Legacy);
        fs::remove_file(root.path().join("hub.redb")).unwrap();
        fs::create_dir(root.path().join(ACCOUNTS_DIRECTORY)).unwrap();
        assert_eq!(
            inspect_layout(root.path()).unwrap(),
            AccountLayout::Accounts
        );
        assert!(AccountSlots::open(root.path(), 0).is_ok());
    }

    #[test]
    fn a_legacy_root_is_refused() {
        let root = tempfile::tempdir().unwrap();
        fs::write(root.path().join("hub.redb"), b"old store").unwrap();
        assert!(matches!(
            AccountSlots::open(root.path(), 0),
            Err(AccountSlotsError::LegacyLayout)
        ));
    }

    #[test]
    fn a_fresh_root_gets_one_slot_and_a_durable_registry() {
        let root = tempfile::tempdir().unwrap();
        let slots = AccountSlots::open(root.path(), 0).unwrap();
        assert_eq!(slots.accounts().len(), 1);
        assert_eq!(slots.active().slot, slots.accounts()[0].slot);
        assert!(slots.slot_dir(&slot(&slots.active().slot)).is_dir());
        let stored: AccountRegistry = read_settings_file(&root.path().join(ACCOUNTS_FILE))
            .unwrap()
            .unwrap();
        assert_eq!(stored, *slots.registry());
        assert!(!root.path().join(PUSH_ROUTES_FILE).exists());

        let reopened = AccountSlots::open(root.path(), 0).unwrap();
        assert_eq!(reopened.registry(), slots.registry());
    }

    #[test]
    fn repair_drops_missing_inactive_slots_and_recreates_the_active_one() {
        let root = tempfile::tempdir().unwrap();
        let accounts = root.path().join(ACCOUNTS_DIRECTORY);
        fs::create_dir_all(accounts.join("0001020304050607")).unwrap();
        fs::create_dir_all(accounts.join("3031323334353637")).unwrap();
        let stored = registry(
            "0001020304050607",
            vec![
                entry("0001020304050607", "1011121314151617"),
                entry("2021222324252627", "2021222324252627"),
            ],
        );
        write_settings_file(&root.path().join(ACCOUNTS_FILE), &stored).unwrap();

        let slots = AccountSlots::open(root.path(), 0).unwrap();
        let slots_now: Vec<&str> = slots
            .accounts()
            .iter()
            .map(|entry| entry.slot.as_str())
            .collect();
        // A valid registry is authoritative: the missing inactive slot is
        // dropped, the active one stays, and an unknown directory is ignored
        // rather than resurrected after a removal crash.
        assert_eq!(slots_now, ["0001020304050607"]);
        assert!(accounts.join("0001020304050607").is_dir());
        assert!(!accounts.join("2021222324252627").exists());
        assert!(accounts.join("3031323334353637").is_dir());
    }

    /// M-3: a file where the active slot should be must not stop every start:
    /// the entry is dropped, the entry after it becomes active, and the file stays.
    #[test]
    fn an_active_slot_path_that_is_a_file_is_dropped_and_the_next_account_starts() {
        let root = tempfile::tempdir().unwrap();
        let accounts = root.path().join(ACCOUNTS_DIRECTORY);
        fs::create_dir_all(accounts.join("0001020304050607")).unwrap();
        fs::write(accounts.join("1011121314151617"), b"not a slot").unwrap();
        fs::create_dir_all(accounts.join("4041424344454647")).unwrap();
        write_settings_file(
            &root.path().join(ACCOUNTS_FILE),
            &registry(
                "1011121314151617",
                vec![
                    entry("0001020304050607", "2021222324252627"),
                    entry("1011121314151617", "3031323334353637"),
                    entry("4041424344454647", "5051525354555657"),
                ],
            ),
        )
        .unwrap();

        let slots = AccountSlots::open(root.path(), 0).unwrap();
        assert_eq!(slots.active().slot, "4041424344454647");
        assert_eq!(slots.accounts().len(), 2);
        assert_eq!(
            fs::read(accounts.join("1011121314151617")).unwrap(),
            b"not a slot"
        );
    }

    /// M-3: with no other entry left, a new slot takes the odd active path's
    /// place in the registry; the odd file itself is not touched.
    #[test]
    fn the_only_active_slot_being_a_file_is_replaced_with_a_new_slot() {
        let root = tempfile::tempdir().unwrap();
        let accounts = root.path().join(ACCOUNTS_DIRECTORY);
        fs::create_dir_all(&accounts).unwrap();
        fs::write(accounts.join("0001020304050607"), b"not a slot").unwrap();
        write_settings_file(
            &root.path().join(ACCOUNTS_FILE),
            &registry(
                "0001020304050607",
                vec![entry("0001020304050607", "2021222324252627")],
            ),
        )
        .unwrap();

        let slots = AccountSlots::open(root.path(), 0).unwrap();
        assert_ne!(slots.active().slot, "0001020304050607");
        assert_eq!(slots.accounts().len(), 1);
        assert!(slots.slot_dir(&slot(&slots.active().slot)).is_dir());
        assert_eq!(
            fs::read(accounts.join("0001020304050607")).unwrap(),
            b"not a slot"
        );
    }

    /// M-3: a symlink at the active slot's path is dropped, the next account
    /// starts, and the link and its target are left alone.
    #[cfg(unix)]
    #[test]
    fn an_active_slot_symlink_is_dropped_and_the_next_account_starts() {
        let root = tempfile::tempdir().unwrap();
        let accounts = root.path().join(ACCOUNTS_DIRECTORY);
        fs::create_dir_all(accounts.join("1011121314151617")).unwrap();
        let outside = tempfile::tempdir().unwrap();
        fs::write(outside.path().join("keep"), b"keep").unwrap();
        std::os::unix::fs::symlink(outside.path(), accounts.join("0001020304050607")).unwrap();
        write_settings_file(
            &root.path().join(ACCOUNTS_FILE),
            &registry(
                "0001020304050607",
                vec![
                    entry("0001020304050607", "2021222324252627"),
                    entry("1011121314151617", "3031323334353637"),
                ],
            ),
        )
        .unwrap();

        let slots = AccountSlots::open(root.path(), 0).unwrap();
        assert_eq!(slots.active().slot, "1011121314151617");
        assert_eq!(slots.accounts().len(), 1);
        assert!(
            fs::symlink_metadata(accounts.join("0001020304050607"))
                .unwrap()
                .file_type()
                .is_symlink()
        );
        assert_eq!(fs::read(outside.path().join("keep")).unwrap(), b"keep");
    }

    /// M-3: the same for a Windows junction.
    #[cfg(windows)]
    #[test]
    fn an_active_slot_junction_is_dropped_and_the_next_account_starts() {
        use std::os::windows::fs::FileTypeExt;

        let root = tempfile::tempdir().unwrap();
        let accounts = root.path().join(ACCOUNTS_DIRECTORY);
        fs::create_dir_all(accounts.join("1011121314151617")).unwrap();
        let outside = tempfile::tempdir().unwrap();
        fs::write(outside.path().join("keep"), b"keep").unwrap();
        let junction = accounts.join("0001020304050607");
        let created = std::process::Command::new("cmd")
            .args(["/C", "mklink", "/J"])
            .arg(&junction)
            .arg(outside.path())
            .output()
            .unwrap();
        assert!(created.status.success());
        write_settings_file(
            &root.path().join(ACCOUNTS_FILE),
            &registry(
                "0001020304050607",
                vec![
                    entry("0001020304050607", "2021222324252627"),
                    entry("1011121314151617", "3031323334353637"),
                ],
            ),
        )
        .unwrap();

        let slots = AccountSlots::open(root.path(), 0).unwrap();
        assert_eq!(slots.active().slot, "1011121314151617");
        assert_eq!(slots.accounts().len(), 1);
        assert!(
            fs::symlink_metadata(&junction)
                .unwrap()
                .file_type()
                .is_symlink_dir()
        );
        assert_eq!(fs::read(outside.path().join("keep")).unwrap(), b"keep");
        fs::remove_dir(&junction).unwrap();
    }

    #[test]
    fn an_unreadable_or_invalid_registry_is_rebuilt_from_the_slot_directories() {
        for bytes in [b"not json".as_slice(), b"{\"version\":1}".as_slice()] {
            let root = tempfile::tempdir().unwrap();
            let accounts = root.path().join(ACCOUNTS_DIRECTORY);
            fs::create_dir_all(accounts.join("0001020304050607")).unwrap();
            fs::create_dir_all(accounts.join("1011121314151617")).unwrap();
            fs::write(root.path().join(ACCOUNTS_FILE), bytes).unwrap();

            let slots = AccountSlots::open(root.path(), 0).unwrap();
            assert_eq!(slots.accounts().len(), 2);
            assert!(slots.active().slot == "0001020304050607");
            assert_eq!(
                slots
                    .accounts()
                    .iter()
                    .map(|entry| entry.slot.as_str())
                    .collect::<Vec<_>>(),
                ["0001020304050607", "1011121314151617"]
            );
            let stored: AccountRegistry = read_settings_file(&root.path().join(ACCOUNTS_FILE))
                .unwrap()
                .unwrap();
            assert_eq!(stored, *slots.registry());
        }
    }

    /// FC-17: a registry file a newer app wrote is good data this build cannot
    /// read. It is refused as "update the app" and never rebuilt from the slot
    /// directories or overwritten.
    #[test]
    fn a_newer_registry_file_asks_for_an_update_and_is_not_rebuilt() {
        let root = tempfile::tempdir().unwrap();
        let accounts = root.path().join(ACCOUNTS_DIRECTORY);
        fs::create_dir_all(accounts.join("0001020304050607")).unwrap();
        let path = root.path().join(ACCOUNTS_FILE);
        let bytes =
            br#"{"version":2,"value":{"version":1,"active":"0001020304050607","accounts":[]}}"#;
        fs::write(&path, bytes).unwrap();

        for _ in 0..2 {
            assert!(matches!(
                AccountSlots::open(root.path(), 0),
                Err(AccountSlotsError::NeedsNewerApp)
            ));
            assert_eq!(fs::read(&path).unwrap(), bytes);
        }
    }

    /// A registry body at a newer inner version is a newer app's data too: refused,
    /// never rebuilt from the slot directories or overwritten.
    #[test]
    fn a_newer_inner_registry_version_asks_for_an_update_and_is_not_rebuilt() {
        let root = tempfile::tempdir().unwrap();
        fs::create_dir_all(
            root.path()
                .join(ACCOUNTS_DIRECTORY)
                .join("0001020304050607"),
        )
        .unwrap();
        let path = root.path().join(ACCOUNTS_FILE);
        let bytes = format!(
            r#"{{"version":1,"value":{{"version":{},"active":"0001020304050607","accounts":[]}}}}"#,
            REGISTRY_VERSION + 1
        );
        fs::write(&path, &bytes).unwrap();

        for _ in 0..2 {
            assert!(matches!(
                AccountSlots::open(root.path(), 0),
                Err(AccountSlotsError::NeedsNewerApp)
            ));
            assert_eq!(fs::read(&path).unwrap(), bytes.as_bytes());
        }
    }

    #[test]
    fn switching_updates_the_old_slots_last_use_and_clears_the_new_waiting_mark() {
        let root = tempfile::tempdir().unwrap();
        let mut slots = AccountSlots::open(root.path(), 0).unwrap();
        let first = slots.active().slot.clone();
        let second = slots.create_slot(0).unwrap().slot;
        slots.mark_push_wake(&slot(&second)).unwrap();
        assert_eq!(slots.entry(&slot(&second)).unwrap().unread_count, 1);
        slots.set_unread_count(&slot(&second), 4).unwrap();
        slots.set_active(&slot(&second), 1_800_000_000_000).unwrap();

        assert_eq!(slots.active().slot, second);
        assert_eq!(
            slots.entry(&slot(&first)).unwrap().last_active_at_ms,
            1_800_000_000_000
        );
        assert!(!slots.entry(&slot(&second)).unwrap().push_waiting);
        assert_eq!(slots.entry(&slot(&second)).unwrap().unread_count, 0);
        assert_eq!(
            AccountSlots::open(root.path(), 0).unwrap().registry(),
            slots.registry()
        );
    }

    #[test]
    fn a_refused_active_write_restores_the_previous_registry() {
        let root = tempfile::tempdir().unwrap();
        let mut slots = AccountSlots::open(root.path(), 0).unwrap();
        let first = slots.active().slot.clone();
        let second = slot(&slots.create_slot(0).unwrap().slot);
        slots.mark_push_wake(&second).unwrap();
        let registry = root.path().join(ACCOUNTS_FILE);
        fs::remove_file(&registry).unwrap();
        fs::create_dir(&registry).unwrap();

        let error = slots.set_active(&second, 1_800_000_000_000).unwrap_err();

        assert!(matches!(error, AccountSlotsError::Io { .. }));
        assert_eq!(slots.active().slot, first);
        assert_eq!(slots.registry().active, first);
        assert!(
            slots.entry(&second).unwrap().push_waiting,
            "the refused commit left the target untouched"
        );
        assert_eq!(slots.entry(&second).unwrap().unread_count, 1);
    }

    #[test]
    fn only_one_slot_can_be_marked_to_open_at_start() {
        let root = tempfile::tempdir().unwrap();
        let mut slots = AccountSlots::open(root.path(), 0).unwrap();
        let first = slot(&slots.active().slot);
        let second = slot(&slots.create_slot(0).unwrap().slot);
        slots.set_auto_open(&first, true).unwrap();
        slots.set_auto_open(&second, true).unwrap();
        assert!(!slots.entry(&first).unwrap().auto_open);
        assert!(slots.entry(&second).unwrap().auto_open);
        let stored: AccountRegistry = read_settings_file(&root.path().join(ACCOUNTS_FILE))
            .unwrap()
            .unwrap();
        assert!(stored.validate().is_ok());
        slots.set_auto_open(&second, false).unwrap();
        assert!(!slots.entry(&second).unwrap().auto_open);
    }

    #[test]
    fn the_startup_slot_is_the_marked_one_else_the_only_account() {
        let root = tempfile::tempdir().unwrap();
        let mut slots = AccountSlots::open(root.path(), 0).unwrap();
        let first = slot(&slots.active().slot);
        // One setup slot holds no account: it resumes its onboarding, never the picker.
        assert_eq!(slots.startup_slot(), Some(first.clone()));

        slots
            .record_open(&first, Some(&"11".repeat(32)), Some("Ada"), None)
            .unwrap();
        assert_eq!(slots.startup_slot(), Some(first.clone()));

        let second = slot(&slots.create_slot(0).unwrap().slot);
        assert_eq!(slots.startup_slot(), Some(first.clone()));
        slots
            .record_open(&second, Some(&"22".repeat(32)), Some("Bea"), None)
            .unwrap();
        assert_eq!(slots.startup_slot(), None, "two accounts show the picker");
        slots.set_auto_open(&second, true).unwrap();
        assert_eq!(slots.startup_slot(), Some(second.clone()));
        slots.set_auto_open(&second, false).unwrap();
        assert_eq!(slots.startup_slot(), None);
    }

    #[test]
    fn a_routed_wake_marks_the_slot_waiting_and_adds_to_its_badge() {
        let root = tempfile::tempdir().unwrap();
        let mut slots = AccountSlots::open(root.path(), 0).unwrap();
        let id = slot(&slots.active().slot);
        slots.mark_push_wake(&id).unwrap();
        assert!(slots.entry(&id).unwrap().push_waiting);
        assert_eq!(slots.entry(&id).unwrap().unread_count, 1);
        slots.mark_push_wake(&id).unwrap();
        assert_eq!(slots.entry(&id).unwrap().unread_count, 2);
        slots.set_unread_count(&id, 7).unwrap();
        assert_eq!(slots.entry(&id).unwrap().unread_count, 7);
        assert_eq!(
            AccountSlots::open(root.path(), 0).unwrap().registry(),
            slots.registry()
        );
    }

    #[test]
    fn a_registry_marking_two_slots_to_open_is_invalid() {
        let mut first = entry("0001020304050607", "2021222324252627");
        let mut second = entry("1011121314151617", "3031323334353637");
        first.auto_open = true;
        second.auto_open = true;
        let invalid = registry("0001020304050607", vec![first, second]);
        assert_eq!(invalid.validate(), Err(RegistryError::AutoOpen));
    }

    #[test]
    fn labels_are_trimmed_bounded_and_local() {
        let root = tempfile::tempdir().unwrap();
        let mut slots = AccountSlots::open(root.path(), 0).unwrap();
        let id = slot(&slots.active().slot);
        slots.rename(&id, "  Home  ").unwrap();
        assert_eq!(slots.entry(&id).unwrap().label, "Home");
        assert!(matches!(
            slots.rename(&id, &"x".repeat(MAX_LABEL_CHARS + 1)),
            Err(AccountSlotsError::LabelInvalid)
        ));
        assert!(matches!(
            slots.rename(&id, "two\nlines"),
            Err(AccountSlotsError::LabelInvalid)
        ));
        slots
            .record_open(&id, Some(&"11".repeat(32)), Some("Ada"), Some("store_busy"))
            .unwrap();
        assert_eq!(slots.push_routes()[0].label, "Home");
        slots.rename(&id, "").unwrap();
        // The display name stays in the registry; the native route list is local-label only.
        assert_eq!(slots.push_routes()[0].label, "");
        assert_eq!(
            slots.entry(&id).unwrap().display_name.as_deref(),
            Some("Ada")
        );
        assert!(matches!(
            slots.record_open(&id, Some("xyz"), None, None),
            Err(AccountSlotsError::Registry(RegistryError::AccountId))
        ));
    }

    #[test]
    fn the_push_route_file_carries_each_slots_label_and_choice() {
        let root = tempfile::tempdir().unwrap();
        let mut slots = AccountSlots::open(root.path(), 0).unwrap();
        let first = slots.active().slot.clone();
        let second = slots.create_slot(0).unwrap().slot;
        slots.rename(&slot(&first), "Work").unwrap();
        slots.set_push_enabled(&slot(&first), true).unwrap();
        slots.set_push_enabled(&slot(&second), false).unwrap();
        slots.write_push_routes().unwrap();

        let routes: Vec<PushRouteEntry> = read_settings_file(&root.path().join(PUSH_ROUTES_FILE))
            .unwrap()
            .unwrap();
        assert_eq!(routes.len(), 2);
        assert_eq!(
            routes[0],
            PushRouteEntry {
                route: slots.entry(&slot(&first)).unwrap().push_route.clone(),
                slot: first,
                label: "Work".to_owned(),
                notify: true,
            }
        );
        assert!(!routes[1].notify);
    }

    #[test]
    fn an_active_slot_cannot_be_removed_and_an_inactive_one_can() {
        let root = tempfile::tempdir().unwrap();
        let mut slots = AccountSlots::open(root.path(), 0).unwrap();
        let active = slots.active().slot.clone();
        let inactive = slots.create_slot(0).unwrap().slot;
        assert!(matches!(
            slots.remove_inactive(&slot(&active)),
            Err(AccountSlotsError::ActiveSlot)
        ));
        slots.remove_inactive(&slot(&inactive)).unwrap();
        assert!(slots.entry(&slot(&inactive)).is_none());
        // The caller wipes the removed slot's directory after the registry
        // stops naming it; a left-over directory would be adopted again.
        fs::remove_dir_all(slots.slot_dir(&slot(&inactive))).unwrap();
        assert_eq!(
            AccountSlots::open(root.path(), 0).unwrap().accounts().len(),
            1
        );
    }

    #[test]
    fn the_switcher_avatar_path_is_inside_the_slot_and_bounded() {
        let root = tempfile::tempdir().unwrap();
        let slots = AccountSlots::open(root.path(), 0).unwrap();
        let id = slot(&slots.active().slot);
        let path = slots.avatar_path(&id);
        assert_eq!(path, slots.slot_dir(&id).join(SWITCHER_AVATAR_FILE));
        assert!(!slots.has_avatar(&id));
        fs::write(&path, vec![0; MAX_SWITCHER_AVATAR_BYTES as usize]).unwrap();
        assert!(slots.has_avatar(&id));
        fs::write(&path, vec![0; MAX_SWITCHER_AVATAR_BYTES as usize + 1]).unwrap();
        assert!(!slots.has_avatar(&id));
    }
}
