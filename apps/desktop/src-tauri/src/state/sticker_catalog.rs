//! The sticker catalog's per-account privacy answer, its per-account accepted
//! generation, and the device-wide rollback floor.
//!
//! The privacy answer and the account's own generation live in that account's
//! data directory in `sticker-catalog.json`. The floor lives once per device
//! in the app data directory in `sticker-catalog-floor.json`: the highest
//! generation any account on this device accepted. The effective floor is the
//! higher of the two, so a second account — or an account whose own file was
//! deleted — still refuses an older signed catalog. The floor write is
//! durable and atomic ([`write_settings_file`]); when it cannot be saved the
//! acceptance fails instead of pretending the rollback guard moved.
//!
//! A missing or unreadable account file is unconfirmed with generation 0, and
//! the notice is asked again. A missing floor file is 0; a floor file that
//! cannot be read fails the catalog fetch closed.

use std::{
    ffi::OsStr,
    path::{Path, PathBuf},
    sync::Mutex,
};

use hub_core::sync::LockExt;
use serde::{Deserialize, Serialize};

use super::DesktopState;
use super::settings_file::{SettingsFileError, read_settings_file, write_settings_file};

const STICKER_CATALOG_SETTINGS_FILE: &str = "sticker-catalog.json";
pub(crate) const STICKER_CATALOG_FLOOR_FILE: &str = "sticker-catalog-floor.json";

/// One process writes one floor: serialize the read/raise/write across the
/// account states that can be open at once, so an older value never lands on
/// a newer one.
static FLOOR_WRITE: Mutex<()> = Mutex::new(());

#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct StoredStickerCatalog {
    privacy_confirmed: bool,
    /// The highest signed catalog generation this account accepted.
    generation: u64,
}

#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct StoredFloor {
    /// The highest generation any account on this device accepted.
    generation: u64,
}

/// This account's sticker catalog settings and its device's floor, held by
/// [`super::DesktopState`].
pub(super) struct DesktopStickerCatalog {
    path: PathBuf,
    floor_path: PathBuf,
    stored: Mutex<StoredStickerCatalog>,
}

impl DesktopStickerCatalog {
    pub(super) fn open(data_dir: &Path) -> Self {
        Self::open_paths(
            data_dir.join(STICKER_CATALOG_SETTINGS_FILE),
            device_floor_path(data_dir),
        )
    }

