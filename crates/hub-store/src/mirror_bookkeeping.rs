//! M2 durable LOCAL bookkeeping, not membership or attachment authority.
//!
//! No producer is wired here. App must validate the current readable referencing
//! message and immutable origin before recording interest. Every setting change,
//! restart, or source invalidation starts a new epoch BEFORE relying on this
//! registry; workers use exact epoch/progress/interest CAS. Finish is a caller's
//! local reconciliation assertion, not proof of full history or a network grant.
//! New interests may not be written after finish. Off/cancel preserves old
//! interests until bounded cleanup; incomplete enabled rooms block downgrades.
//!
//! Downgrade checks and the physical-owner CAS share ONE transaction. No stale
//! "last interest" capability escapes. Existing physical-ledger work belongs on
//! a blocking background path, never a room admission or preference hot path.
use crate::{
    PhysicalBlobKey, PhysicalBlobStoreError, ScopedAttachmentReferenceCursor, Store, StoreError,
    schema,
};
use hub_core::ids::{ContentId, RoomId};
use redb::{ReadableDatabase, ReadableTable, ReadableTableMetadata};
use serde::{Deserialize, Serialize};
const MAX_ROW_BYTES: usize = 256;
const CONTROL: &[u8] = b"pending";
pub(crate) const INTEREST_PROVENANCE_FORMAT: &[u8] = b"interest-provenance-format";
const PAGE: usize = 64;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct MirrorRoomProgress {
    pub epoch: u64,
    pub enabled: bool,
    pub complete: bool,
    pub cursor: Option<ScopedAttachmentReferenceCursor>,
}
impl MirrorRoomProgress {
    fn pending(&self) -> bool {
        self.enabled && !self.complete
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct MirrorContentBinding {
    pub content_id: ContentId,
    pub blob: PhysicalBlobKey,
    pub exact_bytes: u64,
}
/// Exact observed local row identity for subsequent interest CAS. Not authority.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MirrorInterestObservation {
    pub epoch: u64,
    pub binding: MirrorContentBinding,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MirrorInterestPage {
    pub interests: Vec<MirrorInterestObservation>,
    pub after: Option<ContentId>,
    pub has_more: bool,
}
#[derive(Debug, thiserror::Error)]
pub enum MirrorBookkeepingError {
    #[error(transparent)]
    Store(#[from] StoreError),
    #[error(transparent)]
    Physical(#[from] PhysicalBlobStoreError),
    #[error("mirror bookkeeping row is corrupt")]
    Corrupt,
    #[error("mirror custody source changed")]
    SourceChanged,
    #[error("mirror custody evidence exceeds the existing authority-evidence bound")]
    EvidenceLimit,
    #[error("mirror bookkeeping epoch or expected value changed")]
    Conflict,
    #[error("mirror bookkeeping epoch is exhausted")]
    Exhausted,
    #[error("mirror reconciliation is disabled or already finished")]
    Closed,
    #[error("mirror interest remains or another enabled room is unreconciled")]
    Retained,
}

#[derive(Serialize, Deserialize)]
struct StateRow {
    version: u16,
    epoch: u64,
    enabled: bool,
    complete: bool,
    cursor: Option<([u8; 32], [u8; 32], [u8; 32])>,
}
/// Explicit LOCAL V2 codec; V1 tuple remains byte-identical and readable.
/// Worst case: version1+epoch10+binding74+provenance128+checksum32=245 <=256.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct MirrorInterestProvenance {
    pub account_id: hub_core::ids::AccountId,
    pub channel_id: hub_core::ids::RoomChannelId,
    pub create_operation_id: hub_core::ids::RoomOperationId,
    pub origin_operation_id: hub_core::ids::RoomOperationId,
}
#[derive(Clone, Debug, PartialEq, Eq)]
struct InterestRow {
    version: u16,
    epoch: u64,
    binding: MirrorContentBinding,
    provenance: Option<MirrorInterestProvenance>,
}
impl Serialize for InterestRow {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        use serde::ser::SerializeTuple;
        let mut tuple = serializer.serialize_tuple(if self.version == 1 { 3 } else { 4 })?;
        tuple.serialize_element(&self.version)?;
        tuple.serialize_element(&self.epoch)?;
        tuple.serialize_element(&self.binding)?;
        if self.version == 2 {
            let provenance = self
                .provenance
                .as_ref()
                .ok_or_else(|| serde::ser::Error::custom("missing local provenance"))?;
            tuple.serialize_element(provenance)?;
        }
        tuple.end()
    }
}
impl<'de> Deserialize<'de> for InterestRow {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct Visitor;
        impl<'de> serde::de::Visitor<'de> for Visitor {
            type Value = InterestRow;
            fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str("local Mirror interest V1/V2")
            }
            fn visit_seq<A: serde::de::SeqAccess<'de>>(
                self,
                mut seq: A,
            ) -> Result<Self::Value, A::Error> {
                let version: u16 = seq
                    .next_element()?
                    .ok_or_else(|| serde::de::Error::custom("missing version"))?;
                if version != 1 && version != 2 {
                    return Err(serde::de::Error::custom("unsupported local interest"));
                }
                let epoch = seq
                    .next_element()?
                    .ok_or_else(|| serde::de::Error::custom("missing epoch"))?;
                let binding = seq
                    .next_element()?
                    .ok_or_else(|| serde::de::Error::custom("missing binding"))?;
                let provenance = if version == 2 {
                    Some(
                        seq.next_element()?
                            .ok_or_else(|| serde::de::Error::custom("missing provenance"))?,
                    )
                } else {
                    None
                };
                Ok(InterestRow {
                    version,
                    epoch,
                    binding,
                    provenance,
                })
            }
        }
        deserializer.deserialize_tuple(4, Visitor)
    }
}

