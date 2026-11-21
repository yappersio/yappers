//! Local, per-device Space read markers for the scoped protocol (ADR 0055
//! plan slice S7a): a durable "how far has this device read" position per
//! (local account, room, channel), holding exactly the ordering key the
//! scoped projection already sorts messages by -- `(created_at_ms,
//! operation_id)`, G9 -- so a read marker and a message's own paging
//! position are literally the same coordinate, never two independent
//! notions of "where am I".
//!
//! Read state syncs across the account's own devices (owner decision 2026-11-21): signed
//! account-private read receipts derived from these positions travel by own-account sync,
//! never Space dissemination, and a sibling's newer position is adopted here through
//! [`Store::adopt_room_scoped_read_markers_if_evidence_current`], max-merged like any read.
//!
//! `hub-app`'s `scoped_room::read_marker` module is the use-case layer on
//! top of this table: it resolves a caller's target message to a position
//! before ever calling [`Store::advance_room_scoped_read_marker`] (the only
//! way a row here is written), so a marker for a message the local store
//! does not hold is a typed refusal at that layer, never a row this table
//! is asked to accept blindly. This table itself only ever enforces the one
//! invariant it *can* verify on its own -- the position only ever moves
//! forward (see that method's own doc).
//!
//! A move is committed without waiting for the disk
//! ([`Store::commit_deferred`]), so it costs no fsync: every later read, the
//! unread counts' included, sees it at once, and the relayed flusher puts it
//! on disk within about a second, as the store closing cleanly or any durable
//! commit after it does. A crash loses at most that last second of read
//! progress, which the next read marks again; nothing durable is derived from
//! a marker but through a durable commit after it, which carries it.

use hub_core::ids::{AccountId, RoomChannelId, RoomId, RoomOperationId};
use redb::{ReadableDatabase, ReadableTable, ReadableTableMetadata};

use crate::{
    RoomScopedAdmissionError, RoomScopedIndexDelta, RoomScopedIndexTable, Store, StoreError,
    room_scoped_index::{apply_index_delta_in_write, late_unread_range},
    schema,
};

const KEY_BYTES: usize = AccountId::BYTE_LEN + RoomId::BYTE_LEN + RoomChannelId::BYTE_LEN;
const VALUE_VERSION: u16 = 1;
const VALUE_BYTES: usize = size_of::<u16>() + size_of::<u64>() + RoomOperationId::BYTE_LEN;

/// Per-store cap on distinct (local account, room, channel) read markers,
/// so a runaway caller cannot grow this table without bound. A new channel's
/// marker past it evicts the marker with the oldest read position instead
/// of failing: that channel, if it ever gets
/// a new message, counts as unread again from the start.
pub const MAX_ROOM_SCOPED_READ_MARKERS: usize = 8_192;

/// Cheap account metadata sampled before a verified read-hint decision.
/// A view publication can change presence without changing the evidence revision.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct RoomScopedReadHintEvidence {
    pub revision: u64,
    pub header_present: bool,
}

impl Store {
    pub fn room_scoped_read_hint_evidence(
        &self,
        account: AccountId,
    ) -> Result<RoomScopedReadHintEvidence, StoreError> {
        let read = self.database().begin_read()?;
        Ok(RoomScopedReadHintEvidence {
            revision: crate::account_evidence::revision_in_read(&read, account)?,
            header_present: read
                .open_table(schema::ACCOUNT_VIEW_HEADER)?
                .get(account.as_bytes().as_slice())?
                .is_some(),
        })
    }
}

pub(crate) fn read_hint_evidence_matches_in_write(
    write: &redb::WriteTransaction,
    account: AccountId,
    evidence: RoomScopedReadHintEvidence,
) -> Result<bool, StoreError> {
    Ok(
        crate::account_evidence::revision_in_write(write, account)? == evidence.revision
            && write
                .open_table(schema::ACCOUNT_VIEW_HEADER)?
                .get(account.as_bytes().as_slice())?
                .is_some()
                == evidence.header_present,
    )
}

/// One device's exact read-marker position (G9): the `(created_at_ms,
/// operation_id)` of the newest message admitted at or before the point a
/// local account marked a channel read. Mirrors `hub-app`'s own scoped
/// message paging cursor's ordering key exactly -- that type is this
/// crate's caller's public paging cursor; this one is the durable row this
/// table stores -- so `hub-app`'s `scoped_room::read_marker` module
/// converts between the two at its own boundary, and this crate need not
/// depend on `hub-app`'s type to do it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct RoomScopedReadMarkerPosition {
    pub created_at_ms: u64,
    pub operation_id: RoomOperationId,
}

impl RoomScopedReadMarkerPosition {
    #[must_use]
    pub const fn new(created_at_ms: u64, operation_id: RoomOperationId) -> Self {
        Self {
            created_at_ms,
            operation_id,
        }
    }
}

