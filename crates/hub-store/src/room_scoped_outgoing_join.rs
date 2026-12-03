//! #35: the join requests this device sent and waits on, by room: the join
//! link's text it asks through again, the name and note it asked with, when
//! it first asked, whether the Space declined, and whether no member has
//! answered yet (0.0.1 test #165: a join queued while nobody was online).
//! Local bookkeeping only: nothing here is signed or synced, and a row that
//! does not decode is left out of every read and replaced by the next write
//! of its room.
//!
//! At most [`MAX_OUTGOING_JOINS`] rows: a request past it is refused. A row
//! lives until the join completes, its owner cancels or dismisses it, or
//! `hub-app` drops it once [`OUTGOING_JOIN_LIFETIME_MS`] passed.

use hub_core::ids::RoomId;
use redb::{ReadableDatabase, ReadableTable, ReadableTableMetadata};
use serde::{Deserialize, Serialize};

use crate::{Store, StoreError, schema};

/// The most join requests this device waits on at once.
///
/// bound: live -- work in flight; freed when it is sent or settles.
pub const MAX_OUTGOING_JOINS: usize = 32;
/// How long a sent request is waited on: the life of the invite an approval
/// mints.
pub const OUTGOING_JOIN_LIFETIME_MS: u64 = 7 * 24 * 60 * 60 * 1_000;

const VALUE_VERSION: u16 = 1;

/// One join request this device sent.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoomScopedOutgoingJoin {
    /// The join link's text (`hub-app`'s `ScopedJoinLink`).
    pub link: String,
    pub display_name: Option<String>,
    pub note: Option<String>,
    /// When this device first signed the request.
    pub requested_at_ms: u64,
    /// Whether the Space refused it.
    pub declined: bool,
    /// No member answered the link yet, so the request waits for one to come
    /// online (0.0.1 test #165). A link device that stored the request clears
    /// it: from then on the request waits for approval.
    pub waiting_for_member: bool,
}

#[derive(Debug, thiserror::Error)]
pub enum RoomScopedOutgoingJoinError {
    #[error(transparent)]
    Store(#[from] StoreError),
    #[error("this device already waits on {MAX_OUTGOING_JOINS} join requests")]
    Full,
    #[error("a join request row does not encode")]
    Encode,
}

store_error_from_redb!(RoomScopedOutgoingJoinError);

impl Store {
    /// Keeps `join` for `room_id`, in place of a row of the same room.
    pub fn put_outgoing_join(
        &self,
        room_id: RoomId,
        join: &RoomScopedOutgoingJoin,
    ) -> Result<(), RoomScopedOutgoingJoinError> {
        let mut value = VALUE_VERSION.to_be_bytes().to_vec();
        value.extend(postcard::to_allocvec(join).map_err(|_| RoomScopedOutgoingJoinError::Encode)?);
        let mut write = self.database().begin_write()?;
        write.set_durability(redb::Durability::Immediate)?;
        {
            let mut table = write.open_table(schema::ROOM_SCOPED_OUTGOING_JOINS)?;
            let existing = table.get(room_id.as_bytes().as_slice())?.is_some();
            if !existing && table.len()? >= MAX_OUTGOING_JOINS as u64 {
                return Err(RoomScopedOutgoingJoinError::Full);
            }
            table.insert(room_id.as_bytes().as_slice(), value.as_slice())?;
        }
        write.commit()?;
        Ok(())
    }

    /// The row of `room_id`, if one decodes.
    pub fn outgoing_join(
        &self,
        room_id: RoomId,
    ) -> Result<Option<RoomScopedOutgoingJoin>, StoreError> {
        let read = self.database().begin_read()?;
        let table = read.open_table(schema::ROOM_SCOPED_OUTGOING_JOINS)?;
        Ok(table
            .get(room_id.as_bytes().as_slice())?
            .and_then(|value| decode(value.value())))
    }

    /// Every row that decodes, ascending by room.
    pub fn outgoing_joins(&self) -> Result<Vec<(RoomId, RoomScopedOutgoingJoin)>, StoreError> {
        let read = self.database().begin_read()?;
        let table = read.open_table(schema::ROOM_SCOPED_OUTGOING_JOINS)?;
        let mut joins = Vec::new();
        for row in table.iter()? {
            let (key, value) = row?;
            let Ok(room) = <[u8; 32]>::try_from(key.value()) else {
                continue;
            };
            if let Some(join) = decode(value.value()) {
                joins.push((RoomId::from_bytes(room), join));
            }
        }
        Ok(joins)
    }

    /// Removes the row of `room_id`: whether there was one.
    pub fn remove_outgoing_join(&self, room_id: RoomId) -> Result<bool, StoreError> {
        let mut write = self.database().begin_write()?;
        write.set_durability(redb::Durability::Immediate)?;
        let removed = write
            .open_table(schema::ROOM_SCOPED_OUTGOING_JOINS)?
            .remove(room_id.as_bytes().as_slice())?
            .is_some();
        write.commit()?;
        Ok(removed)
    }
}

fn decode(value: &[u8]) -> Option<RoomScopedOutgoingJoin> {
    let (version, body) = value.split_at_checked(2)?;
    if version != VALUE_VERSION.to_be_bytes() {
        return None;
    }
    postcard::from_bytes(body).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn join(at: u64) -> RoomScopedOutgoingJoin {
        RoomScopedOutgoingJoin {
            link: "yapjoin1:link".to_owned(),
            display_name: Some("Ada".to_owned()),
            note: None,
            requested_at_ms: at,
            declined: false,
            waiting_for_member: false,
        }
    }

    #[test]
    fn rows_are_kept_replaced_bounded_and_removed() {
        let temp = tempfile::tempdir().unwrap();
        let store = Store::open(Some(temp.path())).unwrap();
        let room = RoomId::from_bytes([1; 32]);
        store.put_outgoing_join(room, &join(5)).unwrap();
        let waiting = RoomScopedOutgoingJoin {
            waiting_for_member: true,
            ..join(5)
        };
        store.put_outgoing_join(room, &waiting).unwrap();
        assert_eq!(store.outgoing_join(room).unwrap(), Some(waiting));
        let declined = RoomScopedOutgoingJoin {
            declined: true,
            ..join(5)
        };
        store.put_outgoing_join(room, &declined).unwrap();
        assert_eq!(store.outgoing_join(room).unwrap(), Some(declined.clone()));
        for byte in 2..=MAX_OUTGOING_JOINS as u8 {
            store
                .put_outgoing_join(RoomId::from_bytes([byte; 32]), &join(1))
                .unwrap();
        }
        assert!(matches!(
            store.put_outgoing_join(RoomId::from_bytes([200; 32]), &join(1)),
            Err(RoomScopedOutgoingJoinError::Full)
        ));
        assert_eq!(store.outgoing_joins().unwrap().len(), MAX_OUTGOING_JOINS);
        assert!(store.remove_outgoing_join(room).unwrap());
        assert!(!store.remove_outgoing_join(room).unwrap());
        assert_eq!(store.outgoing_join(room).unwrap(), None);
    }
}
