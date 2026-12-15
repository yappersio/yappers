//! The signed sticker pack catalog. The renderer asks for the catalog only on
//! a person's action (or an explicitly enabled daily auto-check); the host
//! verifies the signature under either pinned key, with the sticker domain,
//! every bound and every URL before returning a list. A chosen pack is
//! downloaded file by file, each checked against its signed size and SHA-256
//! and the existing sticker bounds, then stored as personal stickers.
//!
//! Downloaded packs are ordinary personal packs with a `catalog` marker on the
//! renderer side, so sending is the unchanged sticker path and removing a pack
//! never touches stickers already sent.

mod fetch;
pub(crate) mod format;

pub(crate) use fetch::HttpsStickerSource;
pub(crate) use format::StickerCatalogError;

use std::sync::{Mutex, OnceLock};

use hub_core::ids::AccountId;
use hub_core::sync::LockExt;
use serde::{Deserialize, Serialize};

use crate::account_host::Active;
use crate::command_error::CommandError;
use crate::signed_catalog::Localized;

use self::format::{CatalogPack, CatalogPackView};

/// The verified list returned to the renderer.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct StickerCatalog {
    packs: Vec<CatalogPackView>,
    catalog_sha256: String,
    key_fingerprint: String,
}

/// The fetch request. `acknowledgeIp` is the renderer's record that the person
/// saw the privacy notice; the host remembers it for the account.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct CatalogFetchRequest {
    acknowledge_ip: bool,
}

/// One installed pack: its signed metadata and the personal stickers the host
/// stored. The renderer creates or replaces a catalog pack with this.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct StickerCatalogInstall {
    id: String,
    version: String,
    title: Localized,
    author: String,
    license: String,
    stickers: Vec<InstalledSticker>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct InstalledSticker {
    sticker_id: String,
    title: String,
    keywords: Vec<String>,
    width: u16,
    height: u16,
    encoded_bytes: u64,
}

struct FetchedCatalog {
    account: AccountId,
    packs: Vec<CatalogPack>,
}

/// Session memory: the verified packs of the last fetch. Not persisted: a
/// restart asks the account again and re-verifies.
#[derive(Default)]
struct CatalogSession {
    catalog: Mutex<Option<FetchedCatalog>>,
}

impl CatalogSession {
    fn stored_pack(
        &self,
        account: AccountId,
        id: &str,
    ) -> Result<CatalogPack, StickerCatalogError> {
        let catalog = self.catalog.lock_unpoisoned();
        let fetched = catalog.as_ref().ok_or(StickerCatalogError::NotFetched)?;
        if fetched.account != account {
            return Err(StickerCatalogError::NotFetched);
        }
        fetched
            .packs
            .iter()
            .find(|pack| pack.id == id)
            .cloned()
            .ok_or(StickerCatalogError::UnknownPack)
    }

    fn store(&self, account: AccountId, packs: Vec<CatalogPack>) {
        *self.catalog.lock_unpoisoned() = Some(FetchedCatalog { account, packs });
    }
}

fn session() -> &'static CatalogSession {
    static SESSION: OnceLock<CatalogSession> = OnceLock::new();
    SESSION.get_or_init(CatalogSession::default)
}

fn command_error(error: StickerCatalogError) -> CommandError {
    CommandError::from_code(error.code())
}

/// Whether this account already answered the notice, and whether this platform
/// is allowed to ask. No socket opens before both.
fn consent(state: &crate::state::DesktopState, acknowledge: bool) -> Result<bool, CommandError> {
    if crate::signed_catalog::pinned_keys().is_empty() {
        return Err(command_error(StickerCatalogError::NotConfigured));
    }
    Ok(if acknowledge {
        state.confirm_sticker_catalog_privacy()
    } else {
        state.sticker_catalog_privacy_confirmed()
    })
}

/// Fetch and verify the sticker catalog. Refused before any request when the
/// account has not answered the privacy notice.
#[tauri::command]
pub(crate) async fn sticker_catalog_fetch(
    state: Active,
    request: CatalogFetchRequest,
) -> Result<StickerCatalog, CommandError> {
    fetch_catalog(&state, request).await
}

