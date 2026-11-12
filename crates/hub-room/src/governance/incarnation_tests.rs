//! Deep audit 2026-11-12 (H1, H2, M3, L3) and the adversarial review of the
//! lagging-denial fix (G1, G3, G5): one incarnation model, judged by causal
//! facts. Linked as a child of governance/tests.rs.
use super::*;

/// MEMBER accepts two invites from two devices, neither acceptance having
/// seen the other, and THIRD then kicks the second incarnation, having seen
/// both. Returns the two acceptances, the kick and an invite MEMBER's first
/// device signs under the first incarnation outside the kick's frontier --
/// the kick had not seen it.
fn two_live_incarnations(cast: &[Author]) -> (Story<'_>, [RoomOperationId; 4]) {
    let mut story = Story::new(cast, 9501, member_bits());
    let genesis = story.genesis;
    let invite_first = story.invite(0, MEMBER, vec![genesis]);
    let invite_second = story.invite(1, MEMBER, vec![genesis]);
    let first = story.accept(2, invite_first, vec![invite_first]);
    let after_kick = story.invite(2, FOURTH, vec![first]);
    let second = story.accept(3, invite_second, vec![invite_second]);
    let invite_third = story.invite(0, THIRD, vec![first, second]);
    let third = story.accept(4, invite_third, vec![invite_third]);
    let kick = story.deny(
        4,
        RoomScopedDenialKind::GRANT_REVOKED,
        MEMBER,
        Some(second),
        vec![third],
    );
    (story, [first, second, kick, after_kick])
}

/// Deep audit 2026-11-12, H1: a kick naming one of two live incarnations
/// ends both. MEMBER is no member, the first incarnation's lanes are taken
/// by the kick, and a record under the first incarnation the kick had not
/// seen has no effect. The fold agrees, in every order.
#[test]
fn a_kick_ends_every_live_incarnation_it_had_seen() {
    let cast = cast_with_fourth();
    let (story, [first, second, kick, after_kick]) = two_live_incarnations(&cast);
    let evaluator = assert_order_independent(&story, 9501);
    let state = fold(&story);
    for effective in [first, second, kick] {
        assert_verdict_matches_fold(&evaluator, &state, effective, GovernanceVerdict::Effective);
    }
    assert_eq!(evaluator.membership(MEMBER), None);
    assert_eq!(state.membership(MEMBER), None);
    for incarnation in [first, second] {
        assert!(
            evaluator
                .state()
                .incarnation_denials(MEMBER, incarnation)
                .any(|denial| denial == kick)
        );
        assert!(
            state
                .incarnation_denials(MEMBER, incarnation)
                .any(|denial| denial == kick)
        );
    }
    assert_eq!(
        verdict(&evaluator, after_kick),
        no_effect(ScopedRejectReason::AfterDenialCutoff)
    );
    assert!(!state.is_effective(after_kick));
}

/// Deep audit 2026-11-12, H1: an acceptance that had seen a live
/// incarnation of its account has no effect (ADR 0054
/// `TargetAlreadyMember`), so a member never founds a second incarnation
/// a kick of the first would leave alive. After a kick of the first, a new
/// invite's acceptance founds one again. The fold agrees, in every order.
#[test]
fn a_member_cannot_found_a_second_incarnation() {
    let cast = cast();
    let mut story = Story::new(&cast, 9502, member_bits());
    let genesis = story.genesis;
    let invite_first = story.invite(0, MEMBER, vec![genesis]);
    let first = story.accept(2, invite_first, vec![invite_first]);
    let invite_second = story.invite(0, MEMBER, vec![first]);
    let second = story.accept(3, invite_second, vec![invite_second, first]);
    let evaluator = assert_order_independent(&story, 9502);
    let state = fold(&story);
    assert_verdict_matches_fold(
        &evaluator,
        &state,
        second,
        no_effect(ScopedRejectReason::TargetAlreadyMember),
    );
    assert_eq!(evaluator.membership(MEMBER), Some(first));
    assert_eq!(state.membership(MEMBER), Some(first));

    let kick = story.deny(
        0,
        RoomScopedDenialKind::GRANT_REVOKED,
        MEMBER,
        Some(first),
        vec![second],
    );
    let invite_third = story.invite(0, MEMBER, vec![kick]);
    let rejoin = story.accept(2, invite_third, vec![invite_third]);
    let evaluator = assert_order_independent(&story, 9503);
    let state = fold(&story);
    assert_verdict_matches_fold(&evaluator, &state, rejoin, GovernanceVerdict::Effective);
    assert_eq!(evaluator.membership(MEMBER), Some(rejoin));
    assert_eq!(state.membership(MEMBER), Some(rejoin));
}
