//! The signed mini app catalog (lane `webxdc-apps`, S9). The renderer asks for
//! the catalog only on a person's action; the host verifies the signature
//! under either pinned Ed25519 key (main or backup), every bound and every URL
//! before it returns anything, and a chosen `.xdc` is downloaded and
//! hash-checked from the signed entry, never from a renderer-supplied URL.
//!
//! This module owns no mini app runner code: verified bytes go to the existing
//! `webxdc_open` command, and the S2 archive guards still apply there.

mod fetch;
mod format;
mod link;

pub(crate) use fetch::answers_directly;
pub(crate) use link::LinkedYapp;

use std::sync::{Mutex, OnceLock};

use hub_core::ids::AccountId;
use hub_core::sync::LockExt;
use serde::{Deserialize, Serialize};

use crate::account_host::Active;
use crate::command_error::CommandError;

use self::format::{CatalogApp, CatalogAppView, CatalogError};

/// The verified list returned to the renderer.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct WebxdcCatalog {
    apps: Vec<CatalogAppView>,
    catalog_sha256: String,
    key_fingerprint: String,
}

/// The fetch request. `acknowledgeIp` is the renderer's record that the person
/// saw the IP notice; the host remembers it for the account.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct CatalogFetchRequest {
    acknowledge_ip: bool,
}

struct FetchedCatalog {
    account: AccountId,
    apps: Vec<CatalogApp>,
}

/// Session memory: the verified apps of the last fetch. It is deliberately
/// not persisted: a restart asks the account again and re-verifies.
#[derive(Default)]
struct CatalogSession {
    catalog: Mutex<Option<FetchedCatalog>>,
}

impl CatalogSession {
    /// Run `fetch` only when this account already answered the IP notice. The
    /// closure is not called otherwise, so no request is even constructed.
    fn with_confirmation<T>(
        &self,
        confirmed: bool,
        fetch: impl FnOnce() -> T,
    ) -> Result<T, CatalogError> {
        if !confirmed {
            return Err(CatalogError::PrivacyRequired);
        }
        Ok(fetch())
    }

    /// The signed entry for `id`, only from a catalog fetched for this account.
    fn stored_app(&self, account: AccountId, id: &str) -> Result<CatalogApp, CatalogError> {
        let catalog = self.catalog.lock_unpoisoned();
        let fetched = catalog.as_ref().ok_or(CatalogError::NotFetched)?;
        if fetched.account != account {
            return Err(CatalogError::NotFetched);
        }
        fetched
            .apps
            .iter()
            .find(|app| app.id == id)
            .cloned()
            .ok_or(CatalogError::UnknownApp)
    }

    fn store(&self, account: AccountId, apps: Vec<CatalogApp>) {
        *self.catalog.lock_unpoisoned() = Some(FetchedCatalog { account, apps });
    }
}

fn session() -> &'static CatalogSession {
    static SESSION: OnceLock<CatalogSession> = OnceLock::new();
    SESSION.get_or_init(CatalogSession::default)
}

fn command_error(error: CatalogError) -> CommandError {
    CommandError::from_code(error.code())
}

/// An entry that needs a newer host is listed but never downloaded.
fn check_downloadable(app: &CatalogApp) -> Result<(), CatalogError> {
    if app.min_api > hub_core::webxdc::MINIAPP_HOST_API {
        return Err(CatalogError::NeedsNewerApp);
    }
    Ok(())
}

/// Fetch and verify the catalog. Refused before any socket when the session has
/// no privacy confirmation or the build does not pin a real key.
#[tauri::command]
pub(crate) async fn webxdc_catalog_fetch(
    state: Active,
    request: CatalogFetchRequest,
) -> Result<WebxdcCatalog, CommandError> {
    let account = state
        .event_account_id()
        .ok_or_else(|| CommandError::from_code("account_no_open"))?;
    if crate::signed_catalog::pinned_keys().is_empty() {
        return Err(command_error(CatalogError::NotConfigured));
    }
    let confirmed = if request.acknowledge_ip {
        state.confirm_webxdc_catalog_ip()
    } else {
        state.webxdc_catalog_ip_confirmed()
    };
    let min_generation = state.webxdc_catalog_generation();
    let pending = session()
        .with_confirmation(confirmed, || fetch::fetch_catalog(min_generation))
        .map_err(command_error)?;
    let (verified, catalog_sha256, key_fingerprint) = pending.await.map_err(command_error)?;
    state.accept_webxdc_catalog_generation(verified.generation);
    let apps = verified.apps;
    let view = WebxdcCatalog {
        apps: apps.iter().map(CatalogAppView::from).collect(),
        catalog_sha256,
        key_fingerprint,
    };
    session().store(account, apps);
    Ok(view)
}

