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
    room_join_link::{RoomJoinLinkCreatedAction, RoomJoinLinkRevokedAction},
    room_scoped_control::{
        RoomChannelAccessGrantee, RoomScopedControlAction, RoomSpaceUpdatedAction,
        RoomTargetInviteAction, RoomTargetInviteExt, decode_room_scoped_control_action,
    },
    room_scoped_governance::{GovernanceHeader, SpaceField, SubjectKey, SubjectRead, SubjectWrite},
    wire::{Ed25519PublicKey, WireVersion},
};
use hub_crypto::{DeviceKeyBundle, EntropyError, EntropySource};

use hub_core::governance_checkpoint::{CheckpointList, checkpoint_set_root};

use super::*;
use super::{MEMBER, NOW_MS, OWNER, Story, member_bits, verdict};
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

pub(super) fn owner_device(seed: u64) -> super::Author {
    super::Author {
        key: DeviceKeyBundle::generate(1, &mut SequenceEntropy(seed)).unwrap(),
        account: OWNER,
        manifest: ManifestId::from_bytes([11; 32]),
    }
}

pub(super) fn space_name(text: &str) -> RoomScopedControlAction {
    RoomScopedControlAction::space_updated(&RoomSpaceUpdatedAction {
        version: WireVersion::new(),
        name: Some(RoomName::new(text.to_string()).unwrap()),
        description: None,
        ext: Default::default(),
    })
    .unwrap()
}

pub(super) fn header(genesis: RoomOperationId) -> GovernanceHeader {
    GovernanceHeader {
        writes: BoundedVec::new(vec![]).unwrap(),
        reads: BoundedVec::new(vec![]).unwrap(),
        authority: BoundedVec::new(vec![genesis]).unwrap(),
        ext: Default::default(),
    }
}

