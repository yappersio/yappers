//! Schema 131: where each logical index table's rows are stored (the store
//! consolidation design's section 2.1). A table stored alone keeps its keys.
//! Tables whose rows one message writes together share a consolidated
//! physical table instead, so they share its leaves and its branch path:
//! each has a one-byte tag there, and its logical key `k` is stored at
//! `k[..32] ++ tag ++ k[32..]`, the first 32 bytes being the row's owner (an
//! operation, a topic, an epoch, a scope or a room). A consolidated table
//! never holds a key shorter than its owner.
//!
//! Within one tag the mapping preserves byte order, for keys and for bounds
//! of any length: a bound of 32 bytes or more gets the same insertion, and a
//! shorter bound stays as it is. So every read keeps its meaning when it
//! maps its bounds, keeps only its own tag's rows and strips the tag from
//! their keys: a point get, an inclusive or exclusive range in either
//! direction, its first or last row, a prefix and a whole-table scan.
//!
//! Values are never touched. A table joins a consolidated table by naming
//! its [`PhysicalTable::tagged`] place in [`super::RoomScopedIndexTable::physical`],
//! or, for the admission's own rows, as a constant here ([`HEAD_ROWS`],
//! [`AUTHOR_TIP_ROWS`], [`REVISION_ROWS`]); every writer and reader in this
//! crate goes through that [`PhysicalTable`]. A write transaction opens a
//! consolidated table once and hands the one open table to each
//! [`PhysicalTable`] in it: redb refuses a second open of a table while the
//! first is still open.

use std::{borrow::Cow, ops::Bound};

use redb::{AccessGuard, ReadableTable, TableDefinition};

use crate::StoreError;

/// The length of a consolidated row's owner: the logical key bytes before
/// its tag.
pub(crate) const OWNER_BYTES: usize = 32;

/// The rows each content operation owns: its content row
/// ([`OP_CONTENT`]) and, for a create, its message row ([`OP_MESSAGES`]).
pub(crate) const OP_ROWS: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("room_scoped_op_rows");
/// `RoomScopedIndexTable::Content`'s tag in [`OP_ROWS`].
pub(crate) const OP_CONTENT: u8 = 0x10;
/// `RoomScopedIndexTable::Messages`'s tag in [`OP_ROWS`].
pub(crate) const OP_MESSAGES: u8 = 0x11;
/// `RoomScopedIndexTable::ThreadOf`'s tag in [`OP_ROWS`]: the thread a create
/// belongs to, owned by the create.
pub(crate) const OP_THREAD: u8 = 0x12;

/// The postings each topic or epoch owns: a topic's timeline
/// ([`POSTING_TIMELINE`]), unread counters ([`POSTING_UNREAD_COUNTERS`]) and
/// message ids ([`POSTING_MESSAGE_IDS`]), and an epoch's content
/// ([`POSTING_EPOCH_CONTENT`]).
pub(crate) const POSTINGS: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("room_scoped_postings");
/// `RoomScopedIndexTable::Timeline`'s tag in [`POSTINGS`]: the newest
/// timeline row sorts next to the topic's unread counters.
pub(crate) const POSTING_TIMELINE: u8 = 0x10;
/// `RoomScopedIndexTable::UnreadCounters`'s tag in [`POSTINGS`].
pub(crate) const POSTING_UNREAD_COUNTERS: u8 = 0x11;
/// `RoomScopedIndexTable::MessageIds`'s tag in [`POSTINGS`].
pub(crate) const POSTING_MESSAGE_IDS: u8 = 0x12;
/// `RoomScopedIndexTable::AppUpdateQueue`'s tag in [`POSTINGS`], owned by the
/// mini app instance message's create.
pub(crate) const POSTING_APP_UPDATE_QUEUE: u8 = 0x13;
/// `RoomScopedIndexTable::AppUpdateLog`'s tag in [`POSTINGS`], owned by the instance.
pub(crate) const POSTING_APP_UPDATE_LOG: u8 = 0x14;
/// `RoomScopedIndexTable::AppBlockHeld`'s tag in [`POSTINGS`], owned by the instance.
pub(crate) const POSTING_APP_BLOCK_HELD: u8 = 0x15;
/// `RoomScopedIndexTable::AppPace`'s tag in [`POSTINGS`], owned by the lane scope.
pub(crate) const POSTING_APP_PACE: u8 = 0x16;
/// `RoomScopedIndexTable::ThreadMessages`'s tag in [`POSTINGS`], owned by the topic.
pub(crate) const POSTING_THREAD_MESSAGES: u8 = 0x17;
/// `RoomScopedIndexTable::ThreadCounts`'s tag in [`POSTINGS`], owned by the topic.
pub(crate) const POSTING_THREAD_COUNTS: u8 = 0x18;
/// `RoomScopedIndexTable::EpochContent`'s tag in [`POSTINGS`].
pub(crate) const POSTING_EPOCH_CONTENT: u8 = 0x20;

