//! O(1) governance-index change witness only; neither RoomOwner nor ACL proof.
use super::*;
use redb::ReadTransaction;

const FORMAT: &[u8] = b"gov-fence-format";
const UNKNOWN: &[u8] = b"unknown-gov-index";
const PREFIX: &[u8] = b"gov-index/";
const POISON: &[u8] = b"invalid-gov-fence";

/// Minted only by Store reads; App must match an exact loaded/landed actor.
/// Admission revision also covers content-only commits.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MirrorGovernanceStamp {
    room: RoomId,
    admission_revision: u64,
    room_counter: u64,
    unknown_counter: u64,
}
impl MirrorGovernanceStamp {
    pub fn room(&self) -> RoomId {
        self.room
    }
    pub fn admission_revision(&self) -> u64 {
        self.admission_revision
    }
    pub(super) fn check_in_write(
        &self,
        write: &redb::WriteTransaction,
    ) -> Result<(), MirrorBookkeepingError> {
        let states = write
            .open_table(schema::MIRROR_ROOM_PROGRESS)
            .map_err(StoreError::from)?;
        let revisions = write
            .open_table(schema::ROOM_SCOPED_ADMISSION_REVISION)
            .map_err(StoreError::from)?;
        let revision = revisions
            .get(self.room.as_bytes().as_slice())
            .map_err(StoreError::from)?
            .map(|row| row.value())
            .unwrap_or(0);
        if stamp(&states, self.room, revision)? != *self {
            return Err(MirrorBookkeepingError::SourceChanged);
        }
        Ok(())
    }
}
/// Exact writer before/after stamp, returned only after its transaction commits.
/// App may advance an actor witness only if it equals before() and its own
/// evaluator applied that exact batch. This is not an ACL grant.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MirrorGovernanceCommit {
    before: MirrorGovernanceStamp,
    after: MirrorGovernanceStamp,
}
impl MirrorGovernanceCommit {
    pub fn before(&self) -> MirrorGovernanceStamp {
        self.before
    }
    pub fn after(&self) -> MirrorGovernanceStamp {
        self.after
    }
}
pub(crate) fn commit_witness(
    before: Option<MirrorGovernanceStamp>,
    after: Option<MirrorGovernanceStamp>,
) -> Option<MirrorGovernanceCommit> {
    let (before, after) = (before?, after?);
    (before.room == after.room).then_some(MirrorGovernanceCommit { before, after })
}
pub(crate) fn capture_in_write(
    write: &redb::WriteTransaction,
    room: RoomId,
) -> Result<MirrorGovernanceStamp, MirrorBookkeepingError> {
    let states = write
        .open_table(schema::MIRROR_ROOM_PROGRESS)
        .map_err(StoreError::from)?;
    let revisions = write
        .open_table(schema::ROOM_SCOPED_ADMISSION_REVISION)
        .map_err(StoreError::from)?;
    let revision = revisions
        .get(room.as_bytes().as_slice())
        .map_err(StoreError::from)?
        .map(|row| row.value())
        .unwrap_or(0);
    stamp(&states, room, revision)
}
fn key(room: RoomId) -> Vec<u8> {
    let mut key = PREFIX.to_vec();
    key.extend_from_slice(room.as_bytes());
    key
}
fn room_counter(
    table: &impl ReadableTable<&'static [u8], &'static [u8]>,
    room: RoomId,
) -> Result<u64, MirrorBookkeepingError> {
    if get::<u64>(table, FORMAT)? != Some(1) {
        return Err(MirrorBookkeepingError::SourceChanged);
    }
    get::<u64>(table, &key(room))?.ok_or(MirrorBookkeepingError::SourceChanged)
}
fn stamp(
    table: &impl ReadableTable<&'static [u8], &'static [u8]>,
    room: RoomId,
    revision: u64,
) -> Result<MirrorGovernanceStamp, MirrorBookkeepingError> {
    Ok(MirrorGovernanceStamp {
        room,
        admission_revision: revision,
        room_counter: room_counter(table, room)?,
        unknown_counter: get::<u64>(table, UNKNOWN)?
            .ok_or(MirrorBookkeepingError::SourceChanged)?,
    })
}
pub(super) fn capture_in_read(
    read: &ReadTransaction,
    room: RoomId,
) -> Result<MirrorGovernanceStamp, MirrorBookkeepingError> {
    let states = read
        .open_table(schema::MIRROR_ROOM_PROGRESS)
        .map_err(StoreError::from)?;
    let revisions = read
        .open_table(schema::ROOM_SCOPED_ADMISSION_REVISION)
        .map_err(StoreError::from)?;
    let revision = revisions
        .get(room.as_bytes().as_slice())
        .map_err(StoreError::from)?
        .map(|row| row.value())
        .unwrap_or(0);
    stamp(&states, room, revision)
}
fn bump(
    table: &mut redb::Table<'_, &'static [u8], &'static [u8]>,
    key: &[u8],
) -> Result<(), StoreError> {
    let next = get::<u64>(table, key)
        .ok()
        .flatten()
        .and_then(|value| value.checked_add(1));
    let bytes = match next {
        Some(next) => encode(key, &next)
            .map_err(|_| StoreError::Corrupt("governance fence encoding failed"))?,
        None => POISON.to_vec(),
    };
    table.insert(key, bytes.as_slice())?;
    Ok(())
}

