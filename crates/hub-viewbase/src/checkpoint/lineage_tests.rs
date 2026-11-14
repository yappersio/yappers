//! Rule G (AP-5): a rotating checkpoint's generation lineage and its anchor window.
#![allow(clippy::unwrap_used)]
use super::*;

fn candidate(generation: u32, previous: Option<u8>) -> Candidate {
    Candidate {
        operation_id: OperationId::from_bytes([60; 32]),
        selector: (DeviceId::from_bytes([1; 32]), 1),
        source_seq: 1,
        checkpoint: AccountCheckpoint {
            version: WireVersion::new(),
            previous: previous.map(|marker| OperationId::from_bytes([marker; 32])),
            covered: BoundedVec::new(Vec::new()).unwrap(),
            current_count: 0,
            current_digest: [0; 32],
            ext: Default::default(),
        },
        core_generation: generation,
    }
}

#[test]
fn a_rotation_rests_on_a_held_previous_checkpoint_of_a_lower_generation() {
    let lineage = BTreeMap::from([(OperationId::from_bytes([50; 32]), 3)]);
    assert!(lineage_holds(&candidate(4, Some(50)), &lineage, 1));
    // A sibling that held newer containers it had not applied opens a later generation.
    assert!(lineage_holds(&candidate(6, Some(50)), &lineage, 1));
    assert!(!lineage_holds(&candidate(3, Some(50)), &lineage, 1));
    assert!(!lineage_holds(&candidate(2, Some(50)), &lineage, 1));
    assert!(!lineage_holds(&candidate(4, Some(77)), &lineage, 1));
    // A restart without a previous checkpoint is legal inside the window.
    assert!(lineage_holds(&candidate(2, None), &lineage, 1));
}

#[test]
fn the_anchor_window_admits_anchor_plus_1024_and_refuses_one_more() {
    assert!(lineage_holds(
        &candidate(3 + 1024, None),
        &BTreeMap::new(),
        3
    ));
    assert!(!lineage_holds(
        &candidate(3 + 1025, None),
        &BTreeMap::new(),
        3
    ));
    assert!(lineage_holds(
        &candidate(u32::MAX, None),
        &BTreeMap::new(),
        u32::MAX
    ));
    assert!(lineage_holds(
        &candidate(u32::MAX, None),
        &BTreeMap::new(),
        u32::MAX - 1
    ));
}
