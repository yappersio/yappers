//! Moderation pack (2026-11-27): the member timeout and the Space's join
//! guard, judged by the evaluator and the fold alike in every order.
use super::*;
use hub_core::room_moderation_controls::{RoomMemberTimedOutAction, RoomSpaceJoinGuardSetAction};

fn timeout_record(
    story: &mut Story<'_>,
    author: usize,
    subject: AccountId,
    until_ms: u64,
    parents: Vec<RoomOperationId>,
) -> RoomOperationId {
    story.tick();
    let action = RoomMemberTimedOutAction {
        version: WireVersion::new(),
        subject_account_id: subject,
        until_ms,
        ext: Default::default(),
    };
    let control = RoomScopedControlAction::member_timed_out(&action).unwrap();
    story.space_record(author, &control, parents)
}

fn guard_record(
    story: &mut Story<'_>,
    author: usize,
    lockdown: bool,
    parents: Vec<RoomOperationId>,
) -> RoomOperationId {
    story.tick();
    let action = RoomSpaceJoinGuardSetAction {
        version: WireVersion::new(),
        lockdown,
        max_joins: 10,
        per_minutes: 5,
        ext: Default::default(),
    };
    let control = RoomScopedControlAction::space_join_guard_set(&action).unwrap();
    story.space_record(author, &control, parents)
}

/// A timeout needs `moderate_members`, may last at most a week, and follows
/// the role order a purge does: one of the owner has no effect, nor has one
/// of an Admin by anyone but the owner. A later version lifts it.
#[test]
fn a_timeout_needs_its_bit_and_follows_the_role_order() {
    let cast = cast();
    let bits = member_bits().union(RoomPermissions::MODERATE_MEMBERS);
    let mut story = Story::new(&cast, 461, bits);
    let (member, third) = join_both(&mut story);
    let now = story.builder.clock();
    let until = now + 3_600_000;
    let of_owner = timeout_record(&mut story, 4, OWNER, until, vec![member, third]);
    let by_member = timeout_record(&mut story, 2, THIRD, until, vec![of_owner]);
    let appointment = story.appoint(0, THIRD, third, vec![by_member]);
    let of_admin = timeout_record(&mut story, 2, THIRD, until, vec![appointment]);
    let by_owner = timeout_record(&mut story, 0, THIRD, until, vec![of_admin]);
    let lift = timeout_record(&mut story, 0, THIRD, 0, vec![by_owner]);
    let too_long = timeout_record(
        &mut story,
        0,
        MEMBER,
        now + hub_core::limits::MEMBER_TIMEOUT_MAX_MS + 3_600_000,
        vec![lift],
    );
    let evaluator = assert_order_independent(&story, 461);
    let state = fold(&story);
    assert_verdict_matches_fold(
        &evaluator,
        &state,
        of_owner,
        no_effect(ScopedRejectReason::OwnerCannotBeTimedOut),
    );
    assert_verdict_matches_fold(&evaluator, &state, by_member, GovernanceVerdict::Effective);
    assert_verdict_matches_fold(
        &evaluator,
        &state,
        of_admin,
        no_effect(ScopedRejectReason::PrivilegedSubject),
    );
    assert_verdict_matches_fold(&evaluator, &state, by_owner, GovernanceVerdict::Effective);
    assert_verdict_matches_fold(&evaluator, &state, lift, GovernanceVerdict::Effective);
    assert_verdict_matches_fold(
        &evaluator,
        &state,
        too_long,
        GovernanceVerdict::Reject(GovernanceRejectReason::Rule(
            ScopedRejectReason::TimeoutTooLong,
        )),
    );
    let governance = evaluator.state();
    let moderation = governance.moderation();
    let versions: Vec<_> = moderation
        .timeouts_of(THIRD)
        .iter()
        .map(|timeout| timeout.operation_id)
        .collect();
    assert_eq!(versions.len(), 3);
    assert!(versions.contains(&by_member) && versions.contains(&lift));
    assert!(moderation.timeouts_of(OWNER).is_empty());
    // The lift is the latest version: nothing is in force after it.
    assert_eq!(moderation.timeout_until_at(THIRD, now + 600_000), None);
    // A timeout takes no membership and no role.
    assert!(governance.is_member(THIRD));
}

