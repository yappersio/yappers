//! The community relay and mailbox list (Settings > Relays and Settings >
//! Mailbox): a signed JSON file in the public releases repository naming
//! relays and mailboxes other people run, which a person may tick to use.
//!
//! Rules:
//! - Fetched when the Relays or Mailbox screen opens (at most once an hour),
//!   on a manual refresh, and at most once a day in the background. Two plain
//!   GETs of fixed files; no telemetry, nothing about the person is sent.
//! - Privacy mode never fetches: the list would come straight from GitHub, a
//!   direct connection privacy mode exists to avoid. The cached list still
//!   shows, and the screen says why it is not refreshed.
//! - Only a list that verifies under a pinned catalog key, inside its validity
//!   window and no older than the newest one ever accepted replaces the cache
//!   (that floor outlives an expired list); anything else is ignored and the
//!   cache stays. The cache is re-verified on every read.
//! - Mailbox store ids this account ever trusted keep their key: a list naming
//!   one under another key loses that entry.
//! - Latency checks are the renderer's, on a click only, and never in privacy
//!   mode (it reads the live mode before each check).
//! - The list only offers entries. Ticking a relay adds it to the custom relays
//!   through the unchanged relay settings path; choosing a mailbox runs the
//!   unchanged mailbox change flow. The defaults are never removed, and an
//!   entry the person selected that a newer list drops stays selected, shown
//!   as no longer listed.

mod fetch;
pub(crate) mod format;

use std::time::Duration;

use ed25519_dalek::VerifyingKey;
use hub_net::EndpointMode;
use serde::{Deserialize, Serialize};

use crate::account_host::Active;
use crate::command_error::CommandError;
use crate::state::DesktopState;
use crate::state::mailbox_settings::MailboxCatalogSource;

use self::format::KnownPin;
use crate::state::settings_file::{read_settings_file_with_limit, write_settings_file};

use self::fetch::{CommunityCatalogSource, HttpsCommunitySource, fetch_files};
use self::format::{
    CommunityCatalogError, MailboxAccess, MailboxEntry, RelayEntry, VerifiedCatalog,
    valid_mailboxes, valid_relays, verify_catalog,
};

/// Opening a screen fetches again once the cache is this old.
const OPEN_REFRESH_MS: u64 = 60 * 60 * 1000;
/// The background check fetches once the cache is this old.
const BACKGROUND_REFRESH_MS: u64 = 24 * 60 * 60 * 1000;
/// The background task's first look and its interval.
const BACKGROUND_FIRST_CHECK: Duration = Duration::from_secs(5 * 60);
const BACKGROUND_INTERVAL: Duration = Duration::from_secs(60 * 60);
/// The cache file: the list, its signature and a few retired entries.
const MAX_CACHE_BYTES: u64 = 512 * 1024;
/// Retired entries kept: only selected ones, so a handful at most.
const MAX_RETIRED: usize = 16;

/// One refresh at a time per process, so two screens or the background task
/// never interleave a read-modify-write of a cache.
static REFRESH: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

/// What asks for the list.
#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Trigger {
    /// Read the cache only.
    None,
    /// A screen opened: fetch when the cache is an hour old.
    Open,
    /// The person pressed Refresh.
    Manual,
    /// The daily background check.
    #[serde(skip)]
    Background,
}

/// The cache file. The list is kept as its exact signed text so it can be
/// verified again on every read.
#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub(crate) struct StoredCache {
    #[serde(default)]
    catalog: Option<String>,
    #[serde(default)]
    signature: Option<String>,
    #[serde(default)]
    fetched_at_ms: u64,
    #[serde(default)]
    retired_relays: Vec<serde_json::Value>,
    #[serde(default)]
    retired_mailboxes: Vec<serde_json::Value>,
    /// The newest `generated_at` this account ever accepted. It outlives the
    /// list itself, so an expired cache still refuses an older signed list.
    #[serde(default)]
    floor_generated_at: u64,
    /// Every mailbox store this account trusted or used, with its key: a later
    /// list never offers one of them under another key.
    #[serde(default)]
    pins: Vec<KnownPin>,
}

/// What the person uses now: custom relay URLs (canonical) and mailbox store
/// ids (lowercase hex).
#[derive(Clone, Debug, Default)]
pub(crate) struct Selection {
    pub(crate) relays: Vec<String>,
    pub(crate) mailboxes: Vec<String>,
}

/// Everything a refresh reads besides the cache.
#[derive(Clone)]
pub(crate) struct Inputs {
    pub(crate) mode: EndpointMode,
    pub(crate) now_ms: u64,
    pub(crate) keys: Vec<VerifyingKey>,
    /// The pins trusted now: bundled and the current choice's.
    pub(crate) known: Vec<KnownPin>,
    pub(crate) selection: Selection,
}