impl Store {
    /// `local_account_id`'s current read-marker position for `room_id`'s
    /// `channel_id`, or `None` if this device has never marked anything
    /// read there.
    /// Bounded replay for the account-private read receipts siblings adopt. A corrupt row is
    /// skipped.
    pub fn room_scoped_read_markers(
        &self,
        account: AccountId,
    ) -> Result<Vec<(RoomId, RoomChannelId, RoomScopedReadMarkerPosition)>, RoomScopedReadMarkerError>
    {
        let read = self.database().begin_read()?;
        let table = read.open_table(schema::ROOM_SCOPED_READ_MARKERS)?;
        let mut result = Vec::new();
        for row in table
            .range::<&[u8]>(account.as_bytes().as_slice()..)?
            .take(MAX_ROOM_SCOPED_READ_MARKERS)
        {
            let Ok((key, value)) = row else { continue };
            let key = key.value();
            if !key.starts_with(account.as_bytes()) {
                break;
            }
            if key.len() != KEY_BYTES {
                continue;
            }
            let Ok(position) = decode_value(value.value()) else {
                continue;
            };
            let room = RoomId::from_bytes(key[32..64].try_into().expect("checked key length"));
            let channel =
                RoomChannelId::from_bytes(key[64..].try_into().expect("checked key length"));
            result.push((room, channel, position));
        }
        Ok(result)
    }

    pub fn room_scoped_read_marker(
        &self,
        local_account_id: AccountId,
        room_id: RoomId,
        channel_id: RoomChannelId,
    ) -> Result<Option<RoomScopedReadMarkerPosition>, RoomScopedReadMarkerError> {
        let key = encode_key(local_account_id, room_id, channel_id);
        let read = self.database().begin_read()?;
        let table = read.open_table(schema::ROOM_SCOPED_READ_MARKERS)?;
        table
            .get(key.as_slice())?
            .map(|value| decode_value(value.value()))
            .transpose()
    }

    /// Advances `local_account_id`'s read marker for `room_id`'s
    /// `channel_id` to `max(current, candidate)` under G9 order, and
    /// returns whichever position is current afterwards.
    ///
    /// Never regresses and never errors on an older or already-seen
    /// `candidate`: both simply leave the stored position unchanged, which
    /// is exactly what makes marking read idempotent from the caller's side
    /// (`hub-app`'s `scoped_room::read_marker::ScopedRoomUseCases::mark_channel_read`
    /// relies on this rather than re-deriving order itself). This table has
    /// no notion of whether `candidate` actually names a message that
    /// exists anywhere -- that check belongs entirely to the caller, which
    /// is exactly why `mark_channel_read` resolves a message to a position
    /// first and only ever calls this with a position it already confirmed
    /// locally.
    pub fn advance_room_scoped_read_marker(
        &self,
        local_account_id: AccountId,
        room_id: RoomId,
        channel_id: RoomChannelId,
        candidate: RoomScopedReadMarkerPosition,
    ) -> Result<RoomScopedReadMarkerPosition, RoomScopedReadMarkerError> {
        self.advance_room_scoped_read_marker_inner(
            local_account_id,
            room_id,
            channel_id,
            candidate,
            None,
            LateClear::Keep,
        )?
        .ok_or(RoomScopedReadMarkerError::Corrupt)
    }

    /// App read hints carry the account revision observed before their
    /// departure check. A changed revision aborts before any marker write;
    /// `None` is deferral, never a committed candidate.
    pub fn advance_room_scoped_read_marker_if_evidence_current(
        &self,
        local_account_id: AccountId,
        room_id: RoomId,
        channel_id: RoomChannelId,
        candidate: RoomScopedReadMarkerPosition,
        evidence_revision: RoomScopedReadHintEvidence,
    ) -> Result<Option<RoomScopedReadMarkerPosition>, RoomScopedReadMarkerError> {
        self.advance_room_scoped_read_marker_inner(
            local_account_id,
            room_id,
            channel_id,
            candidate,
            Some(evidence_revision),
            LateClear::Keep,
        )
    }

    /// C3-03: a manual read's [`Self::advance_room_scoped_read_marker_if_evidence_current`],
    /// which in the same write -- under the same account evidence, and reaching the disk with
    /// it -- also drops every late-unread row (`room_scoped_late_unread`) of the channel held
    /// then: each sorts at or before the marker it was recorded under, so at or before the
    /// new one. A separate commit after the marker's could lose that clear to an evidence
    /// change in between and leave a read channel's badge standing; a late row recorded after
    /// this write is a later arrival and stays.
    pub fn mark_room_scoped_channel_read_if_evidence_current(
        &self,
        local_account_id: AccountId,
        room_id: RoomId,
        channel_id: RoomChannelId,
        candidate: RoomScopedReadMarkerPosition,
        evidence_revision: RoomScopedReadHintEvidence,
    ) -> Result<Option<RoomScopedReadMarkerPosition>, RoomScopedReadMarkerError> {
        self.advance_room_scoped_read_marker_inner(
            local_account_id,
            room_id,
            channel_id,
            candidate,
            Some(evidence_revision),
            LateClear::Always,
        )
    }