impl InterestRow {
    fn observation(&self) -> MirrorInterestObservation {
        MirrorInterestObservation {
            epoch: self.epoch,
            binding: self.binding,
        }
    }
}

impl Store {
    pub fn mirror_room_progress(
        &self,
        room: RoomId,
    ) -> Result<MirrorRoomProgress, MirrorBookkeepingError> {
        let read = self.database().begin_read().map_err(StoreError::from)?;
        let states = read
            .open_table(schema::MIRROR_ROOM_PROGRESS)
            .map_err(StoreError::from)?;
        state(&states, room)
    }

    /// Invalidates all old workers, including during restart/cancellation.
    /// No interest or physical owner is erased by enabling OR disabling.
    pub fn begin_mirror_epoch(
        &self,
        room: RoomId,
        expected_epoch: u64,
        enabled: bool,
    ) -> Result<MirrorRoomProgress, MirrorBookkeepingError> {
        let mut write = self.database().begin_write().map_err(StoreError::from)?;
        durable(&mut write)?;
        let next = {
            let mut states = write
                .open_table(schema::MIRROR_ROOM_PROGRESS)
                .map_err(StoreError::from)?;
            let old = state(&states, room)?;
            if old.epoch != expected_epoch {
                return Err(MirrorBookkeepingError::Conflict);
            }
            let next = MirrorRoomProgress {
                epoch: old
                    .epoch
                    .checked_add(1)
                    .ok_or(MirrorBookkeepingError::Exhausted)?,
                enabled,
                complete: false,
                cursor: None,
            };
            if old.epoch == 0 {
                custody_guard::bootstrap_room_fence(&mut states, room)?;
                governance_fence::bootstrap_in_table(&mut states, room)?;
            }
            pending_transition(&mut states, old.pending(), next.pending())?;
            put_state(&mut states, room, &next)?;
            next
        };
        write.commit().map_err(StoreError::from)?;
        Ok(next)
    }

    /// Progress advances in topic/key byte order; the worker scans topics sorted.
    /// Recording an end cursor alone does not make the room complete.
    pub fn advance_mirror_progress(
        &self,
        room: RoomId,
        epoch: u64,
        expected: Option<ScopedAttachmentReferenceCursor>,
        next: ScopedAttachmentReferenceCursor,
    ) -> Result<(), MirrorBookkeepingError> {
        self.change_mirror_progress(room, epoch, expected, Some(next), false)
    }