/// The rows each writer-lane scope (or any scope) owns about its chains: a
/// lane's positions ([`CHAIN_POSITION`]) and chain states ([`CHAIN_STATE`]),
/// a scope's heads ([`CHAIN_HEADS`]) and author tips ([`CHAIN_AUTHOR_TIP`]);
/// and, owned by a room id, the room's admission revision
/// ([`CHAIN_REVISION`]). A single-device author's newest position, chain
/// state, heads and tip share a leaf.
pub(crate) const CHAIN_ROWS: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("room_scoped_chain_rows");
/// `RoomScopedIndexTable::ChainPositions`'s tag in [`CHAIN_ROWS`]:
/// `device ++ generation ++ seq ++ op` after the lane scope.
pub(crate) const CHAIN_POSITION: u8 = 0x10;
/// `RoomScopedIndexTable::ChainTimes`'s tag in [`CHAIN_ROWS`]: `device ++
/// generation ++ created_at ++ seq` after the lane scope.
pub(crate) const CHAIN_TIME: u8 = 0x11;
/// `RoomScopedIndexTable::Chains`'s tag in [`CHAIN_ROWS`]: `device ++
/// generation` after the lane scope.
pub(crate) const CHAIN_STATE: u8 = 0x20;
/// A scope generation's admission heads in [`CHAIN_ROWS`]: `generation`
/// after the scope.
pub(crate) const CHAIN_HEADS: u8 = 0x21;
/// An author chain's admission tip in [`CHAIN_ROWS`]: `account ++ device ++
/// generation` after the scope (the scope names the room).
pub(crate) const CHAIN_AUTHOR_TIP: u8 = 0x22;
/// A room's admission revision in [`CHAIN_ROWS`], owned by the room id: a
/// `u64`, big-endian.
pub(crate) const CHAIN_REVISION: u8 = 0x30;
/// Where the admission keeps each scope generation's heads.
pub(crate) const HEAD_ROWS: PhysicalTable = PhysicalTable::tagged(CHAIN_ROWS, CHAIN_HEADS);
/// Where the admission keeps each author chain's tip.
pub(crate) const AUTHOR_TIP_ROWS: PhysicalTable =
    PhysicalTable::tagged(CHAIN_ROWS, CHAIN_AUTHOR_TIP);
/// Where the admission keeps each room's revision.
pub(crate) const REVISION_ROWS: PhysicalTable = PhysicalTable::tagged(CHAIN_ROWS, CHAIN_REVISION);

type Bytes = &'static [u8];
type Row<'t> = (AccessGuard<'t, Bytes>, AccessGuard<'t, Bytes>);

/// Where one logical index table's rows are stored: a physical table of its
/// own, or a tag in a consolidated one.
#[derive(Clone, Copy)]
pub(crate) struct PhysicalTable {
    definition: TableDefinition<'static, Bytes, Bytes>,
    tag: Option<u8>,
}

