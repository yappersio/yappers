//! M17: the join key seals this device owes as a join's issuer. A join is two commits: the
//! joiner's acceptance, then the keys sealed to it. The acceptance's own write records the debt
//! (`Store::commit_room_scoped_join_acceptance`) and the seals' commit clears it, so a crash
//! between them leaves a row the next start, or the joiner's next try, pays. A row that keeps
//! failing is dropped after [`MAX_OWED_JOIN_SEAL_ATTEMPTS`]; one the local account can no longer
//! pay (it left the Space) is dropped at once. Local bookkeeping only: nothing here is signed or
//! synced. One row per (room, joiner): at most a room's members.

use hub_core::ids::{AccountId, RoomId};
use redb::{ReadableDatabase, ReadableTable};

use crate::{Store, StoreError, schema};

/// T5: how many failed seal attempts a debt survives before it is dropped.
pub const MAX_OWED_JOIN_SEAL_ATTEMPTS: u32 = 10;

fn key(room_id: RoomId, joiner: AccountId) -> Vec<u8> {
    [room_id.as_bytes().as_slice(), joiner.as_bytes().as_slice()].concat()
}

/// The attempt count stored beside a debt; an empty value is a row from before the count
/// existed, which is zero failed tries.
fn attempts(value: &[u8]) -> u32 {
    <[u8; 4]>::try_from(value)
        .map(u32::from_be_bytes)
        .unwrap_or(0)
}

/// Records, inside the acceptance's own write, that `joiner` is owed its join seals in `room_id`.
pub(crate) fn owe_in_write(
    write: &redb::WriteTransaction,
    room_id: RoomId,
    joiner: AccountId,
) -> Result<(), StoreError> {
    write
        .open_table(schema::ROOM_SCOPED_OWED_JOIN_SEALS)?
        .insert(key(room_id, joiner).as_slice(), [].as_slice())?;
    Ok(())
}

impl Store {
    /// At most `limit` owed (room, joiner, failed attempts) rows, ascending.
    pub fn room_scoped_owed_join_seals(
        &self,
        limit: usize,
    ) -> Result<Vec<(RoomId, AccountId, u32)>, StoreError> {
        let read = self.database().begin_read()?;
        let table = read.open_table(schema::ROOM_SCOPED_OWED_JOIN_SEALS)?;
        let mut owed = Vec::new();
        for row in table.iter()?.take(limit) {
            let (key, value) = row?;
            let Some((room, joiner)) = key.value().split_at_checked(32) else {
                continue;
            };
            let (Ok(room), Ok(joiner)) = (<[u8; 32]>::try_from(room), <[u8; 32]>::try_from(joiner))
            else {
                continue;
            };
            owed.push((
                RoomId::from_bytes(room),
                AccountId::from_bytes(joiner),
                attempts(value.value()),
            ));
        }
        Ok(owed)
    }

    /// Records one failed attempt to pay a debt. The tenth drops the row, so an unpayable debt
    /// never holds a page forever (T5). Answers whether the row was dropped.
    pub fn record_room_scoped_owed_join_seal_failure(
        &self,
        room_id: RoomId,
        joiner: AccountId,
    ) -> Result<bool, StoreError> {
        let write = crate::durable_write(&self.database())?;
        let mut table = write.open_table(schema::ROOM_SCOPED_OWED_JOIN_SEALS)?;
        let key = key(room_id, joiner);
        let failed = {
            let stored = table.get(key.as_slice())?;
            attempts(
                stored
                    .as_ref()
                    .map(|value| value.value())
                    .unwrap_or_default(),
            )
            .saturating_add(1)
        };
        if failed >= MAX_OWED_JOIN_SEAL_ATTEMPTS {
            table.remove(key.as_slice())?;
            drop(table);
            write.commit()?;
            return Ok(true);
        }
        table.insert(key.as_slice(), failed.to_be_bytes().as_slice())?;
        drop(table);
        write.commit()?;
        Ok(false)
    }

    /// Whether `joiner` is owed its join seals in `room_id`.
    pub fn room_scoped_owes_join_seals(
        &self,
        room_id: RoomId,
        joiner: AccountId,
    ) -> Result<bool, StoreError> {
        let read = self.database().begin_read()?;
        Ok(read
            .open_table(schema::ROOM_SCOPED_OWED_JOIN_SEALS)?
            .get(key(room_id, joiner).as_slice())?
            .is_some())
    }

    /// Clears the debt once the seals committed, or once nothing is owed any more.
    pub fn clear_room_scoped_owed_join_seals(
        &self,
        room_id: RoomId,
        joiner: AccountId,
    ) -> Result<(), StoreError> {
        let write = crate::durable_write(&self.database())?;
        write
            .open_table(schema::ROOM_SCOPED_OWED_JOIN_SEALS)?
            .remove(key(room_id, joiner).as_slice())?;
        write.commit()?;
        Ok(())
    }
}