    pub fn finish_mirror_reconcile(
        &self,
        room: RoomId,
        epoch: u64,
        expected: Option<ScopedAttachmentReferenceCursor>,
    ) -> Result<(), MirrorBookkeepingError> {
        self.change_mirror_progress(room, epoch, expected, expected, true)
    }

    fn change_mirror_progress(
        &self,
        room: RoomId,
        epoch: u64,
        expected: Option<ScopedAttachmentReferenceCursor>,
        next: Option<ScopedAttachmentReferenceCursor>,
        finish: bool,
    ) -> Result<(), MirrorBookkeepingError> {
        let mut write = self.database().begin_write().map_err(StoreError::from)?;
        durable(&mut write)?;
        self.change_mirror_progress_in_write(&write, room, epoch, expected, next, finish)?;
        write.commit().map_err(StoreError::from)?;
        Ok(())
    }

    fn finish_mirror_reconcile_in_write(
        &self,
        write: &redb::WriteTransaction,
        room: RoomId,
        epoch: u64,
        expected: Option<ScopedAttachmentReferenceCursor>,
    ) -> Result<(), MirrorBookkeepingError> {
        self.change_mirror_progress_in_write(write, room, epoch, expected, expected, true)
    }

    fn change_mirror_progress_in_write(
        &self,
        write: &redb::WriteTransaction,
        room: RoomId,
        epoch: u64,
        expected: Option<ScopedAttachmentReferenceCursor>,
        next: Option<ScopedAttachmentReferenceCursor>,
        finish: bool,
    ) -> Result<(), MirrorBookkeepingError> {
        {
            let mut states = write
                .open_table(schema::MIRROR_ROOM_PROGRESS)
                .map_err(StoreError::from)?;
            let mut row = require_epoch(&states, room, epoch)?;
            if !row.enabled || row.complete {
                return Err(MirrorBookkeepingError::Closed);
            }
            if row.cursor != expected
                || !finish
                    && expected
                        .is_some_and(|old| next.is_none_or(|new| new.encode() <= old.encode()))
            {
                return Err(MirrorBookkeepingError::Conflict);
            }
            let was_pending = row.pending();
            row.cursor = next;
            row.complete = finish;
            pending_transition(&mut states, was_pending, row.pending())?;
            put_state(&mut states, room, &row)?;
        }
        Ok(())
    }

    /// Exact room-interest CAS. Bindings are local metadata, NEVER permission.
    /// Same ContentId may have many room interests but one immutable hash/size.
    pub fn put_mirror_interest(
        &self,
        room: RoomId,
        epoch: u64,
        expected: Option<MirrorInterestObservation>,
        binding: MirrorContentBinding,
    ) -> Result<(), MirrorBookkeepingError> {
        let mut write = self.database().begin_write().map_err(StoreError::from)?;
        durable(&mut write)?;
        self.put_mirror_interest_in_write(&write, room, epoch, expected, binding)?;
        write.commit().map_err(StoreError::from)?;
        Ok(())
    }