/// The catalog while none is published: no packs, the hash of no bytes, and the pinned key
/// that would sign one.
fn empty_catalog() -> StickerCatalog {
    StickerCatalog {
        packs: Vec::new(),
        catalog_sha256: crate::signed_catalog::sha256_hex(&[]),
        key_fingerprint: crate::signed_catalog::pinned_keys()
            .first()
            .map(crate::signed_catalog::fingerprint)
            .unwrap_or_default(),
    }
}

/// [`sticker_catalog_fetch`] on the account's state.
pub(crate) async fn fetch_catalog(
    state: &crate::state::DesktopState,
    request: CatalogFetchRequest,
) -> Result<StickerCatalog, CommandError> {
    let account = state
        .event_account_id()
        .ok_or_else(|| CommandError::from_code("account_no_open"))?;
    let confirmed = consent(state, request.acknowledge_ip)?;
    if !confirmed {
        return Err(command_error(StickerCatalogError::PrivacyRequired));
    }
    let min_generation = state
        .sticker_catalog_generation()
        .map_err(|_| command_error(StickerCatalogError::Storage))?;
    let source = HttpsStickerSource::new().map_err(command_error)?;
    let (verified, catalog_sha256, key_fingerprint) =
        match fetch::load_catalog(&source, true, min_generation).await {
            Ok(loaded) => loaded,
            // 0.0.3: no catalog is published yet (yappers.io answers 404). That is an empty
            // catalog, shown as the dialog's empty state, not an "offline" error.
            Err(StickerCatalogError::NotPublished) => {
                session().store(account, Vec::new());
                return Ok(empty_catalog());
            }
            Err(error) => return Err(command_error(error)),
        };
    state
        .accept_sticker_catalog_generation(verified.generation)
        .map_err(|_| command_error(StickerCatalogError::Storage))?;
    let packs = verified.packs;
    let view = StickerCatalog {
        packs: packs.iter().map(CatalogPack::view).collect(),
        catalog_sha256,
        key_fingerprint,
    };
    session().store(account, packs);
    Ok(view)
}

/// One catalog pack's cover bytes (its cover is one of its stickers), checked
/// against the signed hash and the sticker bounds before it reaches the UI.
#[tauri::command]
pub(crate) async fn sticker_catalog_cover(
    pack_id: String,
    state: Active,
) -> Result<tauri::ipc::Response, CommandError> {
    let account = state
        .event_account_id()
        .ok_or_else(|| CommandError::from_code("account_no_open"))?;
    if !state.sticker_catalog_privacy_confirmed() {
        return Err(command_error(StickerCatalogError::PrivacyRequired));
    }
    let pack = session()
        .stored_pack(account, &pack_id)
        .map_err(command_error)?;
    let source = HttpsStickerSource::new().map_err(command_error)?;
    let bytes = fetch::download_cover(&source, &pack)
        .await
        .map_err(command_error)?;
    let title = pack.cover_sticker().title.clone();
    let check = bytes.clone();
    tokio::task::spawn_blocking(move || validate_canonical(&check, &title))
        .await
        .map_err(|_| command_error(StickerCatalogError::Storage))?
        .map_err(command_error)?;
    Ok(tauri::ipc::Response::new(bytes))
}

/// Download and install one catalog pack. Every file is verified before any
/// file is stored, so one bad hash refuses the whole pack and leaves the
/// person's existing packs untouched.
#[tauri::command]
pub(crate) async fn sticker_catalog_install(
    pack_id: String,
    state: Active,
) -> Result<StickerCatalogInstall, CommandError> {
    install_pack(&state, pack_id).await
}

