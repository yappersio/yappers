//! The account's Space directory (ADR 0055 plan slice S37a, owner decision
//! 61): which Spaces the account belongs to, as navigation data every device
//! of the account learns through account sync. The Space's own operations
//! remain the only membership authority.
//!
//! The fold is a set of membership incarnations: an incarnation is live
//! once a `SPACE_DIRECTORY_JOINED` record names it and until a
//! `SPACE_DIRECTORY_LEFT` record names it. A rejoin is a new incarnation, but
//! a joined record that names a left record of its incarnation
//! (`relists_left`) lists it again over that record and every one no later
//! by `(created_at_ms, operation_id)`: the explicit rejoin of a Space the
//! directory hid while the Space's own governance still held the account a
//! member there -- a directory LEFT is a local view and never outlives a live
//! incarnation (deep audit 2026-11-12, H1). Naming the record it overrides,
//! the joined record had seen it, so a joined record concurrent with a leave
//! never revives it. The fold reads no causal parents and is commutative, so
//! any delivery order of the same records reduces to the same directory. Left records of one
//! incarnation with the same signed time and reason are one leave (a re-signed copy, H22): a
//! joined record that names one of them relists all of them. Two genuinely separate leaves of one
//! incarnation in the same millisecond with the same reason (two devices leaving at once) fold as
//! one too; both end the same incarnation the same way, so naming either relists the leave they
//! made together. When several joined records name one incarnation,
//! the latest by `(created_at_ms, operation_id)` supplies its bootstrap hints
//! and the earliest `created_at_ms` its join time: when the account first
//! recorded it.
//!
//! The fold never fails (P-SPACE-SCALE R-SPACE-4): past
//! [`SPACE_DIRECTORY_ROOMS`] live incarnations, which devices of the account
//! recording at once can reach together, it keeps the newest by `(join time
//! descending, room_id, membership_operation_id)` and drops the rest. That
//! order reads only signed record times and ids, so every device keeps the
//! same ones. A dropped incarnation loses only its "needs sync" on a device
//! that does not hold its Space: a held Space is listed from its own
//! governance.

use std::{
    cmp::Ordering,
    collections::{BTreeMap, BTreeSet},
};

use hub_core::{
    domain::SpaceDirectoryBootstrap,
    ids::{AccountId, OperationId, RoomId, RoomOperationId},
    limits::SPACE_DIRECTORY_ROOMS,
    view::SpaceDirectoryView,
};

use crate::domain::{DecodedDomainBody, DecodedDomainOperation};

/// One directory incarnation: its room and membership incarnation.
type Incarnation = (RoomId, RoomOperationId);
/// Orders joined records naming one incarnation: `(created_at_ms,
/// operation_id)`.
type JoinedRank = (u64, OperationId);

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SpaceDirectoryReduction {
    entries: Vec<SpaceDirectoryView>,
    /// Each incarnation a left record ended, with its latest left record.
    left: BTreeMap<Incarnation, JoinedRank>,
    dropped: BTreeSet<Incarnation>,
    /// The latest record's time: the directory's revision.
    revision: u64,
}

impl SpaceDirectoryReduction {
    /// The time of the latest joined or left record folded: the directory's revision, which
    /// grows with every record whatever it changed.
    #[must_use]
    pub const fn revision(&self) -> u64 {
        self.revision
    }

    /// The live incarnations the directory keeps, at most
    /// [`SPACE_DIRECTORY_ROOMS`], sorted and unique by `(room_id,
    /// membership_operation_id)`.
    #[must_use]
    pub fn entries(&self) -> &[SpaceDirectoryView] {
        &self.entries
    }

    /// Whether a `SPACE_DIRECTORY_LEFT` record ended `membership_operation_id`
    /// of `room_id`, and no later joined record listed it again (see the
    /// module doc).
    #[must_use]
    pub fn has_left(&self, room_id: RoomId, membership_operation_id: RoomOperationId) -> bool {
        self.left.contains_key(&(room_id, membership_operation_id))
    }

    /// The latest left record of `membership_operation_id` of `room_id`,
    /// while it keeps the incarnation left: the record a joined record names
    /// to list it again (see the module doc).
    #[must_use]
    pub fn latest_left(
        &self,
        room_id: RoomId,
        membership_operation_id: RoomOperationId,
    ) -> Option<OperationId> {
        self.left
            .get(&(room_id, membership_operation_id))
            .map(|(_, operation_id)| *operation_id)
    }

