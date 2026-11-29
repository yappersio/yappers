//! Moderation pack (2026-11-27): the member timeout and the Space's join
//! guard, judged by the evaluator and the fold alike in every order.
use super::*;
use hub_core::{
    room_moderation_controls::{RoomMemberTimedOutAction, RoomSpaceJoinGuardSetAction},
    room_scoped_control::RoomTargetInviteExt,
};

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
    invite_generation: u32,
    parents: Vec<RoomOperationId>,
) -> RoomOperationId {
    story.tick();
    let action = RoomSpaceJoinGuardSetAction {
        version: WireVersion::new(),
        lockdown,
        max_joins: 10,
        per_minutes: 5,
        invite_generation,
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

/// Story steps for 310 seconds of signed time: past the allowed skew, and
/// two of them stay below the tests' evaluator clock.
const PHASE: usize = 620_000;

/// `author`'s invite of `target` minted under `generation`.
fn invite_under(
    story: &mut Story<'_>,
    author: usize,
    target: AccountId,
    generation: u32,
    parents: Vec<RoomOperationId>,
) -> RoomOperationId {
    story.tick();
    let action = RoomTargetInviteAction {
        version: WireVersion::new(),
        target_account_id: target,
        invite_nonce: story.builder.nonce(),
        expires_at_ms: default_room_target_invite_expiry(story.builder.clock()).unwrap(),
        ext: RoomTargetInviteExt {
            generation: (generation > 0).then_some(generation),
            ..RoomTargetInviteExt::default()
        },
    };
    let control = RoomScopedControlAction::target_invite_created(&action).unwrap();
    story.space_record(author, &control, parents)
}

/// The lockdown, by signed time and the invite generation: no invite minted
/// during it has effect; one minted before it is refused after it and stays
/// refused once it is lifted, since lifting keeps the raised generation; a
/// fresh invite of the new generation admits. The guard needs
/// `manage_space`. Evaluator and fold agree in every order.
#[test]
fn an_invite_from_before_the_lockdown_stays_refused_after_it() {
    let cast = cast_with_fourth();
    let mut story = Story::new(&cast, 463, member_bits().union(RoomPermissions::INVITE));
    let (member, third) = join_both(&mut story);
    let old = invite_under(&mut story, 0, FOURTH, 0, vec![member, third]);
    // Each phase lies well past the allowed clock skew after the one before.
    story.builder.step += PHASE;
    let denied_guard = guard_record(&mut story, 2, true, 1, vec![old]);
    let lockdown = guard_record(&mut story, 0, true, 1, vec![old]);
    let during = invite_under(&mut story, 4, FOURTH, 1, vec![lockdown]);
    story.builder.step += PHASE;
    let reopened = guard_record(&mut story, 0, false, 1, vec![during]);
    let old_join = story.accept(5, old, vec![old, reopened]);
    let stale = invite_under(&mut story, 4, FOURTH, 0, vec![old_join]);
    let fresh = invite_under(&mut story, 0, FOURTH, 1, vec![stale]);
    let joined = story.accept(5, fresh, vec![fresh]);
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
    for effective in [old, lockdown, reopened, fresh, joined] {
        assert_verdict_matches_fold(&evaluator, &state, effective, GovernanceVerdict::Effective);
    }
    assert_verdict_matches_fold(
        &evaluator,
        &state,
        during,
        no_effect(ScopedRejectReason::SpaceLockedDown),
    );
    for refused in [old_join, stale] {
        assert_verdict_matches_fold(
            &evaluator,
            &state,
            refused,
            no_effect(ScopedRejectReason::InviteFromBeforeLockdown),
        );
    }
    assert_eq!(evaluator.membership(FOURTH), Some(joined));
    let governance = evaluator.state();
    let guard = governance.moderation().join_guard().unwrap();
    assert!(!guard.lockdown);
    assert_eq!(guard.invite_generation, 1);
}

/// A join signed to look older than a lockdown its record never saw -- it
/// names only what came before the lockdown -- does not slip under it: a
/// guard that had not seen a join and is signed after the join's claimed
/// time refuses it, as a lagging Admin's kick voids an unseen join of a
/// removed issuer's invite (owner decision 2026-11-20). Evaluator and fold
/// agree in every order.
#[test]
fn a_join_backdated_under_an_unseen_lockdown_is_refused() {
    let cast = cast_with_fourth();
    let mut story = Story::new(&cast, 465, member_bits().union(RoomPermissions::INVITE));
    let (member, third) = join_both(&mut story);
    let old = invite_under(&mut story, 0, FOURTH, 0, vec![member, third]);
    let claimed = story.builder.step;
    story.builder.step += PHASE;
    let lockdown = guard_record(&mut story, 0, true, 1, vec![old]);
    let now = story.builder.step;
    story.builder.step = claimed;
    let backdated = story.accept(5, old, vec![old]);
    story.builder.step = now;
    let evaluator = assert_order_independent(&story, 465);
    let state = fold(&story);
    for effective in [old, lockdown] {
        assert_verdict_matches_fold(&evaluator, &state, effective, GovernanceVerdict::Effective);
    }
    assert_verdict_matches_fold(
        &evaluator,
        &state,
        backdated,
        no_effect(ScopedRejectReason::SpaceLockedDown),
    );
    assert_eq!(evaluator.membership(FOURTH), None);
}

/// Two Admins' guards: one raises the invite generation in a lockdown,
/// the other -- signed later from a view that had not seen it -- names the
/// old generation. The generation never falls back: an invite from before
/// the lockdown stays refused, by the evaluator, the fold and the guard the
/// Space reports.
#[test]
fn a_stale_guard_never_lowers_the_invite_generation() {
    let cast = cast_with_fourth();
    let mut story = Story::new(&cast, 466, member_bits().union(RoomPermissions::INVITE));
    let (member, third) = join_both(&mut story);
    let appointment = story.appoint(0, THIRD, third, vec![member, third]);
    let old = invite_under(&mut story, 0, FOURTH, 0, vec![appointment]);
    story.builder.step += PHASE;
    let lockdown = guard_record(&mut story, 0, true, 1, vec![old]);
    let stale = guard_record(&mut story, 4, false, 0, vec![old]);
    story.builder.step += PHASE;
    let late_join = story.accept(5, old, vec![old, lockdown, stale]);
    let evaluator = assert_order_independent(&story, 466);
    let state = fold(&story);
    for effective in [old, lockdown, stale] {
        assert_verdict_matches_fold(&evaluator, &state, effective, GovernanceVerdict::Effective);
    }
    assert_verdict_matches_fold(
        &evaluator,
        &state,
        late_join,
        no_effect(ScopedRejectReason::InviteFromBeforeLockdown),
    );
    assert_eq!(evaluator.membership(FOURTH), None);
    let governance = evaluator.state();
    let guard = governance.moderation().join_guard().unwrap();
    assert!(!guard.lockdown, "the later guard lifted the lockdown");
    assert_eq!(guard.invite_generation, 1, "but not the generation");
}

/// An invite claiming an invite generation no guard had raised to by its
/// own signed time counts as minted under the generation then in force: a
/// later raise refuses a join through it, whatever it claims. Evaluator and
/// fold agree in every order.
#[test]
fn an_invite_claiming_a_future_generation_does_not_survive_a_raise() {
    let cast = cast_with_fourth();
    let mut story = Story::new(&cast, 467, member_bits().union(RoomPermissions::INVITE));
    let (member, third) = join_both(&mut story);
    let forged = invite_under(&mut story, 2, FOURTH, 5, vec![member, third]);
    story.builder.step += PHASE;
    let lockdown = guard_record(&mut story, 0, true, 1, vec![forged]);
    story.builder.step += PHASE;
    let reopened = guard_record(&mut story, 0, false, 1, vec![lockdown]);
    story.builder.step += PHASE;
    let join = story.accept(5, forged, vec![forged, reopened]);
    let evaluator = assert_order_independent(&story, 467);
    let state = fold(&story);
    for effective in [forged, lockdown, reopened] {
        assert_verdict_matches_fold(&evaluator, &state, effective, GovernanceVerdict::Effective);
    }
    assert_verdict_matches_fold(
        &evaluator,
        &state,
        join,
        no_effect(ScopedRejectReason::InviteFromBeforeLockdown),
    );
    assert_eq!(evaluator.membership(FOURTH), None);
}

/// An honest invite whose author's clock runs behind the moderator who
/// raised the generation: signed eight minutes before the raise, yet the
/// raise is in its causal past (through a third member's record signed four
/// minutes before it). Its claimed generation stands by that causal past,
/// so a join through it after the raise has effect; a claim with no such
/// past stays capped by the guards signed by its time. Evaluator and fold
/// agree in every order.
#[test]
fn a_skewed_inviter_that_saw_the_raise_keeps_its_generation() {
    let cast = cast_with_fourth();
    let mut story = Story::new(&cast, 468, member_bits().union(RoomPermissions::INVITE));
    let (member, third) = join_both(&mut story);
    story.builder.step += 2 * PHASE;
    let lockdown = guard_record(&mut story, 0, true, 1, vec![member, third]);
    let raised_at = story.builder.step;
    let reopened = guard_record(&mut story, 0, false, 1, vec![lockdown]);
    // Four minutes behind: a third member's record naming the reopening.
    story.builder.step = raised_at - 480_000;
    let relay = invite_under(&mut story, 4, OWNER, 1, vec![reopened]);
    // Eight minutes behind: the invite names the relay only.
    story.builder.step = raised_at - 960_000;
    let skewed = invite_under(&mut story, 2, FOURTH, 1, vec![relay]);
    story.builder.step = raised_at + PHASE;
    let join = story.accept(5, skewed, vec![skewed, reopened]);
    let evaluator = assert_order_independent(&story, 468);
    let state = fold(&story);
    for effective in [lockdown, reopened, relay, skewed, join] {
        assert_verdict_matches_fold(&evaluator, &state, effective, GovernanceVerdict::Effective);
    }
    assert_eq!(evaluator.membership(FOURTH), Some(join));
}

/// Cost (no super-linear governance): `count` invites a member signs on
/// one chain, each dated well before a join guard signed later and each
/// deeper than it, ask whether the guard is in their causal past. The
/// ancestry visits that costs over the whole history.
fn backdated_chain_visits(count: usize) -> u64 {
    let cast = cast_with_fourth();
    let mut story = Story::new(&cast, 469, member_bits().union(RoomPermissions::INVITE));
    let (member, third) = join_both(&mut story);
    let claimed = story.builder.step;
    story.builder.step += 2 * PHASE;
    let _guard = guard_record(&mut story, 0, false, 1, vec![member, third]);
    let after = story.builder.step;
    story.builder.step = claimed;
    let mut previous = member;
    for _ in 0..count {
        previous = invite_under(&mut story, 2, FOURTH, 1, vec![previous]);
    }
    story.builder.step = after;
    let inputs = story.inputs();
    let _no_oracles = super::without_oracles();
    evaluate(&inputs).ancestry_walk_visits()
}

/// A member with the invite right signing a long chain of backdated
/// invites costs ancestry visits linear in the chain: twice the invites
/// cost about twice the visits, never a walk per invite down the chain.
#[test]
fn backdated_invites_cost_linear_guard_checks() {
    let few = backdated_chain_visits(150);
    let many = backdated_chain_visits(300);
    eprintln!("backdated invite chain: 150 -> {few} visits, 300 -> {many} visits");
    assert!(
        many * 2 <= few * 5,
        "guard checks of backdated invites grew super-linearly: {few} -> {many}"
    );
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