pub(super) fn write(subject: SubjectKey, supersedes: Vec<RoomOperationId>) -> SubjectWrite {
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
    let base = DerivedClock::from_entries(entries);
    let own = ChainRef::from_bytes([0xff; 32]);
    let written = DerivedClock::join(&[&base], Some((own, 99)));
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

/// W2b item 1: a head that only reads the subject cannot be superseded for
/// it. The invite reads its unlimited join link without writing it; a
/// revocation naming the invite as the link's head is `InvalidSupersedes`,
/// though before this check the invite's read clock answered.
#[test]
fn a_head_that_only_reads_the_subject_is_invalid_supersedes() {
    fn join_link_created(
        story: &mut Story<'_>,
        author: usize,
        parents: Vec<RoomOperationId>,
    ) -> RoomOperationId {
        story.tick();
        let action = RoomJoinLinkCreatedAction {
            version: WireVersion::new(),
            link_key: Ed25519PublicKey::from_bytes(story.builder.nonce()),
            expires_at_ms: None,
            max_uses: None,
            requires_approval: false,
            ext: Default::default(),
        };
        let control = RoomScopedControlAction::join_link_created(&action).unwrap();
        story.space_record(author, &control, parents)
    }

    fn invite_through_link(
        story: &mut Story<'_>,
        author: usize,
        target: AccountId,
        link: RoomOperationId,
        parents: Vec<RoomOperationId>,
    ) -> RoomOperationId {
        story.tick();
        let action = RoomTargetInviteAction {
            version: WireVersion::new(),
            target_account_id: target,
            invite_nonce: story.builder.nonce(),
            expires_at_ms: hub_core::room_scoped_control::default_room_target_invite_expiry(
                story.builder.clock(),
            )
            .unwrap(),
            ext: RoomTargetInviteExt {
                link: Some(link),
                ..RoomTargetInviteExt::default()
            },
        };
        let control = RoomScopedControlAction::target_invite_created(&action).unwrap();
        story.space_record(author, &control, parents)
    }

    let cast = vec![owner_device(1)];
    let mut story = Story::new(&cast, 108, member_bits());
    let genesis = story.genesis;
    let link = join_link_created(&mut story, 0, vec![genesis]);
    let invite = invite_through_link(&mut story, 0, MEMBER, link, vec![link]);
    story.tick();
    let revoke = {
        let action = RoomJoinLinkRevokedAction {
            version: WireVersion::new(),
            link_operation_id: link,
            ext: Default::default(),
        };
        let control = RoomScopedControlAction::join_link_revoked(&action).unwrap();
        story.space_record(0, &control, vec![link, invite])
    };
    let mut inputs = story.inputs();
    let revoke_input = inputs
        .iter_mut()
        .find(|input| input.operation.unsigned.operation_id == revoke)
        .expect("the revocation");
    let mut writes = revoke_input.header.writes.clone().into_inner();
    let write = writes
        .iter_mut()
        .find(|write| write.subject == SubjectKey::JoinLink(link))
        .expect("the JOIN_LINK write");
    write.supersedes = BoundedVec::new(vec![invite]).unwrap();
    revoke_input.header.writes = BoundedVec::new(writes).unwrap();

    let evaluator = super::evaluate(&inputs);
    assert_eq!(
        verdict(&evaluator, revoke),
        GovernanceVerdict::Reject(GovernanceRejectReason::InvalidSupersedes)
    );
}

/// Sets a record's `SPACE_FIELD(NAME)` write to supersede exactly `heads`.
fn set_name_supersedes(input: &mut GovernanceInput, heads: Vec<RoomOperationId>) {
    let mut writes = input.header.writes.clone().into_inner();
    let write = writes
        .iter_mut()
        .find(|write| write.subject == SubjectKey::SpaceField(SpaceField::Name))
        .expect("a NAME write");
    let mut heads = heads;
    heads.sort_unstable();
    write.supersedes = BoundedVec::new(heads).unwrap();
    input.header.writes = BoundedVec::new(writes).unwrap();
}

/// W2b item 2: a stub that held `E:6` and a live head listing `E:2` answer
/// `(E, 4)` as the unpruned peer does.
#[test]
fn a_stub_and_a_live_head_answer_a_dot_as_the_unpruned_peer_does() {
    let cast = super::cast();
    let mut story = Story::new(&cast, 109, member_bits());
    let genesis = story.genesis;
    let mut e = Vec::new();
    let mut previous = genesis;
    for index in 0..4 {
        story.tick();
        previous = story.space_record(0, &space_name(&format!("E{}", index + 1)), vec![previous]);
        e.push(previous);
    }
    story.tick();
    let f1 = story.space_record(1, &space_name("F1"), vec![genesis]);
    story.tick();
    let f2 = story.space_record(1, &space_name("F2"), vec![f1, e[1]]);
    story.tick();
    let e5 = story.space_record(0, &space_name("E5"), vec![e[3]]);
    story.tick();
    let e6 = story.space_record(0, &space_name("E6"), vec![e5]);
    story.tick();
    let y = story.space_record(0, &space_name("Y"), vec![e6, f2]);

    let mut inputs = story.inputs();
    for (id, heads) in [
        (e[0], Vec::new()),
        (e[1], vec![e[0]]),
        (e[2], vec![e[1]]),
        (e[3], vec![e[2]]),
        (f1, Vec::new()),
        (f2, vec![f1, e[1]]),
        (e5, vec![e[3]]),
        (e6, vec![e5]),
        (y, vec![e6, f2]),
    ] {
        let input = inputs
            .iter_mut()
            .find(|input| input.operation.unsigned.operation_id == id)
            .expect("the story record");
        set_name_supersedes(input, heads);
    }
    let name = SubjectKey::SpaceField(SpaceField::Name);

    let full = super::evaluate(&inputs);
    assert_eq!(verdict(&full, y), GovernanceVerdict::Effective);
    assert!(
        full.subject_dominates(y, &name, e[3])
            .expect("both present")
    );

    let stub = full.stub(e6).expect("E6 is present to prune");
    let kept = inputs
        .into_iter()
        .filter(|input| input.operation.unsigned.operation_id != e6)
        .collect();
    let mut pruned = GovernanceEvaluator::new(story.room(), NOW_MS);
    pruned.seed_stubs(std::collections::BTreeMap::from([(e6, stub)]));
    pruned.insert(kept);
    assert_eq!(verdict(&pruned, y), GovernanceVerdict::Effective);
    assert!(
        pruned
            .subject_dominates(y, &name, e[3])
            .expect("both present"),
        "the pruned peer must answer the unpruned peer's true"
    );
}

/// W2b item 3: after a prune, later writes join the stub's kept clock like a
/// live head's, so they neither walk the causal past nor cost more causal
/// tests than the unpruned peer.
#[test]
fn a_pruned_head_costs_later_writes_no_more_than_a_live_one() {
    const WRITERS: usize = 200;
    const LATER: usize = 40;

    let mut cast = vec![owner_device(1)];
    for index in 0..WRITERS as u64 {
        cast.push(owner_device(1_000 + index));
    }
    let mut story = Story::new(&cast, 110, member_bits());
    let genesis = story.genesis;
    let genesis_header = {
        let mut header = header(genesis);
        header.writes = BoundedVec::new(vec![write(SubjectKey::Space, Vec::new())]).unwrap();
        header
    };
    let mut inputs = vec![GovernanceInput {
        operation: Arc::new(story.history().first().expect("genesis").clone()),
        header: genesis_header,
    }];
    let mut previous = genesis;
    for index in 0..WRITERS {
        let id = story.space_record(
            index + 1,
            &space_name(&format!("Name {index}")),
            vec![previous],
        );
        let operation = story
            .history()
            .iter()
            .find(|operation| operation.unsigned.operation_id == id)
            .expect("the writer")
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
        previous = id;
    }
    let pruned_id = previous;
    let initial_len = inputs.len();
    for index in 0..LATER {
        let id = story.space_record(0, &space_name(&format!("Later {index}")), vec![previous]);
        let operation = story
            .history()
            .iter()
            .find(|operation| operation.unsigned.operation_id == id)
            .expect("the later write")
            .clone();
        let mut record = header(genesis);
        record.writes = BoundedVec::new(vec![write(
            SubjectKey::SpaceField(SpaceField::Name),
            vec![previous],
        )])
        .unwrap();
        inputs.push(GovernanceInput {
            operation: Arc::new(operation),
            header: record,
        });
        previous = id;
    }
    let initial = inputs[..initial_len].to_vec();
    let later = inputs[initial_len..].to_vec();
    let last = previous;

    let mut full = super::evaluate(&initial);
    let stub = full.stub(pruned_id).expect("the last writer is present");
    assert!(
        stub.widest_write_clock() > 16,
        "the fixture must prune a wide clock, not an inline one"
    );
    let stub = crate::GovernanceStub::from_bytes(&stub.to_bytes())
        .expect("a stub with a wide clock round-trips");
    let mut pruned = GovernanceEvaluator::new(story.room(), NOW_MS);
    pruned.seed_stubs(std::collections::BTreeMap::from([(pruned_id, stub)]));
    pruned.insert(
        initial
            .into_iter()
            .filter(|input| input.operation.unsigned.operation_id != pruned_id)
            .collect(),
    );

    let full_before = (
        full.causal_tests(),
        full.measurements().causal_fallbacks,
        full.ancestry_walk_visits(),
    );
    full.insert(later.clone());
    let full_after = (
        full.causal_tests(),
        full.measurements().causal_fallbacks,
        full.ancestry_walk_visits(),
    );
    let pruned_before = (
        pruned.causal_tests(),
        pruned.measurements().causal_fallbacks,
        pruned.ancestry_walk_visits(),
    );
    pruned.insert(later);
    let pruned_after = (
        pruned.causal_tests(),
        pruned.measurements().causal_fallbacks,
        pruned.ancestry_walk_visits(),
    );

    assert_eq!(
        full_after.0 - full_before.0,
        pruned_after.0 - pruned_before.0
    );
    assert_eq!(full_after.1, full_before.1);
    assert_eq!(pruned_after.1, pruned_before.1);
    assert_eq!(full_after.2, full_before.2);
    assert_eq!(
        pruned_after.2, pruned_before.2,
        "no later write walked the causal past through the stub"
    );
    assert_eq!(verdict(&full, last), verdict(&pruned, last));
}

/// W2 item 2: a joiner given a checkpoint's stub commitment and the stub's
/// clock data rebuilds the pruning peer's stub, derives the same verdicts,
/// and refuses clock data the committed digest does not name.
#[test]
fn a_joiner_rebuilds_a_stub_from_its_committed_clock_digest() {
    const WRITERS: usize = 20;
    let mut cast = vec![owner_device(1)];
    for index in 0..WRITERS {
        cast.push(owner_device(5_000 + index as u64));
    }
    let mut story = Story::new(&cast, 211, member_bits());
    let genesis = story.genesis;
    let genesis_header = {
        let mut header = header(genesis);
        header.writes = BoundedVec::new(vec![write(SubjectKey::Space, Vec::new())]).unwrap();
        header
    };
    let mut inputs = vec![GovernanceInput {
        operation: Arc::new(story.history().first().expect("genesis").clone()),
        header: genesis_header,
    }];
    let mut previous = genesis;
    for index in 0..WRITERS {
        let id = story.space_record(
            index + 1,
            &space_name(&format!("Committed {index}")),
            vec![previous],
        );
        let operation = story
            .history()
            .iter()
            .find(|operation| operation.unsigned.operation_id == id)
            .expect("the writer")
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
        previous = id;
    }
    let pruned_id = previous;
    let later_id = story.space_record(0, &space_name("Committed later"), vec![previous]);
    let later_operation = story
        .history()
        .iter()
        .find(|operation| operation.unsigned.operation_id == later_id)
        .expect("the later write")
        .clone();
    let mut later_header = header(genesis);
    later_header.writes = BoundedVec::new(vec![write(
        SubjectKey::SpaceField(SpaceField::Name),
        vec![previous],
    )])
    .unwrap();
    let later = GovernanceInput {
        operation: Arc::new(later_operation),
        header: later_header,
    };

    let mut full = super::evaluate(&inputs);
    let stub = full.stub(pruned_id).expect("the last writer is present");
    let chain = hub_core::room_scoped_governance::derive_room_scoped_chain_ref(
        &hub_core::room_scoped_governance::RoomScopedChainRefIdBody {
            version: WireVersion::new(),
            scope: stub.scope,
            account_id: stub.account,
            device_id: stub.device,
            device_generation: stub.generation,
        },
    )
    .unwrap();
    let commitment = hub_core::governance_checkpoint::CheckpointStubCommitment {
        operation: pruned_id,
        chain: *chain.as_bytes(),
        seq: stub.seq,
        previous: stub.previous_operation_id,
        newest_losses: stub.newest_losses.clone(),
        frontier: stub.frontier.clone(),
        depth: stub.depth,
        body_bytes: stub.body_bytes,
        write_clocks: stub.write_clocks_digest(),
        ext: stub.ext.clone(),
    };
    // The signed entry a checkpoint carries round-trips to the same commitment.
    let commitment = hub_core::governance_checkpoint::CheckpointStubCommitment::from_entry(
        &commitment.to_entry(),
    )
    .expect("the committed entry decodes");
    let joined = crate::GovernanceStub::from_commitment(
        stub.scope,
        stub.account,
        stub.device,
        stub.generation,
        stub.created_at_ms,
        &commitment,
        stub.writes.clone(),
    )
    .expect("the committed clock data builds the stub");
    assert_eq!(joined, stub);

    full.insert(vec![later.clone()]);
    let mut pruned = GovernanceEvaluator::new(story.room(), NOW_MS);
    pruned.seed_stubs(std::collections::BTreeMap::from([(pruned_id, joined)]));
    pruned.insert(
        inputs
            .iter()
            .filter(|input| input.operation.unsigned.operation_id != pruned_id)
            .cloned()
            .chain(std::iter::once(later))
            .collect(),
    );
    assert_eq!(verdict(&full, later_id), verdict(&pruned, later_id));

    let mut wrong = stub.writes.clone();
    let fake = ChainRef::from_bytes([0xEE; 32]);
    let subject = wrong[0].0;
    wrong[0].1 = {
        use crate::governance::DerivedClock;
        DerivedClock::join(&[&wrong[0].1], Some((fake, 1)))
    };
    assert!(
        crate::GovernanceStub::from_commitment(
            stub.scope,
            stub.account,
            stub.device,
            stub.generation,
            stub.created_at_ms,
            &commitment,
            wrong,
        )
        .is_none(),
        "{subject:?}'s altered clocks must not match the committed digest"
    );
}

/// W2b item 6: joining two wide heads starts from the largest and copies only
/// the shards whose entries differ.
#[test]
fn joining_two_wide_heads_copies_only_the_differing_shards() {
    use crate::governance::DerivedClock;

    let chain = |first: u8, last: u8| {
        let mut bytes = [0_u8; 32];
        bytes[0] = first;
        bytes[31] = last;
        ChainRef::from_bytes(bytes)
    };
    let mut left_entries = std::collections::BTreeMap::new();
    for first in 0..64_u8 {
        left_entries.insert(chain(first, 0), u64::from(first) + 1);
    }
    let mut right_entries = left_entries.clone();
    // The largest head differs in two shards: one entry of each is missing
    // and one entry of the first is changed.
    right_entries.remove(&chain(4, 0));
    right_entries.remove(&chain(20, 0));
    let changed = chain(4, 1);
    right_entries.insert(changed, 1);
    let extra = chain(200, 0);
    right_entries.insert(extra, 7);
    right_entries.insert(chain(201, 0), 8);
    right_entries.insert(chain(202, 0), 9);
    let left = DerivedClock::from_entries(left_entries);
    let right = DerivedClock::from_entries(right_entries);

    let joined = DerivedClock::join(&[&left, &right], None);
    assert_eq!(joined.len(), 68);
    assert_eq!(joined.get(&changed), Some(1));
    assert_eq!(joined.get(&extra), Some(7));
    assert!(
        right.differing_shards(&joined) == 2,
        "the join touched {} of the largest head's shards",
        right.differing_shards(&joined)
    );
}

/// W2b item 7: a checkpoint's derived clock holds its own dot and nothing
/// else, even though it names the heads it supersedes.
#[test]
fn a_checkpoints_derived_clock_holds_only_its_own_dot() {
    let (inputs, checkpoints) = super::checkpoint_chain_fixture();
    let evaluator = super::evaluate(&inputs);
    let subject = hub_core::room_scoped_governance::SubjectKey::SpaceField(SpaceField::Checkpoint);
    assert!(!checkpoints.is_empty());
    for id in checkpoints {
        let entries = evaluator
            .subject_clock_entries(id, &subject)
            .expect("a checkpoint clock");
        let (chain, seq) = evaluator.chain_and_seq(id).expect("a present checkpoint");
        assert_eq!(entries, vec![(chain, seq)]);
    }
}

fn role_defined_with(name: &str, permissions: RoomPermissions) -> RoomScopedControlAction {
    RoomScopedControlAction::role_defined(&RoomRoleDefinedAction {
        version: WireVersion::new(),
        name: RoomChannelName::new(name.into()).unwrap(),
        permissions,
        color: None,
        badge: None,
        hoist: false,
        ext: Default::default(),
    })
    .unwrap()
}

fn invite_at(
    story: &mut SignedPermissionStory<'_>,
    author: usize,
    last: RoomOperationId,
    index: u32,
) -> RoomOperationId {
    let mut target = [0xb1; 32];
    target[..4].copy_from_slice(&index.to_be_bytes());
    let action = RoomTargetInviteAction {
        version: WireVersion::new(),
        target_account_id: AccountId::from_bytes(target),
        invite_nonce: story.story.builder.nonce(),
        expires_at_ms: default_room_target_invite_expiry(story.story.builder.clock()).unwrap(),
        ext: Default::default(),
    };
    story.parents = Some(vec![last]);
    story.control(
        author,
        None,
        RoomScopedControlAction::target_invite_created(&action).unwrap(),
    )
}
/// opus-governance M3: a role update is a loss (it may take bits), and a
/// stub keeps no mask, so a superseded update is never a stub: a pruning peer
/// keeps it whole and judges a lagging holder's record as a keeping peer does.
#[test]
fn a_superseded_role_update_is_never_a_stub() {
    let cast = cast();
    let mut story = SignedPermissionStory::new(&cast, 236, member_bits());
    let role = story.control(
        0,
        None,
        role_defined_with("kept role", RoomPermissions::PIN_MESSAGES),
    );
    for (name, permissions) in [
        (
            "adds kick",
            RoomPermissions::PIN_MESSAGES.union(RoomPermissions::KICK),
        ),
        ("drops kick", RoomPermissions::PIN_MESSAGES),
    ] {
        story.control(
            0,
            None,
            RoomScopedControlAction::role_updated(&RoomRoleUpdatedAction {
                version: WireVersion::new(),
                role_id: role,
                name: RoomChannelName::new(name.into()).unwrap(),
                permissions,
                color: None,
                badge: None,
                hoist: false,
                ext: Default::default(),
            })
            .unwrap(),
        );
    }
    let mut last = story.control(0, None, space_name("first"));
    for index in 0..255 {
        last = invite_at(&mut story, 0, last, index);
    }
    let digest = story
        .evaluator
        .checkpoint_digest_at(story.story.space(), &[last])
        .unwrap();
    assert_eq!(
        digest.stub_count, 0,
        "a superseded role update became a stub"
    );
}

#[test]
fn a_second_checkpoint_commits_only_the_stubs_since_its_previous() {
    let cast = cast();
    let mut story = SignedPermissionStory::new(&cast, 231, member_bits());
    story.control(0, None, space_name("first"));
    let mut last = story.control(0, None, space_name("second"));
    for index in 0..255 {
        last = invite_at(&mut story, 0, last, index);
    }
    let first = story
        .evaluator
        .checkpoint_digest_at(story.story.space(), &[last])
        .unwrap();
    assert_eq!(first.stub_count, 1, "the superseded rename");
    let checkpoint = story.control(0, None, checkpoint_control(&first, None));
    let mut last = checkpoint;
    for index in 255..511 {
        last = invite_at(&mut story, 0, last, index);
    }
    let second = story
        .evaluator
        .checkpoint_digest_at(story.story.space(), &[last])
        .unwrap();
    assert_eq!(
        second.stub_count, 0,
        "the previous checkpoint already committed the stub"
    );
    let later = story.control(0, None, checkpoint_control(&second, Some(checkpoint)));
    let evaluator = evaluate(&story.inputs());
    for id in [checkpoint, later] {
        assert_eq!(verdict(&evaluator, id), GovernanceVerdict::Effective);
    }
    assert_eq!(
        evaluator.checkpoint_stub_entries(later),
        evaluator.checkpoint_stub_entries(checkpoint),
        "the chain's cumulative list holds the first checkpoint's stub once"
    );
}

#[test]
fn the_union_of_stub_deltas_along_the_previous_chain_is_the_cumulative_list() {
    let (inputs, checkpoints) = checkpoint_life_with_setting_updates(3);
    let evaluator = evaluate(&inputs);
    let mut committed: BTreeSet<Vec<u8>> = BTreeSet::new();
    for (round, id) in checkpoints.iter().enumerate() {
        let cumulative: BTreeSet<Vec<u8>> = evaluator
            .checkpoint_stub_entries(*id)
            .expect("a stored checkpoint")
            .into_iter()
            .collect();
        let expected: Vec<Vec<u8>> = cumulative.difference(&committed).cloned().collect();
        let digest = evaluator.checkpoint_digest(*id).expect("its digest");
        assert_eq!(
            (digest.stub_count, digest.stub_root),
            checkpoint_set_root(CheckpointList::Stubs, expected.iter().map(Vec::as_slice)),
            "round {round}"
        );
        if round == 0 {
            assert_eq!(digest.stub_count, 0, "nothing is superseded yet");
        } else {
            assert!(digest.stub_count > 0, "round {round}");
        }
        committed.extend(expected);
    }
    assert_eq!(
        committed,
        evaluator
            .checkpoint_stub_entries(*checkpoints.last().unwrap())
            .expect("the last checkpoint")
            .into_iter()
            .collect(),
        "the deltas' union is the old cumulative list"
    );
}

#[test]
fn two_concurrent_checkpoints_after_one_previous_both_take_effect() {
    let cast = cast();
    let mut story = SignedPermissionStory::new(&cast, 233, member_bits());
    let membership = story.join(2);
    let admin = story.control(
        0,
        None,
        role_defined_with("branch admin", RoomPermissions::MANAGE_SPACE),
    );
    story.control(
        0,
        None,
        RoomScopedControlAction::role_assigned(&RoomRoleAssignedAction {
            version: WireVersion::new(),
            role_id: admin,
            subject_account_id: MEMBER,
            subject_membership_operation_id: membership,
            ext: Default::default(),
        })
        .unwrap(),
    );
    story.control(0, None, space_name("first"));
    let mut last = story.control(0, None, space_name("second"));
    for index in 0..255 {
        last = invite_at(&mut story, 0, last, index);
    }
    let first = story
        .evaluator
        .checkpoint_digest_at(story.story.space(), &[last])
        .unwrap();
    let previous = story.control(0, None, checkpoint_control(&first, None));
    // Both branches draft their rename from the same snapshot, so neither
    // names the other's rename as a head: each supersedes "second" alone.
    let drafting = evaluate(&story.inputs());
    // Two branches above `previous`, one per author chain: 255 invites and one
    // Space rename each, so both checkpoints are due and both newly supersede
    // the same rename.
    for index in 255..510 {
        let _ = invite_at(&mut story, 0, previous, index);
    }
    let (_, update_a) = sign_drafted_checkpoint(
        &mut story.story,
        &drafting,
        0,
        &space_name("branch a"),
        vec![previous],
    );
    for index in 510..765_u32 {
        let _ = invite_at(&mut story, 2, previous, index);
    }
    let (_, update_b) = sign_drafted_checkpoint(
        &mut story.story,
        &drafting,
        2,
        &space_name("branch b"),
        vec![previous],
    );
    let branching = evaluate(&story.inputs());
    let digest_a = branching
        .checkpoint_digest_at(story.story.space(), &[update_a])
        .unwrap();
    let digest_b = branching
        .checkpoint_digest_at(story.story.space(), &[update_b])
        .unwrap();
    assert_eq!(digest_a.stub_count, 1);
    assert_eq!(digest_b.stub_count, 1);
    assert_eq!(digest_a.stub_root, digest_b.stub_root, "the same new stub");
    let (_, checkpoint_a) = sign_drafted_checkpoint(
        &mut story.story,
        &drafting,
        0,
        &checkpoint_control(&digest_a, Some(previous)),
        vec![update_a],
    );
    let (_, checkpoint_b) = sign_drafted_checkpoint(
        &mut story.story,
        &drafting,
        2,
        &checkpoint_control(&digest_b, Some(previous)),
        vec![update_b],
    );
    let inputs = story.inputs();
    for reverse in [false, true] {
        let mut arrival = inputs.clone();
        if reverse {
            arrival.reverse();
        }
        let mut evaluator = GovernanceEvaluator::new(story.story.room(), NOW_MS);
        evaluator.insert(arrival);
        for id in [checkpoint_a, checkpoint_b] {
            assert_eq!(
                verdict(&evaluator, id),
                GovernanceVerdict::Effective,
                "{id:?} reverse={reverse}"
            );
        }
    }
}

#[test]
fn a_checkpoint_committing_the_cumulative_stub_list_is_a_mismatch() {
    let cast = cast();
    let mut story = SignedPermissionStory::new(&cast, 235, member_bits());
    story.control(0, None, space_name("first"));
    let mut last = story.control(0, None, space_name("second"));
    for index in 0..255 {
        last = invite_at(&mut story, 0, last, index);
    }
    let first = story
        .evaluator
        .checkpoint_digest_at(story.story.space(), &[last])
        .unwrap();
    let previous = story.control(0, None, checkpoint_control(&first, None));
    let mut last = previous;
    for index in 255..511 {
        last = invite_at(&mut story, 0, last, index);
    }
    let mut second = story
        .evaluator
        .checkpoint_digest_at(story.story.space(), &[last])
        .unwrap();
    assert_eq!(second.stub_count, 0);
    let cumulative = story
        .evaluator
        .checkpoint_stub_entries(previous)
        .expect("the previous checkpoint");
    (second.stub_count, second.stub_root) =
        checkpoint_set_root(CheckpointList::Stubs, cumulative.iter().map(Vec::as_slice));
    let checkpoint = story.control(0, None, checkpoint_control(&second, Some(previous)));
    let evaluator = evaluate(&story.inputs());
    // ADR 0068: the verdict reads no root; this device's check finds it wrong.
    assert_eq!(
        verdict(&evaluator, checkpoint),
        GovernanceVerdict::Effective
    );
    assert_eq!(evaluator.verify_checkpoint(checkpoint), Some(false));
}

#[test]
fn a_checkpoint_state_root_is_the_set_root_of_its_rows() {
    let cast = cast();
    let mut story = Story::new(&cast, 223, member_bits());
    let mut last = story.genesis;
    for index in 1..=8_u8 {
        last = story.invite(0, AccountId::from_bytes([index; 32]), vec![last]);
    }
    let evaluator = evaluate(&story.inputs());
    let digest = evaluator
        .checkpoint_digest_at(story.space(), &[last])
        .expect("the story's records are held");
    let state = evaluator.state();
    let rows = state.canonical_checkpoint_state_entries(None);
    assert_eq!(
        (digest.state_rows, digest.state_root),
        checkpoint_set_root(CheckpointList::State, rows.iter().map(Vec::as_slice))
    );
    let mut reordered = rows;
    reordered.reverse();
    assert_eq!(
        checkpoint_set_root(CheckpointList::State, reordered.iter().map(Vec::as_slice)),
        (digest.state_rows, digest.state_root)
    );
}