    fn put_mirror_interest_in_write(
        &self,
        write: &redb::WriteTransaction,
        room: RoomId,
        epoch: u64,
        expected: Option<MirrorInterestObservation>,
        binding: MirrorContentBinding,
    ) -> Result<(), MirrorBookkeepingError> {
        self.put_mirror_interest_with_provenance_in_write(
            write, room, epoch, expected, binding, None,
        )
    }
    fn put_mirror_interest_with_provenance_in_write(
        &self,
        write: &redb::WriteTransaction,
        room: RoomId,
        epoch: u64,
        expected: Option<MirrorInterestObservation>,
        binding: MirrorContentBinding,
        provenance: Option<MirrorInterestProvenance>,
    ) -> Result<(), MirrorBookkeepingError> {
        if provenance.is_some() {
            let state = write
                .open_table(schema::MIRROR_ROOM_PROGRESS)
                .map_err(StoreError::from)?;
            if get::<u64>(&state, INTEREST_PROVENANCE_FORMAT)? != Some(2) {
                return Err(MirrorBookkeepingError::Corrupt);
            }
        }
        if binding.exact_bytes == 0 {
            return Err(MirrorBookkeepingError::Conflict);
        }
        {
            let states = write
                .open_table(schema::MIRROR_ROOM_PROGRESS)
                .map_err(StoreError::from)?;
            let current = require_epoch(&states, room, epoch)?;
            if !current.enabled || current.complete {
                return Err(MirrorBookkeepingError::Closed);
            }
            let mut rooms = write
                .open_table(schema::MIRROR_ROOM_INTERESTS)
                .map_err(StoreError::from)?;
            let mut contents = write
                .open_table(schema::MIRROR_CONTENT_INTERESTS)
                .map_err(StoreError::from)?;
            let key = pair(room.as_bytes(), binding.content_id.as_bytes());
            let reverse = pair(binding.content_id.as_bytes(), room.as_bytes());
            let old: Option<InterestRow> = get(&rooms, &key)?;
            if old.as_ref().map(InterestRow::observation) != expected {
                return Err(MirrorBookkeepingError::Conflict);
            }
            if let Some(old) = &old {
                validate_interest(old)?;
                let opposite: Option<InterestRow> = get(&contents, &reverse)?;
                if opposite.as_ref() != Some(old) {
                    return Err(MirrorBookkeepingError::Corrupt);
                }
            } else if contents
                .get(reverse.as_slice())
                .map_err(StoreError::from)?
                .is_some()
            {
                return Err(MirrorBookkeepingError::Corrupt);
            }
            let (start, end) = bounds(binding.content_id.as_bytes());
            if let Some(entry) = contents
                .range(start.as_slice()..=end.as_slice())
                .map_err(StoreError::from)?
                .next()
            {
                let (other_key, other_value) = entry.map_err(StoreError::from)?;
                let other: InterestRow = decode(other_key.value(), other_value.value())?;
                validate_interest(&other)?;
                if other.binding != binding {
                    return Err(MirrorBookkeepingError::Conflict);
                }
            }
            let provenance =
                provenance.or_else(|| old.as_ref().and_then(|row| row.provenance.clone()));
            let row = InterestRow {
                version: if provenance.is_some() { 2 } else { 1 },
                epoch,
                binding,
                provenance,
            };
            rooms
                .insert(key.as_slice(), encode(&key, &row)?.as_slice())
                .map_err(StoreError::from)?;
            contents
                .insert(reverse.as_slice(), encode(&reverse, &row)?.as_slice())
                .map_err(StoreError::from)?;
        }
        Ok(())
    }

    /// Removal never grants a later downgrade: try_downgrade rechecks separately
    /// in the same transaction as the physical transition.
    pub fn remove_mirror_interest(
        &self,
        room: RoomId,
        epoch: u64,
        expected: MirrorInterestObservation,
    ) -> Result<(), MirrorBookkeepingError> {
        let mut write = self.database().begin_write().map_err(StoreError::from)?;
        durable(&mut write)?;
        {
            let states = write
                .open_table(schema::MIRROR_ROOM_PROGRESS)
                .map_err(StoreError::from)?;
            let current = require_epoch(&states, room, epoch)?;
            if current.complete {
                return Err(MirrorBookkeepingError::Closed);
            }
            let mut rooms = write
                .open_table(schema::MIRROR_ROOM_INTERESTS)
                .map_err(StoreError::from)?;
            let mut contents = write
                .open_table(schema::MIRROR_CONTENT_INTERESTS)
                .map_err(StoreError::from)?;
            let key = pair(room.as_bytes(), expected.binding.content_id.as_bytes());
            let reverse = pair(expected.binding.content_id.as_bytes(), room.as_bytes());
            let old: InterestRow = get(&rooms, &key)?.ok_or(MirrorBookkeepingError::Conflict)?;
            validate_interest(&old)?;
            let opposite: InterestRow =
                get(&contents, &reverse)?.ok_or(MirrorBookkeepingError::Corrupt)?;
            if old != opposite {
                return Err(MirrorBookkeepingError::Corrupt);
            }
            if old.observation() != expected {
                return Err(MirrorBookkeepingError::Conflict);
            }
            if current.enabled && old.version == 2 {
                // The legacy observation omits V2 provenance. Enabled retirement
                // requires the sealed FULL row input, never a partial old token.
                return Err(MirrorBookkeepingError::Retained);
            }
            rooms.remove(key.as_slice()).map_err(StoreError::from)?;
            contents
                .remove(reverse.as_slice())
                .map_err(StoreError::from)?;
        }
        write.commit().map_err(StoreError::from)?;
        Ok(())
    }

