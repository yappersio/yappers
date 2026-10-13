//! This device's own join link keys (6e E1, schema 121): for each join link
//! a device of the local account created, the link's seed sealed to that
//! device's own encryption key (`hub_crypto::seal_join_link_key`), so the
//! device can show the link's text again. Nothing here is signed or synced:
//! the link's record carries its public key alone, and no other device -- a
//! sibling included -- can open a row, whose seal binds the owner account,
//! room, link and device.
//!
//! Keyed by `(room_id, link_operation_id)`. A row is written before the
//! link's record is committed and removed when that commit fails, when the
//! link is revoked, and when the room's state no longer holds the link, so
//! at most [`MAX_OWN_ROOM_LINK_KEYS_PER_ROOM`] rows stay per room.

use hub_core::{
    ids::{AccountId, DeviceId, RoomId, RoomOperationId},
    limits::ROOM_JOIN_LINKS_ACTIVE,
    wire::Ed25519PublicKey,
};
use redb::{ReadableDatabase, ReadableTable, ReadableTableMetadata};

use crate::{Store, StoreError, schema};

const KEY_BYTES: usize = RoomId::BYTE_LEN + RoomOperationId::BYTE_LEN;
const VALUE_VERSION: u16 = 1;
/// version(2) + owner(32) + device(32) + generation(4) + link key(32) +
/// encapsulated key(32) + ciphertext(48).
const VALUE_BYTES: usize = 2 + 32 + 32 + 4 + 32 + 32 + 48;

/// The most link keys one room keeps: one per active link.
pub const MAX_OWN_ROOM_LINK_KEYS_PER_ROOM: usize = ROOM_JOIN_LINKS_ACTIVE;
/// The most link keys this store keeps across every room.
pub const MAX_OWN_ROOM_LINK_KEYS: usize = 4_096;

/// One sealed link seed and what it is bound to.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct OwnRoomLinkKey {
    pub owner: AccountId,
    pub device_id: DeviceId,
    pub device_generation: u32,
    pub link_key: Ed25519PublicKey,
    pub encapsulated_key: [u8; 32],
    pub ciphertext: [u8; 48],
}

impl std::fmt::Debug for OwnRoomLinkKey {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("OwnRoomLinkKey")
            .field("owner", &self.owner)
            .field("device_id", &self.device_id)
            .field("device_generation", &self.device_generation)
            .field("link_key", &self.link_key)
            .finish_non_exhaustive()
    }
}

impl Store {
    /// Keeps `key` for the link `link_operation_id` of `room_id`, replacing a
    /// row of the same link. A new row past either bound is refused.
    pub fn put_own_room_link_key(
        &self,
        room_id: RoomId,
        link_operation_id: RoomOperationId,
        key: &OwnRoomLinkKey,
    ) -> Result<(), OwnRoomLinkKeyError> {
        let row_key = encode_key(room_id, link_operation_id);
        let mut write = self.database().begin_write().map_err(StoreError::from)?;
        write
            .set_durability(redb::Durability::Immediate)
            .map_err(StoreError::from)?;
        {
            let mut table = write
                .open_table(schema::OWN_ROOM_LINK_KEYS)
                .map_err(StoreError::from)?;
            let existing = table
                .get(row_key.as_slice())
                .map_err(StoreError::from)?
                .is_some();
            if !existing {
                if table.len().map_err(StoreError::from)? >= MAX_OWN_ROOM_LINK_KEYS as u64 {
                    return Err(OwnRoomLinkKeyError::QuotaExceeded);
                }
                let (start, end) = room_range(room_id);
                let mut per_room = 0_usize;
                for entry in table
                    .range(start.as_slice()..=end.as_slice())
                    .map_err(StoreError::from)?
                {
                    entry.map_err(StoreError::from)?;
                    per_room += 1;
                }
                if per_room >= MAX_OWN_ROOM_LINK_KEYS_PER_ROOM {
                    return Err(OwnRoomLinkKeyError::RoomQuotaExceeded { room_id });
                }
            }
            table
                .insert(row_key.as_slice(), encode_value(key).as_slice())
                .map_err(StoreError::from)?;
        }
        write.commit().map_err(StoreError::from)?;
        Ok(())
    }

