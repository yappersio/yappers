//! P-RANGED-HISTORY part 1 (D1 option a): the floor this device holds each
//! writer-lane chain from, when it does not hold the chain from position 1.
//!
//! A floor is a position of the chain, the operation there and that
//! operation's previous one, which lies below the floor. It comes from a join
//! window, a widened window, a purge or a prune, and moves down as that
//! previous operation is admitted, in the same commit
//! ([`extend_floor_in_write`]): the hash link verifies it, so a newest-first
//! backfill admits one page at a time. Floors are local: nothing here
//! travels, and no verdict reads one. A chain without a row is held from
//! position 1, which is every chain a store held before floors existed.
//!
//! What a floored lane's operations reference below its floors is absent by
//! design (`crate::room_scoped_held_from`): closure walks stop there.
//!
//! A row is keyed by the chain (`crate::lane_chain_key`: lane scope, device,
//! generation) and holds `position (8, big-endian) ++ operation id (32) ++
//! previous operation id (32)`.

use hub_core::{
    ids::{DeviceId, RoomOperationId, RoomScopeId},
    room_scoped_operation::SignedRoomScopedOperation,
};
use redb::{ReadableDatabase, ReadableTable};

use crate::{LANE_CHAIN_KEY_BYTES, Store, StoreError, StoreResult, lane_chain_key, schema};

const VALUE_BYTES: usize = 8 + 32 + 32;

/// Where this device holds one writer-lane chain from: `seq`, the operation
/// there, and the operation before it, which this device does not hold.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RoomScopedLaneFloor {
    pub seq: u64,
    pub operation_id: RoomOperationId,
    pub previous: RoomOperationId,
}

impl RoomScopedLaneFloor {
    /// The floor `operation` makes as the lowest held of its chain; `None` at
    /// position 1, where the chain is held from its start.
    #[must_use]
    pub fn at(operation: &SignedRoomScopedOperation) -> Option<Self> {
        let body = &operation.unsigned.id_body;
        Some(Self {
            seq: body.author_seq,
            operation_id: operation.unsigned.operation_id,
            previous: body.previous_operation_id?,
        })
        .filter(|floor| floor.seq > 1)
    }

    fn encode(self) -> [u8; VALUE_BYTES] {
        let mut value = [0_u8; VALUE_BYTES];
        value[..8].copy_from_slice(&self.seq.to_be_bytes());
        value[8..40].copy_from_slice(self.operation_id.as_bytes());
        value[40..].copy_from_slice(self.previous.as_bytes());
        value
    }

    /// A row's floor; `None` for a malformed one, which reads as no floor:
    /// the chain is then asked for from its start, as before floors.
    pub(crate) fn decode(value: &[u8]) -> Option<Self> {
        if value.len() != VALUE_BYTES {
            return None;
        }
        let seq: [u8; 8] = value[..8].try_into().ok()?;
        let operation_id: [u8; 32] = value[8..40].try_into().ok()?;
        let previous: [u8; 32] = value[40..].try_into().ok()?;
        let floor = Self {
            seq: u64::from_be_bytes(seq),
            operation_id: RoomOperationId::from_bytes(operation_id),
            previous: RoomOperationId::from_bytes(previous),
        };
        (floor.seq > 1).then_some(floor)
    }
}

/// `lane_scope`'s first and last possible floor keys.
fn lane_range(lane_scope: RoomScopeId) -> ([u8; LANE_CHAIN_KEY_BYTES], [u8; LANE_CHAIN_KEY_BYTES]) {
    let mut start = [0_u8; LANE_CHAIN_KEY_BYTES];
    let mut end = [u8::MAX; LANE_CHAIN_KEY_BYTES];
    start[..32].copy_from_slice(lane_scope.as_bytes());
    end[..32].copy_from_slice(lane_scope.as_bytes());
    (start, end)
}

/// Whether this device holds some chain of the lane `lane_scope` from a
/// floor, as `read` sees it.
pub(crate) fn lane_floored(
    read: &redb::ReadTransaction,
    lane_scope: RoomScopeId,
) -> StoreResult<bool> {
    let table = read.open_table(schema::ROOM_SCOPED_LANE_FLOORS)?;
    let (start, end) = lane_range(lane_scope);
    Ok(table
        .range(start.as_slice()..=end.as_slice())?
        .next()
        .is_some())
}

/// Sets the chain's floor to `floor` in `write`; `None` removes the row, the
/// chain being held from its start.
pub(crate) fn set_lane_floor_in_write(
    write: &redb::WriteTransaction,
    lane_scope: RoomScopeId,
    device: DeviceId,
    generation: u32,
    floor: Option<RoomScopedLaneFloor>,
) -> StoreResult<()> {
    let mut table = write.open_table(schema::ROOM_SCOPED_LANE_FLOORS)?;
    let key = lane_chain_key(lane_scope, device, generation);
    match floor {
        Some(floor) => {
            table.insert(key.as_slice(), floor.encode().as_slice())?;
        }
        None => {
            table.remove(key.as_slice())?;
        }
    }
    Ok(())
}