/// [`sticker_catalog_install`] on the account's state.
pub(crate) async fn install_pack(
    state: &crate::state::DesktopState,
    pack_id: String,
) -> Result<StickerCatalogInstall, CommandError> {
    let account = state
        .event_account_id()
        .ok_or_else(|| CommandError::from_code("account_no_open"))?;
    if !state.sticker_catalog_privacy_confirmed() {
        return Err(command_error(StickerCatalogError::PrivacyRequired));
    }
    let pack = session()
        .stored_pack(account, &pack_id)
        .map_err(command_error)?;
    let source = HttpsStickerSource::new().map_err(command_error)?;
    let files = fetch::download_pack(&source, &pack)
        .await
        .map_err(command_error)?;
    let prepared = tokio::task::spawn_blocking(move || {
        let mut prepared = Vec::with_capacity(files.len());
        for file in files {
            let sticker = validate_canonical(&file.bytes, &file.sticker.title)?;
            prepared.push((file.sticker, sticker));
        }
        Ok::<_, StickerCatalogError>(prepared)
    })
    .await
    .map_err(|_| command_error(StickerCatalogError::Storage))?
    .map_err(command_error)?;

    let imported: Vec<_> = prepared
        .iter()
        .map(|(_, sticker)| sticker.clone())
        .collect();
    state
        .store_catalog_stickers(&imported)
        .map_err(|_| command_error(StickerCatalogError::Storage))?;

    Ok(StickerCatalogInstall {
        id: pack.id,
        version: pack.version,
        title: pack.title,
        author: pack.author,
        license: pack.license,
        stickers: prepared
            .into_iter()
            .map(|(file, sticker)| InstalledSticker {
                sticker_id: crate::state::encode_id(&sticker.sticker_id),
                title: file.title,
                keywords: file.emoji,
                width: sticker.width,
                height: sticker.height,
                encoded_bytes: sticker.bytes.len() as u64,
            })
            .collect(),
    })
}

/// The catalog's files must already be canonical sticker WebPs: the signed
/// hash names the exact bytes stored, so a re-encoding is a refusal, not a
/// silent substitution.
fn validate_canonical(
    bytes: &[u8],
    title: &str,
) -> Result<hub_app::ImportedSticker, StickerCatalogError> {
    let sticker =
        hub_app::import_sticker(bytes, title).map_err(|_| StickerCatalogError::InvalidSticker)?;
    if sticker.bytes != bytes {
        return Err(StickerCatalogError::InvalidSticker);
    }
    Ok(sticker)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 0.0.3: yappers.io serves no catalog yet (404); the app shows the empty list, which
    /// the bridge accepts (a 64-hex hash and a fingerprint), instead of "offline".
    #[test]
    fn an_unpublished_catalog_is_an_empty_list_the_bridge_accepts() {
        let empty = empty_catalog();
        assert!(empty.packs.is_empty());
        assert_eq!(empty.catalog_sha256.len(), 64);
        assert!(
            empty
                .catalog_sha256
                .bytes()
                .all(|byte| byte.is_ascii_hexdigit())
        );
        if !crate::signed_catalog::pinned_keys().is_empty() {
            assert!(!empty.key_fingerprint.is_empty());
        }
    }

    fn account(seed: u8) -> AccountId {
        AccountId::from_bytes([seed; 32])
    }

    fn pack(id: &str) -> CatalogPack {
        CatalogPack {
            id: id.to_owned(),
            version: "1.0.0".to_owned(),
            title: Localized(std::collections::BTreeMap::from([(
                "en".to_owned(),
                "Dots".to_owned(),
            )])),
            author: "Yappers".to_owned(),
            license: "CC0-1.0".to_owned(),
            cover: "one.webp".to_owned(),
            stickers: Vec::new(),
            total_size: 1,
        }
    }

    #[test]
    fn a_pack_is_only_read_back_for_the_account_that_fetched_it() {
        let session = CatalogSession::default();
        assert_eq!(
            session.stored_pack(account(1), "example"),
            Err(StickerCatalogError::NotFetched)
        );
        session.store(account(1), vec![pack("example")]);
        assert_eq!(
            session.stored_pack(account(1), "example").unwrap().id,
            "example"
        );
        assert_eq!(
            session.stored_pack(account(1), "other"),
            Err(StickerCatalogError::UnknownPack)
        );
        assert_eq!(
            session.stored_pack(account(2), "example"),
            Err(StickerCatalogError::NotFetched)
        );
    }

    #[test]
    fn a_non_webp_file_is_not_a_sticker() {
        assert_eq!(
            validate_canonical(b"not a webp", "One"),
            Err(StickerCatalogError::InvalidSticker)
        );
    }
}