    /// The key kept for the link `link_operation_id` of `room_id`, if any.
    pub fn own_room_link_key(
        &self,
        room_id: RoomId,
        link_operation_id: RoomOperationId,
    ) -> Result<Option<OwnRoomLinkKey>, OwnRoomLinkKeyError> {
        let read = self.database().begin_read().map_err(StoreError::from)?;
        let table = read
            .open_table(schema::OWN_ROOM_LINK_KEYS)
            .map_err(StoreError::from)?;
        table
            .get(encode_key(room_id, link_operation_id).as_slice())
            .map_err(StoreError::from)?
            .map(|value| decode_value(value.value()))
            .transpose()
    }

    /// Every key kept for `room_id`, ascending by link.
    pub fn own_room_link_keys(
        &self,
        room_id: RoomId,
    ) -> Result<Vec<(RoomOperationId, OwnRoomLinkKey)>, OwnRoomLinkKeyError> {
        let read = self.database().begin_read().map_err(StoreError::from)?;
        let table = read
            .open_table(schema::OWN_ROOM_LINK_KEYS)
            .map_err(StoreError::from)?;
        let (start, end) = room_range(room_id);
        let mut keys = Vec::new();
        for entry in table
            .range(start.as_slice()..=end.as_slice())
            .map_err(StoreError::from)?
        {
            let (row_key, value) = entry.map_err(StoreError::from)?;
            keys.push((
                link_from_key(row_key.value())?,
                decode_value(value.value())?,
            ));
        }
        Ok(keys)
    }

    /// Removes the key kept for the link `link_operation_id` of `room_id`:
    /// whether there was one.
    pub fn remove_own_room_link_key(
        &self,
        room_id: RoomId,
        link_operation_id: RoomOperationId,
    ) -> Result<bool, OwnRoomLinkKeyError> {
        let mut write = self.database().begin_write().map_err(StoreError::from)?;
        write
            .set_durability(redb::Durability::Immediate)
            .map_err(StoreError::from)?;
        let removed = {
            let mut table = write
                .open_table(schema::OWN_ROOM_LINK_KEYS)
                .map_err(StoreError::from)?;
            table
                .remove(encode_key(room_id, link_operation_id).as_slice())
                .map_err(StoreError::from)?
                .is_some()
        };
        write.commit().map_err(StoreError::from)?;
        Ok(removed)
    }
}

fn encode_key(room_id: RoomId, link_operation_id: RoomOperationId) -> [u8; KEY_BYTES] {
    let mut key = [0_u8; KEY_BYTES];
    key[..RoomId::BYTE_LEN].copy_from_slice(room_id.as_bytes());
    key[RoomId::BYTE_LEN..].copy_from_slice(link_operation_id.as_bytes());
    key
}

/// Inclusive key bounds covering exactly `room_id`'s rows.
fn room_range(room_id: RoomId) -> ([u8; KEY_BYTES], [u8; KEY_BYTES]) {
    let mut start = [0_u8; KEY_BYTES];
    let mut end = [0xFF_u8; KEY_BYTES];
    start[..RoomId::BYTE_LEN].copy_from_slice(room_id.as_bytes());
    end[..RoomId::BYTE_LEN].copy_from_slice(room_id.as_bytes());
    (start, end)
}

fn link_from_key(key: &[u8]) -> Result<RoomOperationId, OwnRoomLinkKeyError> {
    let bytes: [u8; 32] = key
        .get(RoomId::BYTE_LEN..)
        .and_then(|bytes| bytes.try_into().ok())
        .ok_or(OwnRoomLinkKeyError::Corrupt)?;
    Ok(RoomOperationId::from_bytes(bytes))
}

