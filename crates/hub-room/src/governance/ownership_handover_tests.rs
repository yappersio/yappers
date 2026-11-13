//! ADR 0063, the ownership-finality design's section 7: an ownership offer
//! moves nothing until its heir accepts it; an acceptance stands on its
//! records alone; two that had not seen each other are a dispute that gives
//! the Space to nobody; ownership never flows back to a link's old owner.
//! Every story runs through `assert_order_independent`. Cast: 0 and 1 are
//! OWNER's devices, 2 and 3 MEMBER's, 4 THIRD's.
use super::*;
use crate::GovernanceOwnershipOffer;

fn effective(evaluator: &GovernanceEvaluator, id: RoomOperationId) {
    assert_eq!(verdict(evaluator, id), GovernanceVerdict::Effective);
}

fn without_effect(
    evaluator: &GovernanceEvaluator,
    id: RoomOperationId,
    reason: ScopedRejectReason,
) {
    assert_eq!(verdict(evaluator, id), no_effect(reason));
}

/// T1, the G4 construction: the owner hands the Space to MEMBER, who
/// accepts and appoints an Admin; months later the owner's fresh device
/// offers the Space to THIRD from a chain that never saw the handover, dated
/// later. Without an acceptance that offer does nothing: it has no effect,
/// MEMBER owns the Space and its appointment stands.
#[test]
fn t1_a_late_second_offer_changes_nothing() {
    let cast = cast();
    let mut story = Story::new(&cast, 6301, member_bits());
    let (member, third) = join_both(&mut story);
    let handover = story.hand_over(0, 2, MEMBER, member, vec![member, third]);
    let appointment = story.appoint(2, THIRD, third, vec![handover]);
    story.builder.step += 400;
    let forged = story.offer(1, THIRD, third, vec![third]);
    let evaluator = assert_order_independent(&story, 6301);
    effective(&evaluator, handover);
    effective(&evaluator, appointment);
    without_effect(
        &evaluator,
        forged,
        ScopedRejectReason::OwnershipOfferNotOwner,
    );
    assert_eq!(evaluator.owner(), Some(MEMBER));
}

/// T2: as T1, and THIRD accepts the forged offer without having seen the
/// handover: the two acceptances dispute the genesis link. Neither has
/// effect, the Space has no owner, MEMBER's appointment loses effect, and
/// the founder gets nothing back: an owner-only record it signs beside the
/// forged offer has no effect either.
#[test]
fn t2_an_accomplice_acceptance_disputes_the_handover_and_nobody_owns() {
    let cast = cast();
    let mut story = Story::new(&cast, 6302, member_bits());
    let (member, third) = join_both(&mut story);
    let handover = story.hand_over(0, 2, MEMBER, member, vec![member, third]);
    let appointment = story.appoint(2, THIRD, third, vec![handover]);
    let forged = story.offer(1, THIRD, third, vec![third]);
    let rival = story.accept_offer(4, forged, vec![forged]);
    let by_founder = story.appoint(1, MEMBER, member, vec![forged]);
    let evaluator = assert_order_independent(&story, 6302);
    for acceptance in [handover, rival] {
        without_effect(
            &evaluator,
            acceptance,
            ScopedRejectReason::OwnershipDisputed,
        );
    }
    assert!(!verdict(&evaluator, appointment).is_effective());
    assert!(!verdict(&evaluator, by_founder).is_effective());
    assert_eq!(evaluator.owner(), None);
}

/// T4: an heir that accepts a forged offer after it had seen the handover
/// is late: its acceptance has no effect and MEMBER stays the owner.
#[test]
fn t4_an_acceptance_that_had_seen_the_handover_is_late() {
    let cast = cast();
    let mut story = Story::new(&cast, 6304, member_bits());
    let (member, third) = join_both(&mut story);
    let handover = story.hand_over(0, 2, MEMBER, member, vec![member, third]);
    let forged = story.offer(1, THIRD, third, vec![third]);
    let late = story.accept_offer(4, forged, vec![forged, handover]);
    let evaluator = assert_order_independent(&story, 6304);
    effective(&evaluator, handover);
    without_effect(
        &evaluator,
        late,
        ScopedRejectReason::OwnershipAlreadyHandedOver,
    );
    assert_eq!(evaluator.owner(), Some(MEMBER));
}

