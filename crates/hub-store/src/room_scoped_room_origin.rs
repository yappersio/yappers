//! Per-device origin of every Space this device holds (ADR 0055 plan slice
//! S37a, owner decision 67): whether the local account created the Space,
//! joined it, or this device obtained it by syncing from the account's own
//! devices, and when this device first admitted the Space's genesis. A Space
//! obtained by sync counts the messages created before that first admission
//! as read, since read markers stay per device (S7 decision).
//!
//! Like [`crate::room_scoped_read_marker`], a row here is local to this
//! device and never travels anywhere. The first recorded origin of a room is
//! final: a later record for the same room leaves it unchanged, so a genesis
//! admitted again (a rejoin reusing the kept local data, say) never moves the
//! floor.

use hub_core::ids::RoomId;
use redb::{ReadableDatabase, ReadableTable, ReadableTableMetadata};

use crate::{Store, StoreError, schema};

const VALUE_VERSION: u16 = 1;
const VALUE_BYTES: usize = size_of::<u16>() + size_of::<u8>() + size_of::<u64>();

/// Generous per-store cap on recorded room origins, following the same
/// defensive-quota convention as
/// [`crate::room_scoped_read_marker::MAX_ROOM_SCOPED_READ_MARKERS`]: four
/// times the Spaces one account's directory may list at once
/// ([`hub_core::limits::SPACE_DIRECTORY_ROOMS`]), since a Space a device left
/// keeps its local data and its row.
pub const MAX_ROOM_SCOPED_ROOM_ORIGINS: usize = 4 * hub_core::limits::SPACE_DIRECTORY_ROOMS;

/// How this device came to hold a Space.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RoomScopedRoomOrigin {
    /// The local account created it on this device.
    Created,
    /// The local account joined it on this device.
    Joined,
    /// This device fetched it from another device of the local account or
    /// a member, knowing it only from the account's Space directory.
    Synced,
}

impl RoomScopedRoomOrigin {
    const fn code(self) -> u8 {
        match self {
            Self::Created => 1,
            Self::Joined => 2,
            Self::Synced => 3,
        }
    }

    const fn from_code(code: u8) -> Option<Self> {
        match code {
            1 => Some(Self::Created),
            2 => Some(Self::Joined),
            3 => Some(Self::Synced),
            _ => None,
        }
    }
}

/// One room's recorded origin and the wall-clock time this device first
/// admitted its genesis.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RoomScopedRoomOriginRecord {
    pub origin: RoomScopedRoomOrigin,
    pub first_admitted_ms: u64,
}

impl Store {
    /// `room_id`'s recorded origin, or `None` if this device never recorded
    /// one.
    pub fn room_scoped_room_origin(
        &self,
        room_id: RoomId,
    ) -> Result<Option<RoomScopedRoomOriginRecord>, RoomScopedRoomOriginError> {
        let read = self.database().begin_read().map_err(StoreError::from)?;
        let table = read
            .open_table(schema::ROOM_SCOPED_ROOM_ORIGIN)
            .map_err(StoreError::from)?;
        table
            .get(room_id.as_bytes().as_slice())
            .map_err(StoreError::from)?
            .map(|value| decode_value(value.value()))
            .transpose()
    }

    /// Records `record` as `room_id`'s origin unless one is recorded already,
    /// and returns whichever record is current afterwards: the first one
    /// recorded is final (see the module doc).
    pub fn record_room_scoped_room_origin(
        &self,
        room_id: RoomId,
        record: RoomScopedRoomOriginRecord,
    ) -> Result<RoomScopedRoomOriginRecord, RoomScopedRoomOriginError> {
        if record.first_admitted_ms == 0 {
            return Err(RoomScopedRoomOriginError::InvalidRecord);
        }
        let mut write = self.database().begin_write().map_err(StoreError::from)?;
        write
            .set_durability(redb::Durability::Immediate)
            .map_err(StoreError::from)?;
        let current = {
            let mut table = write
                .open_table(schema::ROOM_SCOPED_ROOM_ORIGIN)
                .map_err(StoreError::from)?;
            let existing = table
                .get(room_id.as_bytes().as_slice())
                .map_err(StoreError::from)?
                .map(|value| decode_value(value.value()))
                .transpose()?;
            match existing {
                Some(existing) => existing,
                None => {
                    ensure_capacity(table.len().map_err(StoreError::from)?)?;
                    let value = encode_value(record);
                    table
                        .insert(room_id.as_bytes().as_slice(), value.as_slice())
                        .map_err(StoreError::from)?;
                    record
                }
            }
        };
        write.commit().map_err(StoreError::from)?;
        Ok(current)
    }
}

fn ensure_capacity(count: u64) -> Result<(), RoomScopedRoomOriginError> {
    let maximum =
        u64::try_from(MAX_ROOM_SCOPED_ROOM_ORIGINS).expect("room-scoped origin bound fits u64");
    if count > maximum {
        return Err(RoomScopedRoomOriginError::Corrupt);
    }
    if count == maximum {
        return Err(RoomScopedRoomOriginError::QuotaExceeded);
    }
    Ok(())
}

