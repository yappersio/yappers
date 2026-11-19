//! The signed mini app catalog (lane `webxdc-apps`, S9). The renderer asks for
//! the catalog only on a person's action; the host verifies one pinned Ed25519
//! key, every bound and every URL before it returns anything, and a chosen
//! `.xdc` is downloaded and hash-checked from the signed entry, never from a
//! renderer-supplied URL.
//!
//! This module owns no mini app runner code: verified bytes go to the existing
//! `webxdc_open` command, and the S2 archive guards still apply there.

mod fetch;
mod format;
mod key;

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, OnceLock};

use hub_core::ids::AccountId;
use hub_core::sync::LockExt;
use serde::{Deserialize, Serialize};

use crate::account_host::Active;
use crate::commands::CommandError;

use self::format::{CatalogApp, CatalogAppView, CatalogError, Localized};

/// The verified list returned to the renderer.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct WebxdcCatalog {
    apps: Vec<CatalogAppView>,
    catalog_sha256: String,
    key_fingerprint: String,
}

/// The fetch request. `acknowledgeIp` is the renderer's record that the person
/// saw the GitHub IP notice; the host remembers it for the app session.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct CatalogFetchRequest {
    acknowledge_ip: bool,
}

/// The download request names only a signed app id, never a URL or hash.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct CatalogDownloadRequest {
    app_id: String,
}

/// The verified `.xdc`, ready for `webxdc_open`.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct WebxdcCatalogBundle {
    id: String,
    name: Localized,
    version: String,
    sha256: String,
    size: u64,
    bytes: Vec<u8>,
}

struct FetchedCatalog {
    account: AccountId,
    apps: Vec<CatalogApp>,
}

/// Session memory: the privacy answer and the verified apps of the last fetch.
/// It is deliberately not persisted: a restart asks again and re-verifies.
#[derive(Default)]
struct CatalogSession {
    ip_confirmed: AtomicBool,
    catalog: Mutex<Option<FetchedCatalog>>,
}

impl CatalogSession {
    /// Record an explicit confirmation and answer whether one exists now.
    fn confirm(&self, acknowledge: bool) -> bool {
        if acknowledge {
            self.ip_confirmed.store(true, Ordering::Release);
        }
        self.ip_confirmed.load(Ordering::Acquire)
    }

    /// Run `fetch` only when the session has a confirmation. The closure is not
    /// called otherwise, so no request is even constructed.
    fn with_confirmation<T>(
        &self,
        acknowledge: bool,
        fetch: impl FnOnce() -> T,
    ) -> Result<T, CatalogError> {
        if !self.confirm(acknowledge) {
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
    if app.min_api > format::HOST_API {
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
    if key::pinned_key().is_none() {
        return Err(command_error(CatalogError::NotConfigured));
    }
    let pending = session()
        .with_confirmation(request.acknowledge_ip, fetch::fetch_catalog)
        .map_err(command_error)?;
    let (apps, catalog_sha256, key_fingerprint) = pending.await.map_err(command_error)?;
    let view = WebxdcCatalog {
        apps: apps.iter().map(CatalogAppView::from).collect(),
        catalog_sha256,
        key_fingerprint,
    };
    session().store(account, apps);
    Ok(view)
}

/// Download one app from the signed entry and verify its exact size and SHA-256
/// before returning any bytes.
#[tauri::command]
pub(crate) async fn webxdc_catalog_download(
    state: Active,
    request: CatalogDownloadRequest,
) -> Result<WebxdcCatalogBundle, CommandError> {
    let account = state
        .event_account_id()
        .ok_or_else(|| CommandError::from_code("account_no_open"))?;
    if !session().confirm(false) {
        return Err(command_error(CatalogError::PrivacyRequired));
    }
    let app = session()
        .stored_app(account, &request.app_id)
        .map_err(command_error)?;
    check_downloadable(&app).map_err(command_error)?;
    let bytes = fetch::download_app(&app).await.map_err(command_error)?;
    Ok(WebxdcCatalogBundle {
        id: app.id,
        name: app.name,
        version: app.version,
        sha256: app.sha256,
        size: app.size,
        bytes,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn account(seed: u8) -> AccountId {
        AccountId::from_bytes([seed; 32])
    }

    fn app(id: &str) -> CatalogApp {
        CatalogApp {
            id: id.to_owned(),
            name: Localized {
                en: "Checklist".to_owned(),
                tr: "Yapılacaklar".to_owned(),
            },
            description: Localized {
                en: "A shared list.".to_owned(),
                tr: "Ortak bir liste.".to_owned(),
            },
            icon: "https://raw.githubusercontent.com/yappers/yappers-apps/main/icon.png".to_owned(),
            version: "1.0.0".to_owned(),
            url: "https://github.com/yappers/yappers-apps/releases/download/v1/a.xdc".to_owned(),
            sha256: "a".repeat(64),
            size: 1,
            licence: "MIT".to_owned(),
            source: "https://github.com/yappers/yappers-apps".to_owned(),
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
        assert!(session.confirm(false), "the session remembers the answer");
        assert_eq!(session.with_confirmation(false, || 8), Ok(8));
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
        older.min_api = format::HOST_API + 1;
        assert_eq!(check_downloadable(&older), Err(CatalogError::NeedsNewerApp));
    }
}
