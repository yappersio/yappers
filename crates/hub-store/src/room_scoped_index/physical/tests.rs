//! The mapping against a plain ordered model: every read kind of every
//! consolidated table returns exactly its own logical rows, in logical order,
//! beside adversarial neighbours -- the other tables' rows under the same
//! owners (the admission's heads, tips and revisions among them), rows under
//! tags nobody registered and keys too short for a tag.

use std::collections::{BTreeMap, BTreeSet};

use redb::{ReadableDatabase, TableHandle};

use super::*;
use crate::{RoomScopedIndexDelta, RoomScopedIndexTable, Store};

/// The consolidated tables and their logical key lengths.
const MAPPED: [(RoomScopedIndexTable, usize); 15] = [
    (RoomScopedIndexTable::Content, 32),
    (RoomScopedIndexTable::Messages, 32),
    (RoomScopedIndexTable::ThreadOf, 32),
    (RoomScopedIndexTable::ThreadMessages, 104),
    (RoomScopedIndexTable::ThreadCounts, 64),
    (RoomScopedIndexTable::Timeline, 72),
    (RoomScopedIndexTable::UnreadCounters, 64),
    (RoomScopedIndexTable::MessageIds, 104),
    (RoomScopedIndexTable::EpochContent, 64),
    (RoomScopedIndexTable::AppUpdateQueue, 72),
    (RoomScopedIndexTable::AppUpdateLog, 72),
    (RoomScopedIndexTable::AppPace, 77),
    (RoomScopedIndexTable::ChainPositions, 108),
    (RoomScopedIndexTable::ChainTimes, 84),
    (RoomScopedIndexTable::Chains, 68),
];

/// The admission's own rows in [`CHAIN_ROWS`] and their key lengths.
const ADMISSION_ROWS: [(PhysicalTable, usize); 3] =
    [(HEAD_ROWS, 64), (AUTHOR_TIP_ROWS, 100), (REVISION_ROWS, 32)];

/// Bytes keys and bounds are drawn from: every registered tag, its
/// neighbours and both extremes, so a key's own bytes look like tags.
const ALPHABET: [u8; 13] = [
    0x00, 0x0f, 0x10, 0x11, 0x12, 0x13, 0x14, 0x15, 0x16, 0x17, 0x18, 0x20, 0xff,
];

type Model = BTreeMap<Vec<u8>, Vec<u8>>;

/// A small deterministic generator (xorshift64).
struct Draw(u64);

impl Draw {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }

    fn below(&mut self, bound: usize) -> usize {
        (self.next() % bound as u64) as usize
    }

    fn byte(&mut self) -> u8 {
        ALPHABET[self.below(ALPHABET.len())]
    }

    /// One of a few owners, two of them equal but for their last byte and
    /// every one of them made of tag-like bytes.
    fn owner(&mut self) -> [u8; OWNER_BYTES] {
        let mut owner = [ALPHABET[self.below(4) + 1]; OWNER_BYTES];
        if self.below(3) == 0 {
            owner[OWNER_BYTES - 1] = self.byte();
        }
        owner
    }

    fn key(&mut self, length: usize) -> Vec<u8> {
        let mut key = self.owner().to_vec();
        key.extend((OWNER_BYTES..length).map(|_| self.byte()));
        key
    }

    /// A bound or prefix of any length, shorter and longer than an owner,
    /// usually starting with one.
    fn bound(&mut self, key_length: usize) -> Vec<u8> {
        let lengths = [0, 1, 16, 31, 32, 33, 40, key_length, key_length + 3];
        let length = lengths[self.below(lengths.len())];
        let mut bound = if self.below(4) == 0 {
            Vec::new()
        } else {
            self.owner().to_vec()
        };
        bound.resize_with(length.min(bound.len()), || 0);
        bound.extend((bound.len()..length).map(|_| self.byte()));
        bound
    }

    fn limit(&mut self) -> usize {
        [0, 1, 2, 7, 65, usize::MAX][self.below(6)]
    }
}