    /// #217: a Space-wide "mark all as read": [`Self::mark_room_scoped_channel_read_if_evidence_current`]
    /// for each `(channel, candidate)` of `room_id`, all in ONE write under one account-evidence
    /// check, so a Space with many channels costs one commit. `None` is deferral (the evidence
    /// moved): nothing was written. Returns each channel's resulting position and whether this
    /// write moved it or cleared any of its late-unread rows, in `marks` order.
    pub fn mark_room_scoped_channels_read_if_evidence_current(
        &self,
        local_account_id: AccountId,
        room_id: RoomId,
        marks: &[(RoomChannelId, RoomScopedReadMarkerPosition)],
        evidence_revision: RoomScopedReadHintEvidence,
    ) -> Result<Option<Vec<RoomScopedChannelRead>>, RoomScopedReadMarkerError> {
        self.mark_read_in_one_write(
            local_account_id,
            room_id,
            marks,
            Some(evidence_revision),
            LateClear::Always,
        )
    }

    /// Adopts read positions a sibling device of the same account signed (owner decision
    /// 2026-11-21): [`Self::mark_room_scoped_channels_read_if_evidence_current`], except that a
    /// channel's late-unread rows are cleared only when the sibling's position moves this
    /// device's marker. An older or equal position changes nothing: a sibling never un-reads,
    /// and an echo of a position this device already holds never clears a later arrival.
    pub fn adopt_room_scoped_read_markers_if_evidence_current(
        &self,
        local_account_id: AccountId,
        room_id: RoomId,
        marks: &[(RoomChannelId, RoomScopedReadMarkerPosition)],
        evidence_revision: RoomScopedReadHintEvidence,
    ) -> Result<Option<Vec<RoomScopedChannelRead>>, RoomScopedReadMarkerError> {
        self.mark_read_in_one_write(
            local_account_id,
            room_id,
            marks,
            Some(evidence_revision),
            LateClear::WhenMoved,
        )
    }

    fn advance_room_scoped_read_marker_inner(
        &self,
        local_account_id: AccountId,
        room_id: RoomId,
        channel_id: RoomChannelId,
        candidate: RoomScopedReadMarkerPosition,
        evidence_revision: Option<RoomScopedReadHintEvidence>,
        clear_late: LateClear,
    ) -> Result<Option<RoomScopedReadMarkerPosition>, RoomScopedReadMarkerError> {
        Ok(self
            .mark_read_in_one_write(
                local_account_id,
                room_id,
                &[(channel_id, candidate)],
                evidence_revision,
                clear_late,
            )?
            .and_then(|reads| reads.first().map(|read| read.position)))
    }

    fn mark_read_in_one_write(
        &self,
        local_account_id: AccountId,
        room_id: RoomId,
        marks: &[(RoomChannelId, RoomScopedReadMarkerPosition)],
        evidence_revision: Option<RoomScopedReadHintEvidence>,
        clear_late: LateClear,
    ) -> Result<Option<Vec<RoomScopedChannelRead>>, RoomScopedReadMarkerError> {
        for (_, candidate) in marks {
            validate_position(*candidate)?;
        }
        let write = self.database().begin_write()?;
        if let Some(expected) = evidence_revision
            && !read_hint_evidence_matches_in_write(&write, local_account_id, expected)?
        {
            return Ok(None);
        }
        let mut reads = Vec::with_capacity(marks.len());
        let mut any_changed = false;
        let mut late = RoomScopedIndexDelta::for_room(room_id);
        for &(channel_id, candidate) in marks {
            let key = encode_key(local_account_id, room_id, channel_id);
            let (position, changed) = {
                let mut table = write.open_table(schema::ROOM_SCOPED_READ_MARKERS)?;
                let current = table
                    .get(key.as_slice())?
                    .map(|value| decode_value(value.value()))
                    .transpose()?;
                let selected = match current {
                    Some(current) if current >= candidate => current,
                    _ => candidate,
                };
                if current != Some(selected) {
                    if current.is_none() && at_capacity(table.len()?)? {
                        evict_oldest_read_position(&mut table)?;
                    }
                    table.insert(key.as_slice(), encode_value(selected).as_slice())?;
                }
                (selected, current != Some(selected))
            };
            let mut cleared = false;
            if clear_late == LateClear::Always || (clear_late == LateClear::WhenMoved && changed) {
                let (start, end) = late_unread_range(local_account_id, room_id, channel_id);
                let physical = RoomScopedIndexTable::LateUnread.physical();
                let table = write.open_table(physical.definition())?;
                for row in physical.range(
                    &table,
                    std::ops::Bound::Included(start.as_slice()),
                    std::ops::Bound::Included(end.as_slice()),
                )? {
                    let (key, _) = row?;
                    late.delete(
                        RoomScopedIndexTable::LateUnread,
                        &physical.logical(key.value()),
                    );
                    cleared = true;
                }
            }
            any_changed |= changed;
            reads.push(RoomScopedChannelRead {
                channel_id,
                position,
                moved: changed || cleared,
            });
        }
        if !late.is_empty() {
            apply_index_delta_in_write(&write, &late).map_err(|error| match error {
                RoomScopedAdmissionError::Store(error) => RoomScopedReadMarkerError::Store(error),
                _ => RoomScopedReadMarkerError::Corrupt,
            })?;
        }
        // An unchanged position and no late row commit nothing: dropping the write aborts it.
        // Anything else does not wait for the disk (see the module doc).
        if any_changed || !late.is_empty() {
            self.commit_deferred(write)?;
        }
        if !late.is_empty() {
            self.note_mirror_source_change(Some(room_id));
        }
        Ok(Some(reads))
    }
}

