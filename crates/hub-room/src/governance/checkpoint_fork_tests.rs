//! opus-governance HIGH: two checkpoints over the two branches of one
//! same-sequence fork commit the same covered root (the root holds each
//! chain's highest sequence only), so a digest kept by that root must never
//! answer for the other branch. Every peer judges both checkpoints alike,
//! whichever arrives first.
use super::*;

/// A Space rename by the owner device at `place`, naming `parents`.
fn rename_at(
    story: &mut Story<'_>,
    text: &str,
    place: (u64, Option<RoomOperationId>),
    parents: Vec<RoomOperationId>,
) -> RoomOperationId {
    story.tick();
    let control = RoomScopedControlAction::space_updated(
        &hub_core::room_scoped_control::RoomSpaceUpdatedAction {
            version: WireVersion::new(),
            name: Some(RoomName::new(text.to_string()).unwrap()),
            description: None,
            ext: Default::default(),
        },
    )
    .unwrap();
    let draft = story.builder.space_draft(&control);
    story.sign(0, draft, parents, Some(place))
}

/// The forked history: enough owner records for a checkpoint to be due, the
/// owner device's two renames at one sequence, and one honest checkpoint over
/// each branch, written by an author that holds only that branch. Returns the
/// story, the two branch records and the two checkpoints.
fn forked_checkpoints(cast: &[Author]) -> (Story<'_>, [RoomOperationId; 2], [RoomOperationId; 2]) {
    let mut story = Story::new(cast, 7301, member_bits());
    join_both(&mut story);
    let mut last = story.genesis;
    for index in 1..=u8::MAX {
        let mut target = [index; 32];
        target[0] = 0xf7;
        last = story.invite(0, AccountId::from_bytes(target), vec![]);
    }
    let place = story.next(0, &story.space());
    let left = rename_at(&mut story, "left branch", place, vec![last]);
    let right = rename_at(&mut story, "right branch", place, vec![last]);
    let all = story.inputs();
    let without = |skip: RoomOperationId| -> Vec<GovernanceInput> {
        all.iter()
            .filter(|input| input.operation.unsigned.operation_id != skip)
            .cloned()
            .collect()
    };
    let mut checkpoints = [left; 2];
    for (index, (author, head, other)) in
        [(2, left, right), (3, right, left)].into_iter().enumerate()
    {
        let holder = evaluate(&without(other));
        let digest = holder.checkpoint_digest_at(story.space(), &[head]).unwrap();
        let control = checkpoint_control(&digest, None);
        let (_, id) = sign_drafted_checkpoint(&mut story, &holder, author, &control, vec![head]);
        checkpoints[index] = id;
    }
    (story, [left, right], checkpoints)
}

/// Inserts `inputs` in two batches: everything but `late` first, then `late`.
fn evaluate_in_two(inputs: &[GovernanceInput], late: &[RoomOperationId]) -> GovernanceEvaluator {
    let room = inputs[0].operation.unsigned.id_body.scope.room_id;
    let mut evaluator = GovernanceEvaluator::new(room, NOW_MS);
    let (second, first): (Vec<GovernanceInput>, Vec<GovernanceInput>) = inputs
        .iter()
        .cloned()
        .partition(|input| late.contains(&input.operation.unsigned.operation_id));
    for batch in [first, second] {
        let report = evaluator.insert(batch);
        assert!(report.refused.is_empty(), "refused {:?}", report.refused);
    }
    evaluator
}

/// Both arrival orders give both honest checkpoints the same verdict: each
/// commits its own branch's state, which differs from the other's.
#[test]
fn checkpoints_over_two_branches_of_a_fork_are_judged_alike_in_both_orders() {
    let cast = cast();
    let (story, [left, right], [over_left, over_right]) = forked_checkpoints(&cast);
    let inputs = story.inputs();
    let left_first = evaluate_in_two(&inputs, &[right, over_right]);
    let right_first = evaluate_in_two(&inputs, &[left, over_left]);
    for (name, evaluator) in [("left first", &left_first), ("right first", &right_first)] {
        for checkpoint in [over_left, over_right] {
            assert_eq!(
                verdict(evaluator, checkpoint),
                GovernanceVerdict::Effective,
                "{name}: {checkpoint:?}"
            );
        }
    }
    assert_order_independent(&story, 7301);
}