fn holds_bounds(key: &[u8], start: Bound<&[u8]>, end: Bound<&[u8]>) -> bool {
    let above = match start {
        Bound::Included(start) => key >= start,
        Bound::Excluded(start) => key > start,
        Bound::Unbounded => true,
    };
    let below = match end {
        Bound::Included(end) => key <= end,
        Bound::Excluded(end) => key < end,
        Bound::Unbounded => true,
    };
    above && below
}

fn slice(bound: &Bound<Vec<u8>>) -> Bound<&[u8]> {
    match bound {
        Bound::Included(bound) => Bound::Included(bound.as_slice()),
        Bound::Excluded(bound) => Bound::Excluded(bound.as_slice()),
        Bound::Unbounded => Bound::Unbounded,
    }
}

fn logical_key(physical: PhysicalTable, row: Result<Row<'_>, StoreError>) -> Vec<u8> {
    physical.logical(row.unwrap().0.value()).into_owned()
}

fn model_range(model: &Model, start: &[u8], end: &[u8], limit: usize, reverse: bool) -> Model {
    let rows = model
        .iter()
        .filter(|(key, _)| holds_bounds(key, Bound::Included(start), Bound::Included(end)));
    let rows: Vec<_> = if reverse {
        rows.rev().take(limit).collect()
    } else {
        rows.take(limit).collect()
    };
    rows.into_iter()
        .map(|(key, value)| (key.clone(), value.clone()))
        .collect()
}

fn as_model(rows: Vec<crate::OwnedRow>) -> Model {
    rows.into_iter().collect()
}

/// Each consolidated table's model, committed to `store` through the
/// index's own writes, with rows deleted and overwritten by a second
/// commit; and the adversarial neighbours written straight into the
/// physical tables.
fn seeded(store: &Store, draw: &mut Draw) -> BTreeMap<RoomScopedIndexTable, Model> {
    let mut models: BTreeMap<RoomScopedIndexTable, Model> = BTreeMap::new();
    let mut first = RoomScopedIndexDelta::default();
    for (table, length) in MAPPED {
        let model = models.entry(table).or_default();
        for index in 0..80_u32 {
            let key = draw.key(length);
            let value = index.to_be_bytes().to_vec();
            first.put(table, &key, &value);
            model.insert(key, value);
        }
    }
    store.commit_room_scoped_index(&first).unwrap();
    let mut second = RoomScopedIndexDelta::default();
    for (table, model) in &mut models {
        let keys: Vec<_> = model.keys().cloned().collect();
        for (index, key) in keys.into_iter().enumerate() {
            match index % 5 {
                0 => {
                    second.delete(*table, &key);
                    model.remove(&key);
                }
                1 => {
                    second.put(*table, &key, b"overwritten");
                    model.insert(key, b"overwritten".to_vec());
                }
                _ => {}
            }
        }
    }
    store.commit_room_scoped_index(&second).unwrap();

    let mut registered: BTreeMap<String, BTreeSet<u8>> = BTreeMap::new();
    for (table, _) in MAPPED {
        let physical = table.physical();
        registered
            .entry(physical.definition().name().to_owned())
            .or_default()
            .insert(physical.tag.unwrap());
    }
    let write = store.database().begin_write().unwrap();
    {
        let mut chain_rows = write.open_table(CHAIN_ROWS).unwrap();
        for (physical, length) in ADMISSION_ROWS {
            for _ in 0..20 {
                physical
                    .insert(&mut chain_rows, &draw.key(length), b"admission")
                    .unwrap();
            }
        }
    }
    for definition in [OP_ROWS, POSTINGS, CHAIN_ROWS] {
        let mut open = write.open_table(definition).unwrap();
        for tag in ALPHABET {
            if registered[definition.name()].contains(&tag) {
                continue;
            }
            for _ in 0..12 {
                let mut key = draw.owner().to_vec();
                key.push(tag);
                key.extend((0..draw.below(80)).map(|_| draw.byte()));
                open.insert(key.as_slice(), b"neighbour".as_slice())
                    .unwrap();
            }
        }
        for _ in 0..6 {
            let owner = draw.owner();
            open.insert(owner.as_slice(), b"no tag".as_slice()).unwrap();
            open.insert(&owner[..OWNER_BYTES - 1], b"too short".as_slice())
                .unwrap();
        }
    }
    write.commit().unwrap();
    models
}

