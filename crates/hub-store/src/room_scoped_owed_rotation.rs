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

fn due_at(value: &[u8]) -> Option<u64> {
    let value: &[u8; 8] = value.try_into().ok()?;
    Some(u64::from_be_bytes(*value))
}

/// Records the owed rotation of `line` in `room_id` inside the loss batch's
/// own write. A row that is present keeps the earlier due time, so later
/// losses of the same raid coalesce into the first one's rotation.
pub fn owe(
    write: &redb::WriteTransaction,
    room_id: RoomId,
    line: RoomChannelId,
    due_at_ms: u64,
) -> Result<(), StoreError> {
    let mut table = write.open_table(schema::ROOM_SCOPED_OWED_ROTATIONS)?;
    let key = key(room_id, line);
    let due_at_ms = table
        .get(key.as_slice())?
        .as_ref()
        .and_then(|stored| due_at(stored.value()))
        .map_or(due_at_ms, |stored| stored.min(due_at_ms));
    table.insert(key.as_slice(), due_at_ms.to_be_bytes().as_slice())?;
    Ok(())
}

/// Removes `line`'s owed rotation from `room_id` in the transaction that
/// commits the rotation, or after finding the line no longer exposed.
pub fn clear(
    write: &redb::WriteTransaction,
    room_id: RoomId,
    line: RoomChannelId,
) -> Result<(), StoreError> {
    write
        .open_table(schema::ROOM_SCOPED_OWED_ROTATIONS)?
        .remove(key(room_id, line).as_slice())?;
    Ok(())
}

/// Removes every owed rotation of `room_id` in `write`: a device whose account
/// no longer holds `manage_channels` cannot pay them.
pub fn clear_room(write: &redb::WriteTransaction, room_id: RoomId) -> Result<(), StoreError> {
    let prefix = room_prefix(room_id);
    let mut table = write.open_table(schema::ROOM_SCOPED_OWED_ROTATIONS)?;
    let mut keys = Vec::new();
    for row in table.range::<&[u8]>(prefix.as_slice()..)? {
        let (key, _) = row?;
        let key = key.value();
        if key.get(..32) != Some(prefix.as_slice()) {
            break;
        }
        keys.push(key.to_vec());
    }
    for key in keys {
        table.remove(key.as_slice())?;
    }
    Ok(())
}

impl Store {
    /// Every line of `room_id` whose owed rotation is due at `now_ms`,
    /// ascending by line id.
    pub fn room_scoped_owed_rotations_due(
        &self,
        room_id: RoomId,
        now_ms: u64,
    ) -> Result<Vec<RoomChannelId>, StoreError> {
        let read = self.database().begin_read()?;
        let table = read.open_table(schema::ROOM_SCOPED_OWED_ROTATIONS)?;
        let prefix = room_prefix(room_id);
        let mut due = Vec::new();
        for row in table.range::<&[u8]>(prefix.as_slice()..)? {
            let (key, value) = row?;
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
            let (Ok(line), Some(due_at_ms)) = (<[u8; 32]>::try_from(line), due_at(value.value()))
            else {
                continue;
            };
            if due_at_ms <= now_ms {
                due.push(RoomChannelId::from_bytes(line));
            }
        }
        Ok(due)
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

    /// When `line`'s owed rotation in `room_id` falls due, if the room has
    /// that row.
    pub fn room_scoped_owed_rotation(
        &self,
        room_id: RoomId,
        line: RoomChannelId,
    ) -> Result<Option<u64>, StoreError> {
        let read = self.database().begin_read()?;
        let table = read.open_table(schema::ROOM_SCOPED_OWED_ROTATIONS)?;
        Ok(table
            .get(key(room_id, line).as_slice())?
            .as_ref()
            .and_then(|stored| due_at(stored.value())))
    }

    /// Clears `line`'s owed rotation in one write: the watcher uses it when
    /// the line is no longer exposed.
    pub fn clear_room_scoped_owed_rotation(
        &self,
        room_id: RoomId,
        line: RoomChannelId,
    ) -> Result<(), StoreError> {
        let write = crate::durable_write(&self.database())?;
        clear(&write, room_id, line)?;
        write.commit()?;
        Ok(())
    }

    /// Clears every owed rotation of `room_id` in one write: a device whose
    /// account no longer holds `manage_channels` cannot pay them.
    pub fn clear_room_scoped_owed_rotations(&self, room_id: RoomId) -> Result<(), StoreError> {
        let write = crate::durable_write(&self.database())?;
        clear_room(&write, room_id)?;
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
            let (key, value) = row?;
            let key = key.value();
            let Some(room) = key.get(..32) else {
                continue;
            };
            if room != prefix.as_slice() {
                break;
            }
            let Some(due_at_ms) = due_at(value.value()) else {
                continue;
            };
            earliest = Some(earliest.map_or(due_at_ms, |earlier: u64| earlier.min(due_at_ms)));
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
            store.room_scoped_owed_rotation(ROOM, LINE).unwrap(),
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

        assert_eq!(
            store.room_scoped_owed_rotations_due(ROOM, 99).unwrap(),
            Vec::<RoomChannelId>::new()
        );
        assert_eq!(
            store.room_scoped_owed_rotations_due(ROOM, 100).unwrap(),
            vec![LINE]
        );
        assert_eq!(
            store.room_scoped_owed_rotations_due(ROOM, 200).unwrap(),
            vec![LINE, OTHER_LINE]
        );
    }

    #[test]
    fn clear_room_removes_every_line_of_one_room_only() {
        let (_dir, store) = store();
        let write = store.database().begin_write().unwrap();
        owe(&write, ROOM, LINE, 100).unwrap();
        owe(&write, ROOM, OTHER_LINE, 200).unwrap();
        owe(&write, OTHER_ROOM, LINE, 300).unwrap();
        write.commit().unwrap();

        let write = store.database().begin_write().unwrap();
        clear_room(&write, ROOM).unwrap();
        write.commit().unwrap();

        assert!(
            store
                .room_scoped_owed_rotations_due(ROOM, u64::MAX)
                .unwrap()
                .is_empty()
        );
        assert_eq!(
            store
                .room_scoped_owed_rotations_due(OTHER_ROOM, u64::MAX)
                .unwrap(),
            vec![LINE]
        );
    }
}