/// T6: the owner's two devices offer the Space to MEMBER and THIRD at once;
/// only MEMBER accepts. MEMBER owns the Space, the other offer has no
/// effect, and THIRD's acceptance after it had seen MEMBER's is late.
#[test]
fn t6_of_two_honest_offers_the_accepted_one_counts() {
    let cast = cast();
    let mut story = Story::new(&cast, 6306, member_bits());
    let (member, third) = join_both(&mut story);
    let to_member = story.offer(0, MEMBER, member, vec![member, third]);
    let to_third = story.offer(1, THIRD, third, vec![member, third]);
    let accepted = story.accept_offer(2, to_member, vec![to_member]);
    let late = story.accept_offer(4, to_third, vec![to_third, accepted]);
    let evaluator = assert_order_independent(&story, 6306);
    effective(&evaluator, to_member);
    effective(&evaluator, accepted);
    without_effect(
        &evaluator,
        to_third,
        ScopedRejectReason::OwnershipOfferNotOwner,
    );
    without_effect(
        &evaluator,
        late,
        ScopedRejectReason::OwnershipAlreadyHandedOver,
    );
    assert_eq!(evaluator.owner(), Some(MEMBER));
    assert_eq!(evaluator.cut_component_size(accepted), 1);
}

/// The two honest offers of T6, both accepted before either heir saw the
/// other.
fn double_accept(story: &mut Story<'_>) -> [RoomOperationId; 4] {
    let (member, third) = join_both(story);
    let to_member = story.offer(0, MEMBER, member, vec![member, third]);
    let to_third = story.offer(1, THIRD, third, vec![member, third]);
    let by_member = story.accept_offer(2, to_member, vec![to_member]);
    let by_third = story.accept_offer(4, to_third, vec![to_third]);
    [to_member, to_third, by_member, by_third]
}

/// T7: both heirs accept before either saw the other: a dispute. THIRD
/// steps back with a close of its offer that had seen both acceptances:
/// MEMBER owns the Space. Both stepping back leaves the dispute standing.
#[test]
fn t7_a_double_accept_is_a_dispute_until_one_side_steps_back() {
    let cast = cast();
    let mut story = Story::new(&cast, 6307, member_bits());
    let [_, _, by_member, by_third] = double_accept(&mut story);
    let evaluator = assert_order_independent(&story, 6307);
    for acceptance in [by_member, by_third] {
        without_effect(
            &evaluator,
            acceptance,
            ScopedRejectReason::OwnershipDisputed,
        );
    }
    assert_eq!(evaluator.owner(), None);

    let mut story = Story::new(&cast, 6307, member_bits());
    let [_, to_third, by_member, by_third] = double_accept(&mut story);
    let step_back = story.close_offer(4, to_third, vec![by_member, by_third]);
    let evaluator = assert_order_independent(&story, 6308);
    effective(&evaluator, step_back);
    effective(&evaluator, by_member);
    without_effect(
        &evaluator,
        by_third,
        ScopedRejectReason::OwnershipOfferClosed,
    );
    assert_eq!(evaluator.owner(), Some(MEMBER));

    let mut story = Story::new(&cast, 6307, member_bits());
    let [to_member, to_third, by_member, by_third] = double_accept(&mut story);
    story.close_offer(4, to_third, vec![by_member, by_third]);
    story.close_offer(2, to_member, vec![by_member, by_third]);
    let evaluator = assert_order_independent(&story, 6309);
    for acceptance in [by_member, by_third] {
        without_effect(
            &evaluator,
            acceptance,
            ScopedRejectReason::OwnershipDisputed,
        );
    }
    assert_eq!(evaluator.owner(), None);
}

/// T8: a step back that had not seen the rival acceptance, and one outside
/// any dispute, change nothing.
#[test]
fn t8_a_step_back_outside_a_dispute_counts_for_nothing() {
    let cast = cast();
    let mut story = Story::new(&cast, 6310, member_bits());
    let [_, to_third, by_member, by_third] = double_accept(&mut story);
    story.close_offer(4, to_third, vec![by_third]);
    let evaluator = assert_order_independent(&story, 6310);
    for acceptance in [by_member, by_third] {
        without_effect(
            &evaluator,
            acceptance,
            ScopedRejectReason::OwnershipDisputed,
        );
    }
    assert_eq!(evaluator.owner(), None);

    let mut story = Story::new(&cast, 6311, member_bits());
    let (member, third) = join_both(&mut story);
    let offer = story.offer(0, MEMBER, member, vec![member, third]);
    let accepted = story.accept_offer(2, offer, vec![offer]);
    let close = story.close_offer(2, offer, vec![accepted]);
    let evaluator = assert_order_independent(&story, 6311);
    effective(&evaluator, close);
    effective(&evaluator, accepted);
    assert_eq!(evaluator.owner(), Some(MEMBER));
}

