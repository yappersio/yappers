//! T4: the rooms whose purge or prune left deletion work. The maintenance pass visits only these
//! instead of loading every known Space's governance. The purge and prune commits add a room; the
//! deletion pass clears it once nothing is left, or when the local account has left the Space.
//! Local bookkeeping only: nothing here is signed or synced.

use hub_core::ids::RoomId;
use redb::{ReadableDatabase, ReadableTable};

use crate::{Store, StoreError, schema};

impl Store {
    /// Records that `room_id` has deletion work to continue.
    pub fn mark_room_scoped_deletion_open(&self, room_id: RoomId) -> Result<(), StoreError> {
        let write = crate::durable_write(&self.database())?;
        write
            .open_table(schema::ROOM_SCOPED_DELETION_ROOMS)?
            .insert(room_id.as_bytes().as_slice(), [].as_slice())?;
        write.commit()?;
        Ok(())
    }

    /// Whether `room_id` has open deletion work, one row read.
    pub fn room_scoped_deletion_open(&self, room_id: RoomId) -> Result<bool, StoreError> {
        let read = self.database().begin_read()?;
        let table = read.open_table(schema::ROOM_SCOPED_DELETION_ROOMS)?;
        Ok(table.get(room_id.as_bytes().as_slice())?.is_some())
    }

    /// Clears `room_id` once its deletion work is finished (or no longer can run).
    pub fn clear_room_scoped_deletion_open(&self, room_id: RoomId) -> Result<(), StoreError> {
        let write = crate::durable_write(&self.database())?;
        write
            .open_table(schema::ROOM_SCOPED_DELETION_ROOMS)?
            .remove(room_id.as_bytes().as_slice())?;
        write.commit()?;
        Ok(())
    }

    /// The rooms with open deletion work, ascending.
    pub fn room_scoped_deletion_rooms(&self) -> Result<Vec<RoomId>, StoreError> {
        let read = self.database().begin_read()?;
        let table = read.open_table(schema::ROOM_SCOPED_DELETION_ROOMS)?;
        let mut rooms = Vec::new();
        for row in table.iter()? {
            let (key, _) = row?;
            let Ok(bytes) = <[u8; 32]>::try_from(key.value()) else {
                continue;
            };
            rooms.push(RoomId::from_bytes(bytes));
        }
        Ok(rooms)
    }
}