/// The downward extension (see the module doc): `operation`, of the lane
/// `lane_scope`, newly stored in `write`, lowers its chain's floor to itself
/// when the floor's operation names it as previous. Whether it did; the
/// caller keeps it out of its scope's heads, since its successor is held.
pub(crate) fn extend_floor_in_write(
    write: &redb::WriteTransaction,
    lane_scope: RoomScopeId,
    operation: &SignedRoomScopedOperation,
) -> StoreResult<bool> {
    let body = &operation.unsigned.id_body;
    let key = lane_chain_key(
        lane_scope,
        body.author_device_id,
        body.author_device_generation,
    );
    let floor = {
        let table = write.open_table(schema::ROOM_SCOPED_LANE_FLOORS)?;
        table
            .get(key.as_slice())?
            .and_then(|value| RoomScopedLaneFloor::decode(value.value()))
    };
    let extends = floor.is_some_and(|floor| {
        floor.previous == operation.unsigned.operation_id
            && floor.seq == body.author_seq.saturating_add(1)
    });
    if extends {
        set_lane_floor_in_write(
            write,
            lane_scope,
            body.author_device_id,
            body.author_device_generation,
            RoomScopedLaneFloor::at(operation),
        )?;
    }
    Ok(extends)
}

impl Store {
    /// Where this device holds the chain (`lane_scope`, `device`,
    /// `generation`) from; `None` when it holds it from position 1.
    pub fn room_scoped_lane_floor(
        &self,
        lane_scope: RoomScopeId,
        device: DeviceId,
        generation: u32,
    ) -> StoreResult<Option<RoomScopedLaneFloor>> {
        let read = self.database().begin_read()?;
        let table = read.open_table(schema::ROOM_SCOPED_LANE_FLOORS)?;
        let key = lane_chain_key(lane_scope, device, generation);
        Ok(table
            .get(key.as_slice())?
            .and_then(|value| RoomScopedLaneFloor::decode(value.value())))
    }

    /// Whether this device holds some chain of the lane `lane_scope` from a
    /// floor: what the lane's operations reference that is missing may lie
    /// below one.
    pub fn room_scoped_lane_floored(&self, lane_scope: RoomScopeId) -> StoreResult<bool> {
        let read = self.database().begin_read()?;
        lane_floored(&read, lane_scope)
    }

    /// Sets the chain's floor (see the module doc); `None` holds it from
    /// its start again.
    pub fn set_room_scoped_lane_floor(
        &self,
        lane_scope: RoomScopeId,
        device: DeviceId,
        generation: u32,
        floor: Option<RoomScopedLaneFloor>,
    ) -> StoreResult<()> {
        let write = self.database().begin_write()?;
        set_lane_floor_in_write(&write, lane_scope, device, generation, floor)?;
        write.commit().map_err(StoreError::from)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn chain() -> (RoomScopeId, DeviceId, u32) {
        (
            RoomScopeId::from_bytes([1; 32]),
            DeviceId::from_bytes([2; 32]),
            3,
        )
    }

    #[test]
    fn a_chain_without_a_floor_is_held_from_its_start_and_a_floor_moves_down() {
        let temp = tempfile::tempdir().unwrap();
        let store = Store::open(Some(temp.path())).unwrap();
        let (scope, device, generation) = chain();
        assert_eq!(
            store
                .room_scoped_lane_floor(scope, device, generation)
                .unwrap(),
            None
        );

        let floor = RoomScopedLaneFloor {
            seq: 40,
            operation_id: RoomOperationId::from_bytes([4; 32]),
            previous: RoomOperationId::from_bytes([3; 32]),
        };
        store
            .set_room_scoped_lane_floor(scope, device, generation, Some(floor))
            .unwrap();
        assert!(store.room_scoped_lane_floored(scope).unwrap());
        assert!(
            !store
                .room_scoped_lane_floored(RoomScopeId::from_bytes([9; 32]))
                .unwrap()
        );
        assert_eq!(
            store
                .room_scoped_lane_floor(scope, device, generation)
                .unwrap(),
            Some(floor)
        );
        let other = DeviceId::from_bytes([5; 32]);
        assert_eq!(
            store
                .room_scoped_lane_floor(scope, other, generation)
                .unwrap(),
            None,
            "a floor is the chain's own"
        );

        let lower = RoomScopedLaneFloor {
            seq: 39,
            operation_id: RoomOperationId::from_bytes([3; 32]),
            previous: RoomOperationId::from_bytes([6; 32]),
        };
        store
            .set_room_scoped_lane_floor(scope, device, generation, Some(lower))
            .unwrap();
        assert_eq!(
            store
                .room_scoped_lane_floor(scope, device, generation)
                .unwrap(),
            Some(lower)
        );

        store
            .set_room_scoped_lane_floor(scope, device, generation, None)
            .unwrap();
        assert_eq!(
            store
                .room_scoped_lane_floor(scope, device, generation)
                .unwrap(),
            None,
            "a chain held from its start again has no floor"
        );
    }

    /// Schema 96 adds the table empty: every chain stored before is held
    /// from its start.
    #[test]
    fn migration_leaves_every_lane_unfloored() {
        let temp = tempfile::tempdir().unwrap();
        {
            Store::open(Some(temp.path())).unwrap();
        }
        let database = redb::Database::open(temp.path().join("hub.redb")).unwrap();
        let write = database.begin_write().unwrap();
        crate::schema_init::rewind_in_write(&write, 95);
        write.commit().unwrap();
        drop(database);

        let store = Store::open(Some(temp.path())).unwrap();
        assert_eq!(
            store.schema_version().unwrap(),
            crate::CURRENT_SCHEMA_VERSION
        );
        let (scope, device, generation) = chain();
        assert_eq!(
            store
                .room_scoped_lane_floor(scope, device, generation)
                .unwrap(),
            None
        );
    }
}