/// Whether this device may fetch the list itself: the standard mode only.
/// Privacy mode (relay only) and the local-only network never do.
pub(crate) fn fetch_allowed(mode: EndpointMode) -> bool {
    mode == EndpointMode::Public
}

/// Whether `trigger` asks for a fetch given the cache's age.
fn due(trigger: Trigger, fetched_at_ms: u64, now_ms: u64) -> bool {
    let age = now_ms.saturating_sub(fetched_at_ms);
    match trigger {
        Trigger::None => false,
        Trigger::Manual => true,
        Trigger::Open => fetched_at_ms == 0 || age >= OPEN_REFRESH_MS,
        Trigger::Background => fetched_at_ms == 0 || age >= BACKGROUND_REFRESH_MS,
    }
}

/// The cached list when it still verifies now.
fn cached(stored: &StoredCache, inputs: &Inputs) -> Option<VerifiedCatalog> {
    let catalog = stored.catalog.as_ref()?;
    let signature = stored.signature.as_ref()?;
    verify_catalog(
        catalog.as_bytes(),
        signature.as_bytes(),
        &inputs.keys,
        inputs.now_ms / 1000,
        0,
        &inputs.known,
    )
    .ok()
}

/// The outcome of one refresh: the cache to keep, whether it changed, and
/// what the screen shows.
pub(crate) struct Refreshed {
    pub(crate) stored: StoredCache,
    pub(crate) changed: bool,
    pub(crate) view: CommunityCatalogView,
}

/// Refresh `stored` for `trigger`. `source` is only called when a fetch is
/// due and allowed, so in privacy mode it is never even constructed.
pub(crate) async fn refresh<S, F>(
    source: F,
    mut stored: StoredCache,
    trigger: Trigger,
    inputs: &Inputs,
) -> Refreshed
where
    S: CommunityCatalogSource,
    F: FnOnce() -> Result<S, CommunityCatalogError>,
{
    let pins = merged_pins(&inputs.known, &stored);
    let widened = Inputs {
        known: pins.clone(),
        ..inputs.clone()
    };
    let inputs = &widened;
    let mut changed = stored.pins != pins;
    stored.pins = pins;
    let current = cached(&stored, inputs);
    if let Some(list) = &current
        && list.generated_at > stored.floor_generated_at
    {
        stored.floor_generated_at = list.generated_at;
        changed = true;
    }
    let privacy_blocked = !fetch_allowed(inputs.mode);
    let mut error = None;
    let mut catalog = current.clone();
    if !privacy_blocked && due(trigger, stored.fetched_at_ms, inputs.now_ms) {
        let floor = stored
            .floor_generated_at
            .max(current.as_ref().map_or(0, |list| list.generated_at));
        let fetched = match source() {
            Ok(source) => fetch_files(&source).await,
            Err(failure) => Err(failure),
        };
        let verified = fetched.and_then(|(bytes, signature)| {
            let list = verify_catalog(
                &bytes,
                &signature,
                &inputs.keys,
                inputs.now_ms / 1000,
                floor,
                &inputs.known,
            )?;
            let text = String::from_utf8(bytes).map_err(|_| CommunityCatalogError::InvalidJson)?;
            let signature =
                String::from_utf8(signature).map_err(|_| CommunityCatalogError::BadSignature)?;
            Ok((list, text, signature))
        });
        match verified {
            Ok((list, text, signature)) => {
                let (retired_relays, retired_mailboxes) =
                    retire(&stored, current.as_ref(), &list, inputs);
                let mut pins = std::mem::take(&mut stored.pins);
                for entry in valid_mailboxes(retired_mailboxes.clone(), &pins) {
                    if let Some(pin) = KnownPin::of_entry(&entry) {
                        add_pin(&mut pins, pin);
                    }
                }
                stored = StoredCache {
                    catalog: Some(text),
                    signature: Some(signature),
                    fetched_at_ms: inputs.now_ms,
                    retired_relays,
                    retired_mailboxes,
                    floor_generated_at: list.generated_at.max(floor),
                    pins,
                };
                catalog = Some(list);
                changed = true;
            }
            Err(failure) => {
                tracing::debug!(
                    code = failure.code(),
                    "community list not refreshed; the cache stays"
                );
                error = Some(failure.code());
            }
        }
    }
    let view = view(&stored, catalog.as_ref(), inputs, privacy_blocked, error);
    Refreshed {
        stored,
        changed,
        view,
    }
}

