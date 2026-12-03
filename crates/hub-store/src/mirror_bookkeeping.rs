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
/// bound: object -- the size of one item; nothing accumulates.
const MAX_ROW_BYTES: usize = 256;
const CONTROL: &[u8] = b"pending";
/// Prefix of a room's held-bytes counter: the sum of its interests' exact bytes, kept by every
/// interest writer, so a status read never walks the interests.
const HELD_BYTES_PREFIX: &[u8] = b"room-bytes/";
/// Prefix of a room's proof row: the epoch whose cursor and completion the custody stamp
/// beside it proves, so the next epoch begun under that same stamp resumes there.
const PROOF_PREFIX: &[u8] = b"room-proof/";
/// The local interest row's format.
const INTEREST_ROW_VERSION: u16 = 1;
const PAGE: usize = 64;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct MirrorRoomProgress {
    pub epoch: u64,
    pub enabled: bool,
    pub complete: bool,
    pub cursor: Option<ScopedAttachmentReferenceCursor>,
    /// Security claim M10: references added at or before `cursor` since its prefix was
    /// proven, which a resumed pass judges before it walks on from `cursor`. Set only by
    /// [`Store::resume_mirror_epoch`]; never stored.
    pub rejudge: Vec<ScopedAttachmentReferenceCursor>,
}
impl MirrorRoomProgress {
    fn pending(&self) -> bool {
        self.enabled && !self.complete
    }
    /// Whether the stored row reads as `expected`: `rejudge` is never stored, so a resumed
    /// epoch with references to judge again still matches its own row.
    fn stored_as(&self, expected: &Self) -> bool {
        self.epoch == expected.epoch
            && self.enabled == expected.enabled
            && self.complete == expected.complete
            && self.cursor == expected.cursor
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

store_error_from_redb!(MirrorBookkeepingError);

#[derive(Serialize, Deserialize)]
struct StateRow {
    version: u16,
    epoch: u64,
    enabled: bool,
    complete: bool,
    cursor: Option<([u8; 32], [u8; 32], [u8; 32])>,
}
/// Local metadata only: how far an epoch's progress was proven, and under which custody stamp.
/// Advances past a gap leave it as it was, so it keeps the proven prefix.
#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
struct ProofRow {
    epoch: u64,
    stamp: custody_guard::CustodyStamp,
    cursor: Option<CursorParts>,
    complete: bool,
}
/// The reference an interest row was promoted from: local metadata, never authority.
/// Worst case row: version1+epoch10+binding74+provenance128+checksum32=245 <=256.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct MirrorInterestProvenance {
    pub account_id: hub_core::ids::AccountId,
    pub channel_id: hub_core::ids::RoomChannelId,
    pub create_operation_id: hub_core::ids::RoomOperationId,
    pub origin_operation_id: hub_core::ids::RoomOperationId,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct InterestRow {
    version: u16,
    epoch: u64,
    binding: MirrorContentBinding,
    provenance: MirrorInterestProvenance,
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
        let read = self.database().begin_read()?;
        let states = read.open_table(schema::MIRROR_ROOM_PROGRESS)?;
        state(&states, room)
    }

    /// Invalidates all old workers, including during restart/cancellation.
    /// No interest or physical owner is erased by enabling OR disabling.
    /// The new epoch begins from the start; any proven progress is dropped.
    pub fn begin_mirror_epoch(
        &self,
        room: RoomId,
        expected_epoch: u64,
        enabled: bool,
    ) -> Result<MirrorRoomProgress, MirrorBookkeepingError> {
        let write = crate::durable_write(&self.database())?;
        let next = begin_epoch_in_write(&write, room, expected_epoch, enabled, None)?;
        write.commit()?;
        Ok(next)
    }

    /// [`Self::begin_mirror_epoch`] for an enabled room that keeps proven progress. The old
    /// epoch's proven prefix (the cursor and completion of its last proven advance or finish,
    /// before any gap) carries into the new epoch only when `source` is current in this writer
    /// and its custody stamp is the one that prefix was proven under. Anything else (a stale
    /// `source`, a changed stamp, nothing proven, a disabled old epoch) begins from the start,
    /// as `begin_mirror_epoch` does.
    pub fn resume_mirror_epoch(
        &self,
        room: RoomId,
        expected_epoch: u64,
        source: &MirrorCustodySourceSnapshot,
    ) -> Result<MirrorRoomProgress, MirrorBookkeepingError> {
        let write = crate::durable_write(&self.database())?;
        let current = source.target().room_id == room && source.check_in_write(&write).is_ok();
        let stamp = current.then(|| source.custody_stamp());
        let next = begin_epoch_in_write(&write, room, expected_epoch, true, stamp)?;
        write.commit()?;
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
        let write = crate::durable_write(&self.database())?;
        self.change_mirror_progress_in_write(&write, room, epoch, expected, next, finish, None)?;
        write.commit()?;
        Ok(())
    }

    fn finish_mirror_reconcile_in_write(
        &self,
        write: &redb::WriteTransaction,
        room: RoomId,
        epoch: u64,
        expected: Option<ScopedAttachmentReferenceCursor>,
        proof: Option<custody_guard::CustodyStamp>,
    ) -> Result<(), MirrorBookkeepingError> {
        self.change_mirror_progress_in_write(write, room, epoch, expected, expected, true, proof)
    }

    /// Moves the cursor (and completion) of the current epoch. `proof` is the custody stamp
    /// the new position is proven under, kept with it for [`Self::resume_mirror_epoch`]; `None`
    /// leaves the proof row as it is, so the prefix proven before a gap still resumes.
    #[allow(clippy::too_many_arguments)]
    fn change_mirror_progress_in_write(
        &self,
        write: &redb::WriteTransaction,
        room: RoomId,
        epoch: u64,
        expected: Option<ScopedAttachmentReferenceCursor>,
        next: Option<ScopedAttachmentReferenceCursor>,
        finish: bool,
        proof: Option<custody_guard::CustodyStamp>,
    ) -> Result<(), MirrorBookkeepingError> {
        {
            let mut states = write.open_table(schema::MIRROR_ROOM_PROGRESS)?;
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
            if let Some(stamp) = proof {
                let row = ProofRow {
                    epoch,
                    stamp,
                    cursor: next.map(cursor_parts),
                    complete: finish,
                };
                put_proof(&mut states, room, Some(row))?;
            }
        }
        Ok(())
    }

    /// Exact room-interest CAS. Bindings are local metadata, NEVER permission.
    /// Same ContentId may have many room interests but one immutable hash/size.
    fn put_mirror_interest_with_provenance_in_write(
        &self,
        write: &redb::WriteTransaction,
        room: RoomId,
        epoch: u64,
        expected: Option<MirrorInterestObservation>,
        binding: MirrorContentBinding,
        provenance: MirrorInterestProvenance,
    ) -> Result<(), MirrorBookkeepingError> {
        if binding.exact_bytes == 0 {
            return Err(MirrorBookkeepingError::Conflict);
        }
        {
            let mut states = write.open_table(schema::MIRROR_ROOM_PROGRESS)?;
            let current = require_epoch(&states, room, epoch)?;
            if !current.enabled || current.complete {
                return Err(MirrorBookkeepingError::Closed);
            }
            let mut rooms = write.open_table(schema::MIRROR_ROOM_INTERESTS)?;
            let mut contents = write.open_table(schema::MIRROR_CONTENT_INTERESTS)?;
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
            } else if contents.get(reverse.as_slice())?.is_some() {
                return Err(MirrorBookkeepingError::Corrupt);
            }
            let (start, end) = bounds(binding.content_id.as_bytes());
            if let Some(entry) = contents.range(start.as_slice()..=end.as_slice())?.next() {
                let (other_key, other_value) = entry?;
                let other: InterestRow = decode(other_key.value(), other_value.value())?;
                validate_interest(&other)?;
                if other.binding != binding {
                    return Err(MirrorBookkeepingError::Conflict);
                }
            }
            let row = InterestRow {
                version: INTEREST_ROW_VERSION,
                epoch,
                binding,
                provenance,
            };
            rooms.insert(key.as_slice(), encode(&key, &row)?.as_slice())?;
            contents.insert(reverse.as_slice(), encode(&reverse, &row)?.as_slice())?;
            let replaced = old.map_or(0, |old| old.binding.exact_bytes);
            change_held_bytes(&mut states, room, binding.exact_bytes, replaced)?;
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
        let write = crate::durable_write(&self.database())?;
        {
            let mut states = write.open_table(schema::MIRROR_ROOM_PROGRESS)?;
            let current = require_epoch(&states, room, epoch)?;
            if current.complete {
                return Err(MirrorBookkeepingError::Closed);
            }
            let mut rooms = write.open_table(schema::MIRROR_ROOM_INTERESTS)?;
            let mut contents = write.open_table(schema::MIRROR_CONTENT_INTERESTS)?;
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
            if current.enabled {
                // An observation omits the row's provenance. Enabled retirement
                // requires the sealed FULL row input, never a partial old token.
                return Err(MirrorBookkeepingError::Retained);
            }
            rooms.remove(key.as_slice())?;
            contents.remove(reverse.as_slice())?;
            change_held_bytes(&mut states, room, 0, old.binding.exact_bytes)?;
        }
        write.commit()?;
        Ok(())
    }

    /// P6-S4 (security claim M11): no shown message of `room` references `content_id` any
    /// more, and the release that read its release row removes the file's owners. `room`'s
    /// mirror interest in it goes in the same pass, with its held bytes, enabled mirror or not:
    /// an interest nothing references would never be retired otherwise. Idempotent; whether an
    /// interest was there.
    pub fn release_unreferenced_mirror_interest(
        &self,
        room: RoomId,
        content_id: ContentId,
    ) -> Result<bool, MirrorBookkeepingError> {
        let write = crate::durable_write(&self.database())?;
        let released = {
            let mut rooms = write.open_table(schema::MIRROR_ROOM_INTERESTS)?;
            let key = pair(room.as_bytes(), content_id.as_bytes());
            match get::<InterestRow>(&rooms, &key)? {
                None => false,
                Some(row) => {
                    validate_interest(&row)?;
                    let mut contents = write.open_table(schema::MIRROR_CONTENT_INTERESTS)?;
                    let reverse = pair(content_id.as_bytes(), room.as_bytes());
                    rooms.remove(key.as_slice())?;
                    contents.remove(reverse.as_slice())?;
                    change_held_bytes(
                        &mut write.open_table(schema::MIRROR_ROOM_PROGRESS)?,
                        room,
                        0,
                        row.binding.exact_bytes,
                    )?;
                    true
                }
            }
        };
        if released {
            write.commit()?;
        }
        Ok(released)
    }

    /// What `room`'s interests add up to: the bytes this device keeps as mirror custody for the
    /// Space. One row read, never a walk of the interests.
    pub fn mirror_room_held_bytes(&self, room: RoomId) -> Result<u64, MirrorBookkeepingError> {
        let read = self.database().begin_read()?;
        let states = read.open_table(schema::MIRROR_ROOM_PROGRESS)?;
        Ok(get::<u64>(&states, &held_bytes_key(room))?.unwrap_or(0))
    }

    /// Blocking background-only operation; existing physical ledger may scan
    /// custody. Never invoke from setting/admission hot paths.
    pub fn try_downgrade_uninterested_mirror(
        &self,
        binding: MirrorContentBinding,
        physical_revision: u64,
        now_ms: u64,
    ) -> Result<(), MirrorBookkeepingError> {
        let write = crate::durable_write(&self.database())?;
        {
            let states = write.open_table(schema::MIRROR_ROOM_PROGRESS)?;
            if pending(&states)? != 0 {
                return Err(MirrorBookkeepingError::Retained);
            }
            let contents = write.open_table(schema::MIRROR_CONTENT_INTERESTS)?;
            let (start, end) = bounds(binding.content_id.as_bytes());
            if contents
                .range(start.as_slice()..=end.as_slice())?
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
        write.commit()?;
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
        let read = self.database().begin_read()?;
        let rows = read.open_table(schema::MIRROR_ROOM_INTERESTS)?;
        let mut interests = Vec::new();
        let mut position = after;
        let mut has_more = false;
        for entry in rows
            .range(start.as_slice()..=end.as_slice())?
            .take(limit + 1)
        {
            let (key, value) = entry?;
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

/// Called only for a fresh store. Missing control on an existing database is corruption,
/// never reset to zero.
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
    custody_guard::initialize_fence_in_write(write)?;
    custody_guard::initialize_room_fence_format_in_write(write)?;
    governance_fence::initialize_in_write(write)?;
    Ok(())
}
fn validate_interest(row: &InterestRow) -> Result<(), MirrorBookkeepingError> {
    if row.version != INTEREST_ROW_VERSION || row.epoch == 0 || row.binding.exact_bytes == 0 {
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
    let cursor = row.cursor.map(cursor_from_parts).transpose()?;
    Ok(MirrorRoomProgress {
        epoch: row.epoch,
        enabled: row.enabled,
        complete: row.complete,
        cursor,
        rejudge: Vec::new(),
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
        cursor: row.cursor.map(cursor_parts),
    };
    table.insert(
        room.as_bytes().as_slice(),
        encode(room.as_bytes(), &body)?.as_slice(),
    )?;
    Ok(())
}
/// A cursor's (topic, origin, create) row form.
type CursorParts = ([u8; 32], [u8; 32], [u8; 32]);
fn cursor_parts(cursor: ScopedAttachmentReferenceCursor) -> CursorParts {
    let raw = cursor.encode();
    let (mut topic, mut origin, mut create) = ([0; 32], [0; 32], [0; 32]);
    topic.copy_from_slice(&raw[2..34]);
    origin.copy_from_slice(&raw[34..66]);
    create.copy_from_slice(&raw[66..]);
    (topic, origin, create)
}
fn cursor_from_parts(
    (topic, origin, create): CursorParts,
) -> Result<ScopedAttachmentReferenceCursor, MirrorBookkeepingError> {
    let mut raw = [0; 98];
    raw[..2].copy_from_slice(&1u16.to_be_bytes());
    raw[2..34].copy_from_slice(&topic);
    raw[34..66].copy_from_slice(&origin);
    raw[66..].copy_from_slice(&create);
    ScopedAttachmentReferenceCursor::decode(&raw).map_err(|_| MirrorBookkeepingError::Corrupt)
}
/// Begins `room`'s next epoch in `write`. With `current`, the custody stamp of a source this
/// writer found current, the old enabled epoch's proven prefix (the cursor and completion its
/// proof row holds) carries over when that row holds exactly that stamp; otherwise the new
/// epoch begins from the start.
fn begin_epoch_in_write(
    write: &redb::WriteTransaction,
    room: RoomId,
    expected_epoch: u64,
    enabled: bool,
    current: Option<custody_guard::CustodyStamp>,
) -> Result<MirrorRoomProgress, MirrorBookkeepingError> {
    let mut states = write.open_table(schema::MIRROR_ROOM_PROGRESS)?;
    let old = state(&states, room)?;
    if old.epoch != expected_epoch {
        return Err(MirrorBookkeepingError::Conflict);
    }
    let epoch = old
        .epoch
        .checked_add(1)
        .ok_or(MirrorBookkeepingError::Exhausted)?;
    // A malformed proof row proves nothing; it is replaced below like any other.
    let proven = current.and_then(|_| proof(&states, room).ok().flatten());
    let mut carried = None;
    let mut rejudge = Vec::new();
    if let (Some(stamp), Some(row)) = (current, proven)
        && old.enabled
        && enabled
        && row.epoch == old.epoch
        && let Ok(cursor) = row.cursor.map(cursor_from_parts).transpose()
    {
        if row.stamp == stamp {
            carried = Some((row, cursor, row.complete));
        } else if row.stamp.same_but_custody_fence(&stamp)
            && let Ok(Some(adds)) = custody_guard::reference_adds_since(
                &states,
                room,
                row.stamp.custody_fence(),
                stamp.custody_fence(),
            )
        {
            // M10: only references were added or removed since the prefix was proven. The
            // prefix stands; the adds at or before its cursor are judged again, those after
            // it are walked, and a finished walk goes on past its cursor.
            let references = write.open_table(schema::ROOM_SCOPED_ATTACHMENT_REFS)?;
            for key in adds {
                let parts = (
                    key[..32].try_into().expect("fixed width"),
                    key[32..64].try_into().expect("fixed width"),
                    key[64..].try_into().expect("fixed width"),
                );
                let added = cursor_from_parts(parts)?;
                if cursor.is_some_and(|at| added.encode() <= at.encode())
                    && references.get(key.as_slice())?.is_some()
                {
                    rejudge.push(added);
                }
            }
            carried = Some((row, cursor, false));
        }
    }
    let next = MirrorRoomProgress {
        epoch,
        enabled,
        complete: carried.is_some_and(|(_, _, complete)| complete),
        cursor: carried.and_then(|(_, cursor, _)| cursor),
        rejudge,
    };
    if old.epoch == 0 {
        custody_guard::bootstrap_room_fence(&mut states, room)?;
        governance_fence::bootstrap_in_table(&mut states, room)?;
    }
    pending_transition(&mut states, old.pending(), next.pending())?;
    put_state(&mut states, room, &next)?;
    put_proof(
        &mut states,
        room,
        carried.map(|(row, _, _)| ProofRow { epoch, ..row }),
    )?;
    Ok(next)
}
fn proof_key(room: RoomId) -> Vec<u8> {
    let mut key = PROOF_PREFIX.to_vec();
    key.extend_from_slice(room.as_bytes());
    key
}
fn proof(
    table: &impl ReadableTable<&'static [u8], &'static [u8]>,
    room: RoomId,
) -> Result<Option<ProofRow>, MirrorBookkeepingError> {
    get(table, &proof_key(room))
}
/// Writes `room`'s proof row, or removes it for `None`.
fn put_proof(
    table: &mut redb::Table<'_, &'static [u8], &'static [u8]>,
    room: RoomId,
    row: Option<ProofRow>,
) -> Result<(), MirrorBookkeepingError> {
    let key = proof_key(room);
    match row {
        Some(row) => {
            table.insert(key.as_slice(), encode(&key, &row)?.as_slice())?;
        }
        None => {
            table.remove(key.as_slice())?;
        }
    }
    Ok(())
}
fn held_bytes_key(room: RoomId) -> Vec<u8> {
    let mut key = HELD_BYTES_PREFIX.to_vec();
    key.extend_from_slice(room.as_bytes());
    key
}
/// Moves `room`'s held-bytes counter by an interest write that added `added` and dropped
/// `removed` bytes, in that write's own transaction.
fn change_held_bytes(
    table: &mut redb::Table<'_, &'static [u8], &'static [u8]>,
    room: RoomId,
    added: u64,
    removed: u64,
) -> Result<(), MirrorBookkeepingError> {
    let key = held_bytes_key(room);
    let held = get::<u64>(table, &key)?
        .unwrap_or(0)
        .saturating_sub(removed)
        .saturating_add(added);
    table.insert(key.as_slice(), encode(&key, &held)?.as_slice())?;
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
    table.insert(CONTROL, encode(CONTROL, &count)?.as_slice())?;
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

fn get<T: serde::de::DeserializeOwned + Serialize>(
    table: &impl ReadableTable<&'static [u8], &'static [u8]>,
    key: &[u8],
) -> Result<Option<T>, MirrorBookkeepingError> {
    table
        .get(key)?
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
mod cached_worker;
pub(crate) mod custody_guard;
pub(crate) mod governance_fence;
pub(crate) mod grant_page;
pub use cached_worker::{MirrorInterestReproofInput, MirrorProgressCursor, MirrorProgressPage};
pub use custody_guard::{MirrorCustodySourceSnapshot, MirrorSourceTarget};
pub use governance_fence::{MirrorGovernanceCommit, MirrorGovernanceStamp};
pub use grant_page::{MirrorKeyGrantCursor, MirrorKeyGrantPage, MirrorKeyGrantRow};

#[cfg(test)]
impl Store {
    /// A test's interest, written as a promotion writes one, with
    /// [`test_interest_provenance`] for its content.
    pub(crate) fn put_mirror_interest(
        &self,
        room: RoomId,
        epoch: u64,
        expected: Option<MirrorInterestObservation>,
        binding: MirrorContentBinding,
    ) -> Result<(), MirrorBookkeepingError> {
        let write = crate::durable_write(&self.database())?;
        self.put_mirror_interest_with_provenance_in_write(
            &write,
            room,
            epoch,
            expected,
            binding,
            test_interest_provenance(binding.content_id),
        )?;
        write.commit()?;
        Ok(())
    }
}

/// A fixed provenance for a test's interest in `content`.
#[cfg(test)]
pub(crate) fn test_interest_provenance(content: ContentId) -> MirrorInterestProvenance {
    MirrorInterestProvenance {
        account_id: hub_core::ids::AccountId::from_bytes([0xa1; 32]),
        channel_id: hub_core::ids::RoomChannelId::from_bytes([0xa2; 32]),
        create_operation_id: hub_core::ids::RoomOperationId::from_bytes(*content.as_bytes()),
        origin_operation_id: hub_core::ids::RoomOperationId::from_bytes(*content.as_bytes()),
    }
}

#[cfg(test)]
mod tests;
