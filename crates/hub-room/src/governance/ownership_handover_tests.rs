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

/// T3: two heirs accept one link's offers without having seen each other,
/// one of them dated ahead. At NOW only MEMBER's acceptance stands; once
/// THIRD's falls due the two stand and neither had seen the other, so
/// ownership is disputed: neither has effect, the Space has no owner, and
/// the founder does not get it back. Both arrival orders and a fresh
/// evaluator past that date reach the same verdicts.
#[test]
fn t3_a_future_acceptance_by_another_heir_once_due_disputes_in_every_order() {
    let cast = cast();
    let mut story = Story::new(&cast, 6303, member_bits());
    let (member, third) = join_both(&mut story);
    let to_member = story.offer(0, MEMBER, member, vec![member, third]);
    let to_third = story.offer(1, THIRD, third, vec![member, third]);
    let by_member = story.accept_offer(2, to_member, vec![to_member]);
    let due = NOW_MS + 10 * FUTURE_DATED_MS;
    let by_third = story.accept_offer_at(4, to_third, vec![to_third], due);
    let inputs = story.inputs();

    let mut forward = evaluate(&inputs);
    let mut reversed = inputs.clone();
    reversed.reverse();
    let mut backward = evaluate(&reversed);
    for evaluator in [&forward, &backward] {
        assert_eq!(
            verdict(evaluator, by_third),
            GovernanceVerdict::Pending(GovernanceWait::FutureDated)
        );
        effective(evaluator, by_member);
        assert_eq!(evaluator.owner(), Some(MEMBER));
    }
    assert_eq!(verdicts(&forward), verdicts(&backward));

    forward.set_now(due);
    backward.set_now(due);
    let mut fresh = GovernanceEvaluator::new(story.room(), due);
    assert!(fresh.insert(inputs).refused.is_empty());
    for evaluator in [&forward, &backward, &fresh] {
        for acceptance in [by_member, by_third] {
            without_effect(evaluator, acceptance, ScopedRejectReason::OwnershipDisputed);
        }
        assert_eq!(evaluator.owner(), None);
    }
    assert_eq!(verdicts(&forward), verdicts(&backward));
    assert_eq!(verdicts(&forward), verdicts(&fresh));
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

/// T5: the OWNER heads an offer and the acceptance that takes it name decide
/// nothing. A non-owner's earlier offer leaves the subject's previous OWNER
/// head without effect; the owner's offer names or omits it, and the
/// acceptance names or omits the offer's OWNER head. Every combination hands
/// the Space to MEMBER.
#[test]
fn t5_owner_heads_decide_nothing() {
    fn name_owner_heads(
        inputs: &mut [GovernanceInput],
        id: RoomOperationId,
        supersedes: Vec<RoomOperationId>,
    ) {
        let input = inputs
            .iter_mut()
            .find(|input| input.operation.unsigned.operation_id == id)
            .expect("the record");
        let mut writes = input.header.writes.clone().into_inner();
        let write = writes
            .iter_mut()
            .find(|write| write.subject == SubjectKey::SpaceField(SpaceField::Owner))
            .expect("an OWNER write");
        write.supersedes = BoundedVec::new(supersedes).expect("at most eight heads");
        input.header.writes = BoundedVec::new(writes).expect("the header's writes");
    }

    let cast = cast();
    let mut story = Story::new(&cast, 6305, member_bits());
    let (member, third) = join_both(&mut story);
    let stray = story.offer(4, THIRD, third, vec![member, third]);
    let offer = story.offer(0, MEMBER, member, vec![member, third]);
    let accepted = story.accept_offer(2, offer, vec![offer]);
    for offer_names_stray in [false, true] {
        for acceptance_names_offer in [false, true] {
            let mut inputs = story.inputs();
            name_owner_heads(
                &mut inputs,
                offer,
                if offer_names_stray {
                    vec![stray]
                } else {
                    Vec::new()
                },
            );
            name_owner_heads(
                &mut inputs,
                accepted,
                if acceptance_names_offer {
                    vec![offer]
                } else {
                    Vec::new()
                },
            );
            let evaluator = evaluate(&inputs);
            effective(&evaluator, offer);
            effective(&evaluator, accepted);
            assert_eq!(
                evaluator.owner(),
                Some(MEMBER),
                "offer names stray={offer_names_stray}, acceptance names offer={acceptance_names_offer}"
            );
        }
    }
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

/// OWN-2: one heir accepting the same offer from two devices is one
/// contender, not a dispute. The least operation id is the handover and the
/// Space stays the heir's in every order.
#[test]
fn own2_two_acceptances_by_one_heir_are_one_contender() {
    let cast = cast();
    let mut story = Story::new(&cast, 6330, member_bits());
    let (member, third) = join_both(&mut story);
    let offer = story.offer(0, MEMBER, member, vec![member, third]);
    let first = story.accept_offer(2, offer, vec![offer]);
    let second = story.accept_offer(3, offer, vec![offer]);
    let evaluator = assert_order_independent(&story, 6330);
    for acceptance in [first, second] {
        effective(&evaluator, acceptance);
        assert_eq!(evaluator.cut_component_size(acceptance), 1);
    }
    assert_eq!(evaluator.owner(), Some(MEMBER));
    assert!(evaluator.state().ownership_dispute().is_empty());
}

/// OWN-2: a former heir's fork from another of its devices cannot dispute
/// the handover it already made; both acceptances are one contender and the
/// heir still owns the Space.
#[test]
fn own2_a_former_heirs_fork_cannot_dispute() {
    let cast = cast();
    let mut story = Story::new(&cast, 6331, member_bits());
    let (member, third) = join_both(&mut story);
    let handover = story.hand_over(0, 2, MEMBER, member, vec![member, third]);
    let forged = story.offer(1, MEMBER, member, vec![member, third]);
    let fork = story.accept_offer(3, forged, vec![forged]);
    let evaluator = assert_order_independent(&story, 6331);
    assert_eq!(evaluator.owner(), Some(MEMBER));
    assert!(evaluator.state().ownership_dispute().is_empty());
    for acceptance in [handover, fork] {
        effective(&evaluator, acceptance);
    }
}

/// F6: every open, effective acceptance of the heir's link takes the old
/// owner's ownership, so the old owner's client records each in every channel.
#[test]
fn f6_every_open_sibling_takes_the_old_owners_ownership() {
    let cast = cast();
    let mut story = Story::new(&cast, 6360, member_bits());
    let (member, third) = join_both(&mut story);
    let offer = story.offer(0, MEMBER, member, vec![member, third]);
    let first = story.accept_offer(2, offer, vec![offer]);
    let sibling = story.accept_offer(3, offer, vec![offer]);
    let evaluator = assert_order_independent(&story, 6360);
    effective(&evaluator, first);
    effective(&evaluator, sibling);
    for acceptance in [first, sibling] {
        let subjects = evaluator.state().loss_subjects(acceptance);
        assert!(subjects.contains(&OWNER), "{acceptance:?}: {subjects:?}");
    }
}

/// F3: an offer naming a sibling acceptance without effect still binds while
/// another member of the same logical link has effect, so the chain goes on.
#[test]
fn f3_an_offer_naming_an_ineffective_sibling_still_continues_the_chain() {
    let cast = cast();
    let mut story = Story::new(&cast, 6333, member_bits());
    let (member, third) = join_both(&mut story);
    let offer = story.offer(0, MEMBER, member, vec![member, third]);
    let first = story.accept_offer(2, offer, vec![offer]);
    let sibling = story.accept_offer(3, offer, vec![offer, first]);
    let next_offer = story.offer(2, THIRD, third, vec![first]);
    let second = story.accept_offer(4, next_offer, vec![next_offer]);
    let mut inputs = story.inputs();
    inputs
        .iter_mut()
        .find(|input| input.operation.unsigned.operation_id == next_offer)
        .expect("the next offer")
        .header
        .authority = BoundedVec::new(vec![sibling]).unwrap();
    let evaluator = assert_order_independent_with(&story, inputs, 6333);
    effective(&evaluator, first);
    without_effect(
        &evaluator,
        sibling,
        ScopedRejectReason::OwnershipAlreadyHandedOver,
    );
    effective(&evaluator, next_offer);
    effective(&evaluator, second);
    assert_eq!(evaluator.owner(), Some(THIRD));
}

/// F4: a lagging kick faces the new owner when any open member of the
/// handover's logical link had not seen it, whichever sibling carries the
/// lower id.
#[test]
fn f4_a_kick_faces_the_owner_through_any_lagging_sibling() {
    let cast = cast();
    let mut lower_first = None;
    let mut lower_second = None;
    for offset in 0..64_usize {
        let mut story = Story::new(&cast, 6334, member_bits());
        story.builder.step += offset;
        let (member, third) = join_both(&mut story);
        let offer = story.offer(0, MEMBER, member, vec![member, third]);
        let kick = story.deny(
            1,
            RoomScopedDenialKind::GRANT_REVOKED,
            MEMBER,
            Some(member),
            vec![offer],
        );
        let saw = story.accept_offer(2, offer, vec![offer, kick]);
        let missed = story.accept_offer(3, offer, vec![offer]);
        if saw < missed && lower_first.is_none() {
            lower_first = Some(offset);
        }
        if missed < saw && lower_second.is_none() {
            lower_second = Some(offset);
        }
        if lower_first.is_some() && lower_second.is_some() {
            break;
        }
    }
    let (Some(lower_first), Some(lower_second)) = (lower_first, lower_second) else {
        panic!("the helper produced no two sibling id orders in 64 tries");
    };
    for offset in [lower_first, lower_second] {
        let mut story = Story::new(&cast, 6334, member_bits());
        story.builder.step += offset;
        let (member, third) = join_both(&mut story);
        let offer = story.offer(0, MEMBER, member, vec![member, third]);
        let kick = story.deny(
            1,
            RoomScopedDenialKind::GRANT_REVOKED,
            MEMBER,
            Some(member),
            vec![offer],
        );
        let saw = story.accept_offer(2, offer, vec![offer, kick]);
        let missed = story.accept_offer(3, offer, vec![offer]);
        let evaluator = assert_order_independent(&story, 6334);
        effective(&evaluator, saw);
        effective(&evaluator, missed);
        without_effect(&evaluator, kick, ScopedRejectReason::OwnerCannotBeDenied);
        assert_eq!(evaluator.owner(), Some(MEMBER));
        assert!(evaluator.state().ownership_dispute().is_empty());
    }
}

/// R1: an owner record naming a sibling acceptance of the heir's logical
/// link has owner standing, even when that acceptance is not the group's
/// least-id name.
#[test]
fn r1_a_record_naming_a_sibling_acceptance_has_owner_standing() {
    let cast = cast();
    let mut story = Story::new(&cast, 6332, member_bits());
    let (member, third) = join_both(&mut story);
    let offer = story.offer(0, MEMBER, member, vec![member, third]);
    let a = story.accept_offer(2, offer, vec![offer]);
    let b = story.accept_offer(3, offer, vec![offer]);
    let (device, non_least) = if a < b { (3, b) } else { (2, a) };
    let appointment = story.appoint(device, THIRD, third, vec![non_least]);
    let mut inputs = story.inputs();
    let input = inputs
        .iter_mut()
        .find(|input| input.operation.unsigned.operation_id == appointment)
        .expect("the appointment");
    input.header.authority = BoundedVec::new(vec![non_least]).unwrap();
    let evaluator = evaluate(&inputs);
    effective(&evaluator, appointment);
    assert_eq!(evaluator.owner(), Some(MEMBER));
    inputs.reverse();
    let reversed = evaluate(&inputs);
    effective(&reversed, appointment);
    assert_eq!(reversed.owner(), Some(MEMBER));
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
/// MEMBER's other device sign a second acceptance of the genesis link. Both
/// acceptances are the same heir's logical link, so they are both effective,
/// THIRD's acceptance still rests on an effective link, and THIRD owns the
/// Space: the ex-owner never owns the Space again.
#[test]
fn t14_a_dispute_of_an_earlier_link_leaves_the_space_without_owner() {
    let cast = cast();
    let mut story = Story::new(&cast, 6319, member_bits());
    let (member, third) = join_both(&mut story);
    let first = story.hand_over(0, 2, MEMBER, member, vec![member, third]);
    let second = story.hand_over(2, 4, THIRD, third, vec![first]);
    let forged = story.offer(1, MEMBER, member, vec![member, third]);
    let rival = story.accept_offer(3, forged, vec![forged]);
    let mut inputs = story.inputs();
    let second_offer = inputs
        .iter()
        .find_map(|input| {
            let operation = &input.operation;
            (operation.unsigned.operation_id == second)
                .then(|| {
                    hub_core::room_scoped_governance::decode_governance_record_body(
                        operation.unsigned.id_body.operation_body.as_slice(),
                    )
                    .ok()?
                    .decode_action()
                    .ok()
                })
                .flatten()
                .and_then(|action| match action {
                    Action::OwnershipAccepted(accepted) => Some(accepted.offer_operation_id),
                    _ => None,
                })
        })
        .expect("the second acceptance names its offer");
    inputs
        .iter_mut()
        .find(|input| input.operation.unsigned.operation_id == second_offer)
        .expect("the second offer")
        .header
        .authority = BoundedVec::new(vec![first]).unwrap();
    let evaluator = assert_order_independent_with(&story, inputs, 6319);
    for acceptance in [first, rival, second] {
        effective(&evaluator, acceptance);
    }
    assert_eq!(evaluator.owner(), Some(THIRD));
    assert!(evaluator.state().ownership_dispute().is_empty());

    // The same history, with the later offer naming the other sibling.
    let mut inputs = story.inputs();
    let second_offer = inputs
        .iter()
        .find_map(|input| {
            let operation = &input.operation;
            (operation.unsigned.operation_id == second)
                .then(|| {
                    hub_core::room_scoped_governance::decode_governance_record_body(
                        operation.unsigned.id_body.operation_body.as_slice(),
                    )
                    .ok()?
                    .decode_action()
                    .ok()
                })
                .flatten()
                .and_then(|action| match action {
                    Action::OwnershipAccepted(accepted) => Some(accepted.offer_operation_id),
                    _ => None,
                })
        })
        .expect("the second acceptance names its offer");
    inputs
        .iter_mut()
        .find(|input| input.operation.unsigned.operation_id == second_offer)
        .expect("the second offer")
        .header
        .authority = BoundedVec::new(vec![rival]).unwrap();
    let evaluator = assert_order_independent_with(&story, inputs, 6341);
    for acceptance in [first, rival, second] {
        effective(&evaluator, acceptance);
    }
    assert_eq!(evaluator.owner(), Some(THIRD));
}

/// R1: a former heir's lower-id fork of its old acceptance, signed after a
/// later handover, is another member of the same logical link and changes
/// nothing: THIRD still owns the Space.
#[test]
fn r1_an_ex_owners_lower_id_fork_after_a_later_handover_changes_nothing() {
    let cast = cast();
    let mut lower = Vec::new();
    let mut higher = Vec::new();
    for offset in 0..64_usize {
        let mut story = Story::new(&cast, 6350, member_bits());
        story.builder.step += offset;
        let (member, third) = join_both(&mut story);
        let offer = story.offer(0, MEMBER, member, vec![member, third]);
        let first = story.accept_offer(2, offer, vec![offer]);
        let second = story.hand_over(2, 4, THIRD, third, vec![first]);
        let fork = story.accept_offer(3, offer, vec![offer]);
        if fork < first {
            lower.push(offset);
        } else if fork > first {
            higher.push(offset);
        }
        let _ = second;
    }
    assert!(
        !lower.is_empty() && !higher.is_empty(),
        "the helper produced no lower and higher fork ids in 64 tries"
    );
    for offset in [lower[0], higher[0]] {
        let mut story = Story::new(&cast, 6350, member_bits());
        story.builder.step += offset;
        let (member, third) = join_both(&mut story);
        let offer = story.offer(0, MEMBER, member, vec![member, third]);
        let first = story.accept_offer(2, offer, vec![offer]);
        let second = story.hand_over(2, 4, THIRD, third, vec![first]);
        let fork = story.accept_offer(3, offer, vec![offer]);
        assert_ne!(fork, first, "a different acceptance");
        for named in [first, fork] {
            let mut inputs = story.inputs();
            let second_offer = inputs
                .iter()
                .find_map(|input| {
                    let operation = &input.operation;
                    (operation.unsigned.operation_id == second)
                        .then(|| {
                            hub_core::room_scoped_governance::decode_governance_record_body(
                                operation.unsigned.id_body.operation_body.as_slice(),
                            )
                            .ok()?
                            .decode_action()
                            .ok()
                        })
                        .flatten()
                        .and_then(|action| match action {
                            Action::OwnershipAccepted(accepted) => {
                                Some(accepted.offer_operation_id)
                            }
                            _ => None,
                        })
                })
                .expect("the second acceptance names its offer");
            inputs
                .iter_mut()
                .find(|input| input.operation.unsigned.operation_id == second_offer)
                .expect("the second offer")
                .header
                .authority = BoundedVec::new(vec![named]).unwrap();
            let evaluator = assert_order_independent_with(&story, inputs, 6350);
            effective(&evaluator, second);
            assert_eq!(evaluator.owner(), Some(THIRD));
            assert_ne!(evaluator.owner(), Some(MEMBER));
            assert!(evaluator.state().ownership_dispute().is_empty());
            assert!(verdict(&evaluator, fork).is_effective());
        }
    }
}

/// T14b: two hops, and a distinct account disputes the first link. Then the
/// first handover is disputed, the second acceptance rests on a link without
/// effect, and nobody owns the Space.
#[test]
fn t14b_a_distinct_heirs_dispute_of_an_earlier_link_leaves_the_space_without_owner() {
    let cast = cast();
    let mut story = Story::new(&cast, 6320, member_bits());
    let (member, third) = join_both(&mut story);
    let first = story.hand_over(0, 2, MEMBER, member, vec![member, third]);
    let second = story.hand_over(2, 4, THIRD, third, vec![first]);

    // MEMBER's lagging other device offers link A1 back to the founder; the
    // founder accepts it without having seen the second handover. The two
    // acceptances of A1 dispute it and nobody owns the Space.
    let forged = story.offer(3, OWNER, story.genesis, vec![first]);
    let rival = story.accept_offer(1, forged, vec![forged]);
    let evaluator = assert_order_independent(&story, 6320);
    effective(&evaluator, first);
    for acceptance in [second, rival] {
        without_effect(
            &evaluator,
            acceptance,
            ScopedRejectReason::OwnershipDisputed,
        );
    }
    assert_eq!(evaluator.owner(), None);
}

/// OWN-4: a chain of handovers, about 1,000 offer and acceptance records,
/// evaluates near-linearly: the owner queries index title records by link and
/// offer, and each logical link's class is kept as it becomes present, so no
/// judgment walks the handover chain (round 8). The timed evaluations run
/// without the whole-past oracles; the smaller history is also evaluated with
/// every oracle on and must judge alike.
#[test]
fn own4_a_thousand_title_records_stay_near_linear() {
    let cast = cast();
    let mut timings = Vec::new();
    let mut judged = Vec::new();
    for handovers in [125_usize, 500] {
        let mut story = Story::new(&cast, 6340, member_bits());
        let (member, third) = join_both(&mut story);
        let mut last = story.hand_over(0, 2, MEMBER, member, vec![member, third]);
        for hop in 0..handovers - 1 {
            last = if hop % 2 == 0 {
                story.hand_over(2, 0, OWNER, story.genesis, vec![last])
            } else {
                story.hand_over(0, 2, MEMBER, member, vec![last])
            };
        }
        let inputs = story.inputs();
        let checked = (handovers == 125).then(|| verdicts(&evaluate(&inputs)));
        let (evaluator, elapsed) = {
            let _no_oracles = without_oracles();
            let started = std::time::Instant::now();
            let evaluator = evaluate(&inputs);
            (evaluator, started.elapsed())
        };
        if let Some(checked) = checked {
            assert_eq!(
                verdicts(&evaluator),
                checked,
                "the oracles judged otherwise"
            );
        }
        // The same evaluation walking the handover chain per judgment, as
        // before round 8: the before number of the measurement.
        let walked = {
            let _no_oracles = without_oracles();
            let _no_index = crate::governance::without_link_class_index();
            let started = std::time::Instant::now();
            let walked = evaluate(&inputs);
            let elapsed = started.elapsed();
            assert_eq!(verdicts(&walked), verdicts(&evaluator));
            elapsed
        };
        eprintln!("OWN-4 {handovers} handovers walking the chain per judgment: {walked:?}");
        timings.push(elapsed);
        judged.push(evaluator.judgments());
        assert!(
            verdict(&evaluator, last).is_effective(),
            "the last handover stands"
        );
        assert_eq!(
            evaluator.owner(),
            Some(if handovers % 2 == 1 { MEMBER } else { OWNER })
        );
        let measured = evaluator.measurements();
        eprintln!(
            "OWN-4 {handovers} handovers ({} title records): {elapsed:?}, judgments {}; \
             judgment {:.1} ms, settle {:.1} ms; by kind {:?}",
            handovers * 2,
            evaluator.judgments(),
            measured.judgment_nanos as f64 / 1e6,
            measured.settle_nanos as f64 / 1e6,
            evaluator.judgment_kinds()
        );
    }
    assert!(
        judged[1] < judged[0] * 5,
        "title-record judgments grew superlinearly: {judged:?}"
    );
    // Four times the title records: about four times the time.
    assert!(
        timings[1] < timings[0] * 6,
        "title-record evaluation grew superlinearly: {timings:?}"
    );
}

/// Round 9: after `handovers` handovers ending at MEMBER, THIRD leaves, and
/// then joins again through MEMBER's invite and leaves `handovers` times.
/// Each leave reads the ownership chain (`owner_facing`).
fn chain_readers(cast: &[Author], handovers: usize) -> Vec<GovernanceInput> {
    let mut story = Story::new(cast, 6350, member_bits());
    let (member, third) = join_both(&mut story);
    let mut last = story.hand_over(0, 2, MEMBER, member, vec![member, third]);
    for hop in 0..handovers - 1 {
        last = if hop % 2 == 0 {
            story.hand_over(2, 0, OWNER, story.genesis, vec![last])
        } else {
            story.hand_over(0, 2, MEMBER, member, vec![last])
        };
    }
    let mut previous = story.deny(
        4,
        RoomScopedDenialKind::MEMBER_LEFT,
        THIRD,
        Some(third),
        vec![last],
    );
    for _ in 0..handovers {
        let invite = story.invite(2, THIRD, vec![previous]);
        let rejoin = story.accept(4, invite, vec![invite]);
        previous = story.deny(
            4,
            RoomScopedDenialKind::MEMBER_LEFT,
            THIRD,
            Some(rejoin),
            vec![rejoin],
        );
    }
    story.inputs()
}

/// Round 9: denials, purges and role changes read the ownership chain. It is
/// kept in the rules memo with a wake-up from `propagate`, so twice the
/// handovers and twice the readers cost about twice, and the chain is walked
/// a bounded number of times rather than once per reader. Round 10: each
/// rejoin weighs only the denials its invite had not seen, so acceptance
/// judgments cost about twice too. The timed runs
/// have the whole-past oracles off; the smaller history is also judged with
/// every oracle on, the kept chain checked against a fresh walk at every
/// read, and the same build without the memo gives the before numbers.
#[test]
fn ownership_chain_readers_stay_near_linear() {
    let cast = cast();
    let mut timings = Vec::new();
    let mut walks = Vec::new();
    let mut accepted = Vec::new();
    for handovers in [61_usize, 121] {
        let inputs = chain_readers(&cast, handovers);
        let checked = (handovers == 61).then(|| verdicts(&evaluate(&inputs)));
        // As of round 8 (every reader walks the chain), round 9 (the kept
        // chain), round 10 (the kept enders and the join denial index) and
        // round 11 (the live-incarnation index).
        for round in [8, 9, 10, 11] {
            let _walk = (round < 9).then(crate::governance::without_ownership_chain_memo);
            let _enders = (round < 10).then(crate::governance::without_enders_memo);
            let _scan = (round < 10).then(crate::governance::without_join_denial_index);
            let _live = (round < 11).then(crate::governance::without_live_incarnation_index);
            let _no_oracles = without_oracles();
            let started = std::time::Instant::now();
            let evaluator = evaluate(&inputs);
            let elapsed = started.elapsed();
            if let Some(checked) = &checked {
                assert_eq!(&verdicts(&evaluator), checked, "round {round}");
            }
            assert_eq!(evaluator.owner(), Some(MEMBER));
            assert!(!evaluator.state().is_member(THIRD));
            let kinds = evaluator.judgment_kinds();
            let acceptance_nanos = kinds
                .get("TargetInviteAccepted")
                .map_or(0, |(_, nanos)| *nanos);
            eprintln!(
                "chain readers, {handovers} handovers, round {round}: {elapsed:?}, judgments {}, \
                 chain walks {}, acceptance judgment {:.1} ms; settle {:.1} ms; kinds {kinds:?}",
                evaluator.judgments(),
                evaluator.ownership_chain_walks(),
                acceptance_nanos as f64 / 1e6,
                evaluator.measurements().settle_nanos as f64 / 1e6,
            );
            if round == 11 {
                timings.push(elapsed);
                walks.push(evaluator.ownership_chain_walks());
                accepted.push(acceptance_nanos);
            }
        }
    }
    assert!(
        walks[1] <= walks[0] * 5 / 2,
        "the ownership chain was walked per reader: {walks:?}"
    );
    assert!(
        timings[1] <= timings[0] * 3,
        "ownership chain readers grew superlinearly: {timings:?}"
    );
    assert!(
        accepted[1] <= accepted[0] * 5 / 2,
        "acceptance judgments grew superlinearly: {accepted:?}"
    );
}

/// T17: a large-member Space with one handover. A late forged offer and its
/// acceptance add a bounded number of judgments: no ownership query walks the
/// member set. (The story helper caps one history at 10,000 operations, so
/// this stands at 1,000 generated members; the 5,000-member run is the same
/// shape.)
#[test]
fn t17_a_large_member_space_handover_is_bounded() {
    struct ScaleEntropy(u64);
    impl hub_crypto::EntropySource for ScaleEntropy {
        fn fill(&mut self, destination: &mut [u8]) -> Result<(), hub_crypto::EntropyError> {
            destination.fill(0);
            let bytes = self.0.to_le_bytes();
            let len = destination.len().min(bytes.len());
            destination[..len].copy_from_slice(&bytes[..len]);
            Ok(())
        }
    }
    let mut cast = cast();
    for index in 0..1_000_u64 {
        let mut account = [0_u8; 32];
        account[..8].copy_from_slice(&(index + 1).to_le_bytes());
        cast.push(Author {
            key: DeviceKeyBundle::generate(1, &mut ScaleEntropy(20_000 + index)).unwrap(),
            account: AccountId::from_bytes(account),
            manifest: super::super::MEMBER_MANIFEST,
        });
    }
    let mut story = Story::new(&cast, 6_400, member_bits());
    let genesis = story.genesis;
    let (member, third) = join_both(&mut story);
    for index in 0..1_000_usize {
        let author = index % 2;
        let invite = story.invite(author, cast[5 + index].account, vec![genesis]);
        story.accept(5 + index, invite, vec![invite]);
    }
    let handover = story.hand_over(0, 2, MEMBER, member, vec![genesis]);
    let baseline = evaluate(&story.inputs());
    assert_eq!(baseline.owner(), Some(MEMBER));

    let forged = story.offer(1, THIRD, third, vec![genesis]);
    let rival = story.accept_offer(4, forged, vec![forged]);
    let with_forged = evaluate(&story.inputs());
    assert_eq!(with_forged.owner(), None);
    assert!(!verdict(&with_forged, handover).is_effective());
    assert!(!verdict(&with_forged, rival).is_effective());
    let extra = with_forged.judgments().saturating_sub(baseline.judgments());
    eprintln!(
        "T17 1,000 generated members: baseline {} judgments, forged {extra} more",
        baseline.judgments()
    );
    assert!(
        extra <= 20_000,
        "a late forged offer and acceptance cost {extra} judgments"
    );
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

/// GOV-08: the new owner kicks the founder; the founder's other device, lagging, kicks the new
/// owner naming the genesis. The counter-kick has no effect of its own, and it voids nothing.
#[test]
fn an_ex_owners_counter_kick_leaves_the_owners_kick_of_it() {
    let cast = cast();
    let mut story = Story::new(&cast, 9_601, member_bits());
    let (member, third) = join_both(&mut story);
    let genesis = story.genesis;
    let handover = story.hand_over(0, 2, MEMBER, member, vec![member, third]);
    let owner_kick = story.deny(
        2,
        RoomScopedDenialKind::GRANT_REVOKED,
        OWNER,
        Some(genesis),
        vec![handover],
    );
    assert_eq!(evaluate(&story.inputs()).membership(OWNER), None);
    let counter = story.deny(
        1,
        RoomScopedDenialKind::GRANT_REVOKED,
        MEMBER,
        Some(member),
        vec![member, third],
    );
    let evaluator = assert_order_independent(&story, 9_601);
    without_effect(&evaluator, counter, ScopedRejectReason::OwnerCannotBeDenied);
    effective(&evaluator, owner_kick);
    assert_eq!(evaluator.membership(OWNER), None);
    assert_eq!(evaluator.owner(), Some(MEMBER));
}
