//! SEC-1: the in-batch channel-key rotations this device still owes a room.
//!
//! A loss by a `manage_channels` holder rotates a line in its own batch only
//! when the line's current epoch is older than the in-batch window. When it
//! skips that rotation, the loss batch records here that the line is due a
//! rotation, so a restart does not lose it ([`owe`]). The room's sweep watcher
//! pays a row when it falls due and deletes it in the transaction that commits
//! the rotation, or once the line is no longer exposed ([`Store::room_scoped_owed_rotations_due`],
//! [`clear`]). Local bookkeeping only: never synced, never signed, never
//! backed up.

use hub_core::ids::{RoomChannelId, RoomId};
use redb::{ReadableDatabase, ReadableTable};

use crate::{Store, StoreError, schema};

fn key(room_id: RoomId, line: RoomChannelId) -> Vec<u8> {
    [room_id.as_bytes().as_slice(), line.as_bytes().as_slice()].concat()
}

fn room_prefix(room_id: RoomId) -> Vec<u8> {
    room_id.as_bytes().to_vec()
}

/// One owed rotation's stored value: when it falls due and a generation every
/// write bumps. A pass that clears a row it read compares both, so a loss that
/// refreshed the row after that read keeps it for the next pass.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct OwedRotationRow {
    /// When the line's rotation falls due, Unix ms.
    pub due_at_ms: u64,
    /// Bumped by every write, so a clear can tell a later loss refreshed it.
    pub generation: u64,
}

impl OwedRotationRow {
    fn encode(self) -> [u8; 16] {
        let mut bytes = [0; 16];
        bytes[..8].copy_from_slice(&self.due_at_ms.to_be_bytes());
        bytes[8..].copy_from_slice(&self.generation.to_be_bytes());
        bytes
    }
}

fn value(bytes: &[u8]) -> Option<OwedRotationRow> {
    let bytes: &[u8; 16] = bytes.try_into().ok()?;
    Some(OwedRotationRow {
        due_at_ms: u64::from_be_bytes(bytes[..8].try_into().ok()?),
        generation: u64::from_be_bytes(bytes[8..].try_into().ok()?),
    })
}

/// Records the owed rotation of `line` in `room_id` inside the loss batch's
/// own write. A row that is present keeps the earlier due time, so later
/// losses of the same raid coalesce into the first one's rotation, but every
/// write bumps its generation so a concurrent clear can see it changed.
pub fn owe(
    write: &redb::WriteTransaction,
    room_id: RoomId,
    line: RoomChannelId,
    due_at_ms: u64,
) -> Result<(), StoreError> {
    let mut table = write.open_table(schema::ROOM_SCOPED_OWED_ROTATIONS)?;
    let key = key(room_id, line);
    let stored = table
        .get(key.as_slice())?
        .as_ref()
        .and_then(|stored| value(stored.value()));
    let row = stored.map_or(
        OwedRotationRow {
            due_at_ms,
            generation: 1,
        },
        |stored| OwedRotationRow {
            due_at_ms: stored.due_at_ms.min(due_at_ms),
            generation: stored.generation.saturating_add(1),
        },
    );
    table.insert(key.as_slice(), row.encode().as_slice())?;
    Ok(())
}

/// Removes `line`'s owed rotation from `room_id` in the transaction that
/// commits the rotation, or after finding the line no longer exposed, only
/// when the row still holds `read`: a loss that refreshed it since keeps it
/// for the next pass. Returns whether the row was removed.
pub fn clear(
    write: &redb::WriteTransaction,
    room_id: RoomId,
    line: RoomChannelId,
    read: OwedRotationRow,
) -> Result<bool, StoreError> {
    let mut table = write.open_table(schema::ROOM_SCOPED_OWED_ROTATIONS)?;
    let key = key(room_id, line);
    let stored = table
        .get(key.as_slice())?
        .as_ref()
        .and_then(|stored| value(stored.value()));
    if stored != Some(read) {
        return Ok(false);
    }
    table.remove(key.as_slice())?;
    Ok(true)
}

impl Store {
    /// Every line of `room_id` whose owed rotation is due at `now_ms`,
    /// ascending by line id, with the value read.
    pub fn room_scoped_owed_rotations_due(
        &self,
        room_id: RoomId,
        now_ms: u64,
    ) -> Result<Vec<(RoomChannelId, OwedRotationRow)>, StoreError> {
        let read = self.database().begin_read()?;
        let table = read.open_table(schema::ROOM_SCOPED_OWED_ROTATIONS)?;
        let prefix = room_prefix(room_id);
        let mut due = Vec::new();
        for row in table.range::<&[u8]>(prefix.as_slice()..)? {
            let (key, stored) = row?;
            let key = key.value();
            let Some(room) = key.get(..32) else {
                continue;
            };
            if room != prefix.as_slice() {
                break;
            }
            let Some(line) = key.get(32..64) else {
                continue;
            };
            let (Ok(line), Some(stored)) = (<[u8; 32]>::try_from(line), value(stored.value()))
            else {
                continue;
            };
            if stored.due_at_ms <= now_ms {
                due.push((RoomChannelId::from_bytes(line), stored));
            }
        }
        Ok(due)
    }

