//! Ownership-finality design, test T16: the join and ownership loop. On
//! integrate 85381d3f2, before ADR 0063, every arrival order already settled
//! on one outcome (owner by timestamp). Under ADR 0063 the two acceptances
//! dispute the genesis link: every arrival order ends with no owner, one
//! outcome, and the deferral cap is never hit.
use super::*;

/// The owner invites THIRD, who joins; the owner's second device offers the
/// Space to THIRD, who accepts (T'), from a chain that never saw MEMBER's
/// invite; the owner then invites MEMBER (members hold no `invite`, so only
/// the owner's ownership lets it invite), MEMBER joins, and the owner's
/// first device hands the Space to MEMBER, who accepts (T1), never having
/// seen T'. Returns the story and (T', MEMBER's invite, MEMBER's join, T1).
fn t16(cast: &[Author], forged_last: bool) -> (Story<'_>, [RoomOperationId; 4]) {
    let bits = member_bits().difference(RoomPermissions::INVITE);
    let mut story = Story::new(cast, 9901, bits);
    let genesis = story.genesis;
    let invite_third = story.invite(0, THIRD, vec![genesis]);
    let third = story.accept(4, invite_third, vec![invite_third]);
    let early = story.builder.step;
    if forged_last {
        story.builder.step += 400;
    }
    let forged = story.hand_over(1, 4, THIRD, third, vec![third]);
    story.builder.step = early + 2;
    let invite_member = story.invite(0, MEMBER, vec![third]);
    let member = story.accept(2, invite_member, vec![invite_member]);
    let handover = story.hand_over(0, 2, MEMBER, member, vec![member]);
    (story, [forged, invite_member, member, handover])
}

fn describe_outcome(evaluator: &GovernanceEvaluator, ids: &[(&str, RoomOperationId)]) -> String {
    let mut out = format!("owner={:?}", evaluator.owner());
    for (name, id) in ids {
        out.push_str(&format!(" {name}={:?}", evaluator.verdict(*id)));
    }
    out
}

#[test]
fn t16_the_join_and_ownership_loop_settles_alike_in_every_order() {
    for forged_last in [false, true] {
        probe(forged_last);
    }
}

fn probe(forged_last: bool) {
    let cast = cast();
    let (story, [forged, invite_member, member, handover]) = t16(&cast, forged_last);
    let ids = [
        ("T'", forged),
        ("invite_member", invite_member),
        ("member_join", member),
        ("T1", handover),
    ];
    let inputs = story.inputs();
    let mut seen = BTreeMap::<String, Vec<String>>::new();
    let mut record = |label: String, evaluator: &GovernanceEvaluator| {
        seen.entry(describe_outcome(evaluator, &ids))
            .or_default()
            .push(label);
    };
    record("forward".into(), &evaluate(&inputs));
    let mut reversed = inputs.clone();
    reversed.reverse();
    record("reversed".into(), &evaluate(&reversed));
    let mut rng = SplitMix64(9901);
    for round in 0..32 {
        record(
            format!("shuffled {round}"),
            &evaluate_shuffled(&inputs, &mut rng),
        );
    }
    for last in [forged, handover, member, invite_member] {
        let (late, early): (Vec<GovernanceInput>, Vec<GovernanceInput>) = inputs
            .iter()
            .cloned()
            .partition(|input| input.operation.unsigned.operation_id == last);
        let mut evaluator = GovernanceEvaluator::new(story.room(), NOW_MS);
        let first = evaluator.insert(early);
        let second = evaluator.insert(late);
        record(
            format!("{last:?} last (capped {} {})", first.capped, second.capped),
            &evaluator,
        );
    }
    for (outcome, labels) in &seen {
        eprintln!(
            "T16 OUTCOME {outcome}\n    in {} runs: {:?}",
            labels.len(),
            labels
        );
    }
    assert_eq!(seen.len(), 1, "T16 settles on one outcome in every order");
    let (outcome, labels) = seen.iter().next().unwrap();
    assert!(outcome.starts_with("owner=None"), "{outcome}");
    assert!(labels.iter().all(|label| !label.contains("capped true")));
}