/// T9: a close by the owner (withdraw) or the heir (decline) that the
/// acceptance had seen leaves it without effect, and the link is not spent:
/// the founder still owns the Space. An acceptance that had not seen the
/// close stands.
#[test]
fn t9_a_close_the_acceptance_had_seen_keeps_the_owner() {
    let cast = cast();
    for (closer, seed) in [(0, 6312), (3, 6313)] {
        let mut story = Story::new(&cast, seed, member_bits());
        let (member, third) = join_both(&mut story);
        let offer = story.offer(0, MEMBER, member, vec![member, third]);
        let close = story.close_offer(closer, offer, vec![offer]);
        let accepted = story.accept_offer(2, offer, vec![close]);
        let evaluator = assert_order_independent(&story, seed);
        effective(&evaluator, close);
        without_effect(
            &evaluator,
            accepted,
            ScopedRejectReason::OwnershipOfferClosed,
        );
        assert_eq!(evaluator.owner(), Some(OWNER));
    }
    let mut story = Story::new(&cast, 6314, member_bits());
    let (member, third) = join_both(&mut story);
    let offer = story.offer(0, MEMBER, member, vec![member, third]);
    let close = story.close_offer(1, offer, vec![offer]);
    let accepted = story.accept_offer(2, offer, vec![offer]);
    let evaluator = assert_order_independent(&story, 6314);
    effective(&evaluator, close);
    effective(&evaluator, accepted);
    assert_eq!(evaluator.owner(), Some(MEMBER));
}

/// T10: a kick of the heir that its acceptance had seen leaves the
/// acceptance without effect, and the link spent: nobody owns the Space and
/// the founder does not get it back.
#[test]
fn t10_an_heir_that_accepts_while_kicked_gets_nothing() {
    let cast = cast();
    let mut story = Story::new(&cast, 6315, member_bits());
    let (member, third) = join_both(&mut story);
    let offer = story.offer(0, MEMBER, member, vec![member, third]);
    let kick = story.deny(
        4,
        RoomScopedDenialKind::GRANT_REVOKED,
        MEMBER,
        Some(member),
        vec![offer],
    );
    let accepted = story.accept_offer(2, offer, vec![kick]);
    let evaluator = assert_order_independent(&story, 6315);
    effective(&evaluator, kick);
    without_effect(
        &evaluator,
        accepted,
        ScopedRejectReason::OwnershipTargetNotMember,
    );
    assert_eq!(evaluator.owner(), None);
}

/// T11: a forged-old kick of the heir by the founder's fresh device, naming
/// the genesis, that the acceptance had not seen: it meets the new owner,
/// no loss cuts the acceptance, and the acceptance stands alone.
#[test]
fn t11_a_forged_old_kick_never_cuts_the_acceptance() {
    let cast = cast();
    let mut story = Story::new(&cast, 6316, member_bits());
    let (member, third) = join_both(&mut story);
    let handover = story.hand_over(0, 2, MEMBER, member, vec![member, third]);
    let kick = story.deny(
        1,
        RoomScopedDenialKind::GRANT_REVOKED,
        MEMBER,
        Some(member),
        vec![member, third],
    );
    let evaluator = assert_order_independent(&story, 6316);
    effective(&evaluator, handover);
    without_effect(&evaluator, kick, ScopedRejectReason::OwnerCannotBeDenied);
    assert_eq!(evaluator.cut_component_size(handover), 1);
    assert_eq!(evaluator.owner(), Some(MEMBER));
}

/// T12 (decision 91 as amended): the heir's leave from its other device that
/// had not seen the acceptance meets the new owner and has no effect; the
/// Space does not go back to the founder.
#[test]
fn t12_a_lagging_leave_of_the_heir_meets_the_new_owner() {
    let cast = cast();
    let mut story = Story::new(&cast, 6317, member_bits());
    let (member, third) = join_both(&mut story);
    let offer = story.offer(0, MEMBER, member, vec![member, third]);
    let leave = story.deny(
        3,
        RoomScopedDenialKind::MEMBER_LEFT,
        MEMBER,
        Some(member),
        vec![offer],
    );
    let accepted = story.accept_offer(2, offer, vec![offer]);
    let evaluator = assert_order_independent(&story, 6317);
    effective(&evaluator, accepted);
    without_effect(&evaluator, leave, ScopedRejectReason::OwnerCannotBeDenied);
    assert_eq!(evaluator.owner(), Some(MEMBER));
    assert_eq!(evaluator.membership(MEMBER), Some(member));
}

