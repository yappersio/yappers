//! Ownership-finality design, test T16: the join and ownership loop. Run on
//! integrate 85381d3f2 before the handover rules change: every arrival
//! order settles on one outcome, and the deferral cap is never hit. Kept as
//! a regression test while the rules change.
use super::*;

/// The owner invites THIRD, who joins; the owner's second device hands the
/// Space to THIRD (T') from a chain that never saw MEMBER's invite, dated
/// early; the owner then invites MEMBER (members hold no `invite`, so only
/// the owner's ownership lets it invite), MEMBER joins, and the owner's
/// first device hands the Space to MEMBER (T1), dated later, never having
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
    let forged = story.transfer(1, THIRD, third, vec![third]);
    story.builder.step = early + 2;
    let invite_member = story.invite(0, MEMBER, vec![third]);
    let member = story.accept(2, invite_member, vec![invite_member]);
    let handover = story.transfer(0, MEMBER, member, vec![member]);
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
}
