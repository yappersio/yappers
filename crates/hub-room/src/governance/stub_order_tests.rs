//! R1 (r11 review, 2026-11-17): the stub-eligibility answer must equal the
//! pairwise oracle, and must not depend on arrival order. `dominates` is a
//! clock test, not a transitive one, so the maxima of a subject's bucket are
//! only a shortcut for "superseded"; a "no" has to fall back to the whole
//! bucket. These fixtures are the review's case A and case B.
use hub_core::room_scoped_control::RoomSpaceUpdatedAction;

use super::*;
use crate::CheckpointDigest;

/// A Space rename: one write of the Space's name subject.
fn r1_rename(
    story: &mut Story<'_>,
    author: usize,
    name: &str,
    parents: Vec<RoomOperationId>,
) -> RoomOperationId {
    let control = RoomScopedControlAction::space_updated(&RoomSpaceUpdatedAction {
        version: WireVersion::new(),
        name: Some(RoomName::new(name.to_string()).unwrap()),
        description: None,
        ext: Default::default(),
    })
    .unwrap();
    story.space_record(author, &control, parents)
}

/// A Space description update: a write of another subject.
fn r1_description(
    story: &mut Story<'_>,
    author: usize,
    text: &str,
    parents: Vec<RoomOperationId>,
) -> RoomOperationId {
    let control = RoomScopedControlAction::space_updated(&RoomSpaceUpdatedAction {
        version: WireVersion::new(),
        name: None,
        description: Some(
            hub_core::room_scoped_control::RoomDescription::new(text.to_string()).unwrap(),
        ),
        ext: Default::default(),
    })
    .unwrap();
    story.space_record(author, &control, parents)
}

/// Replaces the write of `subject` with exactly `supersedes` and `clock`.
fn r1_patch_write(
    inputs: &mut [GovernanceInput],
    id: RoomOperationId,
    subject: SubjectKey,
    supersedes: Vec<RoomOperationId>,
    clock: Vec<(ChainRef, u64)>,
) {
    let input = inputs
        .iter_mut()
        .find(|input| input.operation.unsigned.operation_id == id)
        .expect("the record");
    let mut clock = clock;
    clock.sort_unstable();
    clock.dedup();
    let mut supersedes = supersedes;
    supersedes.sort_unstable();
    supersedes.dedup();
    let writes: Vec<SubjectWrite> = input
        .header
        .writes
        .as_slice()
        .iter()
        .map(|write| {
            if write.subject == subject {
                SubjectWrite {
                    subject: write.subject,
                    supersedes: BoundedVec::new(supersedes.clone()).unwrap(),
                    clock: SubjectClock {
                        entries: BoundedVec::new(clock.clone()).unwrap(),
                        truncated: false,
                    },
                }
            } else {
                write.clone()
            }
        })
        .collect();
    input.header.writes = BoundedVec::new(writes).unwrap();
}

/// The name subject every record here writes.
fn r1_name_subject() -> SubjectKey {
    SubjectKey::SpaceField(SpaceField::Name)
}

/// The `order` of `records` first, in that order, then the rest: the arrival
/// order a bucket takes.
fn r1_ordered(
    inputs: Vec<GovernanceInput>,
    records: &[RoomOperationId],
    order: [usize; 3],
) -> Vec<GovernanceInput> {
    let mut ordered = Vec::with_capacity(inputs.len());
    let mut rest = inputs;
    let wanted: Vec<RoomOperationId> = order.iter().map(|index| records[*index]).collect();
    for id in wanted {
        let at = rest
            .iter()
            .position(|input| input.operation.unsigned.operation_id == id)
            .expect("the record");
        ordered.push(rest.remove(at));
    }
    ordered.extend(rest);
    ordered
}

/// Case A (review): `x` writes S on chain X; `b` on D seq 1 supersedes `x`
/// with clock `{X:2, D:1}`; `h` on D seq 2, after `b`, supersedes nothing with
/// clock `{D:2}`. `h` dominates `b`, `b` dominates `x`, `h` does not dominate
/// `x`, so the maxima-only scan leaves `x` out of the dominated set while the
/// pairwise oracle puts it in. Returns the inputs in `order` and the heads a
/// checkpoint at them covers.
fn r1_case_a(order: [usize; 3]) -> (Vec<GovernanceInput>, Vec<RoomOperationId>) {
    let cast = cast();
    let mut story = Story::new(&cast, 8801, member_bits());
    let genesis = story.genesis;
    let x = r1_rename(&mut story, 0, "r1 case a x", vec![genesis]);
    let b = r1_rename(&mut story, 1, "r1 case a b", vec![x]);
    let h = r1_rename(&mut story, 1, "r1 case a h", vec![b]);
    let mut inputs = story.inputs();
    let h_input = inputs
        .iter()
        .find(|input| input.operation.unsigned.operation_id == h)
        .expect("h");
    let h_chain = chain_ref_of(&h_input.operation);
    // h's own dot alone: it supersedes nothing, so it does not hold X.
    r1_patch_write(
        &mut inputs,
        h,
        r1_name_subject(),
        Vec::new(),
        vec![(h_chain, 2)],
    );
    let records = [x, b, h];
    (r1_ordered(inputs, &records, order), vec![x, b, h])
}