/// The pins trusted now, then every pin this account kept, then those of the
/// retired entries it still shows; the first key named for a store id wins.
fn merged_pins(live: &[KnownPin], stored: &StoredCache) -> Vec<KnownPin> {
    let mut pins = Vec::new();
    for pin in live.iter().chain(&stored.pins) {
        add_pin(&mut pins, pin.clone());
    }
    for value in &stored.retired_mailboxes {
        if let Ok(entry) = serde_json::from_value::<MailboxEntry>(value.clone())
            && let Some(pin) = KnownPin::of_entry(&entry)
        {
            add_pin(&mut pins, pin);
        }
    }
    pins
}

fn add_pin(pins: &mut Vec<KnownPin>, pin: KnownPin) {
    if !pins.iter().any(|held| held.store_id == pin.store_id) {
        pins.push(pin);
    }
}

/// The previous list's and the previous retired entries that `next` no longer
/// lists and the person still uses, so they stay visible as no longer listed.
fn retire(
    stored: &StoredCache,
    previous: Option<&VerifiedCatalog>,
    next: &VerifiedCatalog,
    inputs: &Inputs,
) -> (Vec<serde_json::Value>, Vec<serde_json::Value>) {
    let mut relays: Vec<RelayEntry> = previous.map(|list| list.relays.clone()).unwrap_or_default();
    relays.extend(valid_relays(stored.retired_relays.clone()));
    let mut kept_relays: Vec<RelayEntry> = Vec::new();
    for entry in relays {
        let listed = next.relays.iter().any(|listed| listed.url == entry.url);
        let selected = inputs.selection.relays.contains(&entry.url);
        let seen = kept_relays.iter().any(|kept| kept.url == entry.url);
        if !listed && selected && !seen && kept_relays.len() < MAX_RETIRED {
            kept_relays.push(entry);
        }
    }
    let mut mailboxes: Vec<MailboxEntry> = previous
        .map(|list| list.mailboxes.clone())
        .unwrap_or_default();
    mailboxes.extend(valid_mailboxes(
        stored.retired_mailboxes.clone(),
        &inputs.known,
    ));
    let mut kept_mailboxes: Vec<MailboxEntry> = Vec::new();
    for entry in mailboxes {
        let listed = next
            .mailboxes
            .iter()
            .any(|listed| listed.store_id == entry.store_id);
        let selected = inputs.selection.mailboxes.contains(&entry.store_id);
        let seen = kept_mailboxes
            .iter()
            .any(|kept| kept.store_id == entry.store_id);
        if !listed && selected && !seen && kept_mailboxes.len() < MAX_RETIRED {
            kept_mailboxes.push(entry);
        }
    }
    (to_values(kept_relays), to_values(kept_mailboxes))
}

fn to_values<T: Serialize>(entries: Vec<T>) -> Vec<serde_json::Value> {
    entries
        .into_iter()
        .filter_map(|entry| serde_json::to_value(entry).ok())
        .collect()
}

/// The list as the screens show it.
#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub(crate) struct CommunityCatalogView {
    privacy_blocked: bool,
    fetched_at_ms: Option<u64>,
    generated_at_ms: Option<u64>,
    error: Option<&'static str>,
    relays: Vec<RelayView>,
    mailboxes: Vec<MailboxView>,
    retired_relays: Vec<RelayView>,
    retired_mailboxes: Vec<MailboxView>,
}

#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub(crate) struct RelayView {
    id: String,
    url: String,
    region: String,
    country: Option<String>,
    operator_name: String,
    operator_contact: String,
    notes: Option<String>,
    quic_port: Option<u16>,
}

#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub(crate) struct MailboxView {
    id: String,
    region: String,
    country: Option<String>,
    operator_name: String,
    operator_contact: String,
    notes: Option<String>,
    access: MailboxAccess,
    store_id: String,
    source: MailboxCatalogSource,
}

impl From<RelayEntry> for RelayView {
    fn from(entry: RelayEntry) -> Self {
        Self {
            id: entry.id,
            url: entry.url,
            region: entry.region,
            country: entry.country,
            operator_name: entry.operator.name,
            operator_contact: entry.operator.contact,
            notes: entry.notes,
            quic_port: entry.quic_port,
        }
    }
}

impl MailboxView {
    fn from_entry(entry: MailboxEntry) -> Option<Self> {
        let source = entry.source()?;
        Some(Self {
            id: entry.id,
            region: entry.region,
            country: entry.country,
            operator_name: entry.operator.name,
            operator_contact: entry.operator.contact,
            notes: entry.notes,
            access: entry.access,
            store_id: entry.store_id,
            source,
        })
    }
}

