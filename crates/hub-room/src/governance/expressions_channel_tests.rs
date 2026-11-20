//! Review M2: marking a channel as the Space's hidden expressions channel
//! takes `manage_expressions` beside `manage_channels`, and the Space holds
//! one: of the marked creations that stand, the lowest operation id. The
//! evaluator, the fold and a peer that pruned replaceable history agree.
//! Linked as a child of governance/tests.rs.
use std::collections::BTreeMap;

use super::*;

/// MEMBER joins through the owner's invite and holds a role carrying
/// `manage_expressions`. Returns the acceptance and the assignment.
fn member_with_expressions(story: &mut Story<'_>) -> (RoomOperationId, RoomOperationId) {
    let genesis = story.genesis;
    let invite = story.invite(0, MEMBER, vec![genesis]);
    let member = story.accept(2, invite, vec![invite]);
    let role = story.define_role(0, RoomPermissions::MANAGE_EXPRESSIONS, vec![member]);
    let assignment = story.assign(0, role, MEMBER, member, vec![role, member]);
    (member, assignment)
}

/// A rule rejection of `reason`.
fn rejected(reason: ScopedRejectReason) -> GovernanceVerdict {
    GovernanceVerdict::Reject(GovernanceRejectReason::Rule(reason))
}

/// The expressions channel the evaluator and the fold each report.
fn expressions_channels(story: &Story<'_>) -> (Vec<RoomChannelId>, Vec<RoomChannelId>) {
    let evaluator = evaluate(&story.inputs());
    let governed = evaluator
        .state()
        .channels()
        .filter(|(_, channel)| channel.expressions)
        .map(|(channel_id, _)| channel_id)
        .collect();
    let folded = fold(story)
        .channels
        .iter()
        .filter(|(_, channel)| channel.expressions)
        .map(|(channel_id, _)| *channel_id)
        .collect();
    (governed, folded)
}

#[test]
fn a_member_without_manage_expressions_cannot_mark_the_expressions_channel() {
    let cast = cast();
    let mut story = Story::new(&cast, 9_101, member_bits());
    let genesis = story.genesis;
    let invite = story.invite(0, MEMBER, vec![genesis]);
    story.accept(2, invite, vec![invite]);
    // The member manages channels, so a plain channel is fine.
    let (_, plain) = story.create_channel(2);
    let (marked_channel, marked) = story.create_expressions_channel(2);
    let evaluator = assert_order_independent(&story, 9_101);
    assert_eq!(verdict(&evaluator, plain), GovernanceVerdict::Effective);
    assert_eq!(
        verdict(&evaluator, marked),
        rejected(ScopedRejectReason::ExpressionsChannelCreatePermissionDenied)
    );
    assert!(evaluator.state().channel(marked_channel).is_none());
    assert!(fold(&story).channel(marked_channel).is_none());
    assert_eq!(expressions_channels(&story), (Vec::new(), Vec::new()));
}

#[test]
fn a_member_holding_manage_expressions_marks_the_expressions_channel() {
    let cast = cast();
    let mut story = Story::new(&cast, 9_102, member_bits());
    member_with_expressions(&mut story);
    let (channel, creation) = story.create_expressions_channel(2);
    let evaluator = assert_order_independent(&story, 9_102);
    assert_eq!(verdict(&evaluator, creation), GovernanceVerdict::Effective);
    assert_eq!(expressions_channels(&story), (vec![channel], vec![channel]));
}