    /// When the latest left record of `membership_operation_id` of `room_id`
    /// was created, while it keeps the incarnation left: a joined record
    /// lists it again only if it had seen that record (see the module doc).
    #[must_use]
    pub fn latest_left_at_ms(
        &self,
        room_id: RoomId,
        membership_operation_id: RoomOperationId,
    ) -> Option<u64> {
        self.left
            .get(&(room_id, membership_operation_id))
            .map(|(created_at_ms, _)| *created_at_ms)
    }

    /// Rooms with proven LEFT records and no live incarnation, including live
    /// incarnations omitted from `entries` by the directory's display bound.
    /// Absence from the list alone is never evidence of departure.
    pub fn departed_rooms(&self) -> BTreeSet<RoomId> {
        let live: BTreeSet<_> = self
            .entries
            .iter()
            .map(|entry| entry.room_id)
            .chain(self.dropped.iter().map(|(room, _)| *room))
            .collect();
        self.left
            .keys()
            .map(|(room, _)| *room)
            .filter(|room| !live.contains(room))
            .collect()
    }

    /// Point proof for hot readers: no live incarnation (listed or dropped),
    /// plus an explicit LEFT record, without allocating the lifetime room sets.
    pub fn is_departed(&self, room: RoomId) -> bool {
        let incarnations = (room, RoomOperationId::from_bytes([0; 32]))
            ..=(room, RoomOperationId::from_bytes([u8::MAX; 32]));
        self.entries
            .binary_search_by_key(&room, |entry| entry.room_id)
            .is_err()
            && self.dropped.range(incarnations.clone()).next().is_none()
            && self.left.range(incarnations).next().is_some()
    }

    /// How many live incarnations the fold dropped past
    /// [`SPACE_DIRECTORY_ROOMS`] (see the module doc).
    #[must_use]
    pub fn dropped(&self) -> usize {
        self.dropped.len()
    }

    /// Whether `membership_operation_id` of `room_id` is live but dropped
    /// past [`SPACE_DIRECTORY_ROOMS`]: a joined record names it, so another
    /// one would change nothing.
    #[must_use]
    pub fn is_dropped(&self, room_id: RoomId, membership_operation_id: RoomOperationId) -> bool {
        self.dropped.contains(&(room_id, membership_operation_id))
    }
}

/// One account-core record the fold reads, stripped to what it needs.
#[derive(Clone, Debug, PartialEq, Eq)]
enum DirectoryRecord {
    Joined {
        incarnation: Incarnation,
        rank: JoinedRank,
        bootstrap: SpaceDirectoryBootstrap,
        relists_left: Option<OperationId>,
    },
    Left {
        incarnation: Incarnation,
        rank: JoinedRank,
        reason: u16,
    },
}

/// Folds `account_id`'s own directory records among `operations` into its
/// live Space directory, keeping the newest [`SPACE_DIRECTORY_ROOMS`] live
/// incarnations (see the module doc).
#[must_use]
pub fn reduce_space_directory(
    account_id: AccountId,
    operations: &[DecodedDomainOperation],
) -> SpaceDirectoryReduction {
    fold_directory(operations.iter().filter_map(|operation| {
        let unsigned = &operation.operation().unsigned;
        if unsigned.id_body.account_id != account_id {
            return None;
        }
        match operation.body() {
            DecodedDomainBody::SpaceDirectoryJoined(joined) => Some(DirectoryRecord::Joined {
                incarnation: (joined.room_id, joined.membership_operation_id),
                rank: (unsigned.id_body.created_at_ms, unsigned.operation_id),
                bootstrap: joined.bootstrap.clone(),
                relists_left: joined.ext.relists_left,
            }),
            DecodedDomainBody::SpaceDirectoryLeft(left) => Some(DirectoryRecord::Left {
                incarnation: (left.room_id, left.membership_operation_id),
                rank: (unsigned.id_body.created_at_ms, unsigned.operation_id),
                reason: left.reason.code(),
            }),
            _ => None,
        }
    }))
}

