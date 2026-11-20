//! Owner decision 2026-11-20: a banned or kicked member's invites from
//! before its removal stop working. An acceptance of an invite whose issuer a
//! kick or ban removed -- one ending the incarnation the invite was issued
//! under -- has no effect unless that kick or ban had seen it, judged from
//! the records alone, so every peer holding them agrees. This closes the ban
//! evasion through an accomplice account (opus-governance design risk).
use super::*;

/// MEMBER joins and invites THIRD, its accomplice; the owner removes MEMBER
/// with `kind`, having seen the invite when `seen_invite`; THIRD then accepts
/// without naming the removal. Returns the story, MEMBER's join, the invite,
/// the removal and THIRD's acceptance.
fn removed_issuer(
    cast: &[Author],
    kind: RoomScopedDenialKind,
    seen_invite: bool,
) -> (Story<'_>, [RoomOperationId; 4]) {
    let mut story = Story::new(cast, 9_901, member_bits());
    let genesis = story.genesis;
    let invite_member = story.invite(0, MEMBER, vec![genesis]);
    let member = story.accept(2, invite_member, vec![invite_member]);
    let invite = story.invite(2, THIRD, vec![member]);
    let named = (kind != RoomScopedDenialKind::ACCOUNT_BANNED).then_some(member);
    let parents = if seen_invite {
        vec![invite]
    } else {
        vec![member]
    };
    let removal = story.deny(0, kind, MEMBER, named, parents);
    let accepted = story.accept(4, invite, vec![invite]);
    (story, [member, invite, removal, accepted])
}

/// The ban evasion: a banned member's accomplice accepts its pre-ban invite
/// after the ban, without naming it. The join has no effect in every arrival
/// order, whether the ban had seen the invite or not, and the fold agrees.
#[test]
fn a_banned_members_accomplice_cannot_join_through_a_pre_ban_invite() {
    let cast = cast();
    for seen_invite in [true, false] {
        let (story, [member, _, ban, accepted]) =
            removed_issuer(&cast, RoomScopedDenialKind::ACCOUNT_BANNED, seen_invite);
        let evaluator = assert_order_independent(&story, 9_901);
        assert_late_arrivals_settle_alike(&story, &[ban, accepted]);
        let state = fold(&story);
        assert_verdict_matches_fold(&evaluator, &state, ban, GovernanceVerdict::Effective);
        assert_verdict_matches_fold(&evaluator, &state, member, GovernanceVerdict::Effective);
        assert_verdict_matches_fold(
            &evaluator,
            &state,
            accepted,
            no_effect(ScopedRejectReason::InviteIssuerLostRight),
        );
        assert_eq!(evaluator.membership(MEMBER), None, "seen {seen_invite}");
        assert_eq!(evaluator.membership(THIRD), None, "seen {seen_invite}");
        assert!(!state.is_member(THIRD));
    }
}

/// A kick ends the issuer's invites alike.
#[test]
fn a_kicked_members_pre_kick_invite_stops_working() {
    let cast = cast();
    let (story, [_, _, kick, accepted]) =
        removed_issuer(&cast, RoomScopedDenialKind::GRANT_REVOKED, true);
    let evaluator = assert_order_independent(&story, 9_902);
    assert_late_arrivals_settle_alike(&story, &[kick, accepted]);
    let state = fold(&story);
    assert_verdict_matches_fold(&evaluator, &state, kick, GovernanceVerdict::Effective);
    assert_verdict_matches_fold(
        &evaluator,
        &state,
        accepted,
        no_effect(ScopedRejectReason::InviteIssuerLostRight),
    );
    assert_eq!(evaluator.membership(THIRD), None);
}

/// A join the ban had seen happened before it: it keeps its effect.
#[test]
fn a_join_the_removal_had_seen_keeps_its_effect() {
    let cast = cast();
    let mut story = Story::new(&cast, 9_903, member_bits());
    let genesis = story.genesis;
    let invite_member = story.invite(0, MEMBER, vec![genesis]);
    let member = story.accept(2, invite_member, vec![invite_member]);
    let invite = story.invite(2, THIRD, vec![member]);
    let third = story.accept(4, invite, vec![invite]);
    let ban = story.deny(
        0,
        RoomScopedDenialKind::ACCOUNT_BANNED,
        MEMBER,
        None,
        vec![third],
    );
    let evaluator = assert_order_independent(&story, 9_903);
    let state = fold(&story);
    for effective in [ban, third] {
        assert_verdict_matches_fold(&evaluator, &state, effective, GovernanceVerdict::Effective);
    }
    assert_eq!(evaluator.membership(THIRD), Some(third));
    assert_eq!(evaluator.membership(MEMBER), None);
}