fn view(
    stored: &StoredCache,
    catalog: Option<&VerifiedCatalog>,
    inputs: &Inputs,
    privacy_blocked: bool,
    error: Option<&'static str>,
) -> CommunityCatalogView {
    let relays = catalog.map(|list| list.relays.clone()).unwrap_or_default();
    let mailboxes = catalog
        .map(|list| list.mailboxes.clone())
        .unwrap_or_default();
    let retired_relays = valid_relays(stored.retired_relays.clone())
        .into_iter()
        .filter(|entry| {
            inputs.selection.relays.contains(&entry.url)
                && !relays.iter().any(|listed| listed.url == entry.url)
        })
        .map(RelayView::from)
        .collect();
    let retired_mailboxes = valid_mailboxes(stored.retired_mailboxes.clone(), &inputs.known)
        .into_iter()
        .filter(|entry| {
            inputs.selection.mailboxes.contains(&entry.store_id)
                && !mailboxes
                    .iter()
                    .any(|listed| listed.store_id == entry.store_id)
        })
        .filter_map(MailboxView::from_entry)
        .collect();
    CommunityCatalogView {
        privacy_blocked,
        fetched_at_ms: catalog.map(|_| stored.fetched_at_ms),
        generated_at_ms: catalog.map(|list| list.generated_at.saturating_mul(1000)),
        error,
        relays: relays.into_iter().map(RelayView::from).collect(),
        mailboxes: mailboxes
            .into_iter()
            .filter_map(MailboxView::from_entry)
            .collect(),
        retired_relays,
        retired_mailboxes,
    }
}

fn inputs(state: &DesktopState) -> Result<Inputs, CommandError> {
    Ok(Inputs {
        mode: state.community_catalog_mode(),
        now_ms: hub_core::time::unix_now_ms()
            .map_err(|_| CommandError::from_code("clock_unavailable"))?,
        keys: crate::signed_catalog::pinned_keys(),
        known: state
            .mailbox_known_pins()
            .iter()
            .filter_map(KnownPin::of)
            .collect(),
        selection: Selection {
            relays: state.community_selected_relays(),
            mailboxes: state.community_selected_mailboxes(),
        },
    })
}

/// Read, maybe refresh, and save the cache of `state`'s account.
async fn run(state: &DesktopState, trigger: Trigger) -> Result<CommunityCatalogView, CommandError> {
    let _guard = REFRESH.lock().await;
    let inputs = inputs(state)?;
    let path = state.community_catalog_path();
    let stored = read_settings_file_with_limit::<StoredCache>(&path, MAX_CACHE_BYTES)
        .unwrap_or_else(|error| {
            tracing::warn!(%error, "community list cache unreadable; starting empty");
            None
        })
        .unwrap_or_default();
    let refreshed = refresh(HttpsCommunitySource::new, stored, trigger, &inputs).await;
    if refreshed.changed
        && let Err(error) = write_settings_file(&path, &refreshed.stored)
    {
        tracing::warn!(%error, "community list cache not saved");
    }
    Ok(refreshed.view)
}

/// The community list for the Relays and Mailbox screens. `trigger` is
/// `none` (cache only), `open` (a screen opened) or `manual` (Refresh).
#[tauri::command]
pub(crate) async fn community_catalog(
    state: Active,
    trigger: Trigger,
) -> Result<CommunityCatalogView, CommandError> {
    if trigger == Trigger::Background {
        return Err(CommandError::from_code("invalid_request"));
    }
    run(&state, trigger).await
}

/// A latency check of a listed relay. The backend reads the connection mode
/// itself and refuses (`community_check_private`) before dialing anything in
/// privacy mode or on the local-only network; the renderer's own guard is only
/// the visible half of that rule.
#[tauri::command]
pub(crate) async fn community_check_relay(
    url: String,
    state: Active,
) -> Result<crate::state::RelayTestResponse, CommandError> {
    state
        .community_check_relay(url)
        .await
        .map_err(CommandError::from_code)
}

/// A latency check of a listed mailbox, refused the same way.
#[tauri::command]
pub(crate) async fn community_check_mailbox(
    source: MailboxCatalogSource,
    state: Active,
) -> Result<crate::state::MailboxTestResponse, CommandError> {
    state.require_app_unlocked()?;
    state
        .community_check_mailbox(source)
        .await
        .map_err(CommandError::from_code)
}

/// The daily background check of `runtime`'s account: a look five minutes
/// after start, then hourly; it fetches only when the cache is a day old and
/// the device is not in privacy mode.
pub(crate) fn spawn_background(runtime: &std::sync::Arc<crate::account_host::AccountRuntime>) {
    let state = std::sync::Arc::clone(runtime.state());
    runtime.spawn("community-catalog", async move {
        tokio::time::sleep(BACKGROUND_FIRST_CHECK).await;
        loop {
            if fetch_allowed(state.community_catalog_mode()) {
                let _ = run(&state, Trigger::Background).await;
            }
            tokio::time::sleep(BACKGROUND_INTERVAL).await;
        }
    });
}

#[cfg(test)]
mod tests;
