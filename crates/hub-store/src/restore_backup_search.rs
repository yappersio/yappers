//! #32/#179: the backup search window of a device restored from the recovery words, kept in
//! the store so it commits durably with the rest of the device's state (HUNT-recovery-3).
//!
//! One row: when the search opened, until when it runs (a closed search keeps its row with an
//! end in the past), whether the person went on without the backup (a fresh start), and
//! whether they chose "Start empty". A row this build cannot read is reported as corrupt; the
//! caller decides what an unknown window means (a restored device that adopted nothing keeps
//! its backups held back).
use redb::ReadableDatabase;

use crate::{Store, StoreError, schema};

const KEY: &[u8] = b"window";
const ROW_BYTES: usize = 17;
const SKIPPED: u8 = 1;
const STARTED_EMPTY: u8 = 2;

/// The backup search window of this device's restore.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RestoreBackupSearchWindow {
    pub opened_ms: u64,
    pub until_ms: u64,
    /// The person went on without the backup: their next backup may replace the old copies
    /// their friends hold (a fresh start).
    pub skipped: bool,
    /// The person chose "Start empty" (#179).
    pub started_empty: bool,
}

impl RestoreBackupSearchWindow {
    fn encode(self) -> [u8; ROW_BYTES] {
        let mut row = [0; ROW_BYTES];
        row[..8].copy_from_slice(&self.opened_ms.to_be_bytes());
        row[8..16].copy_from_slice(&self.until_ms.to_be_bytes());
        row[16] = if self.skipped { SKIPPED } else { 0 }
            | if self.started_empty { STARTED_EMPTY } else { 0 };
        row
    }

    fn decode(row: &[u8]) -> Option<Self> {
        let row = <&[u8; ROW_BYTES]>::try_from(row).ok()?;
        let flags = row[16];
        if flags & !(SKIPPED | STARTED_EMPTY) != 0 {
            return None;
        }
        Some(Self {
            opened_ms: u64::from_be_bytes(row[..8].try_into().ok()?),
            until_ms: u64::from_be_bytes(row[8..16].try_into().ok()?),
            skipped: flags & SKIPPED != 0,
            started_empty: flags & STARTED_EMPTY != 0,
        })
    }
}

impl Store {
    /// This device's restore backup search window; `None` when none was ever opened.
    pub fn restore_backup_search_window(
        &self,
    ) -> Result<Option<RestoreBackupSearchWindow>, StoreError> {
        let read = self.database().begin_read()?;
        let table = read.open_table(schema::RESTORE_BACKUP_SEARCH)?;
        let Some(row) = table.get(KEY)? else {
            return Ok(None);
        };
        RestoreBackupSearchWindow::decode(row.value())
            .map(Some)
            .ok_or(StoreError::Corrupt("restore backup search window"))
    }

    /// Replaces the window in one durable write.
    pub fn write_restore_backup_search_window(
        &self,
        window: RestoreBackupSearchWindow,
    ) -> Result<(), StoreError> {
        let write = crate::durable_write(&self.database())?;
        write
            .open_table(schema::RESTORE_BACKUP_SEARCH)?
            .insert(KEY, window.encode().as_slice())?;
        write.commit()?;
        Ok(())
    }

    /// Test-only: writes `row` as the window, torn or not.
    #[cfg(any(test, feature = "test-support"))]
    pub fn write_raw_restore_backup_search_window(&self, row: &[u8]) -> Result<(), StoreError> {
        let write = crate::durable_write(&self.database())?;
        write
            .open_table(schema::RESTORE_BACKUP_SEARCH)?
            .insert(KEY, row)?;
        write.commit()?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_window_round_trips_and_a_torn_row_is_corrupt_not_absent() {
        let directory = tempfile::tempdir().unwrap();
        let store = Store::open(Some(directory.path())).unwrap();
        assert_eq!(store.restore_backup_search_window().unwrap(), None);
        let window = RestoreBackupSearchWindow {
            opened_ms: 5,
            until_ms: 9,
            skipped: true,
            started_empty: true,
        };
        store.write_restore_backup_search_window(window).unwrap();
        assert_eq!(store.restore_backup_search_window().unwrap(), Some(window));
        // A row of the wrong length (the old 16-byte layout included) or with unknown flags is
        // no window at all: the caller must not read it as a closed search.
        let mut unknown_flag = [0_u8; 17];
        unknown_flag[16] = 4;
        for row in [&[0_u8; 16][..], &[0_u8; 18][..], &unknown_flag[..]] {
            store.write_raw_restore_backup_search_window(row).unwrap();
            assert!(matches!(
                store.restore_backup_search_window(),
                Err(StoreError::Corrupt(_))
            ));
        }
    }
}
