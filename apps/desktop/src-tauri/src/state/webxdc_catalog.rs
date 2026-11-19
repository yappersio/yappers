//! The mini-app catalog's GitHub IP notice (`webxdc_catalog`, S9).
//!
//! The answer is per account, held in that account's own data directory in
//! `webxdc-catalog.json`, so one account's privacy decision never answers the
//! notice for the next. A swap opens the next account's own file; a missing or
//! unreadable file is unconfirmed, and the notice is asked again.

use std::{
    path::{Path, PathBuf},
    sync::atomic::{AtomicBool, Ordering},
};

use serde::{Deserialize, Serialize};

use super::DesktopState;
use super::settings_file::{read_settings_file, write_settings_file};

const WEBXDC_CATALOG_SETTINGS_FILE: &str = "webxdc-catalog.json";

#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct StoredWebxdcCatalog {
    ip_confirmed: bool,
}

/// This account's catalog settings (see the module doc), held by
/// [`super::DesktopState`].
pub(super) struct DesktopWebxdcCatalog {
    path: PathBuf,
    ip_confirmed: AtomicBool,
}

impl DesktopWebxdcCatalog {
    /// The settings read back from `data_dir`; an unreadable file stays
    /// unconfirmed and is only rewritten by a new confirmation.
    pub(super) fn open(data_dir: &Path) -> Self {
        let path = data_dir.join(WEBXDC_CATALOG_SETTINGS_FILE);
        let ip_confirmed = match read_settings_file::<StoredWebxdcCatalog>(&path) {
            Ok(stored) => stored.is_some_and(|stored| stored.ip_confirmed),
            Err(error) => {
                tracing::warn!(%error, "mini app catalog settings were unreadable");
                false
            }
        };
        Self {
            path,
            ip_confirmed: AtomicBool::new(ip_confirmed),
        }
    }

    /// Whether this account already answered the GitHub IP notice.
    pub(super) fn ip_confirmed(&self) -> bool {
        self.ip_confirmed.load(Ordering::Acquire)
    }

    /// Record this account's confirmation and answer it. A failed write still
    /// lets this run's fetch go ahead; the next start asks again.
    pub(super) fn confirm_ip(&self) -> bool {
        self.ip_confirmed.store(true, Ordering::Release);
        if let Err(error) =
            write_settings_file(&self.path, &StoredWebxdcCatalog { ip_confirmed: true })
        {
            tracing::warn!(%error, "mini app catalog IP consent was not saved");
        }
        true
    }
}

impl DesktopState {
    /// Whether this account already answered the mini-app catalog's GitHub IP
    /// notice.
    pub(crate) fn webxdc_catalog_ip_confirmed(&self) -> bool {
        self.webxdc_catalog.ip_confirmed()
    }

    /// Record this account's answer to the notice and return it.
    pub(crate) fn confirm_webxdc_catalog_ip(&self) -> bool {
        self.webxdc_catalog.confirm_ip()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_catalog_ip_consent_belongs_to_one_account_and_survives_its_reopen() {
        let first = tempfile::tempdir().unwrap();
        let second = tempfile::tempdir().unwrap();
        let first_state = DesktopState::open(Some(first.path())).unwrap();
        let second_state = DesktopState::open(Some(second.path())).unwrap();
        assert!(!first_state.webxdc_catalog_ip_confirmed());
        assert!(!second_state.webxdc_catalog_ip_confirmed());
        assert!(first_state.confirm_webxdc_catalog_ip());
        assert!(first_state.webxdc_catalog_ip_confirmed());
        assert!(
            !second_state.webxdc_catalog_ip_confirmed(),
            "one account's privacy answer must not reach another account"
        );
        drop(first_state);
        let reopened = DesktopState::open(Some(first.path())).unwrap();
        assert!(
            reopened.webxdc_catalog_ip_confirmed(),
            "the account's own answer survives its reopen"
        );
    }
}