/// Two marked creations, by the owner and by a member holding the bit, in
/// every arrival order: the lower operation id is the expressions channel
/// and the other has no effect, in the evaluator and the fold alike.
#[test]
fn the_space_holds_one_expressions_channel_the_lowest_marked_id() {
    let cast = cast();
    let mut story = Story::new(&cast, 9_103, member_bits());
    member_with_expressions(&mut story);
    let (owner_channel, by_owner) = story.create_expressions_channel(0);
    let (member_channel, by_member) = story.create_expressions_channel(2);
    let (winner, winner_channel, loser, loser_channel) = if by_owner < by_member {
        (by_owner, owner_channel, by_member, member_channel)
    } else {
        (by_member, member_channel, by_owner, owner_channel)
    };
    let evaluator = assert_order_independent(&story, 9_103);
    assert_eq!(verdict(&evaluator, winner), GovernanceVerdict::Effective);
    assert_eq!(
        verdict(&evaluator, loser),
        rejected(ScopedRejectReason::ExpressionsChannelExists)
    );
    assert!(evaluator.state().channel(loser_channel).is_none());
    assert_eq!(
        expressions_channels(&story),
        (vec![winner_channel], vec![winner_channel])
    );
}

/// A peer that pruned the Space's earlier names to stubs judges both marked
/// creations, arriving after the pruning, exactly as the peer that kept
/// every record.
#[test]
fn pruned_and_keeping_peers_agree_on_the_expressions_channel() {
    let cast = cast();
    let mut story = Story::new(&cast, 9_104, member_bits());
    let (member, assignment) = member_with_expressions(&mut story);
    let first = rename_space(&mut story, 0, "First", vec![assignment, member]);
    let second = rename_space(&mut story, 0, "Second", vec![first]);
    let last = rename_space(&mut story, 0, "Last", vec![second]);
    let (_, by_owner) = story.create_expressions_channel(0);
    let (_, by_member) = story.create_expressions_channel(2);
    let inputs = story.inputs();
    let full = evaluate(&inputs);
    let mut stubs = BTreeMap::new();
    for id in [first, second] {
        stubs.insert(id, full.stub(id).expect("a replaceable name"));
    }
    let late = [by_owner, by_member];
    let early: Vec<GovernanceInput> = inputs
        .iter()
        .filter(|input| {
            let id = input.operation.unsigned.operation_id;
            !late.contains(&id) && !stubs.contains_key(&id)
        })
        .cloned()
        .collect();
    let late_inputs: Vec<GovernanceInput> = inputs
        .iter()
        .filter(|input| late.contains(&input.operation.unsigned.operation_id))
        .cloned()
        .collect();
    let mut pruned = GovernanceEvaluator::new(story.room(), NOW_MS);
    pruned.seed_stubs(stubs);
    assert!(pruned.insert(early).refused.is_empty());
    assert!(pruned.insert(late_inputs).refused.is_empty());
    for id in [last, by_owner, by_member] {
        assert_eq!(
            pruned.verdict(id),
            full.verdict(id),
            "{id:?} verdict differs"
        );
    }
    let marked = |evaluator: &GovernanceEvaluator| {
        evaluator
            .state()
            .channels()
            .filter(|(_, channel)| channel.expressions)
            .map(|(channel_id, _)| channel_id)
            .collect::<Vec<_>>()
    };
    assert_eq!(marked(&pruned).len(), 1);
    assert_eq!(marked(&pruned), marked(&full));
}

/// A refused marked creation never holds the Space's one channel: the
/// member without `manage_expressions` is refused and the owner's marked
/// creation stands, whichever operation id is lower and in every arrival
/// order, in the evaluator and the fold alike.
#[test]
fn a_refused_marked_creation_does_not_block_the_permitted_one() {
    let cast = cast();
    let mut story = Story::new(&cast, 9_105, member_bits());
    let genesis = story.genesis;
    let invite = story.invite(0, MEMBER, vec![genesis]);
    story.accept(2, invite, vec![invite]);
    let (member_channel, by_member) = story.create_expressions_channel(2);
    let (owner_channel, by_owner) = story.create_expressions_channel(0);
    let evaluator = assert_order_independent(&story, 9_105);
    assert_eq!(
        verdict(&evaluator, by_member),
        rejected(ScopedRejectReason::ExpressionsChannelCreatePermissionDenied)
    );
    assert_eq!(verdict(&evaluator, by_owner), GovernanceVerdict::Effective);
    assert!(evaluator.state().channel(member_channel).is_none());
    assert_eq!(
        expressions_channels(&story),
        (vec![owner_channel], vec![owner_channel])
    );
}