    /// Blocking background-only operation; existing physical ledger may scan
    /// custody. Never invoke from setting/admission hot paths.
    pub fn try_downgrade_uninterested_mirror(
        &self,
        binding: MirrorContentBinding,
        physical_revision: u64,
        now_ms: u64,
    ) -> Result<(), MirrorBookkeepingError> {
        let mut write = self.database().begin_write().map_err(StoreError::from)?;
        durable(&mut write)?;
        {
            let states = write
                .open_table(schema::MIRROR_ROOM_PROGRESS)
                .map_err(StoreError::from)?;
            if pending(&states)? != 0 {
                return Err(MirrorBookkeepingError::Retained);
            }
            let contents = write
                .open_table(schema::MIRROR_CONTENT_INTERESTS)
                .map_err(StoreError::from)?;
            let (start, end) = bounds(binding.content_id.as_bytes());
            if contents
                .range(start.as_slice()..=end.as_slice())
                .map_err(StoreError::from)?
                .next()
                .is_some()
            {
                return Err(MirrorBookkeepingError::Retained);
            }
        }
        crate::physical_blobs::transaction::swap_scoped_attachment_mirror_in_write(
            &write,
            binding.blob,
            binding.exact_bytes,
            binding.content_id,
            physical_revision,
            false,
            now_ms,
            self.content_lease_now_ms(),
        )?;
        // The ordinary background budget collector now decides when to evict.
        // Avoid introducing a global budget scan in this one-content transition.
        write.commit().map_err(StoreError::from)?;
        Ok(())
    }

    /// Bounded cleanup/restart enumeration, never reads message history.
    pub fn mirror_interest_page(
        &self,
        room: RoomId,
        after: Option<ContentId>,
        limit: usize,
    ) -> Result<MirrorInterestPage, MirrorBookkeepingError> {
        let limit = limit.clamp(1, PAGE);
        let (mut start, end) = bounds(room.as_bytes());
        if let Some(after) = after {
            start = pair(room.as_bytes(), after.as_bytes());
            if !increment(&mut start[32..]) {
                return Ok(MirrorInterestPage {
                    interests: Vec::new(),
                    after: Some(after),
                    has_more: false,
                });
            }
        }
        let read = self.database().begin_read().map_err(StoreError::from)?;
        let rows = read
            .open_table(schema::MIRROR_ROOM_INTERESTS)
            .map_err(StoreError::from)?;
        let mut interests = Vec::new();
        let mut position = after;
        let mut has_more = false;
        for entry in rows
            .range(start.as_slice()..=end.as_slice())
            .map_err(StoreError::from)?
            .take(limit + 1)
        {
            let (key, value) = entry.map_err(StoreError::from)?;
            if interests.len() == limit {
                has_more = true;
                break;
            }
            let row: InterestRow = decode(key.value(), value.value())?;
            validate_interest(&row)?;
            if key.value().len() != 64 || &key.value()[32..] != row.binding.content_id.as_bytes() {
                return Err(MirrorBookkeepingError::Corrupt);
            }
            position = Some(row.binding.content_id);
            interests.push(row.observation());
        }
        Ok(MirrorInterestPage {
            interests,
            after: position,
            has_more,
        })
    }
}