/// T13: the founder keeps every right until the acceptance: its record
/// between offer and acceptance that the acceptance had seen has effect;
/// one concurrent with the acceptance has none.
#[test]
fn t13_the_old_owner_holds_what_the_acceptance_had_seen() {
    let cast = cast();
    let mut story = Story::new(&cast, 6318, member_bits());
    let (member, third) = join_both(&mut story);
    let offer = story.offer(0, MEMBER, member, vec![member, third]);
    let seen = story.appoint(0, THIRD, third, vec![offer]);
    let concurrent = story.appoint(1, THIRD, third, vec![offer]);
    let accepted = story.accept_offer(2, offer, vec![seen]);
    let evaluator = assert_order_independent(&story, 6318);
    effective(&evaluator, accepted);
    effective(&evaluator, seen);
    assert!(!verdict(&evaluator, concurrent).is_effective());
    assert_eq!(evaluator.owner(), Some(MEMBER));
}

/// T14: two hops. MEMBER hands the Space on to THIRD; then the founder and
/// MEMBER's other device dispute the genesis link. The first handover is
/// disputed, THIRD's acceptance rests on a link without effect, and nobody
/// owns the Space.
#[test]
fn t14_a_dispute_of_an_earlier_link_leaves_the_space_without_owner() {
    let cast = cast();
    let mut story = Story::new(&cast, 6319, member_bits());
    let (member, third) = join_both(&mut story);
    let first = story.hand_over(0, 2, MEMBER, member, vec![member, third]);
    let second = story.hand_over(2, 4, THIRD, third, vec![first]);
    let evaluator = assert_order_independent(&story, 6319);
    effective(&evaluator, first);
    effective(&evaluator, second);
    assert_eq!(evaluator.owner(), Some(THIRD));

    let forged = story.offer(1, MEMBER, member, vec![member, third]);
    let rival = story.accept_offer(3, forged, vec![forged]);
    let evaluator = assert_order_independent(&story, 6320);
    for acceptance in [first, rival] {
        without_effect(
            &evaluator,
            acceptance,
            ScopedRejectReason::OwnershipDisputed,
        );
    }
    without_effect(&evaluator, second, ScopedRejectReason::IneffectiveReference);
    assert_eq!(evaluator.owner(), None);
}

/// The state the app reads (ADR 0063): an open offer until it is accepted
/// or closed, the contending heirs of a dispute, and no owner record while
/// nobody owns the Space.
#[test]
fn the_state_shows_open_offers_and_disputes() {
    let cast = cast();
    let mut story = Story::new(&cast, 6321, member_bits());
    let (member, third) = join_both(&mut story);
    let offer = story.offer(0, MEMBER, member, vec![member, third]);
    let evaluator = assert_order_independent(&story, 6321);
    assert_eq!(
        evaluator.state().ownership_offers(),
        &[GovernanceOwnershipOffer {
            operation_id: offer,
            offering_account_id: OWNER,
            heir_account_id: MEMBER,
            heir_membership_operation_id: member,
        }]
    );
    assert!(evaluator.state().ownership_dispute().is_empty());
    story.close_offer(2, offer, vec![offer]);
    let evaluator = assert_order_independent(&story, 6322);
    assert!(evaluator.state().ownership_offers().is_empty());
    assert_eq!(evaluator.owner(), Some(OWNER));

    let mut story = Story::new(&cast, 6323, member_bits());
    let [_, _, by_member, by_third] = double_accept(&mut story);
    let evaluator = assert_order_independent(&story, 6323);
    let mut contending = evaluator.state().ownership_dispute().to_vec();
    contending.sort_unstable();
    let mut expected = vec![MEMBER, THIRD];
    expected.sort_unstable();
    assert_eq!(contending, expected);
    assert!(evaluator.state().ownership_offers().is_empty());
    assert_eq!(evaluator.state().owner_account_id(), None);
    assert_eq!(evaluator.snapshot().owner(), None);
    for acceptance in [by_member, by_third] {
        without_effect(
            &evaluator,
            acceptance,
            ScopedRejectReason::OwnershipDisputed,
        );
    }
}