fn encode_value(key: &OwnRoomLinkKey) -> Vec<u8> {
    let mut value = Vec::with_capacity(VALUE_BYTES);
    value.extend_from_slice(&VALUE_VERSION.to_be_bytes());
    value.extend_from_slice(key.owner.as_bytes());
    value.extend_from_slice(key.device_id.as_bytes());
    value.extend_from_slice(&key.device_generation.to_be_bytes());
    value.extend_from_slice(key.link_key.as_bytes());
    value.extend_from_slice(&key.encapsulated_key);
    value.extend_from_slice(&key.ciphertext);
    value
}

fn decode_value(value: &[u8]) -> Result<OwnRoomLinkKey, OwnRoomLinkKeyError> {
    if value.len() != VALUE_BYTES || value[..2] != VALUE_VERSION.to_be_bytes() {
        return Err(OwnRoomLinkKeyError::Corrupt);
    }
    let mut at = 2;
    let mut take = |len: usize| {
        let bytes = &value[at..at + len];
        at += len;
        bytes
    };
    let id = |bytes: &[u8]| -> [u8; 32] { bytes.try_into().unwrap_or([0; 32]) };
    let owner = AccountId::from_bytes(id(take(32)));
    let device_id = DeviceId::from_bytes(id(take(32)));
    let device_generation = u32::from_be_bytes(
        take(4)
            .try_into()
            .map_err(|_| OwnRoomLinkKeyError::Corrupt)?,
    );
    let link_key = Ed25519PublicKey::from_bytes(id(take(32)));
    let encapsulated_key = id(take(32));
    let ciphertext: [u8; 48] = take(48)
        .try_into()
        .map_err(|_| OwnRoomLinkKeyError::Corrupt)?;
    if device_generation == 0 || owner.as_bytes() == &[0; 32] {
        return Err(OwnRoomLinkKeyError::Corrupt);
    }
    Ok(OwnRoomLinkKey {
        owner,
        device_id,
        device_generation,
        link_key,
        encapsulated_key,
        ciphertext,
    })
}

pub(crate) fn audit(database: &redb::Database) -> Result<(), StoreError> {
    let read = database.begin_read()?;
    let table = read.open_table(schema::OWN_ROOM_LINK_KEYS)?;
    if table.len()? > MAX_OWN_ROOM_LINK_KEYS as u64 {
        return Err(StoreError::Corrupt(
            "own room link key table exceeds its bound",
        ));
    }
    for row in table.iter()? {
        let (key, value) = row?;
        if key.value().len() != KEY_BYTES || decode_value(value.value()).is_err() {
            return Err(StoreError::Corrupt("own room link key row is invalid"));
        }
    }
    Ok(())
}