    /// Every owed rotation of `room_id`, ascending by line id, with the value
    /// read.
    pub fn room_scoped_owed_rotations(
        &self,
        room_id: RoomId,
    ) -> Result<Vec<(RoomChannelId, OwedRotationRow)>, StoreError> {
        let read = self.database().begin_read()?;
        let table = read.open_table(schema::ROOM_SCOPED_OWED_ROTATIONS)?;
        let prefix = room_prefix(room_id);
        let mut rows = Vec::new();
        for row in table.range::<&[u8]>(prefix.as_slice()..)? {
            let (key, stored) = row?;
            let key = key.value();
            let Some(room) = key.get(..32) else {
                continue;
            };
            if room != prefix.as_slice() {
                break;
            }
            let Some(line) = key.get(32..64) else {
                continue;
            };
            let (Ok(line), Some(stored)) = (<[u8; 32]>::try_from(line), value(stored.value()))
            else {
                continue;
            };
            rows.push((RoomChannelId::from_bytes(line), stored));
        }
        Ok(rows)
    }

    /// Records `line`'s owed rotation in one write, keeping an earlier due
    /// time a row already holds.
    pub fn record_room_scoped_owed_rotation(
        &self,
        room_id: RoomId,
        line: RoomChannelId,
        due_at_ms: u64,
    ) -> Result<(), StoreError> {
        let write = crate::durable_write(&self.database())?;
        owe(&write, room_id, line, due_at_ms)?;
        write.commit()?;
        Ok(())
    }

    /// The owed rotation of `line` in `room_id` as stored, if the room has
    /// that row.
    pub fn room_scoped_owed_rotation(
        &self,
        room_id: RoomId,
        line: RoomChannelId,
    ) -> Result<Option<OwedRotationRow>, StoreError> {
        let read = self.database().begin_read()?;
        let table = read.open_table(schema::ROOM_SCOPED_OWED_ROTATIONS)?;
        Ok(table
            .get(key(room_id, line).as_slice())?
            .as_ref()
            .and_then(|stored| value(stored.value())))
    }

    /// Clears `line`'s owed rotation in one write when it still holds `read`:
    /// the watcher uses it when the line is no longer exposed. A loss that
    /// refreshed the row after the read keeps it. Returns whether the row was
    /// removed.
    pub fn clear_room_scoped_owed_rotation_if_unchanged(
        &self,
        room_id: RoomId,
        line: RoomChannelId,
        read: OwedRotationRow,
    ) -> Result<bool, StoreError> {
        let write = crate::durable_write(&self.database())?;
        let removed = clear(&write, room_id, line, read)?;
        write.commit()?;
        Ok(removed)
    }

    /// Clears every row of `room_id` in `read` that still holds the value
    /// read, in one write: a device whose account no longer holds
    /// `manage_channels` cannot pay them. A loss that refreshed or added a row
    /// after the read keeps it.
    pub fn clear_room_scoped_owed_rotations_if_unchanged(
        &self,
        room_id: RoomId,
        read: &[(RoomChannelId, OwedRotationRow)],
    ) -> Result<(), StoreError> {
        let write = crate::durable_write(&self.database())?;
        for (line, stored) in read {
            clear(&write, room_id, *line, *stored)?;
        }
        write.commit()?;
        Ok(())
    }