fn fold_directory(records: impl IntoIterator<Item = DirectoryRecord>) -> SpaceDirectoryReduction {
    let mut joined = BTreeMap::<Incarnation, (JoinedRank, SpaceDirectoryBootstrap)>::new();
    let mut first_joined = BTreeMap::<Incarnation, u64>::new();
    let mut latest_left = BTreeMap::<Incarnation, JoinedRank>::new();
    let mut left_records = BTreeMap::<OperationId, (Incarnation, JoinedRank, u16)>::new();
    // The newest record of each leave: Left records of one incarnation, signed time and reason.
    let mut leaves = BTreeMap::<(Incarnation, u64, u16), JoinedRank>::new();
    let mut relisted = Vec::<(Incarnation, OperationId)>::new();
    let mut revision = 0_u64;
    for record in records {
        match record {
            DirectoryRecord::Joined {
                incarnation,
                rank,
                bootstrap,
                relists_left,
            } => {
                revision = revision.max(rank.0);
                relisted.extend(relists_left.map(|left| (incarnation, left)));
                let first = first_joined.entry(incarnation).or_insert(rank.0);
                *first = (*first).min(rank.0);
                let newer = joined
                    .get(&incarnation)
                    .is_none_or(|(current, _)| rank > *current);
                if newer {
                    joined.insert(incarnation, (rank, bootstrap));
                }
            }
            DirectoryRecord::Left {
                incarnation,
                rank,
                reason,
            } => {
                revision = revision.max(rank.0);
                let latest = latest_left.entry(incarnation).or_insert(rank);
                *latest = (*latest).max(rank);
                left_records.insert(rank.1, (incarnation, rank, reason));
                let leave = leaves.entry((incarnation, rank.0, reason)).or_insert(rank);
                *leave = (*leave).max(rank);
            }
        }
    }
    // The latest left record of each incarnation a joined record named.
    let mut relisted_through = BTreeMap::<Incarnation, JoinedRank>::new();
    for (incarnation, left) in relisted {
        if let Some((left_incarnation, named, reason)) = left_records.get(&left)
            && *left_incarnation == incarnation
        {
            // Naming one record of a leave relists every record of it.
            let rank = &leaves[&(incarnation, named.0, *reason)];
            let through = relisted_through.entry(incarnation).or_insert(*rank);
            *through = (*through).max(*rank);
        }
    }
    // An incarnation stays left unless a joined record named its latest
    // left record (see the module doc).
    let left: BTreeMap<Incarnation, JoinedRank> = latest_left
        .into_iter()
        .filter(|(incarnation, latest)| {
            !joined.contains_key(incarnation)
                || relisted_through
                    .get(incarnation)
                    .is_none_or(|through| through < latest)
        })
        .collect();
    let mut entries = Vec::new();
    for (incarnation, (_, bootstrap)) in joined {
        if left.contains_key(&incarnation) {
            continue;
        }
        let (room_id, membership_operation_id) = incarnation;
        entries.push(SpaceDirectoryView {
            room_id,
            membership_operation_id,
            bootstrap,
            joined_at_ms: first_joined.get(&incarnation).copied().unwrap_or_default(),
        });
    }
    let mut dropped = BTreeSet::new();
    if entries.len() > SPACE_DIRECTORY_ROOMS {
        // The kept ones first, in no particular order, then the dropped.
        entries.select_nth_unstable_by(SPACE_DIRECTORY_ROOMS, newest_first);
        dropped = entries
            .split_off(SPACE_DIRECTORY_ROOMS)
            .into_iter()
            .map(|entry| (entry.room_id, entry.membership_operation_id))
            .collect();
        entries.sort_unstable_by_key(|entry| (entry.room_id, entry.membership_operation_id));
    }
    SpaceDirectoryReduction {
        entries,
        left,
        dropped,
        revision,
    }
}

/// The order the fold keeps live incarnations in past its bound: the latest
/// join time first, then by `(room_id, membership_operation_id)`, unique per
/// incarnation, so it is total.
fn newest_first(first: &SpaceDirectoryView, second: &SpaceDirectoryView) -> Ordering {
    second.joined_at_ms.cmp(&first.joined_at_ms).then_with(|| {
        (first.room_id, first.membership_operation_id)
            .cmp(&(second.room_id, second.membership_operation_id))
    })
}

#[cfg(test)]
mod tests {
    use hub_core::ids::IrohEndpointId;