/// Every read kind of every consolidated table, against its model: point
/// gets, inclusive ranges in both directions, bounded ranges, prefixes and
/// the whole table, with bounds and prefixes shorter and longer than an
/// owner.
#[test]
fn each_tag_reads_exactly_its_own_rows_in_logical_order() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(Some(dir.path())).unwrap();
    let mut draw = Draw(0x9e37_79b9_7f4a_7c15);
    let models = seeded(&store, &mut draw);
    for (table, length) in MAPPED {
        let model = &models[&table];
        assert_eq!(
            as_model(
                store
                    .room_scoped_index_range(table, &[], &[u8::MAX; 256], usize::MAX)
                    .unwrap()
            ),
            *model,
            "{table:?} whole table"
        );
        for _ in 0..150 {
            let key = match model.keys().nth(draw.below(model.len() + 8)) {
                Some(key) => key.clone(),
                None => draw.key(length),
            };
            assert_eq!(
                store.room_scoped_index_get(table, &key).unwrap(),
                model.get(&key).cloned(),
                "{table:?} get"
            );

            let start = draw.bound(length);
            let end = draw.bound(length);
            let limit = draw.limit();
            let forward = store
                .room_scoped_index_range(table, &start, &end, limit)
                .unwrap();
            assert_eq!(
                forward,
                model_range(model, &start, &end, limit, false)
                    .into_iter()
                    .collect::<Vec<_>>(),
                "{table:?} range {start:?}..={end:?} limit {limit}"
            );
            let reverse = store
                .room_scoped_index_range_reverse(table, &start, &end, limit)
                .unwrap();
            assert_eq!(
                reverse,
                model_range(model, &start, &end, limit, true)
                    .into_iter()
                    .rev()
                    .collect::<Vec<_>>(),
                "{table:?} reverse {start:?}..={end:?} limit {limit}"
            );
            let bounded = store
                .room_scoped_index_range_bounded(table, &start, &end, limit, usize::MAX)
                .unwrap();
            assert_eq!(
                bounded,
                model_range(model, &start, &end, limit.min(65), false)
                    .into_iter()
                    .collect::<Vec<_>>(),
                "{table:?} bounded {start:?}..={end:?} limit {limit}"
            );

            let prefix = draw.bound(length);
            let limit = draw.limit();
            let expected: Vec<_> = model
                .iter()
                .filter(|(key, _)| key.starts_with(&prefix))
                .take(limit.min(65))
                .map(|(key, value)| (key.clone(), value.clone()))
                .collect();
            assert_eq!(
                store
                    .room_scoped_index_prefix_bounded(table, &prefix, limit, usize::MAX)
                    .unwrap(),
                expected,
                "{table:?} prefix {prefix:?} limit {limit}"
            );
        }
    }
}

/// A read's byte budget counts logical keys, as it did before the tag: a
/// page that fits exactly with logical lengths still fits.
#[test]
fn read_budgets_count_logical_key_bytes() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(Some(dir.path())).unwrap();
    let table = RoomScopedIndexTable::Content;
    let mut delta = RoomScopedIndexDelta::default();
    delta.put(table, &[1; 32], &[7; 8]);
    delta.put(table, &[2; 32], &[7; 8]);
    store.commit_room_scoped_index(&delta).unwrap();
    let exact = 2 * (32 + 8);
    assert_eq!(
        store
            .room_scoped_index_range_bounded(table, &[], &[u8::MAX; 32], 8, exact)
            .unwrap()
            .len(),
        2
    );
    assert!(
        store
            .room_scoped_index_range_bounded(table, &[], &[u8::MAX; 32], 8, exact - 1)
            .is_err()
    );
    assert_eq!(
        store
            .room_scoped_index_prefix_bounded(table, &[], 8, exact)
            .unwrap()
            .len(),
        2
    );
    assert!(
        store
            .room_scoped_index_prefix_bounded(table, &[], 8, exact - 1)
            .is_err()
    );
}

