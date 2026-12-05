//! #32/#179: the backup search window of a device restored from the recovery words, kept in
//! the store so it commits durably with the rest of the device's state (HUNT-recovery-3).
//!
//! The window row: when the search opened, until when it runs (a closed search keeps its row
//! with an end in the past), whether the person went on without the backup (a fresh start),
//! and whether they chose "Start empty". A row this build cannot read is reported as corrupt;
//! the caller decides what an unknown window means (a restored device that adopted nothing
//! keeps its backups held back).
//!
//! Beside it (owner decision 2026-12-05): the sealed DM-history parts of a backup file picked
//! for a restore, until they are imported, and the restore's history asks -- one "Request
//! history" per restored friend.
use std::collections::{BTreeMap, BTreeSet};

use hub_core::ids::AccountId;
use redb::{ReadableDatabase, ReadableTable};

use crate::{Store, StoreError, schema};

const KEY: &[u8] = b"window";
const HISTORY_ASKS_KEY: &[u8] = b"history-asks";
const HISTORY_PART_PREFIX: &[u8] = b"history-part/";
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

/// The "Request history" asks one restore owes: one per restored friend, once. `covered`
/// names each friend whose conversation the backup brought back, with the time the backup
/// covers it to; the ask for that friend starts there. `settled` once nothing more is coming
/// from a backup (it installed, or the person went on without one).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RestoreHistoryAsks {
    pub armed_at_ms: u64,
    pub settled: bool,
    pub covered: BTreeMap<AccountId, u64>,
    pub asked: BTreeSet<AccountId>,
}

impl RestoreHistoryAsks {
    fn encode(&self) -> Vec<u8> {
        let mut row = Vec::with_capacity(17 + self.covered.len() * 40 + self.asked.len() * 32);
        row.extend_from_slice(&self.armed_at_ms.to_be_bytes());
        row.push(u8::from(self.settled));
        row.extend_from_slice(&(self.covered.len() as u32).to_be_bytes());
        for (account, until_ms) in &self.covered {
            row.extend_from_slice(account.as_bytes());
            row.extend_from_slice(&until_ms.to_be_bytes());
        }
        row.extend_from_slice(&(self.asked.len() as u32).to_be_bytes());
        for account in &self.asked {
            row.extend_from_slice(account.as_bytes());
        }
        row
    }

    fn decode(row: &[u8]) -> Option<Self> {
        fn take<'a>(row: &mut &'a [u8], length: usize) -> Option<&'a [u8]> {
            let (head, tail) = row.split_at_checked(length)?;
            *row = tail;
            Some(head)
        }
        fn account(row: &mut &[u8]) -> Option<AccountId> {
            Some(AccountId::from_bytes(take(row, 32)?.try_into().ok()?))
        }
        let mut row = row;
        let armed_at_ms = u64::from_be_bytes(take(&mut row, 8)?.try_into().ok()?);
        let settled = match take(&mut row, 1)?[0] {
            0 => false,
            1 => true,
            _ => return None,
        };
        let covered_len = u32::from_be_bytes(take(&mut row, 4)?.try_into().ok()?) as usize;
        let mut covered = BTreeMap::new();
        for _ in 0..covered_len {
            let peer = account(&mut row)?;
            let until_ms = u64::from_be_bytes(take(&mut row, 8)?.try_into().ok()?);
            covered.insert(peer, until_ms);
        }
        let asked_len = u32::from_be_bytes(take(&mut row, 4)?.try_into().ok()?) as usize;
        let mut asked = BTreeSet::new();
        for _ in 0..asked_len {
            asked.insert(account(&mut row)?);
        }
        (row.is_empty() && covered.len() == covered_len && asked.len() == asked_len).then_some(
            Self {
                armed_at_ms,
                settled,
                covered,
                asked,
            },
        )
    }
}

fn history_part_key(index: u32) -> Vec<u8> {
    let mut key = HISTORY_PART_PREFIX.to_vec();
    key.extend_from_slice(&index.to_be_bytes());
    key
}