    use super::*;

    fn room(marker: u32) -> RoomId {
        let mut bytes = [0; 32];
        bytes[..4].copy_from_slice(&marker.to_be_bytes());
        RoomId::from_bytes(bytes)
    }

    fn incarnation(room_marker: u32, marker: u8) -> Incarnation {
        let membership_operation_id = RoomOperationId::from_bytes([marker; 32]);
        (room(room_marker), membership_operation_id)
    }

    fn hint(marker: u8) -> (AccountId, IrohEndpointId) {
        let endpoint_id = IrohEndpointId::from_bytes([marker; 32]);
        (AccountId::from_bytes([marker; 32]), endpoint_id)
    }

    /// A joined record; `hint_marker` 0 carries no hint.
    fn joined(room_marker: u32, marker: u8, at_ms: u64, hint_marker: u8) -> DirectoryRecord {
        let hints = if hint_marker == 0 {
            Vec::new()
        } else {
            vec![hint(hint_marker)]
        };
        DirectoryRecord::Joined {
            incarnation: incarnation(room_marker, marker),
            rank: (at_ms, OperationId::from_bytes([hint_marker; 32])),
            bootstrap: SpaceDirectoryBootstrap::new(hints).unwrap(),
            relists_left: None,
        }
    }

    /// A joined record at `at_ms` listing its incarnation again over the left
    /// record `left_at_ms` of it (see [`left_at`]).
    fn relisting(room_marker: u32, marker: u8, at_ms: u64, left_at_ms: u64) -> DirectoryRecord {
        DirectoryRecord::Joined {
            incarnation: incarnation(room_marker, marker),
            rank: (at_ms, OperationId::from_bytes([0xee; 32])),
            bootstrap: SpaceDirectoryBootstrap::new(Vec::new()).unwrap(),
            relists_left: Some(left_id(room_marker, marker, left_at_ms)),
        }
    }

    /// The id of the left record of an incarnation signed at `at_ms`.
    fn left_id(room_marker: u32, marker: u8, at_ms: u64) -> OperationId {
        let mut bytes = [0; 32];
        bytes[..4].copy_from_slice(&room_marker.to_be_bytes());
        bytes[4] = marker;
        bytes[5..13].copy_from_slice(&at_ms.to_be_bytes());
        OperationId::from_bytes(bytes)
    }

    /// A left record, signed after every joined record of these tests.
    fn left(room_marker: u32, marker: u8) -> DirectoryRecord {
        left_at(room_marker, marker, 1_000_000)
    }

    fn left_at(room_marker: u32, marker: u8, at_ms: u64) -> DirectoryRecord {
        DirectoryRecord::Left {
            incarnation: incarnation(room_marker, marker),
            rank: (at_ms, left_id(room_marker, marker, at_ms)),
            reason: 1,
        }
    }

    /// H22: a re-signed copy of a left record (same incarnation, time and reason, another id)
    /// is the same leave. A joined record naming the original relists the copy too, so every
    /// subset of {left, copy, relisting record} that holds the relisting record folds the
    /// incarnation live, whichever id ranks higher.
    #[test]
    fn a_relisting_record_relists_every_copy_of_the_left_record_it_names() {
        let original = left_at(1, 1, 500);
        for copy_marker in [0x00, 0xff] {
            let copy = DirectoryRecord::Left {
                incarnation: incarnation(1, 1),
                rank: (500, OperationId::from_bytes([copy_marker; 32])),
                reason: 1,
            };
            let rejoin = relisting(1, 1, 600, 500);
            for records in [
                vec![joined(1, 1, 10, 1), original.clone(), rejoin.clone()],
                vec![
                    joined(1, 1, 10, 1),
                    original.clone(),
                    copy.clone(),
                    rejoin.clone(),
                ],
            ] {
                let reduction = fold_directory(records);
                assert_eq!(live(&reduction), vec![incarnation(1, 1)]);
                assert!(!reduction.has_left(room(1), incarnation(1, 1).1));
            }
            // A left record of another reason at the same time is another leave.
            let other = DirectoryRecord::Left {
                incarnation: incarnation(1, 1),
                rank: (500, OperationId::from_bytes([0xff; 32])),
                reason: 2,
            };
            let reduction = fold_directory([
                joined(1, 1, 10, 1),
                original.clone(),
                other,
                relisting(1, 1, 600, 500),
            ]);
            assert!(reduction.has_left(room(1), incarnation(1, 1).1));
        }
    }