/// `account`'s newest read positions in `table` (the read-marker table), at most
/// [`hub_core::sibling_wake::MAX_WAKE_READS`], sorted by room and channel: the latest-state
/// Space reads row of the DM history log (owner decision 2026-11-21). A row that does not
/// decode is skipped. One pass over the account's markers.
pub(crate) fn newest_read_positions(
    table: &impl ReadableTable<&'static [u8], &'static [u8]>,
    account: AccountId,
) -> Result<Vec<hub_core::sibling_wake::WakeRead>, StoreError> {
    let mut newest = std::collections::BinaryHeap::new();
    for row in table.range::<&[u8]>(account.as_bytes().as_slice()..)? {
        let (key, value) = row?;
        let key = key.value();
        if !key.starts_with(account.as_bytes()) {
            break;
        }
        if key.len() != KEY_BYTES {
            continue;
        }
        let Ok(position) = decode_value(value.value()) else {
            continue;
        };
        let room = RoomId::from_bytes(key[32..64].try_into().expect("checked key length"));
        let channel = RoomChannelId::from_bytes(key[64..].try_into().expect("checked key length"));
        // A min-heap of the newest: the oldest kept leaves first past the bound.
        newest.push(std::cmp::Reverse((position, room, channel)));
        if newest.len() > hub_core::sibling_wake::MAX_WAKE_READS {
            newest.pop();
        }
    }
    let mut reads: Vec<_> = newest
        .into_iter()
        .map(
            |std::cmp::Reverse((position, room, channel))| hub_core::sibling_wake::WakeRead {
                room,
                channel,
                created_at_ms: position.created_at_ms,
                operation: position.operation_id,
            },
        )
        .collect();
    reads.sort_by_key(|read| (read.room, read.channel));
    Ok(reads)
}

/// Which late-unread rows (`room_scoped_late_unread`) a marker write also clears.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum LateClear {
    /// None: a plain marker advance.
    Keep,
    /// Every row of the channel: a manual read on this device.
    Always,
    /// Every row of the channel, only when the write moved the marker: a sibling's read.
    WhenMoved,
}

/// One channel's outcome in [`Store::mark_room_scoped_channels_read_if_evidence_current`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RoomScopedChannelRead {
    pub channel_id: RoomChannelId,
    /// The marker's position after the write.
    pub position: RoomScopedReadMarkerPosition,
    /// Whether the write moved the marker or cleared late-unread rows of the channel.
    pub moved: bool,
}

fn validate_position(
    position: RoomScopedReadMarkerPosition,
) -> Result<(), RoomScopedReadMarkerError> {
    if position.operation_id.as_bytes() == &[0; RoomOperationId::BYTE_LEN] {
        return Err(RoomScopedReadMarkerError::InvalidPosition);
    }
    Ok(())
}

/// Whether the table holds its cap; past it the table is corrupt.
fn at_capacity(count: u64) -> Result<bool, RoomScopedReadMarkerError> {
    let maximum = u64::try_from(MAX_ROOM_SCOPED_READ_MARKERS)
        .expect("room-scoped read-marker bound fits u64");
    if count > maximum {
        return Err(RoomScopedReadMarkerError::Corrupt);
    }
    Ok(count == maximum)
}

/// Removes the marker with the oldest position, a row that does not decode
/// first. One pass over the full table, only when a new channel's marker
/// meets the cap.
fn evict_oldest_read_position(
    table: &mut redb::Table<&[u8], &[u8]>,
) -> Result<(), RoomScopedReadMarkerError> {
    let mut oldest: Option<(Option<RoomScopedReadMarkerPosition>, Vec<u8>)> = None;
    for row in table.iter()? {
        let (key, value) = row?;
        let position = decode_value(value.value()).ok();
        if oldest.as_ref().is_none_or(|(held, _)| position < *held) {
            oldest = Some((position, key.value().to_vec()));
            if position.is_none() {
                break;
            }
        }
    }
    if let Some((_, key)) = oldest {
        table.remove(key.as_slice())?;
    }
    Ok(())
}

