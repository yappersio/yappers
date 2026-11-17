//! Wire-slice tests (design note 25, W2a and W2b): the locally derived subject
//! clock and the header shape once the clock leaves the wire.

use std::sync::Arc;

use hub_core::{
    bounded::BoundedVec,
    ids::{ChainRef, ManifestId, RoomOperationId},
    limits::SUBJECT_CLOCK_ENTRIES,
    room::RoomName,
    room_scoped_control::{RoomScopedControlAction, RoomSpaceUpdatedAction},
    room_scoped_governance::{
        GovernanceHeader, SpaceField, SubjectClock, SubjectKey, SubjectWrite,
    },
    wire::WireVersion,
};
use hub_crypto::{DeviceKeyBundle, EntropyError, EntropySource};

use super::{NOW_MS, OWNER, Story, chain_ref_of, member_bits};
use crate::{GovernanceEvaluator, GovernanceInput, GovernanceVerdict};

/// Entropy from a counter, so 2,000 distinct devices replay exactly.
struct SequenceEntropy(u64);

impl EntropySource for SequenceEntropy {
    fn fill(&mut self, bytes: &mut [u8]) -> Result<(), EntropyError> {
        for byte in bytes {
            self.0 = self
                .0
                .wrapping_add(0x9E37_79B9_7F4A_7C15)
                .rotate_left(17)
                .wrapping_mul(0xBF58_476D_1CE4_E5B9);
            *byte = self.0 as u8;
        }
        Ok(())
    }
}

fn owner_device(seed: u64) -> super::Author {
    super::Author {
        key: DeviceKeyBundle::generate(1, &mut SequenceEntropy(seed)).unwrap(),
        account: OWNER,
        manifest: ManifestId::from_bytes([11; 32]),
    }
}

fn space_name(text: &str) -> RoomScopedControlAction {
    RoomScopedControlAction::space_updated(&RoomSpaceUpdatedAction {
        version: WireVersion::new(),
        name: Some(RoomName::new(text.to_string()).unwrap()),
        description: None,
        ext: Default::default(),
    })
    .unwrap()
}

fn head(genesis: RoomOperationId) -> GovernanceHeader {
    GovernanceHeader {
        writes: BoundedVec::new(vec![]).unwrap(),
        reads: BoundedVec::new(vec![]).unwrap(),
        authority: BoundedVec::new(vec![genesis]).unwrap(),
        ext: Default::default(),
    }
}

/// W2a: a subject written by 2,000 device chains keeps every causal test a
/// clock lookup on the derived clock; no truncated stated clock is consulted,
/// so nothing falls back to walking the causal past.
#[test]
fn a_subject_with_two_thousand_writer_chains_keeps_every_causal_test_a_lookup() {
    const WRITERS: usize = 2_000;
    let mut cast = vec![owner_device(1)];
    for index in 0..WRITERS {
        cast.push(owner_device(1_000 + index as u64));
    }
    let mut story = Story::new(&cast, 97, member_bits());
    let genesis = story.genesis;
    let mut previous = genesis;
    let mut chains: Vec<ChainRef> = Vec::with_capacity(WRITERS);
    let mut inputs = Vec::with_capacity(WRITERS + 1);
    let genesis_operation = story.history().first().expect("the genesis record").clone();
    let mut genesis_header = head(genesis);
    genesis_header.writes = BoundedVec::new(vec![SubjectWrite {
        subject: SubjectKey::Space,
        supersedes: BoundedVec::new(Vec::new()).unwrap(),
        clock: SubjectClock {
            entries: BoundedVec::new(vec![(chain_ref_of(&genesis_operation), 1)]).unwrap(),
            truncated: false,
        },
    }])
    .unwrap();
    inputs.push(GovernanceInput {
        operation: Arc::new(genesis_operation),
        header: genesis_header,
    });
    for index in 0..WRITERS {
        let control = space_name(&format!("Name {index}"));
        let operation_id = story.space_record(index + 1, &control, vec![previous]);
        let operation = story
            .history()
            .iter()
            .find(|operation| operation.unsigned.operation_id == operation_id)
            .expect("the signed record")
            .clone();
        let own = chain_ref_of(&operation);
        chains.push(own);
        let mut entries = vec![(own, 1)];
        entries.extend(
            chains
                .iter()
                .filter(|chain| **chain != own)
                .take(SUBJECT_CLOCK_ENTRIES - 1)
                .map(|chain| (*chain, 1)),
        );
        entries.sort_unstable_by_key(|(chain, _)| *chain);
        let truncated = entries.len() < chains.len();
        let mut header = head(genesis);
        header.writes = BoundedVec::new(vec![SubjectWrite {
            subject: SubjectKey::SpaceField(SpaceField::Name),
            supersedes: BoundedVec::new(if index == 0 {
                Vec::new()
            } else {
                vec![previous]
            })
            .unwrap(),
            clock: SubjectClock {
                entries: BoundedVec::new(entries).unwrap(),
                truncated,
            },
        }])
        .unwrap();
        inputs.push(GovernanceInput {
            operation: Arc::new(operation),
            header,
        });
        previous = operation_id;
    }
    let mut evaluator = GovernanceEvaluator::new(story.room(), NOW_MS);
    let report = evaluator.insert(inputs);
    assert!(report.refused.is_empty(), "refused: {:?}", report.refused);
    assert_eq!(
        evaluator.verdict(previous),
        Some(&GovernanceVerdict::Effective)
    );
    assert_eq!(
        evaluator.measurements().causal_fallbacks,
        0,
        "a derived clock with {} entries still walked the causal past",
        WRITERS
    );
}

/// W2a: a write naming one head shares that head's clock, copying at most the
/// one shard its own dot falls in.
#[test]
fn one_head_write_copies_at_most_one_shard() {
    use crate::governance::DerivedClock;
    let entries = (0..64_u8)
        .map(|index| {
            let mut chain = [0_u8; 32];
            chain[0] = index;
            (ChainRef::from_bytes(chain), u64::from(index))
        })
        .collect();
    let base = DerivedClock::from_entries(entries, false);
    let own = ChainRef::from_bytes([0xff; 32]);
    let written = DerivedClock::join(&[&base], Some((own, 99)), false);
    assert_eq!(written.get(&own), Some(99));
    assert!(
        base.differing_shards(&written) <= 1,
        "a one-head write copied {} shards",
        base.differing_shards(&written)
    );
}
