//! Wire-slice tests (design note 25, W2a and W2b): the locally derived subject
//! clock and the header shape once the clock leaves the wire.

use std::sync::Arc;

use hub_core::{
    bounded::BoundedVec,
    codec::{decode_canonical_body, encode_canonical_body},
    ids::{AccountId, ChainRef, ManifestId, RoomChannelId, RoomOperationId},
    limits::{
        GOVERNANCE_HEADER_BODY_BYTES, GOVERNANCE_HEADER_READS, GOVERNANCE_HEADER_WRITES,
        GOVERNANCE_NAMED_IDS, SUBJECT_WRITE_BYTES,
    },
    room::RoomName,
    room_scoped_control::{
        RoomChannelAccessGrantee, RoomScopedControlAction, RoomSpaceUpdatedAction,
        decode_room_scoped_control_action,
    },
    room_scoped_governance::{GovernanceHeader, SpaceField, SubjectKey, SubjectRead, SubjectWrite},
    wire::WireVersion,
};
use hub_crypto::{DeviceKeyBundle, EntropyError, EntropySource};

use super::{MEMBER, NOW_MS, OWNER, Story, member_bits};
use crate::{
    GovernanceDraft, GovernanceEvaluator, GovernanceInput, GovernanceRejectReason,
    GovernanceVerdict, acceptance_header,
};

/// Entropy from a counter, so thousands of distinct devices replay exactly.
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

fn header(genesis: RoomOperationId) -> GovernanceHeader {
    GovernanceHeader {
        writes: BoundedVec::new(vec![]).unwrap(),
        reads: BoundedVec::new(vec![]).unwrap(),
        authority: BoundedVec::new(vec![genesis]).unwrap(),
        ext: Default::default(),
    }
}

fn write(subject: SubjectKey, supersedes: Vec<RoomOperationId>) -> SubjectWrite {
    SubjectWrite {
        subject,
        supersedes: BoundedVec::new(supersedes).unwrap(),
    }
}