/// A member without `moderate_members` times nobody out.
#[test]
fn a_timeout_without_the_bit_is_refused() {
    let cast = cast();
    let mut story = Story::new(&cast, 462, member_bits());
    let (member, third) = join_both(&mut story);
    let until = story.builder.clock() + 60_000;
    let denied = timeout_record(&mut story, 2, THIRD, until, vec![member, third]);
    let evaluator = assert_order_independent(&story, 462);
    let state = fold(&story);
    assert_verdict_matches_fold(
        &evaluator,
        &state,
        denied,
        GovernanceVerdict::Reject(GovernanceRejectReason::Rule(
            ScopedRejectReason::TimeoutPermissionDenied,
        )),
    );
    assert!(evaluator.state().moderation().timeouts_of(THIRD).is_empty());
}

/// The lockdown: an invite whose issuer had seen it admits nobody, one that
/// had not seen it still does, and one after it is switched off does again.
/// The guard needs `manage_space`.
#[test]
fn an_invite_signed_after_the_lockdown_admits_nobody() {
    let cast = cast_with_fourth();
    let mut story = Story::new(&cast, 463, member_bits().union(RoomPermissions::INVITE));
    let (member, third) = join_both(&mut story);
    let denied_guard = guard_record(&mut story, 2, true, vec![member, third]);
    let lockdown = guard_record(&mut story, 0, true, vec![member, third]);
    let racing = story.invite(4, FOURTH, vec![member, third]);
    let refused = story.invite(0, FOURTH, vec![lockdown]);
    let reopened = guard_record(&mut story, 0, false, vec![refused]);
    let admitted = story.invite(0, FOURTH, vec![reopened]);
    let evaluator = assert_order_independent(&story, 463);
    let state = fold(&story);
    assert_verdict_matches_fold(
        &evaluator,
        &state,
        denied_guard,
        GovernanceVerdict::Reject(GovernanceRejectReason::Rule(
            ScopedRejectReason::JoinGuardPermissionDenied,
        )),
    );
    assert_verdict_matches_fold(&evaluator, &state, lockdown, GovernanceVerdict::Effective);
    assert_verdict_matches_fold(&evaluator, &state, racing, GovernanceVerdict::Effective);
    assert_verdict_matches_fold(
        &evaluator,
        &state,
        refused,
        no_effect(ScopedRejectReason::SpaceLockedDown),
    );
    assert_verdict_matches_fold(&evaluator, &state, admitted, GovernanceVerdict::Effective);
    let governance = evaluator.state();
    let guard = governance.moderation().join_guard().unwrap();
    assert!(!guard.lockdown);
    assert_eq!(guard.max_joins, 10);
}

/// Forward compatibility: a build that does not know a moderation pack kind
/// -- here the next odd code, as an older build reads 69 or 71 -- stores
/// the record without effect, reports that the Space needs an update, and
/// keeps every member's standing.
#[test]
fn an_older_build_stores_a_moderation_pack_record_without_effect() {
    let cast = cast();
    let mut story = Story::new(&cast, 464, member_bits());
    let (member, third) = join_both(&mut story);
    let (unknown, input) = unknown_record(&mut story, 73, vec![member, third]);
    let mut inputs = story.inputs();
    inputs.push(input);
    let evaluator = evaluate(&inputs);
    assert_eq!(
        verdict(&evaluator, unknown),
        no_effect(ScopedRejectReason::UnknownToThisBuild)
    );
    assert!(evaluator.update_required());
    assert_eq!(evaluator.membership(MEMBER), Some(member));
    assert!(evaluator.state().moderation().is_empty());
}
