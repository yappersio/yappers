//! My Yapps (owner decision 2026-11-24; internal notes 4.10): the Yapps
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

/// A Yapp's bundle, ready for the instance commands that send it into a chat.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct MyYappBundle {
    file_name: String,
    bytes: Vec<u8>,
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
    bundle: Vec<u8>,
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
pub(crate) fn my_yapps_list(state: Active) -> MyYappsList {
    MyYappsList {
        official: official().iter().map(|(yapp, _)| yapp.clone()).collect(),
        yapps: store_of(&state).list(),
    }
}

#[tauri::command]
pub(crate) fn my_yapps_add_file(
    state: Active,
    request: AddFileRequest,
) -> Result<MyYapp, CommandError> {
    keep(
        &state,
        &request.file_name,
        &request.bundle,
        None,
        MyYappSource::File,
        None,
    )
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
pub(crate) fn my_yapps_link_add(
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
    keep(
        &state,
        &link_file_name(&taken.src),
        &taken.linked.bytes,
        taken.linked.version,
        MyYappSource::Link { src: taken.src },
        None,
    )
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
    if id == held.id {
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

#[tauri::command]
pub(crate) fn my_yapps_remove(state: Active, request: IdRequest) -> Result<bool, CommandError> {
    store_of(&state).remove(&request.id).map_err(storage_error)
}

/// The bundle of an official or an added Yapp, for the commands that send it into a chat.
#[tauri::command]
pub(crate) fn my_yapps_bundle(
    state: Active,
    request: IdRequest,
) -> Result<MyYappBundle, CommandError> {
    if let Some((yapp, bytes)) = official().iter().find(|(yapp, _)| yapp.id == request.id) {
        return Ok(MyYappBundle {
            file_name: yapp.file_name.clone(),
            bytes: bytes.to_vec(),
        });
    }
    let (yapp, bytes) = store_of(&state)
        .get(&request.id)
        .map_err(storage_error)?
        .ok_or_else(|| CommandError::from_code("my_yapps_missing"))?;
    Ok(MyYappBundle {
        file_name: yapp.file_name,
        bytes,
    })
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