/// Called only for a fresh store or schema108's empty-table migration.
/// Missing control on an existing database is corruption, never reset to zero.
pub(crate) fn initialize_in_write(write: &redb::WriteTransaction) -> Result<(), StoreError> {
    let mut states = write.open_table(schema::MIRROR_ROOM_PROGRESS)?;
    if states.len()? != 0 {
        return Err(StoreError::Corrupt(
            "mirror initialization requires an empty table",
        ));
    }
    let zero = encode(CONTROL, &0u64)
        .map_err(|_| StoreError::Corrupt("mirror control encoding failed"))?;
    states.insert(CONTROL, zero.as_slice())?;
    drop(states);
    custody_guard::initialize_fence_upgrade_in_write(write)?;
    custody_guard::initialize_room_fence_format_in_write(write)?;
    governance_fence::initialize_in_write(write)?;
    Ok(())
}
fn validate_interest(row: &InterestRow) -> Result<(), MirrorBookkeepingError> {
    if !matches!(row.version, 1 | 2)
        || row.epoch == 0
        || row.binding.exact_bytes == 0
        || (row.version == 1) != row.provenance.is_none()
    {
        return Err(MirrorBookkeepingError::Corrupt);
    }
    Ok(())
}
fn require_epoch(
    table: &impl ReadableTable<&'static [u8], &'static [u8]>,
    room: RoomId,
    epoch: u64,
) -> Result<MirrorRoomProgress, MirrorBookkeepingError> {
    let row = state(table, room)?;
    if row.epoch != epoch || epoch == 0 {
        return Err(MirrorBookkeepingError::Conflict);
    }
    Ok(row)
}
fn state(
    table: &impl ReadableTable<&'static [u8], &'static [u8]>,
    room: RoomId,
) -> Result<MirrorRoomProgress, MirrorBookkeepingError> {
    let row: Option<StateRow> = get(table, room.as_bytes())?;
    let Some(row) = row else {
        return Ok(MirrorRoomProgress::default());
    };
    if row.version != 1 || row.epoch == 0 || !row.enabled && (row.complete || row.cursor.is_some())
    {
        return Err(MirrorBookkeepingError::Corrupt);
    }
    let cursor = row
        .cursor
        .map(|(topic, origin, create)| {
            let mut raw = [0; 98];
            raw[..2].copy_from_slice(&1u16.to_be_bytes());
            raw[2..34].copy_from_slice(&topic);
            raw[34..66].copy_from_slice(&origin);
            raw[66..].copy_from_slice(&create);
            ScopedAttachmentReferenceCursor::decode(&raw)
                .map_err(|_| MirrorBookkeepingError::Corrupt)
        })
        .transpose()?;
    Ok(MirrorRoomProgress {
        epoch: row.epoch,
        enabled: row.enabled,
        complete: row.complete,
        cursor,
    })
}
fn put_state(
    table: &mut redb::Table<'_, &'static [u8], &'static [u8]>,
    room: RoomId,
    row: &MirrorRoomProgress,
) -> Result<(), MirrorBookkeepingError> {
    let body = StateRow {
        version: 1,
        epoch: row.epoch,
        enabled: row.enabled,
        complete: row.complete,
        cursor: row.cursor.map(|cursor| {
            let raw = cursor.encode();
            let (mut topic, mut origin, mut create) = ([0; 32], [0; 32], [0; 32]);
            topic.copy_from_slice(&raw[2..34]);
            origin.copy_from_slice(&raw[34..66]);
            create.copy_from_slice(&raw[66..]);
            (topic, origin, create)
        }),
    };
    table
        .insert(
            room.as_bytes().as_slice(),
            encode(room.as_bytes(), &body)?.as_slice(),
        )
        .map_err(StoreError::from)?;
    Ok(())
}
fn pending(
    table: &impl ReadableTable<&'static [u8], &'static [u8]>,
) -> Result<u64, MirrorBookkeepingError> {
    get::<u64>(table, CONTROL)?.ok_or(MirrorBookkeepingError::Corrupt)
}
fn pending_transition(
    table: &mut redb::Table<'_, &'static [u8], &'static [u8]>,
    old: bool,
    next: bool,
) -> Result<(), MirrorBookkeepingError> {
    if old == next {
        return Ok(());
    }
    let count = pending(table)?;
    let count = if next {
        count.checked_add(1)
    } else {
        count.checked_sub(1)
    }
    .ok_or(MirrorBookkeepingError::Corrupt)?;
    table
        .insert(CONTROL, encode(CONTROL, &count)?.as_slice())
        .map_err(StoreError::from)?;
    Ok(())
}
fn pair(a: &[u8; 32], b: &[u8; 32]) -> [u8; 64] {
    let mut key = [0; 64];
    key[..32].copy_from_slice(a);
    key[32..].copy_from_slice(b);
    key
}
fn bounds(prefix: &[u8; 32]) -> ([u8; 64], [u8; 64]) {
    (pair(prefix, &[0; 32]), pair(prefix, &[u8::MAX; 32]))
}
fn increment(bytes: &mut [u8]) -> bool {
    for byte in bytes.iter_mut().rev() {
        if *byte != u8::MAX {
            *byte += 1;
            return true;
        }
        *byte = 0;
    }
    false
}