    fn live(reduction: &SpaceDirectoryReduction) -> Vec<Incarnation> {
        reduction
            .entries()
            .iter()
            .map(|entry| (entry.room_id, entry.membership_operation_id))
            .collect()
    }

    #[test]
    fn directory_fold_is_order_independent() {
        let records = [
            joined(1, 1, 10, 1),
            joined(2, 1, 20, 2),
            left(2, 1),
            joined(3, 1, 30, 3),
            joined(3, 1, 40, 4),
            left(4, 1),
        ];
        let expected = fold_directory(records.clone());
        assert_eq!(live(&expected), vec![incarnation(1, 1), incarnation(3, 1)]);
        // Every rotation of the records, and its reversal, reduces identically.
        for shift in 0..records.len() {
            let mut rotated = records.to_vec();
            rotated.rotate_left(shift);
            assert_eq!(fold_directory(rotated.clone()), expected);
            rotated.reverse();
            assert_eq!(fold_directory(rotated), expected);
        }
    }

    #[test]
    fn departure_requires_left_and_excludes_rejoined_and_dropped_live_incarnations() {
        let mut records = joined_rooms(1_100, u64::from);
        records.extend([
            left(1, 1),
            joined(1, 2, 0, 0),
            left(1_100, 1),
            left(2_000, 1),
        ]);
        let directory = fold_directory(records);
        assert!(directory.is_dropped(room(1), incarnation(1, 2).1));
        for (marker, expected) in [
            (1, false),
            (2, false),
            (1_100, true),
            (2_000, true),
            (2_001, false),
        ] {
            assert_eq!(directory.is_departed(room(marker)), expected);
            assert_eq!(directory.departed_rooms().contains(&room(marker)), expected);
        }
        assert_eq!(
            directory.departed_rooms(),
            BTreeSet::from([room(1_100), room(2_000)])
        );
        assert!(
            !directory.departed_rooms().contains(&room(2_001)),
            "unknown is not departed"
        );
    }

    #[test]
    fn duplicate_joined_records_keep_the_latest_hints_and_the_first_join_time() {
        let records = [
            joined(1, 1, 20, 2),
            joined(1, 1, 10, 1),
            joined(1, 1, 20, 2),
        ];
        let reduction = fold_directory(records);
        assert_eq!(reduction.entries().len(), 1);
        let entry = &reduction.entries()[0];
        assert_eq!(entry.joined_at_ms, 10);
        assert_eq!(entry.bootstrap.as_slice(), &[hint(2)]);
    }

    #[test]
    fn a_left_incarnation_stays_left_until_a_later_joined_record_lists_it_again() {
        let records = [left(1, 1), joined(1, 1, 10, 0), joined(1, 1, 30, 0)];
        let reduction = fold_directory(records);
        assert!(reduction.entries().is_empty());
        let first = RoomOperationId::from_bytes([1; 32]);
        assert!(reduction.has_left(room(1), first));

        let records = [joined(1, 1, 10, 0), left(1, 1), joined(1, 2, 40, 0)];
        let rejoined = fold_directory(records);
        assert_eq!(live(&rejoined), vec![incarnation(1, 2)]);
        let second = RoomOperationId::from_bytes([2; 32]);
        assert!(!rejoined.has_left(room(1), second));

        // A joined record that names the incarnation's latest left record
        // lists it again (an explicit rejoin while governance still holds it
        // live), in any order; a later joined record that names none, as a
        // concurrent one, does not, nor does one naming an older left record
        // while a later one stands.
        let relisted = [
            joined(1, 1, 10, 0),
            left_at(1, 1, 20),
            relisting(1, 1, 30, 20),
        ];
        let expected = fold_directory(relisted.clone());
        let mut reversed = relisted.to_vec();
        reversed.reverse();
        assert_eq!(fold_directory(reversed), expected);
        assert_eq!(live(&expected), vec![incarnation(1, 1)]);
        assert!(!expected.has_left(room(1), first));
        assert!(!expected.is_departed(room(1)));
        let unnamed = fold_directory([joined(1, 1, 10, 0), left_at(1, 1, 20), joined(1, 1, 30, 0)]);
        assert!(unnamed.has_left(room(1), first));
        let older = fold_directory([
            joined(1, 1, 10, 0),
            left_at(1, 1, 20),
            relisting(1, 1, 30, 20),
            left_at(1, 1, 40),
        ]);
        assert!(older.has_left(room(1), first));
        assert_eq!(older.latest_left(room(1), first), Some(left_id(1, 1, 40)));

        // Two live incarnations of one room are both listed until one ends.
        let both = [joined(1, 1, 10, 0), joined(1, 2, 40, 0)];
        let both = fold_directory(both);
        assert_eq!(live(&both), vec![incarnation(1, 1), incarnation(1, 2)]);
    }