fn history_part_keys(
    table: &impl ReadableTable<&'static [u8], &'static [u8]>,
) -> Result<Vec<Vec<u8>>, StoreError> {
    let mut keys = Vec::new();
    for row in table.range(HISTORY_PART_PREFIX..)? {
        let (key, _) = row?;
        if !key.value().starts_with(HISTORY_PART_PREFIX) {
            break;
        }
        keys.push(key.value().to_vec());
    }
    Ok(keys)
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

    /// The restore's history asks; `None` when no restore armed them.
    pub fn restore_history_asks(&self) -> Result<Option<RestoreHistoryAsks>, StoreError> {
        let read = self.database().begin_read()?;
        let table = read.open_table(schema::RESTORE_BACKUP_SEARCH)?;
        let Some(row) = table.get(HISTORY_ASKS_KEY)? else {
            return Ok(None);
        };
        RestoreHistoryAsks::decode(row.value())
            .map(Some)
            .ok_or(StoreError::Corrupt("restore history asks"))
    }

    /// Replaces the restore's history asks in one durable write.
    pub fn write_restore_history_asks(&self, asks: &RestoreHistoryAsks) -> Result<(), StoreError> {
        let write = crate::durable_write(&self.database())?;
        write
            .open_table(schema::RESTORE_BACKUP_SEARCH)?
            .insert(HISTORY_ASKS_KEY, asks.encode().as_slice())?;
        write.commit()?;
        Ok(())
    }

    /// Keeps `parts` -- the sealed history parts of the backup file picked last, in file order
    /// -- in place of any kept before, in one durable write.
    pub fn stage_backup_history(&self, parts: &[Vec<u8>]) -> Result<(), StoreError> {
        let write = crate::durable_write(&self.database())?;
        {
            let mut table = write.open_table(schema::RESTORE_BACKUP_SEARCH)?;
            for key in history_part_keys(&table)? {
                table.remove(key.as_slice())?;
            }
            for (index, part) in parts.iter().enumerate() {
                let index =
                    u32::try_from(index).map_err(|_| StoreError::Corrupt("history part"))?;
                table.insert(history_part_key(index).as_slice(), part.as_slice())?;
            }
        }
        write.commit()?;
        Ok(())
    }

    /// The kept history parts, in file order.
    pub fn staged_backup_history(&self) -> Result<Vec<Vec<u8>>, StoreError> {
        let read = self.database().begin_read()?;
        let table = read.open_table(schema::RESTORE_BACKUP_SEARCH)?;
        let mut parts = Vec::new();
        for key in history_part_keys(&table)? {
            if let Some(part) = table.get(key.as_slice())? {
                parts.push(part.value().to_vec());
            }
        }
        Ok(parts)
    }

    /// Drops the kept history parts when they are still exactly the parts whose BLAKE3 hashes
    /// `expected` lists, in order: an import never drops parts picked while it ran. Whether
    /// they were dropped.
    pub fn clear_staged_backup_history_if(
        &self,
        expected: &[[u8; 32]],
    ) -> Result<bool, StoreError> {
        let write = crate::durable_write(&self.database())?;
        let cleared = {
            let mut table = write.open_table(schema::RESTORE_BACKUP_SEARCH)?;
            let keys = history_part_keys(&table)?;
            let mut same = keys.len() == expected.len();
            for (key, hash) in keys.iter().zip(expected) {
                same &= table
                    .get(key.as_slice())?
                    .is_some_and(|part| blake3::hash(part.value()).as_bytes() == hash);
            }
            if same {
                for key in keys {
                    table.remove(key.as_slice())?;
                }
            }
            same
        };
        write.commit()?;
        Ok(cleared)
    }

    /// Whether any history part waits for its import.
    pub fn has_staged_backup_history(&self) -> Result<bool, StoreError> {
        let read = self.database().begin_read()?;
        let table = read.open_table(schema::RESTORE_BACKUP_SEARCH)?;
        Ok(!history_part_keys(&table)?.is_empty())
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
    fn history_asks_and_parts_round_trip_beside_the_window() {
        let directory = tempfile::tempdir().unwrap();
        let store = Store::open(Some(directory.path())).unwrap();
        assert_eq!(store.restore_history_asks().unwrap(), None);
        let asks = RestoreHistoryAsks {
            armed_at_ms: 7,
            settled: true,
            covered: [(AccountId::from_bytes([1; 32]), 11)].into_iter().collect(),
            asked: [AccountId::from_bytes([2; 32])].into_iter().collect(),
        };
        store.write_restore_history_asks(&asks).unwrap();
        assert_eq!(store.restore_history_asks().unwrap(), Some(asks));
        store
            .stage_backup_history(&[vec![1], vec![2, 2], vec![3]])
            .unwrap();
        store.stage_backup_history(&[vec![4], vec![5]]).unwrap();
        assert_eq!(
            store.staged_backup_history().unwrap(),
            vec![vec![4], vec![5]],
            "a new pick replaces every part kept before"
        );
        assert_eq!(store.restore_backup_search_window().unwrap(), None);
        store.stage_backup_history(&[]).unwrap();
        assert!(!store.has_staged_backup_history().unwrap());
    }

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
