//! #185: the Spaces the local account asked to leave on this device while it
//! held too little of them to sign the leave -- no genesis, or no admitted
//! membership yet. `hub-app` keeps fetching such a Space, signs the leave as
//! soon as its state shows the membership, and drops the row then; an
//! explicit rejoin drops it too. Local bookkeeping only: nothing here is
//! signed or synced, and a row lives across restarts until one of those.
//!
//! At most [`MAX_PENDING_LEAVES`] rows. Only a Space the account's directory
//! lists can get one, and the directory keeps at most
//! [`hub_core::limits::SPACE_DIRECTORY_ROOMS`] live Spaces, so the bound is
//! defensive.

use hub_core::ids::RoomId;
use redb::{ReadableDatabase, ReadableTable, ReadableTableMetadata};

use crate::{Store, StoreError, schema};

/// The most Spaces this device waits to leave at once.
///
/// bound: live -- work in flight; freed when it is sent or settles.
pub const MAX_PENDING_LEAVES: usize = hub_core::limits::SPACE_DIRECTORY_ROOMS;

#[derive(Debug, thiserror::Error)]
pub enum RoomScopedPendingLeaveError {
    #[error(transparent)]
    Store(#[from] StoreError),
    #[error("this device already waits to leave {MAX_PENDING_LEAVES} Spaces")]
    Full,
}

store_error_from_redb!(RoomScopedPendingLeaveError);

impl Store {
    /// Records that the local account waits to leave `room_id`; a room
    /// already recorded stays as it is.
    pub fn put_pending_leave(&self, room_id: RoomId) -> Result<(), RoomScopedPendingLeaveError> {
        let mut write = self.database().begin_write()?;
        write.set_durability(redb::Durability::Immediate)?;
        {
            let mut table = write.open_table(schema::ROOM_SCOPED_PENDING_LEAVES)?;
            let existing = table.get(room_id.as_bytes().as_slice())?.is_some();
            if !existing && table.len()? >= MAX_PENDING_LEAVES as u64 {
                return Err(RoomScopedPendingLeaveError::Full);
            }
            table.insert(room_id.as_bytes().as_slice(), [].as_slice())?;
        }
        write.commit()?;
        Ok(())
    }

    /// Every room the local account waits to leave, ascending.
    pub fn pending_leaves(&self) -> Result<Vec<RoomId>, StoreError> {
        let read = self.database().begin_read()?;
        let table = read.open_table(schema::ROOM_SCOPED_PENDING_LEAVES)?;
        let mut rooms = Vec::new();
        for row in table.iter()? {
            let (key, _) = row?;
            if let Ok(room) = <[u8; 32]>::try_from(key.value()) {
                rooms.push(RoomId::from_bytes(room));
            }
        }
        Ok(rooms)
    }

    /// Removes the row of `room_id`: whether there was one.
    pub fn remove_pending_leave(&self, room_id: RoomId) -> Result<bool, StoreError> {
        let mut write = self.database().begin_write()?;
        write.set_durability(redb::Durability::Immediate)?;
        let removed = write
            .open_table(schema::ROOM_SCOPED_PENDING_LEAVES)?
            .remove(room_id.as_bytes().as_slice())?
            .is_some();
        write.commit()?;
        Ok(removed)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rows_survive_a_reopen_and_are_bounded_and_removed() {
        let temp = tempfile::tempdir().unwrap();
        let room = RoomId::from_bytes([1; 32]);
        {
            let store = Store::open(Some(temp.path())).unwrap();
            store.put_pending_leave(room).unwrap();
            store.put_pending_leave(room).unwrap();
        }
        let store = Store::open(Some(temp.path())).unwrap();
        assert_eq!(store.pending_leaves().unwrap(), vec![room]);
        for index in 1..MAX_PENDING_LEAVES {
            let mut bytes = [0_u8; 32];
            bytes[..8].copy_from_slice(&(index as u64 + 1).to_be_bytes());
            store.put_pending_leave(RoomId::from_bytes(bytes)).unwrap();
        }
        assert!(matches!(
            store.put_pending_leave(RoomId::from_bytes([200; 32])),
            Err(RoomScopedPendingLeaveError::Full)
        ));
        store.put_pending_leave(room).unwrap();
        assert!(store.remove_pending_leave(room).unwrap());
        assert!(!store.remove_pending_leave(room).unwrap());
        assert!(!store.pending_leaves().unwrap().contains(&room));
    }
}