/// My Yapps: download one app of the catalog this account fetched, verified against its signed
/// entry. Answers the app id, version and bytes.
pub(crate) async fn download_catalog_app(
    state: &crate::state::DesktopState,
    app_id: &str,
) -> Result<(String, String, Vec<u8>), CommandError> {
    let account = state
        .event_account_id()
        .ok_or_else(|| CommandError::from_code("account_no_open"))?;
    if !state.webxdc_catalog_ip_confirmed() {
        return Err(command_error(CatalogError::PrivacyRequired));
    }
    let app = session()
        .stored_app(account, app_id)
        .map_err(command_error)?;
    check_downloadable(&app).map_err(command_error)?;
    let bytes = fetch::download_app(&app).await.map_err(command_error)?;
    Ok((app.id, app.version, bytes))
}

/// The signed catalog entry `app_id` of the catalog this account fetched in this session, when
/// `bytes` are exactly that entry's file (its signed SHA-256): its id and version. No request is
/// made; a catalog not fetched, another account's, or any other bytes answer `None`.
pub(crate) fn verified_catalog_app(
    state: &crate::state::DesktopState,
    app_id: &str,
    bytes: &[u8],
) -> Option<(String, String)> {
    let account = state.event_account_id()?;
    let app = session().stored_app(account, app_id).ok()?;
    (crate::signed_catalog::sha256_hex(bytes) == app.sha256).then_some((app.id, app.version))
}

/// The add link's source (`yappers://yapps/add?src=`): refused before any request unless it is
/// a yappers.io update document or bundle, and only after this account answered the IP notice.
pub(crate) async fn fetch_link(
    state: &crate::state::DesktopState,
    src: &str,
    acknowledge_ip: bool,
) -> Result<LinkedYapp, CommandError> {
    link::link_kind(src).map_err(|_| CommandError::from_code("webxdc_link_invalid"))?;
    let confirmed = if acknowledge_ip {
        state.confirm_webxdc_catalog_ip()
    } else {
        state.webxdc_catalog_ip_confirmed()
    };
    if !confirmed {
        return Err(command_error(CatalogError::PrivacyRequired));
    }
    link::fetch_link(src).await.map_err(command_error)
}

#[cfg(test)]
mod tests {
    use super::format::Localized;
    use super::*;

    fn account(seed: u8) -> AccountId {
        AccountId::from_bytes([seed; 32])
    }

    fn app(id: &str) -> CatalogApp {
        CatalogApp {
            id: id.to_owned(),
            name: Localized(std::collections::BTreeMap::from([
                ("en".to_owned(), "Checklist".to_owned()),
                ("tr".to_owned(), "Yapılacaklar".to_owned()),
            ])),
            description: Localized(std::collections::BTreeMap::from([
                ("en".to_owned(), "A shared list.".to_owned()),
                ("tr".to_owned(), "Ortak bir liste.".to_owned()),
            ])),
            icon: "https://yappers.io/yapps/icons/checklist.png".to_owned(),
            version: "1.0.0".to_owned(),
            url: "https://yappers.io/yapps/a.xdc".to_owned(),
            sha256: "a".repeat(64),
            size: 1,
            licence: "MIT".to_owned(),
            source: "https://github.com/yappersio/yappers-official-yapps".to_owned(),
            min_api: 1,
        }
    }

    #[test]
    fn the_privacy_gate_runs_nothing_before_a_confirmation() {
        let session = CatalogSession::default();
        let mut ran = false;
        assert_eq!(
            session.with_confirmation(false, || {
                ran = true;
            }),
            Err(CatalogError::PrivacyRequired)
        );
        assert!(!ran, "an unconfirmed fetch must not run");
        assert_eq!(session.with_confirmation(true, || 7), Ok(7));
    }

    #[test]
    fn a_download_uses_only_the_entry_stored_for_the_same_account() {
        let session = CatalogSession::default();
        assert_eq!(
            session.stored_app(account(1), "app.one"),
            Err(CatalogError::NotFetched)
        );
        session.store(account(1), vec![app("app.one")]);
        assert_eq!(
            session.stored_app(account(1), "app.one").unwrap().id,
            "app.one"
        );
        assert_eq!(
            session.stored_app(account(1), "app.two"),
            Err(CatalogError::UnknownApp)
        );
        assert_eq!(
            session.stored_app(account(2), "app.one"),
            Err(CatalogError::NotFetched)
        );
    }

    #[test]
    fn an_app_that_needs_a_newer_host_is_listed_but_not_downloaded() {
        let mut older = app("app.one");
        assert_eq!(check_downloadable(&older), Ok(()));
        older.min_api = hub_core::webxdc::MINIAPP_HOST_API + 1;
        assert_eq!(check_downloadable(&older), Err(CatalogError::NeedsNewerApp));
    }
}