    /// When the earliest owed rotation of `room_id` falls due, if it owes one.
    pub fn room_scoped_owed_rotation_earliest(
        &self,
        room_id: RoomId,
    ) -> Result<Option<u64>, StoreError> {
        let read = self.database().begin_read()?;
        let table = read.open_table(schema::ROOM_SCOPED_OWED_ROTATIONS)?;
        let prefix = room_prefix(room_id);
        let mut earliest = None;
        for row in table.range::<&[u8]>(prefix.as_slice()..)? {
            let (key, stored) = row?;
            let key = key.value();
            let Some(room) = key.get(..32) else {
                continue;
            };
            if room != prefix.as_slice() {
                break;
            }
            let Some(stored) = value(stored.value()) else {
                continue;
            };
            earliest = Some(earliest.map_or(stored.due_at_ms, |earlier: u64| {
                earlier.min(stored.due_at_ms)
            }));
        }
        Ok(earliest)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ROOM: RoomId = RoomId::from_bytes([1; 32]);
    const OTHER_ROOM: RoomId = RoomId::from_bytes([2; 32]);
    const LINE: RoomChannelId = RoomChannelId::from_bytes([3; 32]);
    const OTHER_LINE: RoomChannelId = RoomChannelId::from_bytes([4; 32]);

    fn store() -> (tempfile::TempDir, Store) {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(Some(dir.path())).unwrap();
        (dir, store)
    }

    #[test]
    fn owe_keeps_the_earlier_due_time() {
        let (_dir, store) = store();
        let write = store.database().begin_write().unwrap();
        owe(&write, ROOM, LINE, 2_000).unwrap();
        owe(&write, ROOM, LINE, 3_000).unwrap();
        owe(&write, ROOM, LINE, 1_000).unwrap();
        write.commit().unwrap();

        assert_eq!(
            store.room_scoped_owed_rotation_earliest(ROOM).unwrap(),
            Some(1_000)
        );
    }

    #[test]
    fn a_line_read_returns_only_its_own_due_time() {
        let (_dir, store) = store();
        let write = store.database().begin_write().unwrap();
        owe(&write, ROOM, LINE, 100).unwrap();
        owe(&write, ROOM, OTHER_LINE, 200).unwrap();
        write.commit().unwrap();

        assert_eq!(
            store
                .room_scoped_owed_rotation(ROOM, LINE)
                .unwrap()
                .map(|row| row.due_at_ms),
            Some(100)
        );
        assert_eq!(
            store.room_scoped_owed_rotation(OTHER_ROOM, LINE).unwrap(),
            None
        );
    }

    #[test]
    fn due_returns_only_rows_at_or_before_now() {
        let (_dir, store) = store();
        let write = store.database().begin_write().unwrap();
        owe(&write, ROOM, LINE, 100).unwrap();
        owe(&write, ROOM, OTHER_LINE, 200).unwrap();
        write.commit().unwrap();
        let lines = |now_ms| {
            store
                .room_scoped_owed_rotations_due(ROOM, now_ms)
                .unwrap()
                .into_iter()
                .map(|(line, _)| line)
                .collect::<Vec<_>>()
        };

        assert_eq!(lines(99), Vec::<RoomChannelId>::new());
        assert_eq!(lines(100), vec![LINE]);
        assert_eq!(lines(200), vec![LINE, OTHER_LINE]);
    }

    #[test]
    fn a_clear_keeps_a_row_a_later_owe_refreshed() {
        let (_dir, store) = store();
        let write = store.database().begin_write().unwrap();
        owe(&write, ROOM, LINE, 100).unwrap();
        write.commit().unwrap();
        let read = store
            .room_scoped_owed_rotation(ROOM, LINE)
            .unwrap()
            .expect("the row");

        let write = store.database().begin_write().unwrap();
        owe(&write, ROOM, LINE, 100).unwrap();
        write.commit().unwrap();

        let write = store.database().begin_write().unwrap();
        assert!(!clear(&write, ROOM, LINE, read).unwrap());
        write.commit().unwrap();
        assert!(
            store
                .room_scoped_owed_rotation(ROOM, LINE)
                .unwrap()
                .is_some(),
            "the refreshed row survives the old read's clear"
        );

        let read = store
            .room_scoped_owed_rotation(ROOM, LINE)
            .unwrap()
            .expect("the refreshed row");
        let write = store.database().begin_write().unwrap();
        assert!(clear(&write, ROOM, LINE, read).unwrap());
        write.commit().unwrap();
        assert_eq!(store.room_scoped_owed_rotation(ROOM, LINE).unwrap(), None);
    }

    #[test]
    fn a_room_clear_keeps_every_row_a_later_owe_refreshed() {
        let (_dir, store) = store();
        let write = store.database().begin_write().unwrap();
        owe(&write, ROOM, LINE, 100).unwrap();
        owe(&write, ROOM, OTHER_LINE, 200).unwrap();
        owe(&write, OTHER_ROOM, LINE, 300).unwrap();
        write.commit().unwrap();
        let read = store.room_scoped_owed_rotations(ROOM).unwrap();

        let write = store.database().begin_write().unwrap();
        owe(&write, ROOM, LINE, 100).unwrap();
        write.commit().unwrap();

        store
            .clear_room_scoped_owed_rotations_if_unchanged(ROOM, &read)
            .unwrap();

        assert_eq!(
            store.room_scoped_owed_rotation_earliest(ROOM).unwrap(),
            Some(100),
            "the refreshed row is kept"
        );
        assert_eq!(
            store.room_scoped_owed_rotation(ROOM, OTHER_LINE).unwrap(),
            None,
            "the unchanged row is cleared"
        );
        assert!(
            store
                .room_scoped_owed_rotation(OTHER_ROOM, LINE)
                .unwrap()
                .is_some(),
            "another room's rows are untouched"
        );
    }
}