/// [`PhysicalTable::range`] with exclusive and open bounds, and its first
/// and last rows, against the model.
#[test]
fn exclusive_and_open_bounds_and_last_rows_match_the_model() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(Some(dir.path())).unwrap();
    let mut draw = Draw(0x2545_f491_4f6c_dd1d);
    let models = seeded(&store, &mut draw);
    let read = store.database().begin_read().unwrap();
    for (table, length) in MAPPED {
        let model = &models[&table];
        let physical = table.physical();
        let rows = read.open_table(physical.definition()).unwrap();
        for _ in 0..150 {
            let mut low = draw.bound(length);
            let mut high = draw.bound(length);
            if low > high {
                std::mem::swap(&mut low, &mut high);
            }
            let pick = |draw: &mut Draw, bound: &[u8]| -> Bound<Vec<u8>> {
                match draw.below(3) {
                    0 => Bound::Included(bound.to_vec()),
                    1 if low != high => Bound::Excluded(bound.to_vec()),
                    _ => Bound::Unbounded,
                }
            };
            let start = pick(&mut draw, &low);
            let end = pick(&mut draw, &high);
            let expected: Vec<&Vec<u8>> = model
                .keys()
                .filter(|key| holds_bounds(key, slice(&start), slice(&end)))
                .collect();
            let logical = |row| logical_key(physical, row);
            let found: Vec<Vec<u8>> = physical
                .range(&rows, slice(&start), slice(&end))
                .unwrap()
                .map(logical)
                .collect();
            assert_eq!(
                found.iter().collect::<Vec<_>>(),
                expected,
                "{table:?} {start:?}..{end:?}"
            );
            let mut range = physical.range(&rows, slice(&start), slice(&end)).unwrap();
            assert_eq!(
                range.next().map(logical).as_ref(),
                expected.first().copied()
            );
            let mut range_back = physical.range(&rows, slice(&start), slice(&end)).unwrap();
            assert_eq!(
                range_back.next_back().map(logical).as_ref(),
                expected.last().copied(),
                "{table:?} last of {start:?}..{end:?}"
            );
        }
    }
}

/// The mapping itself: the tag goes right after the owner and comes off
/// again, bounds shorter than an owner stay as they are, and a table
/// stored alone keeps every key.
#[test]
fn stored_keys_carry_the_tag_after_their_owner() {
    let tagged = PhysicalTable::tagged(POSTINGS, POSTING_MESSAGE_IDS);
    let mut logical = vec![3; OWNER_BYTES];
    logical.extend([9, 8, 7]);
    let stored = tagged.key(&logical).unwrap().into_owned();
    assert_eq!(&stored[..OWNER_BYTES], &logical[..OWNER_BYTES]);
    assert_eq!(stored[OWNER_BYTES], POSTING_MESSAGE_IDS);
    assert_eq!(&stored[OWNER_BYTES + 1..], &[9, 8, 7]);
    assert!(tagged.holds(&stored));
    assert_eq!(tagged.logical(&stored), logical.as_slice());
    assert_eq!(tagged.logical_len(&stored), logical.len());
    let owner_only = tagged.key(&[3; OWNER_BYTES]).unwrap().into_owned();
    assert_eq!(owner_only.len(), OWNER_BYTES + 1);
    assert_eq!(tagged.key(&[3; OWNER_BYTES - 1]), None);
    assert_eq!(tagged.bound(&[3; 5]), [3_u8; 5].as_slice());
    assert_eq!(tagged.bound(&logical), stored.as_slice());
    assert!(!tagged.holds(&[3; OWNER_BYTES]));
    assert!(
        !tagged.holds(
            &PhysicalTable::tagged(POSTINGS, POSTING_TIMELINE)
                .key(&logical)
                .unwrap()
        )
    );

    let alone = RoomScopedIndexTable::Touches.physical();
    assert_eq!(alone.key(b"any").unwrap(), b"any".as_slice());
    assert_eq!(alone.bound(&logical), logical.as_slice());
    assert!(alone.holds(b""));
    assert_eq!(alone.logical(&logical), logical.as_slice());
    assert_eq!(alone.logical_len(&logical), logical.len());

    assert_eq!(successor(&[1, 2, 0xff, 0xff]), Some(vec![1, 3]));
    assert_eq!(successor(&[0xff, 0xff]), None);
    assert_eq!(successor(&[]), None);
}

