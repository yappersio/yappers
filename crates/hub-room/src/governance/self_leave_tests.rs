//! ADR 0063 R2: which self-leave takes effect. A member's leaves of one
//! incarnation are judged by the ordinary rules, never by operation id, and
//! two self-leaves of one account never cut each other.
use super::*;

fn leave(
    story: &mut Story<'_>,
    device: usize,
    membership: RoomOperationId,
    parents: Vec<RoomOperationId>,
) -> RoomOperationId {
    story.deny(
        device,
        RoomScopedDenialKind::MEMBER_LEFT,
        MEMBER,
        Some(membership),
        parents,
    )
}

/// R2: a later, lower-id leave dated past the future slack never undoes the
/// first leave, before or after its date.
#[test]
fn r2_a_later_lower_id_future_dated_leave_does_not_undo_the_first() {
    let cast = cast();
    let mut chosen = None;
    for offset in 0..64_usize {
        let mut story = Story::new(&cast, 7001, member_bits());
        story.builder.step += offset;
        let (member, _) = join_both(&mut story);
        let first = leave(&mut story, 2, member, vec![member]);
        story.builder.step = 2 * usize::try_from(NOW_MS + FUTURE_DATED_MS).unwrap() + offset;
        let second = leave(&mut story, 2, member, vec![first]);
        if second < first {
            chosen = Some(offset);
            break;
        }
    }
    let Some(offset) = chosen else {
        panic!("the helper produced no lower-id future-dated leave in 64 tries");
    };
    let mut story = Story::new(&cast, 7001, member_bits());
    story.builder.step += offset;
    let (member, _) = join_both(&mut story);
    let first = leave(&mut story, 2, member, vec![member]);
    story.builder.step = 2 * usize::try_from(NOW_MS + FUTURE_DATED_MS).unwrap() + offset;
    let second = leave(&mut story, 2, member, vec![first]);
    assert!(second < first);

    let inputs = story.inputs();
    let pending = evaluate(&inputs);
    assert_eq!(verdict(&pending, first), GovernanceVerdict::Effective);
    assert!(!verdict(&pending, second).is_effective());
    assert_eq!(pending.membership(MEMBER), None);

    let mut due = GovernanceEvaluator::new(story.room(), NOW_MS + FUTURE_DATED_MS + 10_000);
    due.insert(inputs);
    assert_eq!(verdict(&due, first), GovernanceVerdict::Effective);
    assert!(!verdict(&due, second).is_effective());
    assert_eq!(due.membership(MEMBER), None);
}

/// R2: two concurrent leaves from two devices of one member both stand and
/// end the membership; neither cuts the other.
#[test]
fn r2_two_concurrent_leaves_from_two_devices_leave_the_member_gone() {
    let cast = cast();
    let mut story = Story::new(&cast, 7002, member_bits());
    let (member, _) = join_both(&mut story);
    let first = leave(&mut story, 2, member, vec![member]);
    let second = leave(&mut story, 3, member, vec![member]);
    let evaluator = assert_order_independent(&story, 7002);
    for leaf in [first, second] {
        assert_eq!(verdict(&evaluator, leaf), GovernanceVerdict::Effective);
        assert_eq!(evaluator.cut_component_size(leaf), 1);
    }
    assert_eq!(evaluator.membership(MEMBER), None);
}

/// R2: an old refused leave of the owner never blocks a later real leave of
/// the same incarnation, whichever operation id it carries.
#[test]
fn r2_an_old_refused_leave_does_not_block_a_later_real_leave() {
    let cast = cast();
    let mut lower = None;
    let mut higher = None;
    for offset in 0..64_usize {
        let mut story = Story::new(&cast, 7003, member_bits());
        story.builder.step += offset;
        let (member, third) = join_both(&mut story);
        let handover = story.hand_over(0, 2, MEMBER, member, vec![member, third]);
        let old = leave(&mut story, 3, member, vec![member]);
        let second = story.hand_over(2, 4, THIRD, third, vec![handover]);
        let real = leave(&mut story, 2, member, vec![second]);
        if old < real && lower.is_none() {
            lower = Some(offset);
        }
        if old > real && higher.is_none() {
            higher = Some(offset);
        }
        if lower.is_some() && higher.is_some() {
            break;
        }
    }
    let (Some(lower), Some(higher)) = (lower, higher) else {
        panic!("the helper produced no lower and higher refused leave ids in 64 tries");
    };
    for offset in [lower, higher] {
        let mut story = Story::new(&cast, 7003, member_bits());
        story.builder.step += offset;
        let (member, third) = join_both(&mut story);
        let handover = story.hand_over(0, 2, MEMBER, member, vec![member, third]);
        let old = leave(&mut story, 3, member, vec![member]);
        let second = story.hand_over(2, 4, THIRD, third, vec![handover]);
        let real = leave(&mut story, 2, member, vec![second]);
        let evaluator = assert_order_independent(&story, 7003);
        assert_eq!(
            verdict(&evaluator, old),
            no_effect(ScopedRejectReason::OwnerCannotBeDenied)
        );
        assert_eq!(verdict(&evaluator, real), GovernanceVerdict::Effective);
        assert_eq!(evaluator.membership(MEMBER), None);
    }
}