fn encode_key(
    account_id: AccountId,
    room_id: RoomId,
    channel_id: RoomChannelId,
) -> [u8; KEY_BYTES] {
    let mut key = [0_u8; KEY_BYTES];
    key[..AccountId::BYTE_LEN].copy_from_slice(account_id.as_bytes());
    key[AccountId::BYTE_LEN..AccountId::BYTE_LEN + RoomId::BYTE_LEN]
        .copy_from_slice(room_id.as_bytes());
    key[AccountId::BYTE_LEN + RoomId::BYTE_LEN..].copy_from_slice(channel_id.as_bytes());
    key
}

pub(crate) fn reclaim_departed_in_write(
    write: &redb::WriteTransaction,
    account: AccountId,
    rooms: &std::collections::BTreeSet<RoomId>,
) -> Result<usize, StoreError> {
    let mut table = write.open_table(schema::ROOM_SCOPED_READ_MARKERS)?;
    let mut removed = 0;
    for room in rooms {
        let start = encode_key(account, *room, RoomChannelId::from_bytes([0; 32]));
        let end = encode_key(account, *room, RoomChannelId::from_bytes([u8::MAX; 32]));
        let keys = table
            .range(start.as_slice()..=end.as_slice())?
            .map(|row| row.map(|(key, _)| key.value().to_vec()))
            .collect::<Result<Vec<_>, _>>()?;
        for key in keys {
            table.remove(key.as_slice())?;
            removed += 1;
        }
    }
    Ok(removed)
}

#[cfg(any(test, feature = "test-support"))]
impl Store {
    /// Valid-row cap fixture in one transaction, without a long series of fsyncs.
    pub fn fill_room_read_marker_capacity_for_test(
        &self,
        account: AccountId,
        room: RoomId,
    ) -> Result<(), StoreError> {
        let write = self.database().begin_write()?;
        {
            let mut table = write.open_table(schema::ROOM_SCOPED_READ_MARKERS)?;
            let held = table.len()? as usize;
            for index in held..MAX_ROOM_SCOPED_READ_MARKERS {
                let mut bytes = [0x7d; 32];
                bytes[..8].copy_from_slice(&(index as u64).to_be_bytes());
                let key = encode_key(account, room, RoomChannelId::from_bytes(bytes));
                table.insert(
                    key.as_slice(),
                    encode_value(RoomScopedReadMarkerPosition::new(
                        1,
                        RoomOperationId::from_bytes([0x7d; 32]),
                    ))
                    .as_slice(),
                )?;
            }
        }
        write.commit()?;
        Ok(())
    }
}

fn encode_value(position: RoomScopedReadMarkerPosition) -> [u8; VALUE_BYTES] {
    let mut value = [0_u8; VALUE_BYTES];
    value[..2].copy_from_slice(&VALUE_VERSION.to_be_bytes());
    value[2..10].copy_from_slice(&position.created_at_ms.to_be_bytes());
    value[10..].copy_from_slice(position.operation_id.as_bytes());
    value
}

fn decode_value(encoded: &[u8]) -> Result<RoomScopedReadMarkerPosition, RoomScopedReadMarkerError> {
    let encoded: &[u8; VALUE_BYTES] = encoded
        .try_into()
        .map_err(|_| RoomScopedReadMarkerError::Corrupt)?;
    let version = u16::from_be_bytes(
        encoded[..2]
            .try_into()
            .map_err(|_| RoomScopedReadMarkerError::Corrupt)?,
    );
    if version != VALUE_VERSION {
        return Err(RoomScopedReadMarkerError::Corrupt);
    }
    let created_at_ms = u64::from_be_bytes(
        encoded[2..10]
            .try_into()
            .map_err(|_| RoomScopedReadMarkerError::Corrupt)?,
    );
    let operation_id = RoomOperationId::from_bytes(
        encoded[10..]
            .try_into()
            .map_err(|_| RoomScopedReadMarkerError::Corrupt)?,
    );
    let position = RoomScopedReadMarkerPosition::new(created_at_ms, operation_id);
    validate_position(position).map_err(|_| RoomScopedReadMarkerError::Corrupt)?;
    Ok(position)
}

#[derive(Debug, thiserror::Error)]
pub enum RoomScopedReadMarkerError {
    #[error("room-scoped read-marker position is invalid")]
    InvalidPosition,
    #[error("room-scoped read-marker table is corrupt")]
    Corrupt,
    #[error(transparent)]
    Store(#[from] StoreError),
}

store_error_from_redb!(RoomScopedReadMarkerError);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wake_read_replay_skips_a_corrupt_row_and_never_crosses_accounts() {
        let directory = tempfile::tempdir().unwrap();
        let store = Store::open(Some(directory.path())).unwrap();
        let (account, room, channel) = scope();
        let last = RoomChannelId::from_bytes([255; 32]);
        store
            .advance_room_scoped_read_marker(account, room, channel, position(1, 1))
            .unwrap();
        store
            .advance_room_scoped_read_marker(account, room, last, position(2, 2))
            .unwrap();
        store
            .advance_room_scoped_read_marker(
                AccountId::from_bytes([250; 32]),
                room,
                channel,
                position(3, 3),
            )
            .unwrap();
        let write = store.database().begin_write().unwrap();
        {
            let mut table = write.open_table(schema::ROOM_SCOPED_READ_MARKERS).unwrap();
            table
                .insert(
                    encode_key(account, room, RoomChannelId::from_bytes([127; 32])).as_slice(),
                    &[9u8][..],
                )
                .unwrap();
        }
        write.commit().unwrap();
        assert_eq!(
            store.room_scoped_read_markers(account).unwrap(),
            vec![
                (room, channel, position(1, 1)),
                (room, last, position(2, 2))
            ]
        );
    }