#[derive(Debug, thiserror::Error)]
pub enum OwnRoomLinkKeyError {
    #[error("room {room_id:?} keeps the most join link keys it may")]
    RoomQuotaExceeded { room_id: RoomId },
    #[error("the join link key table is full")]
    QuotaExceeded,
    #[error("a join link key row is corrupt")]
    Corrupt,
    #[error(transparent)]
    Store(#[from] StoreError),
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(byte: u8) -> OwnRoomLinkKey {
        OwnRoomLinkKey {
            owner: AccountId::from_bytes([1; 32]),
            device_id: DeviceId::from_bytes([2; 32]),
            device_generation: 3,
            link_key: Ed25519PublicKey::from_bytes([byte; 32]),
            encapsulated_key: [byte; 32],
            ciphertext: [byte; 48],
        }
    }

    #[test]
    fn a_kept_link_key_round_trips_lists_by_room_and_is_removed() {
        let directory = tempfile::tempdir().unwrap();
        let store = Store::open(Some(directory.path())).unwrap();
        let room = RoomId::from_bytes([9; 32]);
        let other_room = RoomId::from_bytes([8; 32]);
        let first = RoomOperationId::from_bytes([4; 32]);
        let second = RoomOperationId::from_bytes([5; 32]);
        store.put_own_room_link_key(room, second, &key(7)).unwrap();
        store.put_own_room_link_key(room, first, &key(6)).unwrap();
        store
            .put_own_room_link_key(other_room, first, &key(5))
            .unwrap();

        assert_eq!(store.own_room_link_key(room, first).unwrap(), Some(key(6)));
        assert_eq!(
            store.own_room_link_keys(room).unwrap(),
            vec![(first, key(6)), (second, key(7))]
        );
        assert!(store.remove_own_room_link_key(room, first).unwrap());
        assert!(!store.remove_own_room_link_key(room, first).unwrap());
        assert_eq!(store.own_room_link_key(room, first).unwrap(), None);
        assert_eq!(
            store.own_room_link_key(other_room, first).unwrap(),
            Some(key(5))
        );
        audit(&store.database()).unwrap();
        // The seal never shows in a log line.
        assert!(!format!("{:?}", key(6)).contains("ciphertext"));
    }

    #[test]
    fn a_room_keeps_at_most_its_active_links_keys() {
        let directory = tempfile::tempdir().unwrap();
        let store = Store::open(Some(directory.path())).unwrap();
        let room = RoomId::from_bytes([9; 32]);
        for index in 0..MAX_OWN_ROOM_LINK_KEYS_PER_ROOM {
            let mut link = [0_u8; 32];
            link[..8].copy_from_slice(&(index as u64 + 1).to_be_bytes());
            store
                .put_own_room_link_key(room, RoomOperationId::from_bytes(link), &key(1))
                .unwrap();
        }
        let full =
            store.put_own_room_link_key(room, RoomOperationId::from_bytes([0xEE; 32]), &key(1));
        assert!(matches!(
            full,
            Err(OwnRoomLinkKeyError::RoomQuotaExceeded { .. })
        ));
        // A link already kept is replaced in place.
        let mut link = [0_u8; 32];
        link[..8].copy_from_slice(&1_u64.to_be_bytes());
        store
            .put_own_room_link_key(room, RoomOperationId::from_bytes(link), &key(2))
            .unwrap();
    }

    /// Schema 120 to 121 adds the empty table in one step: a failed step
    /// leaves the store at 120 with every row it held, the next open
    /// retries, and a key kept afterwards survives a restart.
    #[test]
    fn schema_120_upgrades_to_121_and_keeps_link_keys_across_a_restart() {
        let directory = tempfile::tempdir().unwrap();
        let room = RoomId::from_bytes([9; 32]);
        let requester = AccountId::from_bytes([4; 32]);
        let store = Store::open(Some(directory.path())).unwrap();
        store
            .put_room_scoped_join_request(room, requester, Some("Ada"), None, None, 1_000)
            .unwrap();
        {
            let write = store.database().begin_write().unwrap();
            crate::schema_init::rewind_in_write(&write, 120);
            write.commit().unwrap();
        }
        drop(store);
        crate::schema_init::fail_next_migration();
        assert!(Store::open(Some(directory.path())).is_err());

        let store = Store::open(Some(directory.path())).unwrap();
        assert_eq!(store.schema_version().unwrap(), 125);
        assert_eq!(crate::CURRENT_SCHEMA_VERSION, 125);
        assert!(store.own_room_link_keys(room).unwrap().is_empty());
        assert!(
            store
                .room_scoped_join_request(room, requester)
                .unwrap()
                .is_some()
        );
        let link = RoomOperationId::from_bytes([5; 32]);
        store.put_own_room_link_key(room, link, &key(3)).unwrap();
        drop(store);

        let store = Store::open(Some(directory.path())).unwrap();
        assert_eq!(store.own_room_link_key(room, link).unwrap(), Some(key(3)));
        audit(&store.database()).unwrap();
    }
}
