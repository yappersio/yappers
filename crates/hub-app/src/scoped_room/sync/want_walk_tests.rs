//! [`super::WantWalk`] over a scope longer than the reducer's work limit: a
//! 5,000-member Space's governance, an owner chain of invites with each
//! member's acceptance resting on one.

use std::collections::{BTreeMap, HashSet};

use hub_core::ids::RoomOperationId;

use super::{SCOPED_SYNC_WANT_ANSWER_OPERATIONS, SCOPED_SYNC_WANT_WALK_READS, WantWalk};

fn id(index: u32, tail: u8) -> RoomOperationId {
    let mut bytes = [tail; 32];
    bytes[..4].copy_from_slice(&index.to_be_bytes());
    RoomOperationId::from_bytes(bytes)
}

/// Every page reads at most the walk's bound, sends only what the peer
/// holds all the parents of, and the pages together send the whole scope:
/// 5,100 invites in one chain, each accepted by a record resting on it, the
/// newest acceptance asked for.
#[test]
fn a_scope_past_the_work_limit_goes_over_bounded_pages_ancestors_first() {
    const MEMBERS: u32 = 5_100;
    let mut parents: BTreeMap<RoomOperationId, Vec<RoomOperationId>> = BTreeMap::new();
    for index in 0..MEMBERS {
        let invite = id(index, 1);
        let previous = index.checked_sub(1).map(|before| vec![id(before, 2)]);
        parents.insert(invite, previous.unwrap_or_default());
        // The next invite rests on this one's acceptance.
        parents.insert(id(index, 2), vec![invite]);
    }
    let total = parents.len();
    assert!(total > hub_room::MAX_SCOPED_LOG_ACTIONS);
    let head = id(MEMBERS - 1, 2);

    let mut walk = WantWalk::default();
    let mut held: HashSet<RoomOperationId> = HashSet::new();
    let mut pages = 0;
    loop {
        pages += 1;
        assert!(pages < 1_000, "the walk makes progress");
        // The peer asks again for the head it still lacks.
        if !held.contains(&head) {
            walk.seed(head, parents[&head].clone());
        }
        let known = |operation: &RoomOperationId| held.contains(operation);
        let read = walk
            .advance(
                |operation| Ok::<_, ()>(parents.get(&operation).cloned()),
                known,
                SCOPED_SYNC_WANT_WALK_READS,
            )
            .unwrap();
        assert!(
            read <= SCOPED_SYNC_WANT_WALK_READS,
            "page {pages} read {read}"
        );
        let (page, more) = walk.page(known, SCOPED_SYNC_WANT_ANSWER_OPERATIONS);
        assert!(page.len() <= SCOPED_SYNC_WANT_ANSWER_OPERATIONS);
        for operation in page {
            assert!(
                parents[&operation]
                    .iter()
                    .all(|parent| held.contains(parent)),
                "page {pages} sent an operation before its parents"
            );
            assert!(held.insert(operation), "sent twice");
        }
        if !more {
            break;
        }
    }
    assert_eq!(held.len(), total, "the peer ends with the whole scope");
    assert!(pages > total / SCOPED_SYNC_WANT_ANSWER_OPERATIONS);
}

/// What the peer already holds is never walked below or sent, and an asked
/// operation goes even when the walk settled it before.
#[test]
fn the_walk_stops_at_what_the_peer_holds_and_resends_what_is_asked() {
    let parents: BTreeMap<RoomOperationId, Vec<RoomOperationId>> = (0..10_u32)
        .map(|index| {
            let previous = index.checked_sub(1).map(|before| id(before, 1));
            (id(index, 1), previous.into_iter().collect())
        })
        .collect();
    let held: HashSet<RoomOperationId> = (0..7).map(|index| id(index, 1)).collect();
    let known = |operation: &RoomOperationId| held.contains(operation);
    let mut walk = WantWalk::default();
    walk.seed(id(9, 1), parents[&id(9, 1)].clone());
    let read = walk
        .advance(
            |operation| Ok::<_, ()>(parents.get(&operation).cloned()),
            known,
            100,
        )
        .unwrap();
    assert_eq!(
        read, 2,
        "it reads the two the peer lacks, and nothing it holds"
    );
    let (page, more) = walk.page(known, 100);
    assert_eq!(page, vec![id(7, 1), id(8, 1), id(9, 1)]);
    assert!(!more);

    let mut sent = held.clone();
    sent.extend(page);
    let known = |operation: &RoomOperationId| sent.contains(operation) && *operation != id(9, 1);
    walk.seed(id(9, 1), parents[&id(9, 1)].clone());
    let (page, _) = walk.page(known, 100);
    assert_eq!(page, vec![id(9, 1)], "the asked one goes again");
}

/// A peer asking again and again for heads still being walked, or not
/// walked from yet, adds nothing to the walk's queues.
#[test]
fn asking_again_for_the_same_heads_keeps_the_queues_the_same_size() {
    let parents: BTreeMap<RoomOperationId, Vec<RoomOperationId>> = (0..2_000_u32)
        .map(|index| {
            let previous = index.checked_sub(1).map(|before| id(before, 1));
            (id(index, 1), previous.into_iter().collect())
        })
        .collect();
    let heads = [id(1_999, 1), id(1_500, 1)];
    let known = |_: &RoomOperationId| false;
    let mut walk = WantWalk::default();
    for head in heads {
        walk.seed(head, parents[&head].clone());
    }
    walk.advance(
        |operation| Ok::<_, ()>(parents.get(&operation).cloned()),
        known,
        10,
    )
    .unwrap();
    let sizes = (walk.seeds.len(), walk.path.len(), walk.ready.len());
    for _ in 0..1_000 {
        for head in heads {
            walk.seed(head, parents[&head].clone());
        }
    }
    assert_eq!((walk.seeds.len(), walk.path.len(), walk.ready.len()), sizes);
    assert_eq!(
        walk.seeds.len(),
        1,
        "the head on the path adds nothing, the one not walked from yet is queued once"
    );
}