/// W2a: a subject written by 2,000 device chains keeps every causal test a
/// clock lookup on the derived clock; nothing falls back to walking the
/// causal past.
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
    let mut inputs = Vec::with_capacity(WRITERS + 1);
    let genesis_operation = story.history().first().expect("the genesis record").clone();
    let mut genesis_header = header(genesis);
    genesis_header.writes = BoundedVec::new(vec![write(SubjectKey::Space, Vec::new())]).unwrap();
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
        let mut record = header(genesis);
        record.writes = BoundedVec::new(vec![write(
            SubjectKey::SpaceField(SpaceField::Name),
            if index == 0 {
                Vec::new()
            } else {
                vec![previous]
            },
        )])
        .unwrap();
        inputs.push(GovernanceInput {
            operation: Arc::new(operation),
            header: record,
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

/// W2b: a header's canonical bound is the exact sum of its largest parts: three
/// writes, four reads, eight authority ids, their prefixes and the extension
/// region's bound.
#[test]
fn a_maximal_header_fills_governance_header_body_bytes() {
    let access = |first: u8| SubjectKey::Access {
        channel_id: RoomChannelId::from_bytes([first; 32]),
        grantee: RoomChannelAccessGrantee::Member {
            account_id: AccountId::from_bytes([first.wrapping_add(1); 32]),
            membership_operation_id: RoomOperationId::from_bytes([first.wrapping_add(2); 32]),
        },
    };
    let ids = |first: u8| {
        (0..GOVERNANCE_NAMED_IDS)
            .map(|index| RoomOperationId::from_bytes([first.wrapping_add(index as u8); 32]))
            .collect()
    };
    // An extension region of exactly SMALL_EXTENSION_BYTES: two prefix bytes
    // and one entry of 254 bytes.
    let mut ext = vec![0xFE, 0x01, 0x02, 0xFB, 0x01];
    ext.extend(std::iter::repeat_n(0_u8, 251));
    let mut empty = vec![0, 0, 0];
    empty.extend(ext);
    let ext = decode_canonical_body::<GovernanceHeader>(&empty)
        .expect("an empty header with an ignorable region")
        .ext;

    let writes = (0..GOVERNANCE_HEADER_WRITES)
        .map(|index| write(access(0x10 + index as u8), ids(0x30 + index as u8)))
        .collect();
    let reads = (0..GOVERNANCE_HEADER_READS)
        .map(|index| SubjectRead {
            subject: access(0x50 + index as u8),
            seen: BoundedVec::new(ids(0x70 + index as u8)).unwrap(),
        })
        .collect();
    let maximal = GovernanceHeader {
        writes: BoundedVec::new(writes).unwrap(),
        reads: BoundedVec::new(reads).unwrap(),
        authority: BoundedVec::new(ids(0x90)).unwrap(),
        ext,
    };
    assert_eq!(
        encode_canonical_body(&maximal).unwrap().len(),
        GOVERNANCE_HEADER_BODY_BYTES
    );
    maximal.validate_shape().unwrap();
}

/// W2b: a subject write is its key and at most eight named ids; the clock is
/// not on the wire.
#[test]
fn a_subject_write_is_its_key_and_named_heads() {
    let write = SubjectWrite {
        subject: SubjectKey::Access {
            channel_id: RoomChannelId::from_bytes([0x82; 32]),
            grantee: RoomChannelAccessGrantee::Member {
                account_id: AccountId::from_bytes([0x83; 32]),
                membership_operation_id: RoomOperationId::from_bytes([0x84; 32]),
            },
        },
        supersedes: BoundedVec::new(
            (0..GOVERNANCE_NAMED_IDS as u8)
                .map(|fill| RoomOperationId::from_bytes([fill + 4; 32]))
                .collect(),
        )
        .unwrap(),
    };
    assert_eq!(
        encode_canonical_body(&write).unwrap().len(),
        SUBJECT_WRITE_BYTES
    );
    assert_eq!(
        decode_canonical_body::<SubjectWrite>(&encode_canonical_body(&write).unwrap()).unwrap(),
        write
    );
}

/// A record whose supersedes names a head that does not write the subject is
/// refused as `InvalidSupersedes`.
#[test]
fn a_record_naming_a_head_that_does_not_write_the_subject_is_invalid_supersedes() {
    let cast = vec![owner_device(1)];
    let mut story = Story::new(&cast, 98, member_bits());
    let genesis = story.genesis;
    let full = story.inputs();
    let control = space_name("Invalid");
    let invalid = story.space_record(0, &control, vec![genesis]);
    let mut record = header(genesis);
    record.writes = BoundedVec::new(vec![write(
        SubjectKey::SpaceField(SpaceField::Name),
        vec![genesis],
    )])
    .unwrap();
    let mut evaluator = GovernanceEvaluator::new(story.room(), NOW_MS);
    let mut inputs = full;
    inputs.push(GovernanceInput {
        operation: Arc::new(
            story
                .history()
                .iter()
                .find(|operation| operation.unsigned.operation_id == invalid)
                .unwrap()
                .clone(),
        ),
        header: record,
    });
    evaluator.insert(inputs);
    assert_eq!(
        evaluator.verdict(invalid),
        Some(&GovernanceVerdict::Reject(
            GovernanceRejectReason::InvalidSupersedes
        ))
    );
}

/// A checkpoint whose supersedes names a head that does not write the
/// checkpoint subject is refused as `InvalidSupersedes`.
#[test]
fn a_checkpoint_naming_a_foreign_head_is_invalid_supersedes() {
    let cast = vec![owner_device(1)];
    let mut story = Story::new(&cast, 102, member_bits());
    let genesis = story.genesis;
    let full = story.inputs();
    let digest = super::evaluate(&full)
        .checkpoint_digest_at(story.space(), &[genesis])
        .expect("a digest at the genesis");
    let control = super::checkpoint_control(&digest, None);
    let checkpoint = story.space_record(0, &control, vec![genesis]);
    let mut record = header(genesis);
    record.writes = BoundedVec::new(vec![write(
        SubjectKey::SpaceField(SpaceField::Checkpoint),
        vec![genesis],
    )])
    .unwrap();
    let mut evaluator = GovernanceEvaluator::new(story.room(), NOW_MS);
    let mut inputs = full;
    inputs.push(GovernanceInput {
        operation: Arc::new(
            story
                .history()
                .iter()
                .find(|operation| operation.unsigned.operation_id == checkpoint)
                .unwrap()
                .clone(),
        ),
        header: record,
    });
    evaluator.insert(inputs);
    assert_eq!(
        evaluator.verdict(checkpoint),
        Some(&GovernanceVerdict::Reject(
            GovernanceRejectReason::InvalidSupersedes
        ))
    );
}

/// A record that supersedes a fork at or past its own dot on its own chain is
/// refused as `InvalidClock`.
#[test]
fn a_record_naming_its_own_later_fork_is_invalid_clock() {
    let cast = vec![owner_device(1)];
    let mut story = Story::new(&cast, 99, member_bits());
    let genesis = story.genesis;
    let first_control = space_name("First");
    let first = story.space_record(0, &first_control, vec![genesis]);
    let full = story.inputs();
    let fork_control = space_name("Fork");
    let draft = story.builder.space_draft(&fork_control);
    let fork = story.sign(0, draft, vec![genesis], Some((1, None)));
    let mut record = header(genesis);
    record.writes = BoundedVec::new(vec![write(
        SubjectKey::SpaceField(SpaceField::Name),
        vec![first],
    )])
    .unwrap();
    let mut evaluator = GovernanceEvaluator::new(story.room(), NOW_MS);
    let mut inputs = full;
    inputs.push(GovernanceInput {
        operation: Arc::new(
            story
                .history()
                .iter()
                .find(|operation| operation.unsigned.operation_id == fork)
                .unwrap()
                .clone(),
        ),
        header: record,
    });
    evaluator.insert(inputs);
    assert_eq!(
        evaluator.verdict(fork),
        Some(&GovernanceVerdict::Reject(
            GovernanceRejectReason::InvalidClock
        ))
    );
}

/// Nine concurrent heads: the tenth write names eight, holds those, and stays
/// concurrent with the ninth it did not name.
#[test]
fn nine_concurrent_heads_keep_the_tenth_write_concurrent_with_the_ninth() {
    let mut cast = vec![owner_device(1)];
    for index in 0..10 {
        cast.push(owner_device(2_000 + index));
    }
    let mut story = Story::new(&cast, 100, member_bits());
    let genesis = story.genesis;
    let mut inputs = Vec::new();
    let mut genesis_header = header(genesis);
    genesis_header.writes = BoundedVec::new(vec![write(SubjectKey::Space, Vec::new())]).unwrap();
    inputs.push(GovernanceInput {
        operation: Arc::new(story.history().first().unwrap().clone()),
        header: genesis_header,
    });
    let mut heads = Vec::new();
    for index in 0..9 {
        story.tick();
        let control = space_name(&format!("Head {index}"));
        let head = story.space_record(index + 1, &control, vec![genesis]);
        let mut record = header(genesis);
        record.writes = BoundedVec::new(vec![write(
            SubjectKey::SpaceField(SpaceField::Name),
            Vec::new(),
        )])
        .unwrap();
        inputs.push(GovernanceInput {
            operation: Arc::new(
                story
                    .history()
                    .iter()
                    .find(|operation| operation.unsigned.operation_id == head)
                    .unwrap()
                    .clone(),
            ),
            header: record,
        });
        heads.push(head);
    }
    let mut evaluator = GovernanceEvaluator::new(story.room(), NOW_MS);
    evaluator.insert(inputs);

    story.tick();
    let tenth_control = space_name("Tenth");
    let tenth = story.space_record(10, &tenth_control, vec![genesis]);
    let action = decode_room_scoped_control_action(
        story
            .history()
            .iter()
            .find(|operation| operation.unsigned.operation_id == tenth)
            .unwrap(),
    )
    .unwrap();
    let key = &story.builder.cast[10];
    let draft = GovernanceDraft {
        scope: story.space(),
        author_account_id: key.account,
        author_device_id: key.key.device_id(),
        author_device_generation: key.key.generation(),
        author_seq: 1,
        action: &action,
    };
    let drafted = evaluator.draft_header(&draft).unwrap();
    let write = drafted
        .writes
        .as_slice()
        .iter()
        .find(|write| write.subject == SubjectKey::SpaceField(SpaceField::Name))
        .unwrap();
    assert_eq!(write.supersedes.as_slice().len(), GOVERNANCE_NAMED_IDS);
    let mut operations = story.history().to_vec();
    let operation = operations.pop().unwrap();
    evaluator.insert(vec![GovernanceInput {
        operation: Arc::new(operation),
        header: drafted,
    }]);
    assert_eq!(
        evaluator.verdict(tenth),
        Some(&GovernanceVerdict::Effective)
    );
    let mut expected = vec![heads[0], tenth];
    expected.sort_unstable();
    assert_eq!(
        evaluator
            .subject_heads(&SubjectKey::SpaceField(SpaceField::Name), &story.space())
            .heads,
        expected
    );
}

/// An acceptance header built from the invite alone is accepted by a holder of
/// the full history.
#[test]
fn an_acceptance_built_from_the_invite_alone_is_accepted_by_a_full_history_holder() {
    let cast = super::cast();
    let mut story = Story::new(&cast, 101, member_bits());
    let invite = story.invite(0, MEMBER, vec![story.genesis]);
    let full = story.inputs();
    let invite_input = full
        .iter()
        .find(|input| input.operation.unsigned.operation_id == invite)
        .unwrap();
    let acceptance = story.accept(2, invite, vec![invite]);
    let acceptance_operation = story
        .history()
        .iter()
        .find(|operation| operation.unsigned.operation_id == acceptance)
        .unwrap();
    let action = decode_room_scoped_control_action(acceptance_operation).unwrap();
    let body = &acceptance_operation.unsigned.id_body;
    let header = acceptance_header(
        invite,
        &invite_input.header,
        &GovernanceDraft {
            scope: story.space(),
            author_account_id: body.author_account_id,
            author_device_id: body.author_device_id,
            author_device_generation: body.author_device_generation,
            author_seq: body.author_seq,
            action: &action,
        },
    )
    .unwrap();
    let mut evaluator = GovernanceEvaluator::new(story.room(), NOW_MS);
    let mut inputs = full;
    inputs.push(GovernanceInput {
        operation: Arc::new(acceptance_operation.clone()),
        header,
    });
    evaluator.insert(inputs);
    assert_eq!(
        evaluator.verdict(acceptance),
        Some(&GovernanceVerdict::Effective)
    );
}
