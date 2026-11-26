//! The Yapp catalog's per-account settings (`webxdc_catalog`, S9): the answer
//! to the IP notice, and the highest signed catalog generation accepted.
//!
//! Both are per account, held in that account's own data directory in
//! `webxdc-catalog.json`, so one account's privacy decision never answers the
//! notice for the next. A swap opens the next account's own file; a missing or
//! unreadable file is unconfirmed with generation 0, and the notice is asked
//! again.

use std::{
    path::{Path, PathBuf},
    sync::Mutex,
};

use hub_core::sync::LockExt;
use serde::{Deserialize, Serialize};

use super::DesktopState;
use super::settings_file::{read_settings_file, write_settings_file};

const WEBXDC_CATALOG_SETTINGS_FILE: &str = "webxdc-catalog.json";

#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct StoredWebxdcCatalog {
    ip_confirmed: bool,
    /// The highest signed catalog generation this account accepted; an older one is refused.
    generation: u64,
}

/// This account's catalog settings (see the module doc), held by
/// [`super::DesktopState`].
pub(super) struct DesktopWebxdcCatalog {
    path: PathBuf,
    stored: Mutex<StoredWebxdcCatalog>,
}

impl DesktopWebxdcCatalog {
    /// The settings read back from `data_dir`; an unreadable file stays
    /// unconfirmed and is only rewritten by a new confirmation.
    pub(super) fn open(data_dir: &Path) -> Self {
        let path = data_dir.join(WEBXDC_CATALOG_SETTINGS_FILE);
        let stored = match read_settings_file::<StoredWebxdcCatalog>(&path) {
            Ok(stored) => stored.unwrap_or_default(),
            Err(error) => {
                tracing::warn!(%error, "Yapp catalog settings were unreadable");
                StoredWebxdcCatalog::default()
            }
        };
        Self {
            path,
            stored: Mutex::new(stored),
        }
    }

    /// Whether this account already answered the IP notice.
    pub(super) fn ip_confirmed(&self) -> bool {
        self.stored.lock_unpoisoned().ip_confirmed
    }

    /// Record this account's confirmation and answer it. A failed write still
    /// lets this run's fetch go ahead; the next start asks again.
    pub(super) fn confirm_ip(&self) -> bool {
        let mut stored = self.stored.lock_unpoisoned();
        stored.ip_confirmed = true;
        self.save(&stored, "Yapp catalog IP consent was not saved");
        true
    }

    /// The highest catalog generation this account accepted (0 before any).
    pub(super) fn generation(&self) -> u64 {
        self.stored.lock_unpoisoned().generation
    }

    /// Raise the accepted generation; a lower or equal one changes nothing.
    pub(super) fn accept_generation(&self, generation: u64) {
        let mut stored = self.stored.lock_unpoisoned();
        if generation <= stored.generation {
            return;
        }
        stored.generation = generation;
        self.save(&stored, "the Yapp catalog generation was not saved");
    }

    fn save(&self, stored: &StoredWebxdcCatalog, failure: &str) {
        if let Err(error) = write_settings_file(&self.path, stored) {
            tracing::warn!(%error, "{failure}");
        }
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

    /// The highest signed Yapp catalog generation this account accepted.
    pub(crate) fn webxdc_catalog_generation(&self) -> u64 {
        self.webxdc_catalog.generation()
    }

    /// Record a verified catalog's generation (only ever raised).
    pub(crate) fn accept_webxdc_catalog_generation(&self, generation: u64) {
        self.webxdc_catalog.accept_generation(generation);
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

    #[test]
    fn the_accepted_catalog_generation_only_rises_and_survives_a_reopen() {
        let dir = tempfile::tempdir().unwrap();
        let state = DesktopState::open(Some(dir.path())).unwrap();
        assert_eq!(state.webxdc_catalog_generation(), 0);
        state.accept_webxdc_catalog_generation(5);
        state.accept_webxdc_catalog_generation(3);
        assert_eq!(state.webxdc_catalog_generation(), 5);
        assert!(state.confirm_webxdc_catalog_ip());
        drop(state);
        let reopened = DesktopState::open(Some(dir.path())).unwrap();
        assert_eq!(reopened.webxdc_catalog_generation(), 5);
        assert!(reopened.webxdc_catalog_ip_confirmed());
    }
}