    #[test]
    fn a_new_channel_past_the_cap_evicts_the_oldest_read_position() {
        let directory = tempfile::tempdir().unwrap();
        let store = Store::open(Some(directory.path())).unwrap();
        let (account, room, _) = scope();
        let channel = |index: usize| {
            let mut bytes = [0; 32];
            bytes[..8].copy_from_slice(&(index as u64).to_be_bytes());
            RoomChannelId::from_bytes(bytes)
        };
        // Seed valid rows in one transaction, channel 7 at the oldest read position; the public call
        // exercises admission at the cap.
        let write = store.database().begin_write().unwrap();
        {
            let mut table = write.open_table(schema::ROOM_SCOPED_READ_MARKERS).unwrap();
            for index in 0..MAX_ROOM_SCOPED_READ_MARKERS {
                let read_at = if index == 7 { 1 } else { 5 };
                table
                    .insert(
                        encode_key(account, room, channel(index)).as_slice(),
                        encode_value(position(read_at, 1)).as_slice(),
                    )
                    .unwrap();
            }
        }
        write.commit().unwrap();
        let fresh = channel(MAX_ROOM_SCOPED_READ_MARKERS);
        assert_eq!(
            store
                .advance_room_scoped_read_marker(account, room, fresh, position(9, 2))
                .unwrap(),
            position(9, 2)
        );
        assert_eq!(
            store
                .room_scoped_read_marker(account, room, channel(7))
                .unwrap(),
            None,
            "the oldest read position went"
        );
        assert_eq!(
            store.room_scoped_read_markers(account).unwrap().len(),
            MAX_ROOM_SCOPED_READ_MARKERS
        );
        // An existing marker advances without evicting anything.
        assert_eq!(
            store
                .advance_room_scoped_read_marker(account, room, channel(0), position(9, 3))
                .unwrap(),
            position(9, 3)
        );
        assert_eq!(
            store
                .room_scoped_read_marker(account, room, channel(1))
                .unwrap(),
            Some(position(5, 1))
        );
    }

    /// C3-03: a manual read advances the marker and clears the channel's late-unread rows in
    /// one guarded write: under stale evidence it writes neither, under current evidence
    /// both, and another channel's late row stays.
    #[test]
    fn a_manual_read_clears_its_late_rows_in_the_markers_own_guarded_write() {
        let directory = tempfile::tempdir().unwrap();
        let store = Store::open(Some(directory.path())).unwrap();
        let (account, room, channel) = scope();
        let other = RoomChannelId::from_bytes([4; 32]);
        let late = crate::late_unread_key(account, room, channel, 1);
        let kept = crate::late_unread_key(account, room, other, 1);
        let mut rows = RoomScopedIndexDelta::for_room(room);
        rows.put(RoomScopedIndexTable::LateUnread, &late, &[5; 32]);
        rows.put(RoomScopedIndexTable::LateUnread, &kept, &[6; 32]);
        store.commit_room_scoped_index(&rows).unwrap();
        let late_row = |key: &[u8]| {
            store
                .room_scoped_index_get(RoomScopedIndexTable::LateUnread, key)
                .unwrap()
        };

        let stale = store.room_scoped_read_hint_evidence(account).unwrap();
        let write = store.database().begin_write().unwrap();
        crate::account_evidence::touch_account_in_write(&write, account).unwrap();
        write.commit().unwrap();
        assert_eq!(
            store
                .mark_room_scoped_channel_read_if_evidence_current(
                    account,
                    room,
                    channel,
                    position(1, 1),
                    stale,
                )
                .unwrap(),
            None
        );
        assert_eq!(
            store
                .room_scoped_read_marker(account, room, channel)
                .unwrap(),
            None
        );
        assert!(
            late_row(late.as_slice()).is_some(),
            "a refused read clears nothing"
        );

        let current = store.room_scoped_read_hint_evidence(account).unwrap();
        assert_eq!(
            store
                .mark_room_scoped_channel_read_if_evidence_current(
                    account,
                    room,
                    channel,
                    position(1, 1),
                    current,
                )
                .unwrap(),
            Some(position(1, 1))
        );
        assert_eq!(
            store
                .room_scoped_read_marker(account, room, channel)
                .unwrap(),
            Some(position(1, 1))
        );
        assert_eq!(late_row(late.as_slice()), None);
        assert!(
            late_row(kept.as_slice()).is_some(),
            "another channel's late row stays"
        );

        // A repeated read leaves the marker where it is and still clears what came since.
        rows = RoomScopedIndexDelta::for_room(room);
        rows.put(RoomScopedIndexTable::LateUnread, &late, &[7; 32]);
        store.commit_room_scoped_index(&rows).unwrap();
        assert_eq!(
            store
                .mark_room_scoped_channel_read_if_evidence_current(
                    account,
                    room,
                    channel,
                    position(1, 1),
                    current,
                )
                .unwrap(),
            Some(position(1, 1))
        );
        assert_eq!(late_row(late.as_slice()), None);
    }