/// A consolidated table refuses to store a key shorter than an owner; a
/// read or a delete of one finds nothing.
#[test]
fn a_consolidated_table_refuses_a_key_shorter_than_its_owner() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(Some(dir.path())).unwrap();
    let mut delta = RoomScopedIndexDelta::default();
    delta.put(RoomScopedIndexTable::Content, b"short", b"value");
    assert!(store.commit_room_scoped_index(&delta).is_err());
    assert_eq!(
        store
            .room_scoped_index_get(RoomScopedIndexTable::Content, b"short")
            .unwrap(),
        None
    );
    let mut delete = RoomScopedIndexDelta::default();
    delete.delete(RoomScopedIndexTable::Timeline, b"short");
    store.commit_room_scoped_index(&delete).unwrap();
}

/// No two logical tables share a place: a consolidated table's tags are
/// distinct, a table stored alone is the only one in its physical table,
/// and the design's tags are where it puts them.
#[test]
fn every_logical_table_has_its_own_place() {
    use RoomScopedIndexTable as T;
    let all = [
        T::ChainPositions,
        T::ChainTimes,
        T::LaneAnchors,
        T::AnchorTimes,
        T::Content,
        T::Chains,
        T::Lanes,
        T::Timeline,
        T::Messages,
        T::Touches,
        T::ChainTouches,
        T::MessageIds,
        T::EpochContent,
        T::AppUpdateQueue,
        T::AppUpdateLog,
        T::AppPace,
        T::KeyGrants,
        T::SealRecipients,
        T::KeyHistoryGrants,
        T::SealHolders,
        T::Fingerprints,
        T::Fallout,
        T::IndexMeta,
        T::Refusals,
        T::LateUnread,
        T::DecryptQueue,
        T::ReactionStates,
        T::ReactionReactors,
        T::ReactionChips,
        T::AttachmentRefs,
        T::MessagePayloadRefs,
        T::Mentions,
        T::AutoModFingerprints,
        T::ObjectReclaims,
        T::ObjectReferences,
        T::ObjectBudgets,
        T::UnreadCounters,
        T::Objectless,
        T::GovRecords,
        T::GovPositions,
        T::GovSubjects,
        T::GovDependents,
        T::GovFrontiers,
        T::GovChains,
        T::GovCheckpoints,
        T::GovAttestations,
        T::GovStubs,
    ];
    let mut places: BTreeMap<String, Vec<Option<u8>>> = BTreeMap::new();
    let admission = ADMISSION_ROWS.map(|(physical, _)| physical);
    for physical in all.map(T::physical).into_iter().chain(admission) {
        places
            .entry(physical.definition().name().to_owned())
            .or_default()
            .push(physical.tag);
    }
    for (name, tags) in &places {
        let distinct: BTreeSet<_> = tags.iter().collect();
        assert_eq!(distinct.len(), tags.len(), "{name}");
        assert!(
            tags.len() == 1 || tags.iter().all(Option::is_some),
            "{name} mixes a table stored alone with tagged ones"
        );
    }
    let place = |table: T| {
        let physical = table.physical();
        (physical.definition().name().to_owned(), physical.tag)
    };
    for (table, name, tag) in [
        (T::Content, "room_scoped_op_rows", 0x10),
        (T::Messages, "room_scoped_op_rows", 0x11),
        (T::Timeline, "room_scoped_postings", 0x10),
        (T::UnreadCounters, "room_scoped_postings", 0x11),
        (T::MessageIds, "room_scoped_postings", 0x12),
        (T::EpochContent, "room_scoped_postings", 0x20),
        (T::ChainPositions, "room_scoped_chain_rows", 0x10),
        (T::ChainTimes, "room_scoped_chain_rows", 0x11),
        (T::Chains, "room_scoped_chain_rows", 0x20),
    ] {
        assert_eq!(place(table), (name.to_owned(), Some(tag)), "{table:?}");
    }
    for (physical, tag) in [
        (HEAD_ROWS, 0x21),
        (AUTHOR_TIP_ROWS, 0x22),
        (REVISION_ROWS, 0x30),
    ] {
        assert_eq!(physical.definition().name(), "room_scoped_chain_rows");
        assert_eq!(physical.tag, Some(tag));
    }
}