fn encode_value(record: RoomScopedRoomOriginRecord) -> [u8; VALUE_BYTES] {
    let mut value = [0_u8; VALUE_BYTES];
    value[..2].copy_from_slice(&VALUE_VERSION.to_be_bytes());
    value[2] = record.origin.code();
    value[3..].copy_from_slice(&record.first_admitted_ms.to_be_bytes());
    value
}

fn decode_value(encoded: &[u8]) -> Result<RoomScopedRoomOriginRecord, RoomScopedRoomOriginError> {
    let encoded: &[u8; VALUE_BYTES] = encoded
        .try_into()
        .map_err(|_| RoomScopedRoomOriginError::Corrupt)?;
    let version = u16::from_be_bytes([encoded[0], encoded[1]]);
    let Some(origin) = RoomScopedRoomOrigin::from_code(encoded[2]) else {
        return Err(RoomScopedRoomOriginError::Corrupt);
    };
    let first_admitted_ms = u64::from_be_bytes(
        encoded[3..]
            .try_into()
            .map_err(|_| RoomScopedRoomOriginError::Corrupt)?,
    );
    if version != VALUE_VERSION || first_admitted_ms == 0 {
        return Err(RoomScopedRoomOriginError::Corrupt);
    }
    Ok(RoomScopedRoomOriginRecord {
        origin,
        first_admitted_ms,
    })
}

pub(crate) fn audit(database: &redb::Database) -> Result<(), StoreError> {
    let read = database.begin_read()?;
    let table = read.open_table(schema::ROOM_SCOPED_ROOM_ORIGIN)?;
    if table.len()? > MAX_ROOM_SCOPED_ROOM_ORIGINS as u64 {
        return Err(StoreError::Corrupt(
            "room-scoped room origin table exceeds its bound",
        ));
    }
    for row in table.iter()? {
        let (key, value) = row?;
        if key.value().len() != RoomId::BYTE_LEN {
            return Err(StoreError::Corrupt(
                "room-scoped room origin key is invalid",
            ));
        }
        decode_value(value.value())
            .map_err(|_| StoreError::Corrupt("room-scoped room origin value is invalid"))?;
    }
    Ok(())
}

#[derive(Debug, thiserror::Error)]
pub enum RoomScopedRoomOriginError {
    #[error("room-scoped room origin record is invalid")]
    InvalidRecord,
    #[error("room-scoped room origin table is full")]
    QuotaExceeded,
    #[error("room-scoped room origin table is corrupt")]
    Corrupt,
    #[error(transparent)]
    Store(#[from] StoreError),
}

#[cfg(test)]
mod tests {
    use super::*;

    fn record(origin: RoomScopedRoomOrigin, first_admitted_ms: u64) -> RoomScopedRoomOriginRecord {
        RoomScopedRoomOriginRecord {
            origin,
            first_admitted_ms,
        }
    }

    #[test]
    fn first_origin_is_final_and_survives_restart() {
        let directory = tempfile::tempdir().unwrap();
        let store = Store::open(Some(directory.path())).unwrap();
        let room_id = RoomId::from_bytes([1; 32]);
        assert_eq!(store.room_scoped_room_origin(room_id).unwrap(), None);

        let synced = record(RoomScopedRoomOrigin::Synced, 5_000);
        assert_eq!(
            store
                .record_room_scoped_room_origin(room_id, synced)
                .unwrap(),
            synced
        );
        // A later record, such as a rejoin admitting the genesis again,
        // never moves the floor.
        let joined = record(RoomScopedRoomOrigin::Joined, 9_000);
        assert_eq!(
            store
                .record_room_scoped_room_origin(room_id, joined)
                .unwrap(),
            synced
        );
        drop(store);

        let reopened = Store::open(Some(directory.path())).unwrap();
        assert_eq!(
            reopened.room_scoped_room_origin(room_id).unwrap(),
            Some(synced)
        );
        let other = RoomId::from_bytes([2; 32]);
        assert_eq!(reopened.room_scoped_room_origin(other).unwrap(), None);
    }

    #[test]
    fn origin_codes_round_trip_and_zero_time_is_refused() {
        let directory = tempfile::tempdir().unwrap();
        let store = Store::open(Some(directory.path())).unwrap();
        for (marker, origin) in [
            (1, RoomScopedRoomOrigin::Created),
            (2, RoomScopedRoomOrigin::Joined),
            (3, RoomScopedRoomOrigin::Synced),
        ] {
            let room_id = RoomId::from_bytes([marker; 32]);
            let recorded = record(origin, u64::MAX);
            store
                .record_room_scoped_room_origin(room_id, recorded)
                .unwrap();
            assert_eq!(
                store.room_scoped_room_origin(room_id).unwrap(),
                Some(recorded)
            );
        }
        let zero_time = record(RoomScopedRoomOrigin::Created, 0);
        let unrecorded = RoomId::from_bytes([4; 32]);
        let refused = store.record_room_scoped_room_origin(unrecorded, zero_time);
        assert!(matches!(
            refused,
            Err(RoomScopedRoomOriginError::InvalidRecord)
        ));
        assert!(decode_value(&[0, 1, 4, 0, 0, 0, 0, 0, 0, 0, 1]).is_err());
        assert!(decode_value(&[0, 2, 1, 0, 0, 0, 0, 0, 0, 0, 1]).is_err());
        assert!(decode_value(&[0, 1, 1, 0, 0, 0, 0, 0, 0, 0, 1]).is_ok());
    }
}
