//! My Yapps (decision 2026-11-24; internal notes 4.10): the Yapps
//! a person added, kept per account on this device, and the official Yapps shipped inside the app.
//! The composer's Yapps picker lists both and sends the chosen one into the current chat through
//! the existing instance commands.
//!
//! Sources:
//! - the official Yapps bundled with the app (`yapps/*.xdc`, listed at build time): always there,
//!   no network, never removed;
//! - the signed catalog (verified size and SHA-256);
//! - the add link `yappers://yapps/add?src=` (`webxdc_catalog::fetch_link`), previewed first;
//! - a `.xdc` picked on this device.

mod store;

use std::sync::{Mutex, OnceLock};

use hub_core::ids::AccountId;
use hub_core::sync::LockExt;
use serde::{Deserialize, Serialize};

use crate::account_host::Active;
use crate::command_error::CommandError;
use crate::webxdc_catalog::LinkedYapp;

pub(crate) use store::{MyYapp, MyYappSource, MyYappsStore};

mod bundled {
    include!(concat!(env!("OUT_DIR"), "/bundled_yapps.rs"));
}

/// An official Yapp shipped inside the app.
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct OfficialYapp {
    id: String,
    name: String,
    description: Option<String>,
    file_name: String,
    size: u64,
}

/// What the picker lists.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct MyYappsList {
    official: Vec<OfficialYapp>,
    yapps: Vec<MyYapp>,
}