/// Case B (review): a fork of chain D with equal depths. Chain X is five
/// records deep (`x` is the sixth), so a record that names `x` is at depth 6
/// whatever its chain position. On chain D, `d1` (seq 1) is the fork point;
/// `b` (seq 2, previous `d1`) supersedes `x`; `d2` (seq 2, previous `d1`) is
/// the other branch; `h` (seq 3, previous `d2`) names `x` as a causal parent
/// and supersedes nothing. `depth(b) == depth(h) == 6`, and `h` dominates `b`
/// by its chain sequence though `b` is not in its past: the equal-depth tie
/// follows the bucket's arrival order, so two devices disagree. Returns the
/// records before the fork, then `b` and `h` separately so a test can arrive
/// them in either order, then the heads.
fn r1_case_b() -> (
    Vec<GovernanceInput>,
    GovernanceInput,
    GovernanceInput,
    Vec<RoomOperationId>,
) {
    let cast = cast();
    let mut story = Story::new(&cast, 8802, member_bits());
    let genesis = story.genesis;
    // Chain X: genesis, four fillers, then `x` at depth 5.
    let mut last = genesis;
    for index in 0..4_u32 {
        let mut target = [0xe7; 32];
        target[..4].copy_from_slice(&index.to_be_bytes());
        last = story.invite(0, AccountId::from_bytes(target), vec![last]);
    }
    let x = r1_rename(&mut story, 0, "r1 case b x", vec![last]);
    // Chain D: the fork point and its two branches.
    let d1 = r1_description(&mut story, 1, "r1 case b d1", vec![genesis]);
    let d2 = r1_description(&mut story, 1, "r1 case b d2", vec![d1]);
    let b_control = RoomScopedControlAction::space_updated(&RoomSpaceUpdatedAction {
        version: WireVersion::new(),
        name: Some(RoomName::new("r1 case b b".to_string()).unwrap()),
        description: None,
        ext: Default::default(),
    })
    .unwrap();
    let b = story.sign(
        1,
        story.builder.space_draft(&b_control),
        vec![d1],
        Some((2, Some(d1))),
    );
    let h_control = RoomScopedControlAction::space_updated(&RoomSpaceUpdatedAction {
        version: WireVersion::new(),
        name: Some(RoomName::new("r1 case b h".to_string()).unwrap()),
        description: None,
        ext: Default::default(),
    })
    .unwrap();
    let h = story.sign(
        1,
        story.builder.space_draft(&h_control),
        vec![d2, x],
        Some((3, Some(d2))),
    );
    let mut inputs = story.inputs();
    let b_input = inputs
        .iter()
        .find(|input| input.operation.unsigned.operation_id == b)
        .expect("b");
    let d_chain = chain_ref_of(&b_input.operation);
    let x_input = inputs
        .iter()
        .find(|input| input.operation.unsigned.operation_id == x)
        .expect("x");
    let x_chain = chain_ref_of(&x_input.operation);
    let x_seq = x_input.operation.unsigned.id_body.author_seq;
    r1_patch_write(
        &mut inputs,
        b,
        r1_name_subject(),
        vec![x],
        vec![(d_chain, 2), (x_chain, x_seq)],
    );
    r1_patch_write(
        &mut inputs,
        h,
        r1_name_subject(),
        Vec::new(),
        vec![(d_chain, 3)],
    );
    let at = inputs
        .iter()
        .position(|input| input.operation.unsigned.operation_id == b)
        .expect("b");
    let b_input = inputs.remove(at);
    let at = inputs
        .iter()
        .position(|input| input.operation.unsigned.operation_id == h)
        .expect("h");
    let h_input = inputs.remove(at);
    (inputs, b_input, h_input, vec![x, h, b])
}

fn r1_digest(inputs: &[GovernanceInput], heads: &[RoomOperationId]) -> CheckpointDigest {
    let evaluator = evaluate(inputs);
    let scope = inputs[0].operation.unsigned.id_body.scope;
    evaluator
        .checkpoint_digest_at(scope, heads)
        .expect("a checkpoint digest")
}

/// R1 case A: every insertion order leaves `x` superseded and commits the
/// same stub list.
#[test]
fn a_non_transitive_chain_is_still_superseded_in_every_arrival_order() {
    let (first, heads) = r1_case_a([0, 1, 2]);
    let (second, _) = r1_case_a([0, 2, 1]);
    let one = r1_digest(&first, &heads);
    let two = r1_digest(&second, &heads);
    assert_eq!(
        one.stub_count, two.stub_count,
        "stub counts differ: {one:?} {two:?}"
    );
    assert_eq!(
        one.stub_root, two.stub_root,
        "stub roots differ: {one:?} {two:?}"
    );
    assert_eq!(one.state_root, two.state_root, "state roots differ");
    assert_eq!(one, two);
}

/// R1 case B: the equal-depth fork's tie must not follow arrival order.
#[test]
fn an_equal_depth_fork_tie_is_independent_of_arrival_order() {
    let (prefix, b, h, heads) = r1_case_b();
    let scope = prefix[0].operation.unsigned.id_body.scope;
    let room = prefix[0].operation.unsigned.id_body.scope.room_id;
    let digest = |b_first: bool| {
        let mut evaluator = GovernanceEvaluator::new(room, NOW_MS);
        let report = evaluator.insert(prefix.clone());
        assert!(report.refused.is_empty(), "refused {:?}", report.refused);
        let first = if b_first { b.clone() } else { h.clone() };
        let second = if b_first { h.clone() } else { b.clone() };
        let report = evaluator.insert(vec![first]);
        assert!(report.refused.is_empty(), "refused {:?}", report.refused);
        let report = evaluator.insert(vec![second]);
        assert!(report.refused.is_empty(), "refused {:?}", report.refused);
        evaluator
            .checkpoint_digest_at(scope, &heads)
            .expect("a checkpoint digest")
    };
    let one = digest(true);
    let two = digest(false);
    assert_eq!(
        one.stub_count, two.stub_count,
        "stub counts differ: {one:?} {two:?}"
    );
    assert_eq!(
        one.stub_root, two.stub_root,
        "stub roots differ: {one:?} {two:?}"
    );
    assert_eq!(one.state_root, two.state_root, "state roots differ");
    assert_eq!(one, two);
}
