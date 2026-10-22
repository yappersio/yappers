//! P-RANGED-HISTORY part 1 (D1 option a): the floor this device holds each
//! writer-lane chain from, when it does not hold the chain from position 1,
//! and the chain's lower segment below it.
//!
//! A floor is a position of the chain, the operation there and that
//! operation's previous one, which lies below the floor. It comes from a join
//! window, a widened window, a purge or a prune, and moves down as that
//! previous operation is admitted, in the same commit: the hash link verifies
//! it. Floors are local: nothing here travels, and no verdict reads one. A
//! chain without a row is held from position 1, which is every chain a store
//! held before floors existed.
//!
//! A lower segment ([`RoomScopedLowerSegment`]) is a contiguous run of the
//! chain held below its floor: from position 1, or from an anchored seed a
//! history page named, up to its top. It grows upward one linked position at
//! a time ([`place_below_floor_in_write`]), so a gap of any length below a
//! floor fills page by page; once its top is the floor's previous operation
//! the two merge, and the chain is held from the segment's start. What lies
//! below a floor is never part of the scope's heads.
//!
//! What a floored lane's operations reference below its floors is absent by
//! design (`crate::room_scoped_held_from`): closure walks stop there.
//!
//! A row is keyed by the chain (`crate::lane_chain_key`: lane scope, device,
//! generation) and holds `position (8, big-endian) ++ operation id (32) ++
//! previous operation id (32)`, then, while a lower segment is held, `top
//! position (8, big-endian) ++ top operation id (32) ++ start tag (1)` and,
//! for tag 1, the floor the segment starts from in the same 72-byte form.

use hub_core::{
    ids::{DeviceId, RoomOperationId, RoomScopeId},
    room_scoped_operation::SignedRoomScopedOperation,
};
use redb::{ReadableDatabase, ReadableTable};

use crate::{LANE_CHAIN_KEY_BYTES, Store, StoreError, StoreResult, lane_chain_key, schema};

const FLOOR_BYTES: usize = 8 + 32 + 32;
const SEGMENT_BYTES: usize = 8 + 32 + 1;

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

    fn encode_into(self, value: &mut Vec<u8>) {
        value.extend_from_slice(&self.seq.to_be_bytes());
        value.extend_from_slice(self.operation_id.as_bytes());
        value.extend_from_slice(self.previous.as_bytes());
    }

    /// A floor's 72 bytes; `None` for a malformed one.
    fn decode(value: &[u8]) -> Option<Self> {
        if value.len() != FLOOR_BYTES {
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

/// A contiguous run this device holds of a floored chain below its floor:
/// from `from` -- the chain's start when `None` -- up to `top_seq`, the
/// operation `top`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RoomScopedLowerSegment {
    pub from: Option<RoomScopedLaneFloor>,
    pub top_seq: u64,
    pub top: RoomOperationId,
}

impl RoomScopedLowerSegment {
    /// The position the segment is held from.
    #[must_use]
    pub fn start(&self) -> u64 {
        self.from.map_or(1, |from| from.seq)
    }
}

/// What one chain's row holds: its floor and the lower segment below it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct ChainRow {
    floor: RoomScopedLaneFloor,
    lower: Option<RoomScopedLowerSegment>,
}

impl ChainRow {
    fn encode(self) -> Vec<u8> {
        let mut value = Vec::with_capacity(FLOOR_BYTES + SEGMENT_BYTES + FLOOR_BYTES);
        self.floor.encode_into(&mut value);
        if let Some(lower) = self.lower {
            value.extend_from_slice(&lower.top_seq.to_be_bytes());
            value.extend_from_slice(lower.top.as_bytes());
            match lower.from {
                Some(from) => {
                    value.push(1);
                    from.encode_into(&mut value);
                }
                None => value.push(0),
            }
        }
        value
    }

    /// A row's floor and segment; `None` for a malformed one, which reads as
    /// no floor: the chain is then asked for from its start, as before
    /// floors.
    fn decode(value: &[u8]) -> Option<Self> {
        let floor = RoomScopedLaneFloor::decode(value.get(..FLOOR_BYTES)?)?;
        let rest = &value[FLOOR_BYTES..];
        if rest.is_empty() {
            return Some(Self { floor, lower: None });
        }
        let top_seq = u64::from_be_bytes(rest.get(..8)?.try_into().ok()?);
        let top: [u8; 32] = rest.get(8..40)?.try_into().ok()?;
        let from = match (rest.get(40), rest.len()) {
            (Some(0), SEGMENT_BYTES) => None,
            (Some(1), length) if length == SEGMENT_BYTES + FLOOR_BYTES => {
                Some(RoomScopedLaneFloor::decode(&rest[SEGMENT_BYTES..])?)
            }
            _ => return None,
        };
        let lower = RoomScopedLowerSegment {
            from,
            top_seq,
            top: RoomOperationId::from_bytes(top),
        };
        (lower.start() <= top_seq && top_seq < floor.seq).then_some(Self {
            floor,
            lower: Some(lower),
        })
    }