    fn open_paths(path: PathBuf, floor_path: PathBuf) -> Self {
        let stored = match read_settings_file::<StoredStickerCatalog>(&path) {
            Ok(stored) => stored.unwrap_or_default(),
            Err(error) => {
                tracing::warn!(%error, "sticker catalog settings were unreadable");
                StoredStickerCatalog::default()
            }
        };
        Self {
            path,
            floor_path,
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

    /// The device floor, read fresh so another account's acceptance is seen
    /// even while both states are open. A floor that cannot be read now (an
    /// I/O error, a newer app's file) fails closed instead of falling back to
    /// 0. A damaged floor reads as 0: the account's own generation still
    /// guards it, and the next acceptance rewrites the file (never-brick D05).
    fn device_generation(&self) -> std::io::Result<u64> {
        match read_settings_file::<StoredFloor>(&self.floor_path) {
            Ok(floor) => Ok(floor.map_or(0, |floor| floor.generation)),
            Err(SettingsFileError::Parse(error)) => {
                tracing::warn!(%error, "the sticker catalog device floor is damaged; it is rewritten");
                Ok(0)
            }
            Err(error) => Err(std::io::Error::other(error.to_string())),
        }
    }

    /// The effective floor: the higher of this account's generation and the
    /// device's.
    pub(super) fn generation(&self) -> std::io::Result<u64> {
        let account = self.stored.lock_unpoisoned().generation;
        Ok(account.max(self.device_generation()?))
    }

    /// Raise the device floor first, then this account's own generation. A
    /// failed floor write is an error and leaves both unchanged, so a
    /// generation is never treated as accepted when the rollback guard did
    /// not move.
    pub(super) fn accept_generation(&self, generation: u64) -> std::io::Result<()> {
        let _guard = FLOOR_WRITE.lock_unpoisoned();
        let effective = self.generation()?;
        if generation <= effective {
            return Ok(());
        }
        write_settings_file(&self.floor_path, &StoredFloor { generation })?;
        let mut stored = self.stored.lock_unpoisoned();
        if generation > stored.generation {
            stored.generation = generation;
            self.save(&stored, "the sticker catalog generation was not saved");
        }
        Ok(())
    }

    fn save(&self, stored: &StoredStickerCatalog, failure: &str) {
        if let Err(error) = write_settings_file(&self.path, stored) {
            tracing::warn!(%error, "{failure}");
        }
    }
}

/// The accounts root is `app_data/accounts/<slot>`; the floor sits beside
/// `accounts/`. Any other layout (a test's single directory, a headless
/// runtime) keeps its floor in that directory.
fn device_floor_path(data_dir: &Path) -> PathBuf {
    let Some(accounts) = data_dir.parent() else {
        return data_dir.join(STICKER_CATALOG_FLOOR_FILE);
    };
    if accounts.file_name() != Some(OsStr::new("accounts")) {
        return data_dir.join(STICKER_CATALOG_FLOOR_FILE);
    }
    accounts
        .parent()
        .unwrap_or(accounts)
        .join(STICKER_CATALOG_FLOOR_FILE)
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

    /// The effective signed sticker catalog floor (account and device).
    pub(crate) fn sticker_catalog_generation(&self) -> std::io::Result<u64> {
        self.sticker_catalog.generation()
    }

    /// Record a verified catalog's generation. Fails when the device floor
    /// could not be saved.
    pub(crate) fn accept_sticker_catalog_generation(&self, generation: u64) -> std::io::Result<()> {
        self.sticker_catalog.accept_generation(generation)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn account_dir(root: &Path, name: &str) -> PathBuf {
        let path = root.join("accounts").join(name);
        std::fs::create_dir_all(&path).unwrap();
        path
    }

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
        assert_eq!(state.sticker_catalog_generation().unwrap(), 0);
        state.accept_sticker_catalog_generation(5).unwrap();
        state.accept_sticker_catalog_generation(3).unwrap();
        assert_eq!(state.sticker_catalog_generation().unwrap(), 5);
        drop(state);
        let reopened = DesktopState::open(Some(dir.path())).unwrap();
        assert_eq!(reopened.sticker_catalog_generation().unwrap(), 5);
    }

    #[test]
    fn a_second_account_or_a_deleted_account_file_still_refuses_an_older_catalog() {
        let root = tempfile::tempdir().unwrap();
        let first_dir = account_dir(root.path(), "1111111111111111");
        let second_dir = account_dir(root.path(), "2222222222222222");
        let first = DesktopState::open(Some(&first_dir)).unwrap();
        first.accept_sticker_catalog_generation(5).unwrap();
        // Deleting the account's own generation leaves the device floor.
        std::fs::remove_file(first_dir.join(STICKER_CATALOG_SETTINGS_FILE)).unwrap();
        drop(first);
        let reopened = DesktopState::open(Some(&first_dir)).unwrap();
        assert_eq!(reopened.sticker_catalog_generation().unwrap(), 5);
        // A different account on the same device sees the same floor.
        let second = DesktopState::open(Some(&second_dir)).unwrap();
        assert_eq!(second.sticker_catalog_generation().unwrap(), 5);
        second.accept_sticker_catalog_generation(6).unwrap();
        assert_eq!(reopened.sticker_catalog_generation().unwrap(), 6);
    }

    /// D05 (never-brick): a damaged device floor file must not stop the catalog for good:
    /// it reads as the account's own generation and the next acceptance rewrites it.
    #[test]
    fn a_damaged_device_floor_is_repaired_by_the_next_acceptance() {
        let dir = tempfile::tempdir().unwrap();
        let floor = dir.path().join(STICKER_CATALOG_FLOOR_FILE);
        let catalog = DesktopStickerCatalog::open_paths(
            dir.path().join(STICKER_CATALOG_SETTINGS_FILE),
            floor.clone(),
        );
        catalog.accept_generation(4).unwrap();
        std::fs::write(&floor, b"{ torn").unwrap();
        assert_eq!(
            catalog.generation().unwrap(),
            4,
            "the account floor still holds"
        );
        catalog.accept_generation(6).unwrap();
        assert_eq!(catalog.generation().unwrap(), 6);
        assert!(read_settings_file::<StoredFloor>(&floor).unwrap().is_some());
    }

    #[test]
    fn a_floor_that_cannot_be_saved_fails_the_acceptance() {
        let dir = tempfile::tempdir().unwrap();
        let catalog = DesktopStickerCatalog::open_paths(
            dir.path().join(STICKER_CATALOG_SETTINGS_FILE),
            dir.path().join("missing").join(STICKER_CATALOG_FLOOR_FILE),
        );
        assert!(catalog.accept_generation(5).is_err());
        assert_eq!(catalog.generation().unwrap(), 0);
    }
}