/// Bounded schema113 initialization. Old112 had no governance witness.
/// Present bytes, valid or corrupt, are never reset; corrupt metadata disables
/// Mirror proof only. No epoch, interest, owner or legacy room row is scanned.
pub(crate) fn initialize_in_write(write: &redb::WriteTransaction) -> Result<(), StoreError> {
    let mut table = write.open_table(schema::MIRROR_ROOM_PROGRESS)?;
    for (key, value) in [(FORMAT, 1u64), (UNKNOWN, 0u64)] {
        if table.get(key)?.is_none() {
            let bytes = encode(key, &value)
                .map_err(|_| StoreError::Corrupt("governance fence initialization failed"))?;
            table.insert(key, bytes.as_slice())?;
        }
    }
    Ok(())
}

pub(super) fn bootstrap_in_table(
    table: &mut redb::Table<'_, &'static [u8], &'static [u8]>,
    room: RoomId,
) -> Result<bool, MirrorBookkeepingError> {
    if get::<u64>(table, FORMAT)? != Some(1) {
        return Err(MirrorBookkeepingError::SourceChanged);
    }
    let key = key(room);
    let missing = get::<u64>(table, &key)?.is_none();
    if missing {
        bump(table, UNKNOWN)?;
        let zero = encode(&key, &0u64)?;
        table
            .insert(key.as_slice(), zero.as_slice())
            .map_err(StoreError::from)?;
    }
    Ok(missing)
}

pub(crate) fn note_governance_index_write_in_write(
    write: &redb::WriteTransaction,
    delta: &crate::RoomScopedIndexDelta,
) -> Result<(), StoreError> {
    use crate::RoomScopedIndexTable as T;
    let affects = delta.writes().any(|(table, _, _)| {
        matches!(
            table,
            T::GovRecords
                | T::GovPositions
                | T::GovSubjects
                | T::GovDependents
                | T::GovFrontiers
                | T::GovChains
                | T::GovCheckpoints
                | T::GovMemberCounts
                | T::GovAttestations
                | T::GovStubs
        )
    });
    if !affects {
        return Ok(());
    }
    let mut table = write.open_table(schema::MIRROR_ROOM_PROGRESS)?;
    let key = delta
        .room_context()
        .filter(|room| room_counter(&table, *room).is_ok())
        .map(key)
        .unwrap_or_else(|| UNKNOWN.to_vec());
    bump(&mut table, &key)
}

impl Store {
    pub fn mirror_governance_stamp(
        &self,
        room: RoomId,
    ) -> Result<MirrorGovernanceStamp, MirrorBookkeepingError> {
        let read = self.database().begin_read().map_err(StoreError::from)?;
        capture_in_read(&read, room)
    }

    /// Store-only exact progress/revision CAS; a future App wrapper must hold
    /// the matching room owner. Calling this does not mint an actor or ACL proof.
    pub fn bootstrap_mirror_governance_fence(
        &self,
        room: RoomId,
        expected: &MirrorRoomProgress,
        expected_revision: u64,
    ) -> Result<(), MirrorBookkeepingError> {
        let mut write = self.database().begin_write().map_err(StoreError::from)?;
        durable(&mut write)?;
        {
            let revisions = write
                .open_table(schema::ROOM_SCOPED_ADMISSION_REVISION)
                .map_err(StoreError::from)?;
            let actual = revisions
                .get(room.as_bytes().as_slice())
                .map_err(StoreError::from)?
                .map(|row| row.value())
                .unwrap_or(0);
            if actual != expected_revision {
                return Err(MirrorBookkeepingError::Conflict);
            }
            drop(revisions);
            let mut states = write
                .open_table(schema::MIRROR_ROOM_PROGRESS)
                .map_err(StoreError::from)?;
            if expected.epoch == 0 || state(&states, room)? != *expected {
                return Err(MirrorBookkeepingError::Conflict);
            }
            bootstrap_in_table(&mut states, room)?;
        }
        write.commit().map_err(StoreError::from)?;
        Ok(())
    }
}

#[cfg(test)]
mod tests;