    /// The row once the segment reaches the floor: when its top is the
    /// floor's previous operation, the chain is held from the segment's
    /// start -- from its start when that is position 1, with no row.
    fn merged(self) -> Option<Self> {
        match self.lower {
            Some(lower)
                if lower.top == self.floor.previous
                    && lower.top_seq.checked_add(1) == Some(self.floor.seq) =>
            {
                lower.from.map(|floor| Self { floor, lower: None })
            }
            _ => Some(self),
        }
    }
}

fn read_row(write: &redb::WriteTransaction, key: &[u8]) -> StoreResult<Option<ChainRow>> {
    let table = write.open_table(schema::ROOM_SCOPED_LANE_FLOORS)?;
    Ok(table
        .get(key)?
        .and_then(|value| ChainRow::decode(value.value())))
}

fn write_row(write: &redb::WriteTransaction, key: &[u8], row: Option<ChainRow>) -> StoreResult<()> {
    let mut table = write.open_table(schema::ROOM_SCOPED_LANE_FLOORS)?;
    match row {
        Some(row) => {
            table.insert(key, row.encode().as_slice())?;
        }
        None => {
            table.remove(key)?;
        }
    }
    Ok(())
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

/// The chain's floor and lower segment, as `write` sees them; `None` when
/// it is held from position 1.
pub(crate) fn chain_in_write(
    write: &redb::WriteTransaction,
    lane_scope: RoomScopeId,
    device: DeviceId,
    generation: u32,
) -> StoreResult<Option<(RoomScopedLaneFloor, Option<RoomScopedLowerSegment>)>> {
    let key = lane_chain_key(lane_scope, device, generation);
    Ok(read_row(write, &key)?.map(|row| (row.floor, row.lower)))
}

/// Sets the chain's floor to `floor`, with no lower segment, in `write`;
/// `None` removes the row, the chain being held from its start.
pub(crate) fn set_lane_floor_in_write(
    write: &redb::WriteTransaction,
    lane_scope: RoomScopeId,
    device: DeviceId,
    generation: u32,
    floor: Option<RoomScopedLaneFloor>,
) -> StoreResult<()> {
    let key = lane_chain_key(lane_scope, device, generation);
    write_row(
        write,
        &key,
        floor.map(|floor| ChainRow { floor, lower: None }),
    )
}

/// A matched history page's `seed`, below the floor of a chain holding no
/// lower segment, starts one in `write`: held from the seed, its top the
/// seed itself, which the same commit stores next. Whether it did.
pub(crate) fn begin_lower_segment_in_write(
    write: &redb::WriteTransaction,
    lane_scope: RoomScopeId,
    seed: &SignedRoomScopedOperation,
) -> StoreResult<bool> {
    let body = &seed.unsigned.id_body;
    let key = lane_chain_key(
        lane_scope,
        body.author_device_id,
        body.author_device_generation,
    );
    let Some(row) = read_row(write, &key)? else {
        return Ok(false);
    };
    if row.lower.is_some() || body.author_seq >= row.floor.seq {
        return Ok(false);
    }
    let lower = RoomScopedLowerSegment {
        from: RoomScopedLaneFloor::at(seed),
        top_seq: body.author_seq,
        top: seed.unsigned.operation_id,
    };
    write_row(
        write,
        &key,
        Some(ChainRow {
            floor: row.floor,
            lower: Some(lower),
        }),
    )?;
    Ok(true)
}

/// `operation`, of the lane `lane_scope`, newly stored in `write`: when it
/// lies below its chain's floor it joins what is held there (see the module
/// doc) -- position 1 starts a lower segment, the next linked position
/// raises the segment's top, and the floor's previous operation lowers the
/// floor to itself -- and a segment meeting the floor merges with it.
/// Whether it lies below its chain's floor, where the caller keeps it out of
/// its scope's heads.
pub(crate) fn place_below_floor_in_write(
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
    let Some(row) = read_row(write, &key)? else {
        return Ok(false);
    };
    if body.author_seq >= row.floor.seq {
        return Ok(false);
    }
    let operation_id = operation.unsigned.operation_id;
    let joined = match row.lower {
        None => (body.author_seq == 1).then_some(RoomScopedLowerSegment {
            from: None,
            top_seq: 1,
            top: operation_id,
        }),
        Some(lower) if (lower.top_seq, lower.top) == (body.author_seq, operation_id) => Some(lower),
        Some(lower)
            if lower.top_seq.checked_add(1) == Some(body.author_seq)
                && body.previous_operation_id == Some(lower.top) =>
        {
            Some(RoomScopedLowerSegment {
                top_seq: body.author_seq,
                top: operation_id,
                ..lower
            })
        }
        Some(_) => None,
    };
    let next = match joined {
        Some(lower) => Some(ChainRow {
            floor: row.floor,
            lower: Some(lower),
        }),
        None if row.floor.previous == operation_id
            && row.floor.seq == body.author_seq.saturating_add(1) =>
        {
            RoomScopedLaneFloor::at(operation).map(|floor| ChainRow {
                floor,
                lower: row.lower,
            })
        }
        // Held below the floor off the segment's line: a fork's evidence,
        // which neither moves the floor nor the segment.
        None => return Ok(true),
    };
    write_row(write, &key, next.and_then(ChainRow::merged))?;
    Ok(true)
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
        Ok(self
            .room_scoped_lane_chain(lane_scope, device, generation)?
            .map(|(floor, _)| floor))
    }

    /// The lower segment this device holds of the chain below its floor;
    /// `None` when it holds nothing there, or holds the chain from position 1.
    pub fn room_scoped_lane_lower_segment(
        &self,
        lane_scope: RoomScopeId,
        device: DeviceId,
        generation: u32,
    ) -> StoreResult<Option<RoomScopedLowerSegment>> {
        Ok(self
            .room_scoped_lane_chain(lane_scope, device, generation)?
            .and_then(|(_, lower)| lower))
    }

    fn room_scoped_lane_chain(
        &self,
        lane_scope: RoomScopeId,
        device: DeviceId,
        generation: u32,
    ) -> StoreResult<Option<(RoomScopedLaneFloor, Option<RoomScopedLowerSegment>)>> {
        let read = self.database().begin_read()?;
        let table = read.open_table(schema::ROOM_SCOPED_LANE_FLOORS)?;
        let key = lane_chain_key(lane_scope, device, generation);
        Ok(table
            .get(key.as_slice())?
            .and_then(|value| ChainRow::decode(value.value()))
            .map(|row| (row.floor, row.lower)))
    }

    /// Whether this device holds some chain of the lane `lane_scope` from a
    /// floor: what the lane's operations reference that is missing may lie
    /// below one.
    pub fn room_scoped_lane_floored(&self, lane_scope: RoomScopeId) -> StoreResult<bool> {
        let read = self.database().begin_read()?;
        lane_floored(&read, lane_scope)
    }

    /// Sets the chain's floor, with no lower segment (see the module doc);
    /// `None` holds it from its start again.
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

    #[test]
    fn a_lower_segment_round_trips_and_malformed_ones_read_as_no_floor() {
        let floor = RoomScopedLaneFloor {
            seq: 40,
            operation_id: RoomOperationId::from_bytes([4; 32]),
            previous: RoomOperationId::from_bytes([3; 32]),
        };
        let seed = RoomScopedLaneFloor {
            seq: 7,
            operation_id: RoomOperationId::from_bytes([7; 32]),
            previous: RoomOperationId::from_bytes([6; 32]),
        };
        for from in [None, Some(seed)] {
            let row = ChainRow {
                floor,
                lower: Some(RoomScopedLowerSegment {
                    from,
                    top_seq: 20,
                    top: RoomOperationId::from_bytes([20; 32]),
                }),
            };
            assert_eq!(ChainRow::decode(&row.encode()), Some(row));
        }
        let bare = ChainRow { floor, lower: None };
        assert_eq!(bare.encode().len(), FLOOR_BYTES);
        assert_eq!(ChainRow::decode(&bare.encode()), Some(bare));
        for (top_seq, from) in [(40, None), (6, Some(seed)), (0, None)] {
            let row = ChainRow {
                floor,
                lower: Some(RoomScopedLowerSegment {
                    from,
                    top_seq,
                    top: RoomOperationId::from_bytes([20; 32]),
                }),
            };
            assert_eq!(
                ChainRow::decode(&row.encode()),
                None,
                "a segment at or above its floor, or below its own start, is refused"
            );
        }
        let mut tagged = ChainRow {
            floor,
            lower: Some(RoomScopedLowerSegment {
                from: None,
                top_seq: 20,
                top: RoomOperationId::from_bytes([20; 32]),
            }),
        }
        .encode();
        *tagged.last_mut().unwrap() = 2;
        assert_eq!(ChainRow::decode(&tagged), None, "an unknown start tag");
    }

    #[test]
    fn a_segment_reaching_its_floor_merges_into_the_segments_start() {
        let floor = RoomScopedLaneFloor {
            seq: 40,
            operation_id: RoomOperationId::from_bytes([40; 32]),
            previous: RoomOperationId::from_bytes([39; 32]),
        };
        let seed = RoomScopedLaneFloor {
            seq: 7,
            operation_id: RoomOperationId::from_bytes([7; 32]),
            previous: RoomOperationId::from_bytes([6; 32]),
        };
        let at = |from, top_seq, top: u8| ChainRow {
            floor,
            lower: Some(RoomScopedLowerSegment {
                from,
                top_seq,
                top: RoomOperationId::from_bytes([top; 32]),
            }),
        };
        assert_eq!(at(None, 39, 39).merged(), None, "whole from position 1");
        assert_eq!(
            at(Some(seed), 39, 39).merged(),
            Some(ChainRow {
                floor: seed,
                lower: None
            })
        );
        assert_eq!(at(None, 38, 38).merged(), Some(at(None, 38, 38)));
        assert_eq!(
            at(None, 39, 77).merged(),
            Some(at(None, 39, 77)),
            "a top off the floor's link stays a segment"
        );
    }
}