    /// A sibling's read (owner decision 2026-11-21) moves the marker and clears the channel's
    /// late rows only when it is newer; an older or equal position leaves both, so a sibling
    /// never un-reads and an echo never clears a later arrival.
    #[test]
    fn an_adopted_sibling_read_moves_forward_only_and_clears_late_rows_only_when_it_moves() {
        let directory = tempfile::tempdir().unwrap();
        let store = Store::open(Some(directory.path())).unwrap();
        let (account, room, channel) = scope();
        let late = crate::late_unread_key(account, room, channel, 1);
        let put_late = || {
            let mut rows = RoomScopedIndexDelta::for_room(room);
            rows.put(RoomScopedIndexTable::LateUnread, &late, &[5; 32]);
            store.commit_room_scoped_index(&rows).unwrap();
        };
        let late_held = || {
            store
                .room_scoped_index_get(RoomScopedIndexTable::LateUnread, late.as_slice())
                .unwrap()
                .is_some()
        };
        store
            .advance_room_scoped_read_marker(account, room, channel, position(5, 5))
            .unwrap();
        put_late();
        let evidence = store.room_scoped_read_hint_evidence(account).unwrap();
        let adopt = |at: RoomScopedReadMarkerPosition| {
            store
                .adopt_room_scoped_read_markers_if_evidence_current(
                    account,
                    room,
                    &[(channel, at)],
                    evidence,
                )
                .unwrap()
                .unwrap()[0]
        };

        for older in [position(3, 3), position(5, 5)] {
            let read = adopt(older);
            assert_eq!(read.position, position(5, 5), "never moves back");
            assert!(!read.moved);
            assert!(late_held(), "an older or equal read clears no late row");
        }

        let read = adopt(position(9, 9));
        assert_eq!(read.position, position(9, 9));
        assert!(read.moved);
        assert!(!late_held(), "a newer read clears the channel's late rows");
        assert_eq!(
            store
                .room_scoped_read_marker(account, room, channel)
                .unwrap(),
            Some(position(9, 9))
        );
    }

    fn position(created_at_ms: u64, tag: u8) -> RoomScopedReadMarkerPosition {
        RoomScopedReadMarkerPosition::new(created_at_ms, RoomOperationId::from_bytes([tag; 32]))
    }

    fn scope() -> (AccountId, RoomId, RoomChannelId) {
        (
            AccountId::from_bytes([1; 32]),
            RoomId::from_bytes([2; 32]),
            RoomChannelId::from_bytes([3; 32]),
        )
    }

    #[test]
    fn marker_advances_monotonically_and_survives_restart() {
        let directory = tempfile::tempdir().unwrap();
        let store = Store::open(Some(directory.path())).unwrap();
        let (account_id, room_id, channel_id) = scope();
        assert_eq!(
            store
                .room_scoped_read_marker(account_id, room_id, channel_id)
                .unwrap(),
            None
        );

        let first = position(1_000, 1);
        assert_eq!(
            store
                .advance_room_scoped_read_marker(account_id, room_id, channel_id, first)
                .unwrap(),
            first
        );
        assert_eq!(
            store
                .room_scoped_read_marker(account_id, room_id, channel_id)
                .unwrap(),
            Some(first)
        );

        // An older candidate never moves the marker backwards.
        let older = position(500, 9);
        assert_eq!(
            store
                .advance_room_scoped_read_marker(account_id, room_id, channel_id, older)
                .unwrap(),
            first
        );

        let second = position(2_000, 2);
        assert_eq!(
            store
                .advance_room_scoped_read_marker(account_id, room_id, channel_id, second)
                .unwrap(),
            second
        );
        drop(store);

        let reopened = Store::open(Some(directory.path())).unwrap();
        assert_eq!(
            reopened
                .room_scoped_read_marker(account_id, room_id, channel_id)
                .unwrap(),
            Some(second)
        );
    }