impl PhysicalTable {
    /// A table stored alone, its keys unchanged.
    pub(crate) const fn alone(definition: TableDefinition<'static, Bytes, Bytes>) -> Self {
        Self {
            definition,
            tag: None,
        }
    }

    /// A table stored at `tag` in the consolidated table `definition`.
    pub(crate) const fn tagged(
        definition: TableDefinition<'static, Bytes, Bytes>,
        tag: u8,
    ) -> Self {
        Self {
            definition,
            tag: Some(tag),
        }
    }

    /// The physical table to open.
    pub(crate) fn definition(self) -> TableDefinition<'static, Bytes, Bytes> {
        self.definition
    }

    /// The stored key of the logical key `logical`; `None` for a key shorter
    /// than an owner, which a consolidated table never holds.
    pub(crate) fn key(self, logical: &[u8]) -> Option<Cow<'_, [u8]>> {
        match self.tag {
            None => Some(Cow::Borrowed(logical)),
            Some(tag) if logical.len() >= OWNER_BYTES => Some(Cow::Owned(with_tag(logical, tag))),
            Some(_) => None,
        }
    }

    /// The stored form of the range bound `logical`: mapped like a key when
    /// it is at least an owner long, and unchanged when shorter.
    pub(crate) fn bound(self, logical: &[u8]) -> Cow<'_, [u8]> {
        match self.tag {
            Some(tag) if logical.len() >= OWNER_BYTES => Cow::Owned(with_tag(logical, tag)),
            _ => Cow::Borrowed(logical),
        }
    }

    /// Whether the stored key `physical` is one of this table's rows.
    pub(crate) fn holds(self, physical: &[u8]) -> bool {
        self.tag
            .is_none_or(|tag| physical.get(OWNER_BYTES) == Some(&tag))
    }

    /// The logical key of `physical`, a key this table [holds](Self::holds).
    pub(crate) fn logical(self, physical: &[u8]) -> Cow<'_, [u8]> {
        match self.tag {
            None => Cow::Borrowed(physical),
            Some(_) => {
                let mut logical = Vec::with_capacity(physical.len() - 1);
                logical.extend_from_slice(&physical[..OWNER_BYTES]);
                logical.extend_from_slice(&physical[OWNER_BYTES + 1..]);
                Cow::Owned(logical)
            }
        }
    }

    /// The length of the logical key of `physical`, a key this table
    /// [holds](Self::holds), without copying it: what read budgets count.
    pub(crate) fn logical_len(self, physical: &[u8]) -> usize {
        physical.len() - usize::from(self.tag.is_some())
    }

    /// The row at the logical key `logical` in `table`, this table's open
    /// physical table.
    pub(crate) fn get<'t, T: ReadableTable<Bytes, Bytes>>(
        self,
        table: &'t T,
        logical: &[u8],
    ) -> Result<Option<AccessGuard<'t, Bytes>>, StoreError> {
        match self.key(logical) {
            Some(key) => Ok(table.get(&*key)?),
            None => Ok(None),
        }
    }

    /// This table's rows of `table` whose logical keys lie within `start`
    /// and `end`, ascending (or, reversed, descending), with their stored
    /// keys: [`Self::logical`] gives each one's logical key.
    pub(crate) fn range<'t, T: ReadableTable<Bytes, Bytes>>(
        self,
        table: &'t T,
        start: Bound<&[u8]>,
        end: Bound<&[u8]>,
    ) -> Result<MappedRange<'t>, StoreError> {
        let start = self.map_bound(start);
        let end = self.map_bound(end);
        let range = table.range::<&[u8]>((as_slice(&start), as_slice(&end)))?;
        Ok(MappedRange { range, table: self })
    }

    /// This table's rows of `table` whose logical keys start with `prefix`,
    /// ascending.
    pub(crate) fn prefix<'t, T: ReadableTable<Bytes, Bytes>>(
        self,
        table: &'t T,
        prefix: &[u8],
    ) -> Result<MappedRange<'t>, StoreError> {
        // Every stored key whose logical key starts with `prefix` starts
        // with `prefix`'s stored form, and only those keys do.
        let start = self.bound(prefix);
        let end = successor(&start);
        let range = table.range::<&[u8]>((
            Bound::Included(&*start),
            end.as_deref().map_or(Bound::Unbounded, Bound::Excluded),
        ))?;
        Ok(MappedRange { range, table: self })
    }

    /// Stores `value` at the logical key `logical` in `table`, this table's
    /// open physical table.
    pub(crate) fn insert(
        self,
        table: &mut redb::Table<'_, Bytes, Bytes>,
        logical: &[u8],
        value: &[u8],
    ) -> Result<(), StoreError> {
        let key = self.key(logical).ok_or(StoreError::Corrupt(
            "scoped index key is shorter than its owner",
        ))?;
        table.insert(&*key, value)?;
        Ok(())
    }

    /// Removes the row at the logical key `logical` from `table`, this
    /// table's open physical table, if it is there.
    pub(crate) fn remove(
        self,
        table: &mut redb::Table<'_, Bytes, Bytes>,
        logical: &[u8],
    ) -> Result<(), StoreError> {
        if let Some(key) = self.key(logical) {
            table.remove(&*key)?;
        }
        Ok(())
    }

    fn map_bound(self, bound: Bound<&[u8]>) -> Bound<Cow<'_, [u8]>> {
        match bound {
            Bound::Included(bound) => Bound::Included(self.bound(bound)),
            Bound::Excluded(bound) => Bound::Excluded(self.bound(bound)),
            Bound::Unbounded => Bound::Unbounded,
        }
    }
}