pub(crate) fn initialize_interest_provenance_in_write(
    write: &redb::WriteTransaction,
) -> Result<(), crate::StoreError> {
    let mut table = write.open_table(schema::MIRROR_ROOM_PROGRESS)?;
    // Marker116: bounded absent-only initialization. Unknown/malformed existing
    // bytes remain sticky Mirror-only unavailable; ordinary Store open succeeds.
    if table.get(INTEREST_PROVENANCE_FORMAT)?.is_none() {
        let bytes = encode(INTEREST_PROVENANCE_FORMAT, &2u64)
            .map_err(|_| crate::StoreError::Corrupt("Mirror format encoding"))?;
        table.insert(INTEREST_PROVENANCE_FORMAT, bytes.as_slice())?;
    }
    Ok(())
}

fn get<T: serde::de::DeserializeOwned + Serialize>(
    table: &impl ReadableTable<&'static [u8], &'static [u8]>,
    key: &[u8],
) -> Result<Option<T>, MirrorBookkeepingError> {
    table
        .get(key)
        .map_err(StoreError::from)?
        .map(|row| decode(key, row.value()))
        .transpose()
}
fn encode<T: Serialize>(key: &[u8], value: &T) -> Result<Vec<u8>, MirrorBookkeepingError> {
    let mut bytes = postcard::to_allocvec(value).map_err(|_| MirrorBookkeepingError::Corrupt)?;
    if bytes.len() + 32 > MAX_ROW_BYTES {
        return Err(MirrorBookkeepingError::Corrupt);
    }
    let mut hash = blake3::Hasher::new_derive_key("hub.mirror-bookkeeping-row.v1");
    hash.update(key);
    hash.update(&bytes);
    bytes.extend_from_slice(hash.finalize().as_bytes());
    Ok(bytes)
}
fn decode<T: serde::de::DeserializeOwned + Serialize>(
    key: &[u8],
    bytes: &[u8],
) -> Result<T, MirrorBookkeepingError> {
    if !(33..=MAX_ROW_BYTES).contains(&bytes.len()) {
        return Err(MirrorBookkeepingError::Corrupt);
    }
    let (body, digest) = bytes.split_at(bytes.len() - 32);
    let mut hash = blake3::Hasher::new_derive_key("hub.mirror-bookkeeping-row.v1");
    hash.update(key);
    hash.update(body);
    if hash.finalize().as_bytes().as_slice() != digest {
        return Err(MirrorBookkeepingError::Corrupt);
    }
    let row = postcard::from_bytes::<T>(body).map_err(|_| MirrorBookkeepingError::Corrupt)?;
    if postcard::to_allocvec(&row).map_err(|_| MirrorBookkeepingError::Corrupt)? != body {
        return Err(MirrorBookkeepingError::Corrupt);
    }
    Ok(row)
}
fn durable(write: &mut redb::WriteTransaction) -> Result<(), MirrorBookkeepingError> {
    write
        .set_durability(redb::Durability::Immediate)
        .map_err(StoreError::from)?;
    write.set_two_phase_commit(true);
    write.set_quick_repair(true);
    Ok(())
}
mod cached_worker;
pub(crate) mod custody_guard;
pub(crate) mod governance_fence;
pub(crate) mod grant_page;
pub use cached_worker::{MirrorInterestReproofInput, MirrorProgressCursor, MirrorProgressPage};
pub use custody_guard::{MirrorCustodySourceSnapshot, MirrorSourceTarget};
pub use governance_fence::{MirrorGovernanceCommit, MirrorGovernanceStamp};
pub use grant_page::{MirrorKeyGrantCursor, MirrorKeyGrantPage, MirrorKeyGrantRow};

#[cfg(test)]
mod tests;