/// What an add link fetched, shown before it is added.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct MyYappLinkPreview {
    src: String,
    id: String,
    name: String,
    description: Option<String>,
    author: Option<String>,
    version: Option<String>,
    size: u64,
    /// Whether the link names an update document (its size and SHA-256 were checked).
    verified: bool,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct AddFileRequest {
    file_name: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct SaveInstanceRequest {
    instance: String,
    /// The catalog entry this device noted for the instance, if any; trusted only when the
    /// session's signed catalog names it with the bundle's own SHA-256.
    #[serde(default)]
    catalog_app_id: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct AddCatalogRequest {
    app_id: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct LinkRequest {
    src: String,
    #[serde(default)]
    acknowledge_ip: bool,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct IdRequest {
    id: String,
    #[serde(default)]
    acknowledge_ip: bool,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct UpdateOutcome {
    updated: bool,
    yapp: MyYapp,
}

const MAX_FILE_NAME_BYTES: usize = 255;

/// The official Yapps, read once from the bytes built into the app.
fn official() -> &'static [(OfficialYapp, &'static [u8])] {
    static OFFICIAL: OnceLock<Vec<(OfficialYapp, &'static [u8])>> = OnceLock::new();
    OFFICIAL.get_or_init(|| {
        bundled::BUNDLED_YAPPS
            .iter()
            .filter_map(|(file_name, bytes)| {
                let summary = crate::webxdc::yapp_summary(file_name, bytes).ok()?;
                Some((
                    OfficialYapp {
                        id: summary.id,
                        name: summary.name,
                        description: summary.description,
                        file_name: (*file_name).to_owned(),
                        size: bytes.len() as u64,
                    },
                    *bytes,
                ))
            })
            .collect()
    })
}

/// The identity a Yapp's permission grants key on (`webxdc/notify.rs`): its vouched lineage
/// when this device has one -- a bundled official Yapp (`official:<file>`) or one added here from
/// the signed catalog (`catalog:<id>`) -- else its bundle hash (`hash:<hex>`). A manifest never
/// names its own identity: any bundle could claim another app's name.
pub(crate) fn yapp_identity(state: &crate::state::DesktopState, bundle_hash: &[u8; 32]) -> String {
    let hex = data_encoding::HEXLOWER.encode(bundle_hash);
    if let Some((yapp, _)) = official().iter().find(|(yapp, _)| yapp.id == hex) {
        return format!(
            "official:{}",
            yapp.file_name
                .strip_suffix(".xdc")
                .unwrap_or(&yapp.file_name)
        );
    }
    store_of(state)
        .list()
        .into_iter()
        .find_map(|yapp| match yapp.source {
            MyYappSource::Catalog { app_id } if yapp.id == hex => Some(format!("catalog:{app_id}")),
            _ => None,
        })
        .unwrap_or_else(|| format!("hash:{hex}"))
}

fn store_of(state: &crate::state::DesktopState) -> MyYappsStore {
    MyYappsStore::new(state.app().store().data_dir())
}

fn storage_error(_: std::io::Error) -> CommandError {
    CommandError::from_code("my_yapps_storage")
}

fn now_ms() -> u64 {
    hub_core::time::unix_now_ms().unwrap_or(0)
}

/// Check `bytes` as a Yapp and keep it under `source`; `replaces` is the entry an update takes over.
fn keep(
    state: &crate::state::DesktopState,
    file_name: &str,
    bytes: &[u8],
    version: Option<String>,
    source: MyYappSource,
    replaces: Option<&str>,
) -> Result<MyYapp, CommandError> {
    if file_name.is_empty()
        || file_name.len() > MAX_FILE_NAME_BYTES
        || file_name
            .chars()
            .any(|character| character.is_control() || matches!(character, '/' | '\\'))
    {
        return Err(CommandError::from_code("webxdc_invalid_bundle"));
    }
    let summary = crate::webxdc::yapp_summary(file_name, bytes)?;
    let yapp = MyYapp {
        id: summary.id,
        name: summary.name,
        description: summary.description,
        file_name: file_name.to_owned(),
        size: bytes.len() as u64,
        version,
        source,
        added_at_ms: now_ms(),
    };
    store_of(state)
        .put(yapp, bytes, replaces)
        .map_err(storage_error)
}

#[tauri::command]
pub(crate) async fn my_yapps_list(state: Active) -> Result<MyYappsList, CommandError> {
    // A cold picker validates every bundled archive and may rebuild the index.
    // Keep that work off the native command thread and report a failed worker.
    tokio::task::spawn_blocking(move || list(&state))
        .await
        .map_err(|_| CommandError::from_code("webxdc_storage_unavailable"))
}

/// The official Yapps and the ones this account kept ([`my_yapps_list`]).
pub(crate) fn list(state: &crate::state::DesktopState) -> MyYappsList {
    MyYappsList {
        official: official().iter().map(|(yapp, _)| yapp.clone()).collect(),
        yapps: store_of(state).list(),
    }
}

#[tauri::command]
pub(crate) async fn my_yapps_add_file(
    request: tauri::ipc::Request<'_>,
    state: Active,
) -> Result<MyYapp, CommandError> {
    let (meta, bundle) = crate::ipc_binary::parse_binary_request::<AddFileRequest>(
        &request,
        crate::webxdc::MAX_BUNDLE_BYTES,
    )
    .ok_or_else(|| CommandError::from_code("webxdc_invalid_bundle"))?;
    off_window_thread(move || {
        keep(
            &state,
            &meta.file_name,
            &bundle,
            None,
            MyYappSource::File,
            None,
        )
    })
    .await
}

/// Download one app of the catalog this account fetched (its signed size and SHA-256 checked)
/// and keep it.
#[tauri::command]
pub(crate) async fn my_yapps_add_catalog(
    state: Active,
    request: AddCatalogRequest,
) -> Result<MyYapp, CommandError> {
    let (id, version, bytes) =
        crate::webxdc_catalog::download_catalog_app(&state, &request.app_id).await?;
    keep(
        &state,
        &format!("{id}.xdc"),
        &bytes,
        Some(version),
        MyYappSource::Catalog { app_id: id },
        None,
    )
}

/// How a Yapp saved from a chat is kept: as its verified catalog entry (`Update` then works), else
/// as a file named for the bundle, from its manifest name.
fn saved_source(
    catalog: Option<(String, String)>,
    manifest_name: &str,
) -> (String, Option<String>, MyYappSource) {
    match catalog {
        Some((app_id, version)) => (
            format!("{app_id}.xdc"),
            Some(version),
            MyYappSource::Catalog { app_id },
        ),
        None => {
            let stem: String = manifest_name
                .chars()
                .filter(|character| {
                    character.is_alphanumeric() || matches!(character, '-' | '_' | '.' | ' ')
                })
                .take(64)
                .collect::<String>()
                .trim()
                .to_owned();
            let stem = if stem.is_empty() {
                "yapp".to_owned()
            } else {
                stem
            };
            (format!("{stem}.xdc"), None, MyYappSource::File)
        }
    }
}

/// "Save to My Yapps" on a Yapp message: keep a copy of the app the instance runs, from this
/// device's own store (nothing is fetched), checked as an added file is. Only the app: never the
/// instance's state or updates. A Yapp already kept (the same bundle hash) answers its entry
/// unchanged. Refused for a chat that is locked now.
#[tauri::command]
pub(crate) async fn my_yapps_save_instance(
    state: Active,
    request: SaveInstanceRequest,
) -> Result<MyYapp, CommandError> {
    save_instance(&state, request).await
}

/// [`my_yapps_save_instance`] on the account's state.
pub(crate) async fn save_instance(
    state: &crate::state::DesktopState,
    request: SaveInstanceRequest,
) -> Result<MyYapp, CommandError> {
    let account = state
        .event_account_id()
        .ok_or_else(|| CommandError::from_code("account_no_open"))?;
    let record = state
        .webxdc_instance(account, &request.instance)
        .map_err(|_| CommandError::from_code("webxdc_unavailable"))?
        .ok_or_else(|| CommandError::from_code("webxdc_instance_missing"))?;
    if state.chat_lock_blocks(crate::state::webxdc::webxdc_lock_target(&record)) {
        return Err(CommandError::from_code("chat_locked"));
    }
    let id = data_encoding::HEXLOWER.encode(&record.bundle_hash);
    if let Some(kept) = store_of(state)
        .list()
        .into_iter()
        .find(|yapp| yapp.id == id)
    {
        return Ok(kept);
    }
    let bytes = state
        .webxdc_local_bundle(&record)
        .await
        .map_err(|_| CommandError::from_code("webxdc_bundle_unavailable"))?;
    let catalog = request
        .catalog_app_id
        .as_deref()
        .and_then(|app_id| crate::webxdc_catalog::verified_catalog_app(state, app_id, &bytes));
    save_bundle(state, &bytes, &record.manifest_name, catalog)
}

/// Keeps a chat Yapp's `bytes` ([`my_yapps_save_instance`]); the same bundle again answers the
/// entry already kept.
fn save_bundle(
    state: &crate::state::DesktopState,
    bytes: &[u8],
    manifest_name: &str,
    catalog: Option<(String, String)>,
) -> Result<MyYapp, CommandError> {
    let id = data_encoding::HEXLOWER.encode(&hub_core::webxdc::app_bundle_hash(bytes));
    if let Some(kept) = store_of(state)
        .list()
        .into_iter()
        .find(|yapp| yapp.id == id)
    {
        return Ok(kept);
    }
    let (file_name, version, source) = saved_source(catalog, manifest_name);
    keep(state, &file_name, bytes, version, source, None)
}

/// The one link fetched and waiting for the person's Add, per account.
struct PendingLink {
    account: AccountId,
    src: String,
    linked: LinkedYapp,
}

fn pending() -> &'static Mutex<Option<PendingLink>> {
    static PENDING: OnceLock<Mutex<Option<PendingLink>>> = OnceLock::new();
    PENDING.get_or_init(|| Mutex::new(None))
}

/// Fetch an add link's Yapp and describe it; nothing is kept until `my_yapps_link_add`.
#[tauri::command]
pub(crate) async fn my_yapps_link_preview(
    state: Active,
    request: LinkRequest,
) -> Result<MyYappLinkPreview, CommandError> {
    let account = state
        .event_account_id()
        .ok_or_else(|| CommandError::from_code("account_no_open"))?;
    let linked =
        crate::webxdc_catalog::fetch_link(&state, &request.src, request.acknowledge_ip).await?;
    let file_name = link_file_name(&request.src);
    let summary = crate::webxdc::yapp_summary(&file_name, &linked.bytes)?;
    let preview = MyYappLinkPreview {
        src: request.src.clone(),
        id: summary.id,
        name: summary.name,
        description: summary.description,
        author: summary.author,
        version: linked.version.clone(),
        size: linked.bytes.len() as u64,
        verified: linked.update_url.is_some(),
    };
    *pending().lock_unpoisoned() = Some(PendingLink {
        account,
        src: request.src,
        linked,
    });
    Ok(preview)
}

/// Keep the Yapp the last preview of `src` fetched for this account.
#[tauri::command]
pub(crate) async fn my_yapps_link_add(
    state: Active,
    request: LinkRequest,
) -> Result<MyYapp, CommandError> {
    let account = state
        .event_account_id()
        .ok_or_else(|| CommandError::from_code("account_no_open"))?;
    let taken = {
        let mut slot = pending().lock_unpoisoned();
        match slot.take() {
            Some(held) if held.account == account && held.src == request.src => held,
            other => {
                *slot = other;
                return Err(CommandError::from_code("my_yapps_link_expired"));
            }
        }
    };
    off_window_thread(move || {
        keep(
            &state,
            &link_file_name(&taken.src),
            &taken.linked.bytes,
            taken.linked.version,
            MyYappSource::Link { src: taken.src },
            None,
        )
    })
    .await
}

/// Look for a newer version: a link source fetches its update document again, a catalog source
/// downloads its signed entry from the catalog this account fetched last. A file has no source.
#[tauri::command]
pub(crate) async fn my_yapps_update(
    state: Active,
    request: IdRequest,
) -> Result<UpdateOutcome, CommandError> {
    let store = store_of(&state);
    let (held, _) = store
        .get(&request.id)
        .map_err(storage_error)?
        .ok_or_else(|| CommandError::from_code("my_yapps_missing"))?;
    let (file_name, bytes, version, source) = match &held.source {
        MyYappSource::File => return Err(CommandError::from_code("my_yapps_no_source")),
        MyYappSource::Link { src } => {
            let linked =
                crate::webxdc_catalog::fetch_link(&state, src, request.acknowledge_ip).await?;
            (
                link_file_name(src),
                linked.bytes,
                linked.version,
                held.source.clone(),
            )
        }
        MyYappSource::Catalog { app_id } => {
            let (id, version, bytes) =
                crate::webxdc_catalog::download_catalog_app(&state, app_id).await?;
            (
                format!("{id}.xdc"),
                bytes,
                Some(version),
                held.source.clone(),
            )
        }
    };
    let id = data_encoding::HEXLOWER.encode(&hub_core::webxdc::app_bundle_hash(&bytes));
    if id == held.id || !newer(held.version.as_deref(), version.as_deref()) {
        return Ok(UpdateOutcome {
            updated: false,
            yapp: held,
        });
    }
    let yapp = keep(&state, &file_name, &bytes, version, source, Some(&held.id))?;
    Ok(UpdateOutcome {
        updated: true,
        yapp,
    })
}

/// Whether a fetched version may replace the held one: a signed document served again at an
/// older or the same version never rolls a Yapp back (review YA-8). Without a version on either
/// side (a bare bundle link) the bundle's hash decides.
fn newer(held: Option<&str>, fetched: Option<&str>) -> bool {
    match (held, fetched) {
        (Some(held), Some(fetched)) => {
            crate::signed_catalog::version_order(fetched, held) == std::cmp::Ordering::Greater
        }
        _ => true,
    }
}

#[tauri::command]
pub(crate) fn my_yapps_remove(state: Active, request: IdRequest) -> Result<bool, CommandError> {
    store_of(&state).remove(&request.id).map_err(storage_error)
}

/// The bundle of an official or an added Yapp, for the commands that send it into a chat, as raw
/// bytes (an `ArrayBuffer` in the webview), never a JSON number array.
#[tauri::command]
pub(crate) async fn my_yapps_bundle(
    state: Active,
    request: IdRequest,
) -> Result<tauri::ipc::Response, CommandError> {
    off_window_thread(move || bundle(&state, request))
        .await
        .map(tauri::ipc::Response::new)
}

/// Runs `work` on a Yapp's files, up to 10 MB of them, away from the window's thread.
async fn off_window_thread<T: Send + 'static>(
    work: impl FnOnce() -> Result<T, CommandError> + Send + 'static,
) -> Result<T, CommandError> {
    tokio::task::spawn_blocking(work)
        .await
        .map_err(|_| CommandError::from_code("webxdc_storage_unavailable"))?
}

/// [`my_yapps_bundle`] on the account's state.
pub(crate) fn bundle(
    state: &crate::state::DesktopState,
    request: IdRequest,
) -> Result<Vec<u8>, CommandError> {
    if let Some((_, bytes)) = official().iter().find(|(yapp, _)| yapp.id == request.id) {
        return Ok(bytes.to_vec());
    }
    let (_, bytes) = store_of(state)
        .get(&request.id)
        .map_err(storage_error)?
        .ok_or_else(|| CommandError::from_code("my_yapps_missing"))?;
    Ok(bytes)
}

/// For a bot's AI agent (`local_mcp.rs`, `headless_account.rs`): the official Yapps and the
/// ones this account kept, as `{"id", "name", "description", "fileName"}` rows.
pub(crate) fn library(
    state: &crate::state::DesktopState,
) -> (Vec<serde_json::Value>, Vec<serde_json::Value>) {
    let official = official()
        .iter()
        .map(|(yapp, _)| {
            serde_json::json!({"id": yapp.id, "name": yapp.name,
                "description": yapp.description, "fileName": yapp.file_name})
        })
        .collect();
    let kept = store_of(state)
        .list()
        .into_iter()
        .map(|yapp| {
            serde_json::json!({"id": yapp.id, "name": yapp.name,
                "description": yapp.description, "fileName": yapp.file_name})
        })
        .collect();
    (official, kept)
}

/// The file name and bytes of an official or kept Yapp by its id (bundle hash).
pub(crate) fn named_bundle(
    state: &crate::state::DesktopState,
    id: &str,
) -> Option<(String, Vec<u8>)> {
    if let Some((yapp, bytes)) = official().iter().find(|(yapp, _)| yapp.id == id) {
        return Some((yapp.file_name.clone(), bytes.to_vec()));
    }
    store_of(state)
        .get(id)
        .ok()
        .flatten()
        .map(|(yapp, bytes)| (yapp.file_name, bytes))
}

/// Keeps a Yapp an AI agent made for this account, checked as an added file is.
pub(crate) fn keep_made(
    state: &crate::state::DesktopState,
    file_name: &str,
    bytes: &[u8],
) -> Result<MyYapp, CommandError> {
    keep(state, file_name, bytes, None, MyYappSource::File, None)
}

/// The bundle of an official Yapp or one this account kept, by bundle hash (lowercase hex);
/// `None` when this device holds no such Yapp.
pub(crate) fn held_bundle(state: &crate::state::DesktopState, id: &str) -> Option<Vec<u8>> {
    if let Some((_, bytes)) = official().iter().find(|(yapp, _)| yapp.id == id) {
        return Some(bytes.to_vec());
    }
    store_of(state)
        .get(id)
        .ok()
        .flatten()
        .map(|(_, bytes)| bytes)
}

/// The file name a link's bundle is kept under: its last path segment, as `<name>.xdc`.
fn link_file_name(src: &str) -> String {
    let last = src.rsplit('/').next().unwrap_or("yapp");
    let stem = last
        .strip_suffix(".update.json")
        .or_else(|| last.strip_suffix(".xdc"))
        .unwrap_or(last);
    let stem: String = stem
        .chars()
        .filter(|character| {
            character.is_ascii_alphanumeric() || matches!(character, '-' | '_' | '.')
        })
        .take(64)
        .collect();
    format!("{}.xdc", if stem.is_empty() { "yapp" } else { &stem })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Review YA-8: an older document served again at the same address is no update.
    #[test]
    fn only_a_newer_version_replaces_a_held_yapp() {
        assert!(newer(Some("1.2.0"), Some("1.3.0")));
        assert!(!newer(Some("1.3.0"), Some("1.3.0")));
        assert!(!newer(Some("1.3.0"), Some("1.2.0")));
        assert!(!newer(Some("1.3.0"), Some("1.3.0-beta")));
        assert!(newer(None, None), "a bare bundle link: the hash decides");
    }

    #[test]
    fn every_bundled_official_yapp_is_a_valid_yapp() {
        assert_eq!(
            official().len(),
            bundled::BUNDLED_YAPPS.len(),
            "each bundled file opens as a Yapp"
        );
        for (yapp, bytes) in official() {
            assert_eq!(
                yapp.id,
                data_encoding::HEXLOWER.encode(&hub_core::webxdc::app_bundle_hash(bytes))
            );
            assert!(!yapp.name.is_empty());
        }
        assert!(
            official()
                .iter()
                .any(|(yapp, _)| yapp.file_name == "checklist.xdc")
        );
    }

    /// "Save to My Yapps": a verified catalog entry is kept as `catalog` (Update works), any
    /// other bundle as `file` named for its manifest, the same bundle twice is one entry, and a
    /// bundle that is no Yapp is refused as an added file is.
    #[test]
    fn a_chat_yapp_is_saved_as_its_catalog_entry_or_a_file_once() {
        let directory = tempfile::tempdir().unwrap();
        let state = crate::state::DesktopState::open(Some(directory.path())).unwrap();
        let (official_yapp, bytes) = official()
            .iter()
            .find(|(yapp, _)| yapp.file_name == "checklist.xdc")
            .unwrap();

        let saved = save_bundle(&state, bytes, "Check list!", None).unwrap();
        assert_eq!(saved.id, official_yapp.id);
        assert_eq!(saved.source, MyYappSource::File);
        assert_eq!(saved.file_name, "Check list.xdc");
        let again = save_bundle(
            &state,
            bytes,
            "Other",
            Some(("checklist".to_owned(), "1.2.0".to_owned())),
        )
        .unwrap();
        assert_eq!(again.source, MyYappSource::File, "already kept: unchanged");
        assert_eq!(store_of(&state).list().len(), 1, "one entry per bundle");

        store_of(&state).remove(&saved.id).unwrap();
        let catalog = save_bundle(
            &state,
            bytes,
            "Checklist",
            Some(("checklist".to_owned(), "1.2.0".to_owned())),
        )
        .unwrap();
        assert_eq!(
            catalog.source,
            MyYappSource::Catalog {
                app_id: "checklist".to_owned()
            }
        );
        assert_eq!(catalog.version.as_deref(), Some("1.2.0"));
        assert_eq!(catalog.file_name, "checklist.xdc");

        assert!(save_bundle(&state, b"not a zip", "Broken", None).is_err());
    }

    /// Without the session's signed entry, or with other bytes, there is no catalog source.
    #[test]
    fn an_unverified_catalog_claim_saves_a_file() {
        let directory = tempfile::tempdir().unwrap();
        let state = crate::state::DesktopState::open(Some(directory.path())).unwrap();
        assert_eq!(
            crate::webxdc_catalog::verified_catalog_app(&state, "checklist", b"bytes"),
            None
        );
    }

    /// Saving is refused while the app is locked, and goes through the chat-lock check of its
    /// instance's chat (a FREE command whose handler checks the chat, like removing one).
    #[test]
    fn saving_a_chat_yapp_is_guarded_by_both_locks() {
        assert!(
            !crate::app_lock_guard::ALLOWED_WHILE_LOCKED.contains(&"my_yapps_save_instance"),
            "refused while the app is locked"
        );
        assert!(crate::app_lock_guard::REFUSED_WHILE_LOCKED.contains(&"my_yapps_save_instance"));
        assert!(crate::chat_lock_guard::FREE.contains(&"my_yapps_save_instance"));
    }

    #[test]
    fn a_link_names_its_bundle_by_its_last_segment() {
        assert_eq!(
            link_file_name("https://yappers.io/yapps/checklist.update.json"),
            "checklist.xdc"
        );
        assert_eq!(
            link_file_name("https://yappers.io/yapps/apps/chess.xdc"),
            "chess.xdc"
        );
        assert_eq!(
            link_file_name("https://yappers.io/yapps/%2e%2e.xdc"),
            "2e2e.xdc"
        );
    }
}