/// The rows of one logical table in a range of its physical table: the
/// other tags' rows the range passes are skipped, never counted or copied.
pub(crate) struct MappedRange<'t> {
    range: redb::Range<'t, Bytes, Bytes>,
    table: PhysicalTable,
}

impl<'t> Iterator for MappedRange<'t> {
    type Item = Result<Row<'t>, StoreError>;

    fn next(&mut self) -> Option<Self::Item> {
        loop {
            match self.range.next()? {
                Ok((key, _)) if !self.table.holds(key.value()) => {}
                Ok(row) => return Some(Ok(row)),
                Err(error) => return Some(Err(error.into())),
            }
        }
    }
}

impl DoubleEndedIterator for MappedRange<'_> {
    fn next_back(&mut self) -> Option<Self::Item> {
        loop {
            match self.range.next_back()? {
                Ok((key, _)) if !self.table.holds(key.value()) => {}
                Ok(row) => return Some(Ok(row)),
                Err(error) => return Some(Err(error.into())),
            }
        }
    }
}

fn with_tag(logical: &[u8], tag: u8) -> Vec<u8> {
    let mut key = Vec::with_capacity(logical.len() + 1);
    key.extend_from_slice(&logical[..OWNER_BYTES]);
    key.push(tag);
    key.extend_from_slice(&logical[OWNER_BYTES..]);
    key
}

fn as_slice<'a>(bound: &'a Bound<Cow<'_, [u8]>>) -> Bound<&'a [u8]> {
    match bound {
        Bound::Included(bound) => Bound::Included(&**bound),
        Bound::Excluded(bound) => Bound::Excluded(&**bound),
        Bound::Unbounded => Bound::Unbounded,
    }
}

/// The least byte string above every string that starts with `prefix`;
/// `None` when there is none (an empty or all-`0xff` prefix).
fn successor(prefix: &[u8]) -> Option<Vec<u8>> {
    let last = prefix.iter().rposition(|byte| *byte != u8::MAX)?;
    let mut next = prefix[..=last].to_vec();
    next[last] += 1;
    Some(next)
}

#[cfg(test)]
mod tests;
