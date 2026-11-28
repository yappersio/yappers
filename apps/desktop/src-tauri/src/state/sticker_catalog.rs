//! The sticker catalog's per-account settings: the answer to the privacy
//! notice and the highest signed catalog generation accepted.
//!
//! Both live in the account's own data directory in `sticker-catalog.json`, so
//! one account's answer never answers the next, and a rollback refused for one
//! account is not remembered for another. A missing or unreadable file is
//! unconfirmed with generation 0, and the notice is asked again.

use std::{
    path::{Path, PathBuf},
    sync::Mutex,
};

use hub_core::sync::LockExt;
use serde::{Deserialize, Serialize};

use super::DesktopState;
use super::settings_file::{read_settings_file, write_settings_file};

const STICKER_CATALOG_SETTINGS_FILE: &str = "sticker-catalog.json";

#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct StoredStickerCatalog {
    privacy_confirmed: bool,
    /// The highest signed catalog generation this account accepted.
    generation: u64,
}

/// This account's sticker catalog settings, held by [`super::DesktopState`].
pub(super) struct DesktopStickerCatalog {
    path: PathBuf,
    stored: Mutex<StoredStickerCatalog>,
}

impl DesktopStickerCatalog {
    pub(super) fn open(data_dir: &Path) -> Self {
        let path = data_dir.join(STICKER_CATALOG_SETTINGS_FILE);
        let stored = match read_settings_file::<StoredStickerCatalog>(&path) {
            Ok(stored) => stored.unwrap_or_default(),
            Err(error) => {
                tracing::warn!(%error, "sticker catalog settings were unreadable");
                StoredStickerCatalog::default()
            }
        };
        Self {
            path,
            stored: Mutex::new(stored),
        }
    }

    pub(super) fn privacy_confirmed(&self) -> bool {
        self.stored.lock_unpoisoned().privacy_confirmed
    }

    pub(super) fn confirm_privacy(&self) -> bool {
        let mut stored = self.stored.lock_unpoisoned();
        stored.privacy_confirmed = true;
        self.save(&stored, "sticker catalog privacy consent was not saved");
        true
    }

    pub(super) fn generation(&self) -> u64 {
        self.stored.lock_unpoisoned().generation
    }

    pub(super) fn accept_generation(&self, generation: u64) {
        let mut stored = self.stored.lock_unpoisoned();
        if generation <= stored.generation {
            return;
        }
        stored.generation = generation;
        self.save(&stored, "the sticker catalog generation was not saved");
    }

    fn save(&self, stored: &StoredStickerCatalog, failure: &str) {
        if let Err(error) = write_settings_file(&self.path, stored) {
            tracing::warn!(%error, "{failure}");
        }
    }
}

impl DesktopState {
    /// Whether this account already answered the sticker catalog's privacy notice.
    pub(crate) fn sticker_catalog_privacy_confirmed(&self) -> bool {
        self.sticker_catalog.privacy_confirmed()
    }

    /// Record this account's answer to the notice and return it.
    pub(crate) fn confirm_sticker_catalog_privacy(&self) -> bool {
        self.sticker_catalog.confirm_privacy()
    }

    /// The highest signed sticker catalog generation this account accepted.
    pub(crate) fn sticker_catalog_generation(&self) -> u64 {
        self.sticker_catalog.generation()
    }

    /// Record a verified catalog's generation (only ever raised).
    pub(crate) fn accept_sticker_catalog_generation(&self, generation: u64) {
        self.sticker_catalog.accept_generation(generation);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_privacy_answer_belongs_to_one_account_and_survives_its_reopen() {
        let first = tempfile::tempdir().unwrap();
        let second = tempfile::tempdir().unwrap();
        let first_state = DesktopState::open(Some(first.path())).unwrap();
        let second_state = DesktopState::open(Some(second.path())).unwrap();
        assert!(!first_state.sticker_catalog_privacy_confirmed());
        assert!(!second_state.sticker_catalog_privacy_confirmed());
        assert!(first_state.confirm_sticker_catalog_privacy());
        assert!(first_state.sticker_catalog_privacy_confirmed());
        assert!(!second_state.sticker_catalog_privacy_confirmed());
        drop(first_state);
        let reopened = DesktopState::open(Some(first.path())).unwrap();
        assert!(reopened.sticker_catalog_privacy_confirmed());
    }

    #[test]
    fn the_accepted_generation_only_rises_and_survives_a_reopen() {
        let dir = tempfile::tempdir().unwrap();
        let state = DesktopState::open(Some(dir.path())).unwrap();
        assert_eq!(state.sticker_catalog_generation(), 0);
        state.accept_sticker_catalog_generation(5);
        state.accept_sticker_catalog_generation(3);
        assert_eq!(state.sticker_catalog_generation(), 5);
        drop(state);
        let reopened = DesktopState::open(Some(dir.path())).unwrap();
        assert_eq!(reopened.sticker_catalog_generation(), 5);
    }
}