    /// `count` joined records, one per room marker `1..=count`, each joined
    /// at `at_ms(marker)`.
    fn joined_rooms(count: u32, at_ms: impl Fn(u32) -> u64) -> Vec<DirectoryRecord> {
        (1..=count)
            .map(|marker| joined(marker, 1, at_ms(marker), 0))
            .collect()
    }

    #[test]
    fn room_limit_keeps_the_newest_and_never_fails() {
        let limit = u32::try_from(SPACE_DIRECTORY_ROOMS).unwrap();
        let at_limit = fold_directory(joined_rooms(limit, u64::from));
        assert_eq!(at_limit.entries().len(), SPACE_DIRECTORY_ROOMS);
        assert_eq!(at_limit.dropped(), 0);

        // 1,100 live Spaces, the later room joined later: the 1,024 newest
        // are kept, still sorted by incarnation, and the 76 oldest dropped.
        let mut records = joined_rooms(1_100, u64::from);
        let over = fold_directory(records.clone());
        let newest = (77..=1_100).map(|marker| incarnation(marker, 1));
        assert_eq!(live(&over), newest.collect::<Vec<_>>());
        assert_eq!(over.dropped(), 76);
        let first = RoomOperationId::from_bytes([1; 32]);
        assert!(over.is_dropped(room(76), first));
        assert!(!over.is_dropped(room(77), first));
        assert!(!over.has_left(room(76), first));

        // A leave makes room for the newest dropped one.
        records.push(left(1_100, 1));
        let after_leave = fold_directory(records);
        assert_eq!(after_leave.entries().len(), SPACE_DIRECTORY_ROOMS);
        assert_eq!(after_leave.dropped(), 75);
        assert!(!after_leave.is_dropped(room(76), first));
        assert_eq!(live(&after_leave)[0], incarnation(76, 1));

        // Equal join times keep the lowest incarnations.
        let tied = fold_directory(joined_rooms(1_100, |_| 1));
        let lowest = (1..=limit).map(|marker| incarnation(marker, 1));
        assert_eq!(live(&tied), lowest.collect::<Vec<_>>());
        assert_eq!(tied.dropped(), 76);
    }

    #[test]
    fn truncation_is_order_independent() {
        // Ties in join time, a later duplicate that must not move a join
        // time, and leaves on both sides of the bound.
        let mut records = joined_rooms(1_100, |marker| u64::from(marker % 300));
        records.extend((1..=40).map(|marker| joined(marker, 1, 5_000, 7)));
        records.extend((290..=310).map(|marker| left(marker, 1)));
        let expected = fold_directory(records.clone());
        assert_eq!(expected.entries().len(), SPACE_DIRECTORY_ROOMS);
        assert_eq!(expected.dropped(), 1_100 - 21 - SPACE_DIRECTORY_ROOMS);

        let mut reversed = records.clone();
        reversed.reverse();
        assert_eq!(fold_directory(reversed), expected);
        // A deterministic shuffle (Fisher-Yates over a fixed LCG).
        let mut state: u64 = 0x2545_f491_4f6c_dd1d;
        for round in 0..4 {
            let mut shuffled = records.clone();
            for index in (1..shuffled.len()).rev() {
                state = state
                    .wrapping_mul(6_364_136_223_846_793_005)
                    .wrapping_add(1_442_695_040_888_963_407 + round);
                let other = usize::try_from(state >> 33).unwrap() % (index + 1);
                shuffled.swap(index, other);
            }
            assert_eq!(fold_directory(shuffled), expected);
        }
    }
}
