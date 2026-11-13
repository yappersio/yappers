//! AP-5: a rotating checkpoint's generation lineage, judged from the held checkpoints alone.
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

fn containers(generations: &[u32]) -> BTreeMap<u32, RotatingCheckpointDocument> {
    generations
        .iter()
        .map(|generation| {
            (
                *generation,
                RotatingCheckpointDocument {
                    generation: *generation,
                    operations: BTreeSet::new(),
                    carried: BTreeMap::new(),
                    origins: Vec::new(),
                },
            )
        })
        .collect()
}

#[test]
fn a_rotation_rests_on_a_held_previous_checkpoint_of_a_lower_generation() {
    let lineage = BTreeMap::from([(OperationId::from_bytes([50; 32]), 3)]);
    let held = containers(&[2, 3, 4, 5]);
    assert!(lineage_holds(
        &candidate(4, Some(50)),
        &lineage,
        None,
        &held
    ));
    // A sibling that held newer containers it had not applied opens a later generation.
    assert!(lineage_holds(
        &candidate(6, Some(50)),
        &lineage,
        None,
        &held
    ));
    assert!(!lineage_holds(
        &candidate(3, Some(50)),
        &lineage,
        None,
        &held
    ));
    assert!(!lineage_holds(
        &candidate(2, Some(50)),
        &lineage,
        None,
        &held
    ));
    assert!(!lineage_holds(
        &candidate(4, Some(77)),
        &lineage,
        None,
        &held
    ));
    assert!(lineage_holds(
        &candidate(2, None),
        &lineage,
        None,
        &BTreeMap::new()
    ));
    // A generation beyond the newest held container plus one is refused.
    assert!(!lineage_holds(&candidate(7, None), &lineage, None, &held));
    // The applied checkpoint itself is trusted even after retention detaches its predecessors.
    assert!(lineage_holds(
        &candidate(99, None),
        &lineage,
        Some(OperationId::from_bytes([60; 32])),
        &held
    ));
}
