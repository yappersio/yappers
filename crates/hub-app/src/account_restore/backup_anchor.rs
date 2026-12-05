//! RT-12: the newest backup version a words-only restore learned of. The mailbox recovery
//! record and every admitted holder's grant name the newest backup the account's root-holding
//! device knew; the highest one is kept here, so the backup search never installs an older copy
//! a former or malicious holder serves without the person's confirmation. Kept on disk as well
//! as in memory, like the proven holders (`super::relink`): the app restarts after the recovery
//! screen, before the search runs.
use std::path::Path;
use std::sync::{Mutex, PoisonError};

use hub_core::account_backup::AccountBackupVersion;

/// The anchor file, under the app's data directory.
const BACKUP_ANCHOR_FILE: &str = "restore-backup-anchor.bin";

/// The highest backup version this restore learned of; `None` until one is learned.
#[derive(Default)]
pub(crate) struct BackupAnchor(Mutex<Option<AccountBackupVersion>>);

impl BackupAnchor {
    /// Raises the anchor to `version` when it is higher than the one kept; never lowers it.
    pub(crate) fn raise(&self, data_dir: &Path, version: AccountBackupVersion) {
        if self.get(data_dir).is_some_and(|current| current >= version) {
            return;
        }
        let mut held = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        if held.is_some_and(|current| current >= version) {
            return;
        }
        *held = Some(version);
        if let Err(error) = save(data_dir, version) {
            tracing::debug!(%error, "restore backup anchor was not saved");
        }
    }

    /// The anchor, in memory or saved by an earlier run.
    pub(crate) fn get(&self, data_dir: &Path) -> Option<AccountBackupVersion> {
        let mut held = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        *held = (*held).max(load(data_dir));
        *held
    }

    /// Forgets the anchor: the restore it was learned for was abandoned.
    pub(crate) fn clear(&self, data_dir: &Path) {
        *self.0.lock().unwrap_or_else(PoisonError::into_inner) = None;
        let _ = std::fs::remove_file(data_dir.join(BACKUP_ANCHOR_FILE));
    }
}

fn save(data_dir: &Path, version: AccountBackupVersion) -> std::io::Result<()> {
    let bytes = postcard::to_allocvec(&version).map_err(std::io::Error::other)?;
    hub_store::data_key::write_document(data_dir, BACKUP_ANCHOR_FILE, &bytes)
}

/// The saved anchor; none when the file is missing or unreadable.
fn load(data_dir: &Path) -> Option<AccountBackupVersion> {
    hub_store::data_key::read_document(data_dir, BACKUP_ANCHOR_FILE)
        .and_then(|bytes| postcard::from_bytes(&bytes).ok())
}

#[cfg(test)]
mod tests {
    use super::BackupAnchor;
    use hub_core::account_backup::AccountBackupVersion;

    fn version(counter: u64) -> AccountBackupVersion {
        AccountBackupVersion {
            counter,
            author_device_id: hub_core::ids::DeviceId::from_bytes([4; 32]),
        }
    }

    /// RT-12: the anchor only rises, survives a restart, and goes with an abandoned restore.
    #[test]
    fn the_backup_anchor_only_rises_and_survives_a_restart() {
        let directory = tempfile::tempdir().unwrap();
        let anchor = BackupAnchor::default();
        assert_eq!(anchor.get(directory.path()), None);
        anchor.raise(directory.path(), version(5));
        anchor.raise(directory.path(), version(3));
        assert_eq!(
            anchor.get(directory.path()),
            Some(version(5)),
            "never lowered"
        );
        let restarted = BackupAnchor::default();
        assert_eq!(restarted.get(directory.path()), Some(version(5)));
        restarted.raise(directory.path(), version(7));
        assert_eq!(
            BackupAnchor::default().get(directory.path()),
            Some(version(7))
        );
        restarted.clear(directory.path());
        assert_eq!(BackupAnchor::default().get(directory.path()), None);
    }
}