    #[test]
    fn zero_operation_id_is_rejected() {
        let directory = tempfile::tempdir().unwrap();
        let store = Store::open(Some(directory.path())).unwrap();
        let (account_id, room_id, channel_id) = scope();
        let zero = RoomScopedReadMarkerPosition::new(1, RoomOperationId::from_bytes([0; 32]));
        assert!(matches!(
            store.advance_room_scoped_read_marker(account_id, room_id, channel_id, zero),
            Err(RoomScopedReadMarkerError::InvalidPosition)
        ));
    }

    #[test]
    fn distinct_channels_and_accounts_do_not_interfere() {
        let directory = tempfile::tempdir().unwrap();
        let store = Store::open(Some(directory.path())).unwrap();
        let (account_id, room_id, channel_id) = scope();
        let other_channel_id = RoomChannelId::from_bytes([4; 32]);
        let other_account_id = AccountId::from_bytes([5; 32]);

        let marked = position(1_000, 1);
        store
            .advance_room_scoped_read_marker(account_id, room_id, channel_id, marked)
            .unwrap();

        assert_eq!(
            store
                .room_scoped_read_marker(account_id, room_id, other_channel_id)
                .unwrap(),
            None
        );
        assert_eq!(
            store
                .room_scoped_read_marker(other_account_id, room_id, channel_id)
                .unwrap(),
            None
        );
    }

    fn deferred_off_disk(store: &Store) -> u64 {
        store.local_deferred_off_disk_for_test()
    }

    /// A move is seen at once and costs no durable commit of its own: each is
    /// a local deferred commit, which no delivery evidence waits for (SP-4),
    /// until the relayed flusher's one durable flush puts them all on disk,
    /// where they survive a reopen.
    #[test]
    fn moves_are_seen_at_once_and_reach_the_disk_with_the_relayed_flush() {
        let directory = tempfile::tempdir().unwrap();
        let store = Store::open(Some(directory.path())).unwrap();
        let (account_id, room_id, channel_id) = scope();
        let relayed = store.relayed_commit_counts();
        assert!(!store.relayed_flush_pending());

        for (index, created_at_ms) in [1_000, 2_000, 3_000].into_iter().enumerate() {
            let moved = position(created_at_ms, u8::try_from(index + 1).unwrap());
            store
                .advance_room_scoped_read_marker(account_id, room_id, channel_id, moved)
                .unwrap();
            assert_eq!(
                store
                    .room_scoped_read_marker(account_id, room_id, channel_id)
                    .unwrap(),
                Some(moved)
            );
        }
        // An unchanged position commits nothing at all.
        store
            .advance_room_scoped_read_marker(account_id, room_id, channel_id, position(500, 9))
            .unwrap();
        assert_eq!(deferred_off_disk(&store), 3, "one deferred commit per move");
        assert!(store.relayed_flush_pending());
        assert_eq!(store.relayed_dirty_since(), None);
        assert_eq!(store.relayed_commit_counts(), relayed);

        assert!(store.flush_relayed_admissions().unwrap());
        assert_eq!(deferred_off_disk(&store), 0);
        assert!(!store.relayed_flush_pending());
        drop(store);

        let reopened = Store::open(Some(directory.path())).unwrap();
        assert_eq!(
            reopened
                .room_scoped_read_marker(account_id, room_id, channel_id)
                .unwrap(),
            Some(position(3_000, 3))
        );
    }

    /// H-3: a suspended app puts every waiting commit on disk without asking whether one
    /// waits; a clean store writes nothing and stays clean.
    #[test]
    fn flush_all_to_disk_carries_deferred_commits_and_runs_on_a_clean_store() {
        let directory = tempfile::tempdir().unwrap();
        let store = Store::open(Some(directory.path())).unwrap();
        let (account_id, room_id, channel_id) = scope();
        store
            .advance_room_scoped_read_marker(account_id, room_id, channel_id, position(1, 1))
            .unwrap();
        assert_eq!(deferred_off_disk(&store), 1);
        store.flush_all_to_disk().unwrap();
        assert_eq!(deferred_off_disk(&store), 0);

        let clean_directory = tempfile::tempdir().unwrap();
        let clean = Store::open(Some(clean_directory.path())).unwrap();
        assert!(!clean.flush_relayed_admissions().unwrap());
        clean.flush_all_to_disk().unwrap();
    }

    /// Any durable commit after a move carries it to disk too, so the flusher
    /// has nothing left to write.
    #[test]
    fn a_durable_commit_after_a_move_carries_it() {
        let directory = tempfile::tempdir().unwrap();
        let store = Store::open(Some(directory.path())).unwrap();
        let (account_id, room_id, channel_id) = scope();
        store
            .advance_room_scoped_read_marker(account_id, room_id, channel_id, position(1, 1))
            .unwrap();
        assert_eq!(deferred_off_disk(&store), 1);
        let write = store.begin_durable_write().unwrap();
        store.commit_durable(write).unwrap();
        assert_eq!(deferred_off_disk(&store), 0);
        assert!(!store.relayed_flush_pending());
        assert!(!store.flush_relayed_admissions().unwrap());
    }
}
