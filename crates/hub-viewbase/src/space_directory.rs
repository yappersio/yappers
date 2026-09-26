//! The account's Space directory (ADR 0055 plan slice S37a, owner decision
//! 61): which Spaces the account belongs to, as navigation data every device
//! of the account learns through account sync. The Space's own operations
//! remain the only membership authority.
//!
//! The fold is a two-phase set of membership incarnations: an incarnation
//! is live once a `SPACE_DIRECTORY_JOINED` record names it and until a
//! `SPACE_DIRECTORY_LEFT` record names it, after which no joined record
//! revives it (a rejoin is a new incarnation). It reads no causal parents
//! and is commutative, so any delivery order of the same records reduces to
//! the same directory. When several joined records name one incarnation,
//! the latest by `(created_at_ms, operation_id)` supplies its bootstrap hints
//! and the earliest `created_at_ms` its join time: when the account first
//! recorded it.

use std::collections::{BTreeMap, BTreeSet};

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
    left: BTreeSet<Incarnation>,
}

impl SpaceDirectoryReduction {
    /// Every live incarnation, sorted and unique by `(room_id,
    /// membership_operation_id)`.
    #[must_use]
    pub fn entries(&self) -> &[SpaceDirectoryView] {
        &self.entries
    }

    /// Whether a `SPACE_DIRECTORY_LEFT` record ended `membership_operation_id`
    /// of `room_id`: no joined record can list that incarnation again.
    #[must_use]
    pub fn has_left(&self, room_id: RoomId, membership_operation_id: RoomOperationId) -> bool {
        self.left.contains(&(room_id, membership_operation_id))
    }
}

/// One account-core record the fold reads, stripped to what it needs.
#[derive(Clone, Debug, PartialEq, Eq)]
enum DirectoryRecord {
    Joined {
        incarnation: Incarnation,
        rank: JoinedRank,
        bootstrap: SpaceDirectoryBootstrap,
    },
    Left {
        incarnation: Incarnation,
    },
}

/// Folds `account_id`'s own directory records among `operations` into its
/// live Space directory, refusing more than [`SPACE_DIRECTORY_ROOMS`] live
/// incarnations rather than truncating.
pub fn reduce_space_directory(
    account_id: AccountId,
    operations: &[DecodedDomainOperation],
) -> Result<SpaceDirectoryReduction, SpaceDirectoryReduceError> {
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
            }),
            DecodedDomainBody::SpaceDirectoryLeft(left) => Some(DirectoryRecord::Left {
                incarnation: (left.room_id, left.membership_operation_id),
            }),
            _ => None,
        }
    }))
}

fn fold_directory(
    records: impl IntoIterator<Item = DirectoryRecord>,
) -> Result<SpaceDirectoryReduction, SpaceDirectoryReduceError> {
    let mut joined = BTreeMap::<Incarnation, (JoinedRank, SpaceDirectoryBootstrap)>::new();
    let mut first_joined = BTreeMap::<Incarnation, u64>::new();
    let mut left = BTreeSet::new();
    for record in records {
        match record {
            DirectoryRecord::Joined {
                incarnation,
                rank,
                bootstrap,
            } => {
                let first = first_joined.entry(incarnation).or_insert(rank.0);
                *first = (*first).min(rank.0);
                let newer = joined
                    .get(&incarnation)
                    .is_none_or(|(current, _)| rank > *current);
                if newer {
                    joined.insert(incarnation, (rank, bootstrap));
                }
            }
            DirectoryRecord::Left { incarnation } => {
                left.insert(incarnation);
            }
        }
    }
    let mut entries = Vec::new();
    for (incarnation, (_, bootstrap)) in joined {
        if left.contains(&incarnation) {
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
    if entries.len() > SPACE_DIRECTORY_ROOMS {
        return Err(SpaceDirectoryReduceError::RoomLimit {
            actual: entries.len(),
            limit: SPACE_DIRECTORY_ROOMS,
        });
    }
    Ok(SpaceDirectoryReduction { entries, left })
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum SpaceDirectoryReduceError {
    #[error("space directory exceeds its live incarnation limit: {actual} > {limit}")]
    RoomLimit { actual: usize, limit: usize },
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
        }
    }

    fn left(room_marker: u32, marker: u8) -> DirectoryRecord {
        DirectoryRecord::Left {
            incarnation: incarnation(room_marker, marker),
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
        let expected = fold_directory(records.clone()).unwrap();
        assert_eq!(live(&expected), vec![incarnation(1, 1), incarnation(3, 1)]);
        // Every rotation of the records, and its reversal, reduces identically.
        for shift in 0..records.len() {
            let mut rotated = records.to_vec();
            rotated.rotate_left(shift);
            assert_eq!(fold_directory(rotated.clone()).unwrap(), expected);
            rotated.reverse();
            assert_eq!(fold_directory(rotated).unwrap(), expected);
        }
    }

    #[test]
    fn duplicate_joined_records_keep_the_latest_hints_and_the_first_join_time() {
        let records = [
            joined(1, 1, 20, 2),
            joined(1, 1, 10, 1),
            joined(1, 1, 20, 2),
        ];
        let reduction = fold_directory(records).unwrap();
        assert_eq!(reduction.entries().len(), 1);
        let entry = &reduction.entries()[0];
        assert_eq!(entry.joined_at_ms, 10);
        assert_eq!(entry.bootstrap.as_slice(), &[hint(2)]);
    }

    #[test]
    fn a_left_incarnation_stays_left_and_a_rejoin_is_a_new_incarnation() {
        let records = [left(1, 1), joined(1, 1, 10, 0), joined(1, 1, 30, 0)];
        let reduction = fold_directory(records).unwrap();
        assert!(reduction.entries().is_empty());
        let first = RoomOperationId::from_bytes([1; 32]);
        assert!(reduction.has_left(room(1), first));

        let records = [joined(1, 1, 10, 0), left(1, 1), joined(1, 2, 40, 0)];
        let rejoined = fold_directory(records).unwrap();
        assert_eq!(live(&rejoined), vec![incarnation(1, 2)]);
        let second = RoomOperationId::from_bytes([2; 32]);
        assert!(!rejoined.has_left(room(1), second));

        // Two live incarnations of one room are both listed until one ends.
        let both = [joined(1, 1, 10, 0), joined(1, 2, 40, 0)];
        let both = fold_directory(both).unwrap();
        assert_eq!(live(&both), vec![incarnation(1, 1), incarnation(1, 2)]);
    }

    #[test]
    fn room_limit_fails_closed_without_truncation() {
        let at_limit = (1..=SPACE_DIRECTORY_ROOMS)
            .map(|marker| joined(u32::try_from(marker).unwrap(), 1, 1, 0))
            .collect::<Vec<_>>();
        assert_eq!(
            fold_directory(at_limit.clone()).unwrap().entries().len(),
            SPACE_DIRECTORY_ROOMS
        );

        let mut over_limit = at_limit;
        over_limit.push(joined(u32::MAX, 1, 1, 0));
        assert_eq!(
            fold_directory(over_limit.clone()),
            Err(SpaceDirectoryReduceError::RoomLimit {
                actual: SPACE_DIRECTORY_ROOMS + 1,
                limit: SPACE_DIRECTORY_ROOMS,
            })
        );

        // A left record brings the directory back under the limit.
        over_limit.push(left(1, 1));
        assert_eq!(
            fold_directory(over_limit).unwrap().entries().len(),
            SPACE_DIRECTORY_ROOMS
        );
    }
}
